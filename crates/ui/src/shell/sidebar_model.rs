//! The sidebar's lookups, computed once instead of per row and per frame.
//!
//! A sidebar render used to scan the whole chat list for every row: twice for
//! the row's device, once for its session (`AppState::session_for`), once more
//! per tree for its side-chat rollup (`orchestration::descendants`), and the
//! Working shelf and the list each rebuilt `overview_chats`, whose display
//! statuses scan the sessions again. With 300 sessions that is O(n²) per
//! frame, and a row's hover fade renders the sidebar every frame.
//!
//! [`SidebarModel`] holds id → chat, chat → session and parent → children
//! maps, every chat's display status, the overview order, side-chat rollups
//! and which chats have a blocked side chat below them. One model serves a
//! whole sidebar (or palette) render; it is not kept across frames, because
//! state can change without a notify between them (a cached copy went stale
//! in tests), and building it is linear.

use super::side_chat_attention::SideChatRollup;
use super::*;
use crate::state::{display_status, running_subagents, sort_active};
use halterio_proto::{Chat, ChatIndicator, Session};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SidebarModelKey {
    /// Bumped on every shell notify.
    pub epoch: u64,
    pub chats: usize,
    pub sessions: usize,
}

pub(super) struct SidebarModel {
    key: SidebarModelKey,
    /// Chat id → index in `AppState::chats`.
    chat_ix: HashMap<String, usize>,
    /// Chat id → index in `AppState::sessions` (the first, as `session_for`).
    session_ix: HashMap<String, usize>,
    /// `AppState::display_status_for` of every chat, by chat index.
    status: Vec<ChatIndicator>,
    /// `AppState::overview_chats`, as chat indices.
    overview: Vec<usize>,
    /// Side-chat rollups of chats that have side chats.
    rollups: HashMap<String, SideChatRollup>,
    /// Chats with a live side chat (at any depth) waiting on an answer.
    blocked_below: HashSet<String>,
}

impl SidebarModel {
    pub fn build(state: &AppState, key: SidebarModelKey, now: DateTime<Utc>) -> Self {
        let chats = &state.chats;
        let chat_ix: HashMap<String, usize> = chats
            .iter()
            .enumerate()
            .map(|(ix, chat)| (chat.id.clone(), ix))
            .collect();
        let mut session_ix: HashMap<String, usize> = HashMap::with_capacity(state.sessions.len());
        for (ix, session) in state.sessions.iter().enumerate() {
            session_ix.entry(session.chat_id.clone()).or_insert(ix);
        }
        let status: Vec<ChatIndicator> = chats
            .iter()
            .map(|chat| {
                if state.send_pending(&chat.id, now) {
                    ChatIndicator::Working
                } else {
                    let session = session_ix
                        .get(&chat.id)
                        .and_then(|ix| state.sessions.get(*ix));
                    display_status(chat, session, now)
                }
            })
            .collect();

        let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
        for (ix, chat) in chats.iter().enumerate() {
            if let Some(parent) = chat.parent_chat_id.as_deref() {
                children.entry(parent).or_default().push(ix);
            }
        }
        let mut rollups = HashMap::new();
        let mut blocked_below = HashSet::new();
        for (parent, kids) in &children {
            let mut rollup = SideChatRollup {
                live: kids.iter().filter(|ix| !chats[**ix].archived).count(),
                ..Default::default()
            };
            // Every chat below `parent` at any depth, as
            // `orchestration::descendants` walks it.
            let mut seen: HashSet<usize> = HashSet::new();
            let mut frontier: Vec<&str> = vec![parent];
            while let Some(at) = frontier.pop() {
                for ix in children.get(at).into_iter().flatten() {
                    let chat = &chats[*ix];
                    if chat.id == *parent || !seen.insert(*ix) {
                        continue;
                    }
                    frontier.push(chat.id.as_str());
                    if chat.archived {
                        continue;
                    }
                    match status[*ix] {
                        ChatIndicator::AwaitingInput => {
                            rollup.needs_you += 1;
                            rollup.running += 1;
                        }
                        ChatIndicator::Working => rollup.running += 1,
                        _ => {}
                    }
                }
            }
            if rollup.needs_you > 0 {
                blocked_below.insert((*parent).to_owned());
            }
            rollups.insert((*parent).to_owned(), rollup);
        }

        let spaces: HashSet<&str> = state.spaces.iter().map(|space| space.id.as_str()).collect();
        let mut rows: Vec<(ChatIndicator, &Chat)> = chats
            .iter()
            .enumerate()
            .filter(|(_, chat)| !chat.archived && chat.is_top_level())
            .filter(|(_, chat)| {
                chat.space_id
                    .as_deref()
                    .is_none_or(|space| spaces.contains(space))
            })
            .map(|(ix, chat)| (status[ix], chat))
            .filter(|(status, chat)| {
                !halterio_proto::snooze::hides(
                    state.snooze_until_ms(&chat.id),
                    *status,
                    now.timestamp_millis(),
                )
            })
            .collect();
        sort_active(&mut rows);
        let overview = rows.iter().map(|(_, chat)| chat_ix[&chat.id]).collect();

        Self {
            key,
            chat_ix,
            session_ix,
            status,
            overview,
            rollups,
            blocked_below,
        }
    }

