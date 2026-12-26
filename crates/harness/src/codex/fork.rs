//! Forking a Codex thread at a message (plan Q12): app-server
//! `thread/read` (with turns) finds the turn the cut message opens, then
//! `thread/fork` with `lastTurnId` set to the turn before it copies the
//! thread through that turn into a new thread, run from the fork's cwd.
//! The source thread is not touched. Verified against codex-cli 0.167.0
//! (its generated schema, and live in
//! `crates/engine/tests/chat_fork_live.rs`).
//!
//! The transcript's user messages are counted as the thread's
//! `userMessage` items, not its turns: a message steered into a running
//! turn is a second item of that turn. A cut at such a message can't be
//! made at a turn boundary, so it isn't made natively.

use serde_json::{Value, json};

use crate::{SessionFork, fork_prompt_matches};

/// How long the short-lived app-server may take for the whole fork.
pub(super) const FORK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// One user message of the thread: its turn's index, whether it opens
/// that turn, and its text.
struct Message {
    turn: usize,
    opens: bool,
    text: String,
}

fn messages(turns: &[Value]) -> Vec<Message> {
    let mut out = Vec::new();
    for (turn, entry) in turns.iter().enumerate() {
        let mut first = true;
        for item in entry
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if item.get("type").and_then(Value::as_str) != Some("userMessage") {
                continue;
            }
            let text = item
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|c| c.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            out.push(Message {
                turn,
                opens: first,
                text,
            });
            first = false;
        }
    }
    out
}

/// The `lastTurnId` to fork through: `Some(None)` copies the whole thread,
/// `Some(Some(id))` copies through turn `id`, `None` can't be done (fewer
/// messages than dropped, the message at the cut isn't `fork.expect`, it
/// was steered into a turn, a turn is still running, or nothing is left).
pub(super) fn last_turn(turns: &[Value], fork: &SessionFork) -> Option<Option<String>> {
    let id = |ix: usize| turns.get(ix)?.get("id")?.as_str().map(str::to_owned);
    let settled = |ix: usize| {
        turns
            .get(ix)
            .and_then(|t| t.get("status"))
            .and_then(Value::as_str)
            != Some("inProgress")
    };
    if fork.drop_turns == 0 {
        return (!turns.is_empty() && settled(turns.len() - 1)).then_some(None);
    }
    let messages = messages(turns);
    let cut = messages.get(messages.len().checked_sub(fork.drop_turns)?)?;
    if !cut.opens || cut.turn == 0 {
        return None;
    }
    if let Some(expect) = &fork.expect
        && !fork_prompt_matches(&cut.text, expect)
    {
        return None;
    }
    settled(cut.turn - 1)
        .then(|| id(cut.turn - 1))
        .flatten()
        .map(Some)
}

pub(super) fn read_params(thread: &str) -> Value {
    json!({ "threadId": thread, "includeTurns": true })
}

pub(super) fn fork_params(thread: &str, last_turn: Option<String>, cwd: &str) -> Value {
    let mut params = json!({ "threadId": thread, "excludeTurns": true });
    if let Some(turn) = last_turn {
        params["lastTurnId"] = json!(turn);
    }
    if !cwd.is_empty() {
        params["cwd"] = json!(cwd);
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(id: &str, messages: &[&str]) -> Value {
        let mut items: Vec<Value> = messages
            .iter()
            .map(|text| json!({"type":"userMessage","id":"i","content":[{"type":"text","text":text}]}))
            .collect();
        items.push(json!({"type":"agentMessage","id":"r","text":"ok"}));
        json!({"id": id, "status": "completed", "items": items})
    }

    fn spec(drop_turns: usize, expect: &str) -> SessionFork {
        SessionFork {
            drop_turns,
            expect: (!expect.is_empty()).then(|| expect.to_owned()),
            cwd: "/w".into(),
        }
    }

    #[test]
    fn forks_through_the_turn_before_the_cut() {
        let turns = [
            turn("t1", &["one"]),
            turn("t2", &["two"]),
            turn("t3", &["three"]),
        ];
        assert_eq!(
            last_turn(&turns, &spec(1, "three")),
            Some(Some("t2".into()))
        );
        assert_eq!(last_turn(&turns, &spec(2, "two")), Some(Some("t1".into())));
        assert_eq!(last_turn(&turns, &spec(0, "")), Some(None));
        // Nothing left, too many, or not the transcript's message.
        assert_eq!(last_turn(&turns, &spec(3, "one")), None);
        assert_eq!(last_turn(&turns, &spec(4, "")), None);
        assert_eq!(last_turn(&turns, &spec(1, "two")), None);
    }

    #[test]
    fn a_steered_message_is_counted_but_not_cut_at() {
        // t2 took a steer: the transcript has four user messages.
        let turns = [
            turn("t1", &["one"]),
            turn("t2", &["two", "steer"]),
            turn("t3", &["three"]),
        ];
        assert_eq!(
            last_turn(&turns, &spec(1, "three")),
            Some(Some("t2".into()))
        );
        assert_eq!(last_turn(&turns, &spec(2, "steer")), None);
        assert_eq!(last_turn(&turns, &spec(3, "two")), Some(Some("t1".into())));
    }

    #[test]
    fn a_running_turn_is_not_forked_through() {
        let mut turns = vec![turn("t1", &["one"]), turn("t2", &["two"])];
        turns[1]["status"] = json!("inProgress");
        assert_eq!(last_turn(&turns, &spec(0, "")), None);
        assert_eq!(last_turn(&turns, &spec(1, "two")), Some(Some("t1".into())));
    }
}
