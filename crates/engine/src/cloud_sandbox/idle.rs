//! Awake sandboxes with nothing running. The edge stops one by itself
//! (after its idle window, or to make room for another) and nothing tells
//! its host, so without this a session's line said "Sandbox ready" for as
//! long as nobody asked (seen live: an hour).
//!
//! With "never" for that window (docs/design/cloud-providers.md §5) the edge
//! still stops a sandbox whose host has been silent for a day, so the host
//! says now and then that it is here ([`super::edge::Activity::alive`]).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use halterio_proto::cloud_sandbox::{SandboxRun, SessionSandboxState};

use super::edge::{Activity, SandboxEdge};
use super::{CloudSandboxes, Slot, lock};

/// The longest one answer of the edge is waited for.
const ANSWER: Duration = Duration::from_secs(8);

/// When each idle sandbox was last said to have its host, by slot key.
pub(super) type Heard = HashMap<String, Instant>;

impl CloudSandboxes {
    /// Compare every sandbox this host shows awake with nothing running to
    /// the edge's list, read once. A record is written only when the edge's
    /// state differs from it.
    pub async fn refresh_idle(&self) {
        let idle: Vec<(Slot, String)> = lock(&self.inner.store)
            .sessions
            .iter()
            .filter(|(_, entry)| {
                matches!(
                    entry.state,
                    SessionSandboxState::Idle | SessionSandboxState::Stopping
                ) && !entry.runs.iter().any(SandboxRun::is_live)
            })
            .filter_map(|(key, entry)| Some((Slot::parse(key), entry.sandbox.as_ref()?.id.clone())))
            .collect();
        lock(&self.inner.heard).retain(|key, _| idle.iter().any(|(slot, _)| slot.key() == *key));
        if idle.is_empty() {
            return;
        }
        let Ok(edge) = self.edge_source().edge() else {
            return;
        };
        let Ok(Ok(list)) = tokio::time::timeout(ANSWER, edge.list()).await else {
            return;
        };
        self.remember_limits(&list);
        let mut awake = Vec::new();
        for (slot, id) in idle {
            // At work on it again meanwhile (a run getting ready).
            if self.is_busy(&slot) {
                continue;
            }
            let Some(known) = self
                .entry(&slot)
                .filter(|entry| entry.sandbox.as_ref().is_some_and(|s| s.id == id))
                .map(|entry| entry.state)
            else {
                continue;
            };
            let view = list.sandboxes.iter().find(|view| view.id == id);
            let now = view.map(|view| SessionSandboxState::from_edge(&view.state));
            if now != Some(known) {
                self.apply(&slot, view).await;
            }
            if now == Some(SessionSandboxState::Idle) {
                awake.push((slot, id));
            }
        }
        let never = list
            .r#use
            .as_ref()
            .is_some_and(|set| set.sandbox_idle_minutes.is_none());
        if never {
            self.say_alive(edge.as_ref(), awake).await;
        }
    }

    /// Tell the edge this host is here, once per [`super::Timing::alive_every`]
    /// for each sandbox. It is no use of the sandbox.
    async fn say_alive(&self, edge: &dyn SandboxEdge, awake: Vec<(Slot, String)>) {
        let alive = Activity {
            alive: Some(true),
            ..Default::default()
        };
        for (slot, id) in awake {
            let key = slot.key();
            let due = lock(&self.inner.heard)
                .get(&key)
                .is_none_or(|at| at.elapsed() >= self.inner.timing.alive_every);
            if !due {
                continue;
            }
            match tokio::time::timeout(ANSWER, edge.activity(&id, &alive)).await {
                Ok(Ok(())) => {
                    lock(&self.inner.heard).insert(key, Instant::now());
                }
                // The next pass tries again.
                Ok(Err(error)) => {
                    tracing::debug!(%error, "cloud sandbox: sign of life failed");
                    return;
                }
                Err(_) => return,
            }
        }
    }
}
