//! Stable ownership of child traffic. A thread belongs to its original spawn
//! call; activity ids and early thread notifications are never document ids.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use halterio_proto::AgentEvent;

use super::normalize::{ChildStream, Phase, collab_spawn_child, item_type, map_item};

const MAX_PENDING_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
struct Pending {
    events: Vec<AgentEvent>,
    bytes: usize,
}

pub(super) struct Subagents {
    root: String,
    spawns: HashMap<String, String>,
    pending: HashMap<String, Pending>,
    pending_bytes: usize,
    warned_overflow: bool,
    streams: HashMap<String, ChildStream>,
    emitted_spawns: HashSet<String>,
    resolved_spawns: HashSet<String>,
    /// Child thread → its turn in flight (`turn/started` until its end): what
    /// `turn/interrupt` needs to stop that one subagent.
    active_turns: HashMap<String, String>,
}

impl Subagents {
    pub(super) fn new(root: String) -> Self {
        Self {
            root,
            spawns: HashMap::new(),
            pending: HashMap::new(),
            pending_bytes: 0,
            warned_overflow: false,
            streams: HashMap::new(),
            emitted_spawns: HashSet::new(),
            resolved_spawns: HashSet::new(),
            active_turns: HashMap::new(),
        }
    }

    /// The child thread and its turn in flight for the subagent `spawn`
    /// owns: `turn/interrupt` on exactly that pair stops it alone (verified
    /// live against Codex 0.171.0, multi-agent v1 and v2). `None` when the
    /// subagent is between turns or unknown.
    pub(super) fn live_turn(&self, spawn: &str) -> Option<(String, String)> {
        self.spawns
            .iter()
            .filter(|(_, owner)| owner.as_str() == spawn)
            .find_map(|(child, _)| {
                self.active_turns
                    .get(child)
                    .map(|turn| (child.clone(), turn.clone()))
            })
    }

    fn track_turn(&mut self, child: &str, method: &str, params: &Value) {
        let turn = params
            .pointer("/turn/id")
            .or_else(|| params.get("turnId"))
            .and_then(Value::as_str);
        match (method, turn) {
            ("turn/started", Some(turn)) => {
                self.active_turns.insert(child.to_owned(), turn.to_owned());
            }
            ("turn/completed" | "turn/failed" | "turn/aborted", turn) => {
                if turn.is_none() || self.active_turns.get(child).map(String::as_str) == turn {
                    self.active_turns.remove(child);
                }
            }
            ("thread/closed", _) => {
                self.active_turns.remove(child);
            }
            _ => {}
        }
    }

    /// thread/resume returns the stored parent items. Rebuild ownership without
    /// replaying chips or content that already lives in Halterio's documents.
    pub(super) fn restore(&mut self, thread: &Value) {
        for item in thread
            .get("turns")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .flat_map(|turn| {
                turn.get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
            })
        {
            if super::normalize::is_collab_spawn(item)
                || matches!(item_type(item), "subAgentActivity" | "sub_agent_activity")
            {
                self.parent_item(Phase::Completed, item);
            }
        }
    }

    pub(super) fn notification(
        &mut self,
        child: &str,
        method: &str,
        params: &Value,
    ) -> Vec<AgentEvent> {
        self.track_turn(child, method, params);
        let events = self
            .streams
            .entry(child.to_owned())
            .or_default()
            .map(child, method, params);
        self.route(child, events)
    }

    pub(super) fn parent_item(&mut self, phase: Phase, item: &Value) -> Vec<AgentEvent> {
        let activity = matches!(item_type(item), "subAgentActivity" | "sub_agent_activity");
        let child = if activity {
            let path = item.get("agentPath").and_then(Value::as_str).unwrap_or("");
            if matches!(path, "/" | "/root") {
                return Vec::new();
            }
            if !matches!(
                item.get("kind").and_then(Value::as_str),
                Some("started" | "spawned")
            ) {
                return Vec::new();
            }
            item.get("agentThreadId").and_then(Value::as_str)
        } else {
            collab_spawn_child(item)
        };
        if child == Some(self.root.as_str()) {
            return Vec::new();
        }
        let mut item = std::borrow::Cow::Borrowed(item);
        let mut buffered = Vec::new();
        if let Some(child) = child {
            let call = item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            buffered = self.bind(child, &call);
            if let Some(owner) = self.spawns.get(child) {
                item.to_mut()["id"] = owner.clone().into();
            }
        }
        let mut events: Vec<_> = map_item(phase, &item)
            .into_iter()
            .filter(|event| match event {
                // Completed items refresh tool metadata, but a spawn chip must
                // appear once even when its parent text segment has already ended.
                AgentEvent::ToolCall { id, call } if call.is_subagent_spawn() => {
                    self.emitted_spawns.insert(id.clone())
                }
                AgentEvent::ToolResult { id, .. } if self.emitted_spawns.contains(id) => {
                    self.resolved_spawns.insert(id.clone())
                }
                _ => true,
            })
            .collect();
        events.extend(buffered);
        events
    }

