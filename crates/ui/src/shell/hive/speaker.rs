//! Who a session speaks as (H19, docs/design/hive.md §4): a bug's session,
//! and each of its other conversations (H13), wear the bug's face in the
//! titlebar and in the session tabs where another session wears its agent's
//! icon, and the composer says "Message Checkout…". The agent and the model
//! stay in the model picker.

use halterio_proto::hive;

use super::face::Face;
use crate::state::AppState;

/// The bug a session speaks as.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Speaker {
    pub bug_id: String,
    pub face: Face,
    pub name: String,
}

/// The bug `chat_id` speaks as: itself, or the bug it is a conversation of,
/// settled or not. `None` for every other session, a bug's crew included.
pub(crate) fn speaker(state: &AppState, chat_id: &str) -> Option<Speaker> {
    let prefs = &state.sidebar_preferences;
    let bug = hive::bug(&prefs.hive, chat_id).or_else(|| {
        let bug_id = hive::bug_of(&prefs.hive_threads, &prefs.hive, chat_id)?;
        hive::bug(&prefs.hive, bug_id)
    })?;
    let chat = state.chats.iter().find(|chat| chat.id == bug.session_id)?;
    Some(Speaker {
        bug_id: chat.id.clone(),
        face: Face::of(bug),
        name: super::bug_name(chat),
    })
}
