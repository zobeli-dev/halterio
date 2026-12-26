//! Forking an opencode session at a message (plan Q12): `GET
//! /session/{id}/message` lists the session's messages, and `POST
//! /session/{id}/fork` with `messageID` copies the messages before that one
//! into a new session (without `messageID`, all of them). The source
//! session is not touched. Verified against opencode 1.19.5 (its `/doc`
//! OpenAPI, and live in `crates/engine/tests/chat_fork_live.rs`).
//!
//! opencode keys a session to its directory, so a fork into another folder
//! (a new worktree) isn't made natively.

use serde_json::Value;

use crate::{SessionFork, fork_prompt_matches};

/// The `messageID` to fork at: `Some(None)` copies the whole session,
/// `Some(Some(id))` copies the messages before user message `id`, `None`
/// can't be done (fewer user messages than dropped, the one at the cut
/// isn't `fork.expect`, or nothing would be left).
pub(super) fn fork_message(messages: &[Value], fork: &SessionFork) -> Option<Option<String>> {
    let users: Vec<&Value> = messages
        .iter()
        .filter(|m| m.pointer("/info/role").and_then(Value::as_str) == Some("user"))
        .collect();
    if fork.drop_turns == 0 {
        return (!users.is_empty()).then_some(None);
    }
    let at = users.len().checked_sub(fork.drop_turns)?;
    if at == 0 {
        return None;
    }
    let cut = users[at];
    if let Some(expect) = &fork.expect {
        let text = cut
            .get("parts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        if !fork_prompt_matches(&text, expect) {
            return None;
        }
    }
    cut.pointer("/info/id")
        .and_then(Value::as_str)
        .map(|id| Some(id.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(id: &str, role: &str, text: &str) -> Value {
        json!({"info": {"id": id, "role": role}, "parts": [{"type": "text", "text": text}]})
    }

    fn spec(drop_turns: usize, expect: &str) -> SessionFork {
        SessionFork {
            drop_turns,
            expect: (!expect.is_empty()).then(|| expect.to_owned()),
            cwd: "/w".into(),
        }
    }

    #[test]
    fn forks_at_the_user_message_the_cut_starts_with() {
        let messages = [
            message("msg_1", "user", "one"),
            message("msg_2", "assistant", "ok"),
            message("msg_3", "user", "two"),
            message("msg_4", "assistant", "ok"),
        ];
        assert_eq!(
            fork_message(&messages, &spec(1, "two")),
            Some(Some("msg_3".into()))
        );
        assert_eq!(fork_message(&messages, &spec(0, "")), Some(None));
        assert_eq!(fork_message(&messages, &spec(2, "one")), None);
        assert_eq!(fork_message(&messages, &spec(1, "one")), None);
        assert_eq!(fork_message(&messages, &spec(3, "")), None);
    }
}