    /// Still the model of this state: no notify, and the same chat and
    /// session counts, since it was built.
    pub fn fresh(&self, key: SidebarModelKey) -> bool {
        self.key == key
    }

    pub fn chat<'a>(&self, state: &'a AppState, id: &str) -> Option<&'a Chat> {
        let ix = *self.chat_ix.get(id)?;
        state.chats.get(ix).filter(|chat| chat.id == id)
    }

    pub fn session<'a>(&self, state: &'a AppState, chat_id: &str) -> Option<&'a Session> {
        let ix = *self.session_ix.get(chat_id)?;
        state
            .sessions
            .get(ix)
            .filter(|session| session.chat_id == chat_id)
    }

    /// `AppState::running_subagents_for`.
    pub fn running_subagents(&self, state: &AppState, chat_id: &str, now: DateTime<Utc>) -> u32 {
        running_subagents(self.session(state, chat_id), now)
    }

    /// `side_chat_attention::side_chat_rollup`.
    pub fn rollup(&self, chat_id: &str) -> SideChatRollup {
        self.rollups.get(chat_id).copied().unwrap_or_default()
    }

    /// `side_chat_attention::escalate`.
    pub fn escalate(&self, own: ChatIndicator, chat_id: &str) -> ChatIndicator {
        if matches!(own, ChatIndicator::Working | ChatIndicator::Idle)
            && self.blocked_below.contains(chat_id)
        {
            ChatIndicator::AwaitingInput
        } else {
            own
        }
    }

    /// `side_chat_attention::attention_status`.
    pub fn attention_status(
        &self,
        state: &AppState,
        chat: &Chat,
        now: DateTime<Utc>,
    ) -> ChatIndicator {
        let own = match self.chat_ix.get(&chat.id) {
            Some(ix)
                if state
                    .chats
                    .get(*ix)
                    .is_some_and(|known| known.id == chat.id) =>
            {
                self.status[*ix]
            }
            _ => state.display_status_for(chat, now),
        };
        self.escalate(own, &chat.id)
    }

    /// `AppState::overview_chats`.
    pub fn overview<'a>(&self, state: &'a AppState) -> Vec<(ChatIndicator, &'a Chat)> {
        self.overview
            .iter()
            .filter_map(|ix| Some((*self.status.get(*ix)?, state.chats.get(*ix)?)))
            .collect()
    }

    /// `AppState::sidebar_chats`.
    pub fn sidebar_chats<'a>(
        &self,
        state: &'a AppState,
        space_filter: Option<&str>,
    ) -> Vec<(ChatIndicator, &'a Chat)> {
        let in_filter = state.project_filter(space_filter);
        self.overview
            .iter()
            .filter_map(|ix| Some((*self.status.get(*ix)?, state.chats.get(*ix)?)))
            .filter(|(_, chat)| in_filter(chat))
            .collect()
    }
}

