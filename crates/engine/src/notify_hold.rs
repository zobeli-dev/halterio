//! When a session banner waits (docs/design/inbox.md, "Hold a notification
//! only when the user is looking at that session"). With the setting on
//! (`notificationsBackgroundOnly`, kept as the key so the old choice carries
//! over), a banner about a session is held only while a Halterio window has
//! focus *and* that session is the one open in it. A session finishing while
//! the person reads another one still notifies.
//!
//! Each viewport reports the session it shows with its focus
//! (`SetViewportFocus {openChatId}`), so several windows (Q14) each count with
//! their own. A viewport from before this reports no `openChatId` at all; it
//! counts as showing every session, which is what "background only" did then.

use halterio_proto::Chat;

/// What a focused viewport said about the session open in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum OpenSession {
    /// An older app that doesn't say: treated as showing every session.
    #[default]
    Unknown,
    /// No session open (Settings, Pull requests, a new session's canvas).
    Nothing,
    /// This session is open.
    Chat(String),
}

impl OpenSession {
    /// From `SetViewportFocus`'s params: `openChatId` absent is an older app,
    /// `null` is no session open.
    pub fn from_params(params: &serde_json::Value) -> Self {
        match params.get("openChatId") {
            None => Self::Unknown,
            Some(serde_json::Value::String(id)) if !id.is_empty() => Self::Chat(id.clone()),
            Some(_) => Self::Nothing,
        }
    }

    /// The `openChatId` a viewport sends for `selected`.
    pub fn param(selected: Option<&str>) -> serde_json::Value {
        selected.map_or(serde_json::Value::Null, |id| id.into())
    }

    /// Whether a viewport showing this is looking at `chat`. A side chat is in
    /// view with its parent: it rides that session's lanes and card.
    pub fn shows(&self, chat_id: &str, parent_chat_id: Option<&str>) -> bool {
        match self {
            Self::Unknown => true,
            Self::Nothing => false,
            Self::Chat(open) => open == chat_id || parent_chat_id == Some(open.as_str()),
        }
    }
}

/// Whether a banner about `chat` waits: the setting is on and one of the
/// focused viewports (`focused`, each with what it shows) is looking at it.
pub fn holds_session_banner<'a>(
    background_only: bool,
    mut focused: impl Iterator<Item = &'a OpenSession>,
    chat_id: &str,
    chat: Option<&Chat>,
) -> bool {
    let parent = chat.and_then(|chat| chat.parent_chat_id.as_deref());
    background_only && focused.any(|open| open.shows(chat_id, parent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chat(id: &str, parent: Option<&str>) -> Chat {
        serde_json::from_value(json!({
            "id": id, "deviceId": "mac", "archived": false,
            "createdAt": "2026-11-14T10:00:00Z", "parentChatId": parent,
        }))
        .unwrap()
    }

    #[test]
    fn focused_and_open_holds_the_banner() {
        let open = [OpenSession::Chat("a".into())];
        assert!(holds_session_banner(
            true,
            open.iter(),
            "a",
            Some(&chat("a", None))
        ));
    }

    #[test]
    fn focused_on_another_session_notifies() {
        let open = [OpenSession::Chat("b".into())];
        assert!(!holds_session_banner(
            true,
            open.iter(),
            "a",
            Some(&chat("a", None))
        ));
        let nothing = [OpenSession::Nothing];
        assert!(!holds_session_banner(true, nothing.iter(), "a", None));
    }

    #[test]
    fn unfocused_notifies() {
        let none: [OpenSession; 0] = [];
        assert!(!holds_session_banner(
            true,
            none.iter(),
            "a",
            Some(&chat("a", None))
        ));
    }

    #[test]
    fn the_setting_off_never_holds() {
        let open = [OpenSession::Chat("a".into())];
        assert!(!holds_session_banner(false, open.iter(), "a", None));
    }

    #[test]
    fn each_window_counts_with_its_own_session() {
        let windows = [OpenSession::Chat("b".into()), OpenSession::Chat("a".into())];
        assert!(holds_session_banner(true, windows.iter(), "a", None));
        assert!(!holds_session_banner(true, windows.iter(), "c", None));
    }

    #[test]
    fn a_side_chat_is_in_view_with_its_parent() {
        let open = [OpenSession::Chat("lead".into())];
        assert!(holds_session_banner(
            true,
            open.iter(),
            "child",
            Some(&chat("child", Some("lead")))
        ));
        assert!(!holds_session_banner(
            true,
            open.iter(),
            "other",
            Some(&chat("other", Some("elsewhere")))
        ));
    }

    #[test]
    fn an_older_app_holds_everything_as_before() {
        let old = [OpenSession::Unknown];
        assert!(holds_session_banner(true, old.iter(), "any", None));
        assert_eq!(
            OpenSession::from_params(&json!({"focused": true})),
            OpenSession::Unknown
        );
        assert_eq!(
            OpenSession::from_params(&json!({"openChatId": null})),
            OpenSession::Nothing
        );
        assert_eq!(
            OpenSession::from_params(&json!({"openChatId": "a"})),
            OpenSession::Chat("a".into())
        );
    }
}
