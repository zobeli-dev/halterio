//! Who started a session's turn: the person, or nobody who typed it.
//!
//! An outcome's budget counts the turns nobody typed (docs/design/hive.md
//! §10). Every message Halterio sends by itself says what it is in its first
//! line, and a command an agent asked for names that agent, so what is left
//! is the person's: typed, queued, scheduled, or handed over by them.

use halterio_doc::{
    MessagePart, MessageRole, SessionCommandEntry, SessionCommandPayload, SessionMessageEntry,
};

/// Whether `prompt` is a message this host, or another session, sent: its
/// first line says so.
pub(crate) fn sent_by_itself(prompt: &str) -> bool {
    let prompt = prompt.trim_start();
    crate::parent_wake::is_report(prompt)
        || crate::hive_wake::is_news(prompt)
        || crate::hive_pause::is_resume(prompt)
        || crate::automations::is_automation_message(prompt)
        || crate::automations::is_watcher_message(prompt)
        || halterio_proto::goals::is_continuation(prompt)
        || halterio_proto::hive::is_outcome_work(prompt)
        // Another session's message, another bug's question too.
        || prompt.starts_with("[Message from Halterio chat ")
        // "Fix failing checks" (IM4).
        || prompt.starts_with("The checks on this session’s pull request failed: ")
}

/// Whether the person started the latest turn: the last message in
/// `entries` is theirs. With no transcript here yet (a session on another
/// computer), the latest prompt among `commands` says. Nothing known: not
/// theirs, so an unknown turn is counted rather than let through for free.
pub(crate) fn person_started(
    commands: &[SessionCommandEntry],
    entries: &[SessionMessageEntry],
) -> bool {
    let prompt_of = |command: &SessionCommandEntry| match &command.payload {
        SessionCommandPayload::Run {
            request,
            message_id,
        } => Some((request.prompt.clone(), message_id.clone())),
        SessionCommandPayload::Steer { prompt, message_id } => Some((
            prompt.clone(),
            message_id.clone().unwrap_or_else(|| command.id.clone()),
        )),
        _ => None,
    };
    if let Some(entry) = entries.iter().rfind(|entry| entry.role == MessageRole::User) {
        let agent = commands.iter().any(|command| {
            command.agent.is_some() && prompt_of(command).is_some_and(|(_, id)| id == entry.id)
        });
        let text: String = entry
            .parts
            .iter()
            .filter_map(|part| match part {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        return !agent && !sent_by_itself(&text);
    }
    commands
        .iter()
        .filter_map(|command| Some((command, prompt_of(command)?)))
        .max_by_key(|(command, _)| command.issued_at)
        .is_some_and(|(command, (prompt, _))| command.agent.is_none() && !sent_by_itself(&prompt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(id: &str, text: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text { id: "p".into(), text: text.into() }],
            created_at: 0,
            device_id: "d".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn run(message: &str, prompt: &str, agent: Option<&str>, at: i64) -> SessionCommandEntry {
        serde_json::from_value(json!({
            "id": format!("c-{message}"),
            "payload": {"kind": "run", "messageId": message,
                "request": {"prompt": prompt, "cwd": "/w", "sandbox": "workspace-write"}},
            "issuedBy": "d", "issuedAt": at, "status": "applied",
            "agent": agent.map(|chat| json!({"deviceId": "d", "chatId": chat})),
        }))
        .unwrap()
    }

    #[test]
    fn what_halterio_sends_is_nobody_s_and_the_rest_is_the_person_s() {
        for sent in [
            halterio_proto::hive::ask_message("Shop", "0f3a91c2", "Is it frozen?"),
            format!("{}\n\nDone.", halterio_proto::hive::ANSWER_HEADER),
            format!("{}\n\nMerged.", crate::hive_wake::NEWS_HEADER),
            format!("{}\n\nOne thing.", crate::hive_pause::RESUME_HEADER),
            "[Report from a Halterio side chat you started. Nobody typed this.]\nDone.".into(),
            "[Halterio goal · turn 1 of 5 · Nobody typed this.]\n\nGoal: x".into(),
            "[Halterio outcome · Flaky · Nobody typed this.]\n\nGo".into(),
            "[Halterio automation \"Morning\", started by: a schedule.]".into(),
            "[Halterio watcher \"CI\" fired: x.]".into(),
            halterio_proto::auto_fix_ci::request("https://github.com/a/b/pull/1", "b", "abc", &[], 1),
        ] {
            assert!(sent_by_itself(&sent), "{sent}");
        }
        assert!(!sent_by_itself("Fix the checkout"));
        // The person made the bug: its first turn is theirs.
        assert!(!sent_by_itself(&halterio_proto::hive::kickoff_prompt("Shop")));
    }

    #[test]
    fn the_last_message_says_who_started_the_turn() {
        // A queued message never was a command.
        assert!(person_started(&[], &[user("m1", "Fix it")]));
        let commands = [run("m1", "Fix it", None, 1), run("m2", "Do it", Some("lead"), 2)];
        assert!(person_started(&commands, &[user("m1", "Fix it")]));
        assert!(!person_started(&commands, &[user("m1", "Fix it"), user("m2", "Do it")]));
        // No transcript here yet: the latest command says.
        assert!(!person_started(&commands, &[]));
        assert!(person_started(&commands[..1], &[]));
        assert!(!person_started(&[], &[]));
    }
}