impl Shell {
    /// The sidebar model for the state as it is now. Inside
    /// [`Self::with_sidebar_model`] (a sidebar or palette render) one model is
    /// shared by every row; anywhere else (event handlers, tests) it is built
    /// fresh, because state can change without a notify between frames.
    pub(super) fn sidebar_model(&self, cx: &App) -> Rc<SidebarModel> {
        let state = self.state.read(cx);
        let key = SidebarModelKey {
            epoch: self.sidebar_model_epoch.get(),
            chats: state.chats.len(),
            sessions: state.sessions.len(),
        };
        let now = Utc::now();
        if !self.sidebar_model_live.get() {
            return Rc::new(SidebarModel::build(state, key, now));
        }
        if let Some(model) = self.sidebar_model.borrow().as_ref()
            && model.fresh(key)
        {
            return model.clone();
        }
        let model = Rc::new(SidebarModel::build(state, key, now));
        *self.sidebar_model.borrow_mut() = Some(model.clone());
        model
    }

    /// Run a render pass that shares one sidebar model (nested passes share
    /// the outer one). The model is dropped when the outer pass ends.
    pub(super) fn with_sidebar_model<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let outer = !self.sidebar_model_live.replace(true);
        if outer {
            self.sidebar_model.borrow_mut().take();
        }
        let result = f(self);
        if outer {
            self.sidebar_model_live.set(false);
            self.sidebar_model.borrow_mut().take();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, parent: Option<&str>, archived: bool) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": "dev", "archived": archived,
            "createdAt": "2026-11-04T00:00:00Z", "parentChatId": parent,
        }))
        .unwrap()
    }

    fn key() -> SidebarModelKey {
        SidebarModelKey {
            epoch: 1,
            chats: 0,
            sessions: 0,
        }
    }

    /// The model answers exactly what the per-row scans answered.
    #[test]
    fn model_matches_the_state_scans() {
        let mut state = AppState::default();
        state.chats = vec![
            chat("root", None, false),
            chat("side", Some("root"), false),
            chat("old-side", Some("root"), true),
            chat("grand", Some("side"), false),
            chat("lone", None, false),
            chat("archived", None, true),
        ];
        let now = Utc::now();
        let model = SidebarModel::build(&state, key(), now);
        for id in ["root", "side", "old-side", "grand", "lone", "missing"] {
            assert_eq!(
                model.rollup(id),
                side_chat_attention::side_chat_rollup(&state, id, now),
                "rollup of {id}"
            );
            assert_eq!(
                model.running_subagents(&state, id, now),
                state.running_subagents_for(id, now)
            );
            assert_eq!(
                model.chat(&state, id).map(|chat| chat.id.clone()),
                state
                    .chats
                    .iter()
                    .find(|chat| chat.id == id)
                    .map(|chat| chat.id.clone())
            );
        }
        let ids = |rows: Vec<(ChatIndicator, &Chat)>| {
            rows.into_iter()
                .map(|(status, chat)| (status, chat.id.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(model.overview(&state)), ids(state.overview_chats(now)));
        assert_eq!(
            ids(model.sidebar_chats(&state, None)),
            ids(state.sidebar_chats(now, None))
        );
        for chat in &state.chats {
            for own in [
                ChatIndicator::Working,
                ChatIndicator::Idle,
                ChatIndicator::Completed,
            ] {
                assert_eq!(
                    model.escalate(own, &chat.id),
                    side_chat_attention::escalate(own, &state, chat, now)
                );
            }
        }
    }

    #[test]
    fn a_model_goes_stale_on_notify_or_count_change() {
        let state = AppState::default();
        let now = Utc::now();
        let model = SidebarModel::build(&state, key(), now);
        assert!(model.fresh(key()));
        assert!(!model.fresh(SidebarModelKey { epoch: 2, ..key() }));
        assert!(!model.fresh(SidebarModelKey { chats: 1, ..key() }));
        assert!(!model.fresh(SidebarModelKey {
            sessions: 1,
            ..key()
        }));
    }
}