    /// Call only for a spawn. Emit its parent chip BEFORE the returned events,
    /// so even a child that finished before registration binds to a real chip.
    pub(super) fn bind(&mut self, child: &str, spawn: &str) -> Vec<AgentEvent> {
        if child.is_empty() || child == self.root || spawn.is_empty() {
            return Vec::new();
        }
        let owner = self
            .spawns
            .entry(child.to_owned())
            .or_insert_with(|| spawn.to_owned());
        let Some(pending) = self.pending.remove(child) else {
            return Vec::new();
        };
        self.pending_bytes -= pending.bytes;
        pending.events.into_iter().map(|e| tag(owner, e)).collect()
    }

    pub(super) fn route(&mut self, child: &str, events: Vec<AgentEvent>) -> Vec<AgentEvent> {
        if child.is_empty() || child == self.root {
            return Vec::new();
        }
        if let Some(owner) = self.spawns.get(child) {
            return events.into_iter().map(|e| tag(owner, e)).collect();
        }
        // A child's output may beat both thread/started and the spawn result.
        // Bound the aggregate backlog for threads that never acquire a spawn.
        for event in events {
            let bytes = serde_json::to_vec(&event).map_or(MAX_PENDING_BYTES, |v| v.len());
            if self.pending_bytes.saturating_add(bytes) > MAX_PENDING_BYTES {
                if !self.warned_overflow {
                    tracing::warn!("Codex unbound child backlog full; dropping excess events");
                    self.warned_overflow = true;
                }
                continue;
            }
            self.pending_bytes += bytes;
            let pending = self.pending.entry(child.to_owned()).or_default();
            pending.bytes += bytes;
            pending.events.push(event);
        }
        Vec::new()
    }
}

fn tag(spawn: &str, event: AgentEvent) -> AgentEvent {
    AgentEvent::Subagent {
        parent_tool_use_id: spawn.to_owned(),
        event: Box::new(event),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> AgentEvent {
        AgentEvent::TextDelta { text: text.into() }
    }

    #[test]
    fn binding_is_stable_and_children_are_independent() {
        let mut children = Subagents::new("root".into());
        children.bind("alpha", "spawn-alpha");
        children.bind("beta", "spawn-beta");
        children.bind("alpha", "later-activity");
        assert_eq!(
            children.route("alpha", vec![text("a")]),
            vec![tag("spawn-alpha", text("a"))]
        );
        assert_eq!(
            children.route("beta", vec![text("b")]),
            vec![tag("spawn-beta", text("b"))]
        );
    }

    #[test]
    fn early_content_waits_for_the_spawn_and_drains_once_in_order() {
        let mut children = Subagents::new("root".into());
        assert!(
            children
                .route("alpha", vec![text("first"), text("second")])
                .is_empty()
        );
        assert_eq!(
            children.bind("alpha", "spawn"),
            vec![tag("spawn", text("first")), tag("spawn", text("second"))]
        );
        assert!(children.bind("alpha", "spawn").is_empty());
        assert_eq!(children.pending_bytes, 0);
    }

    #[test]
    fn root_and_missing_ids_never_bind_or_buffer() {
        let mut children = Subagents::new("root".into());
        for child in ["root", ""] {
            assert!(children.bind(child, "spawn").is_empty());
            assert!(children.route(child, vec![text("noise")]).is_empty());
        }
        children.bind("alpha", "");
        assert!(children.spawns.is_empty());
        assert!(children.pending.is_empty());
    }

    #[test]
    fn a_spawn_names_its_childs_turn_in_flight_and_nothing_between_turns() {
        let mut children = Subagents::new("root".into());
        children.bind("alpha", "spawn-alpha");
        children.bind("beta", "spawn-beta");
        let started = |turn: &str| serde_json::json!({ "threadId": "x", "turn": { "id": turn } });
        assert_eq!(children.live_turn("spawn-alpha"), None);
        children.notification("alpha", "turn/started", &started("t1"));
        children.notification("beta", "turn/started", &started("t9"));
        assert_eq!(
            children.live_turn("spawn-alpha"),
            Some(("alpha".into(), "t1".into()))
        );
        // Another turn's end leaves this one in flight.
        children.notification("alpha", "turn/completed", &started("t0"));
        assert!(children.live_turn("spawn-alpha").is_some());
        children.notification("alpha", "turn/completed", &started("t1"));
        assert_eq!(children.live_turn("spawn-alpha"), None);
        assert_eq!(
            children.live_turn("spawn-beta"),
            Some(("beta".into(), "t9".into()))
        );
        assert_eq!(children.live_turn("spawn-unknown"), None);
        // A follow-up turn is live again.
        children.notification("alpha", "turn/started", &started("t2"));
        assert_eq!(
            children.live_turn("spawn-alpha"),
            Some(("alpha".into(), "t2".into()))
        );
    }

    #[test]
    fn unbound_backlog_is_bounded_without_affecting_known_children() {
        let mut children = Subagents::new("root".into());
        children.route("unknown", vec![text(&"x".repeat(MAX_PENDING_BYTES))]);
        assert!(children.pending.is_empty());
        children.bind("alpha", "spawn");
        assert_eq!(
            children.route("alpha", vec![text("ok")]),
            vec![tag("spawn", text("ok"))]
        );
    }
}
