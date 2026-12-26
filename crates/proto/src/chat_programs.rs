//! Chat programs (DAN-113, docs/design/agent-terminals.md): long-running
//! programs (dev servers, `docker compose up`, watchers) that a session's
//! agent starts with `terminal_run`. Each runs in a managed terminal on the
//! chat's host, tied to that chat, so it shows up as a tab in the session
//! instead of an external console window; the apps call them the session's
//! programs.

use serde::{Deserialize, Serialize};

/// [`ChatProgram::command`] is cut at this many characters.
pub const COMMAND_MAX_CHARS: usize = 500;
/// [`ChatProgram::name`] is at most this many characters.
pub const NAME_MAX_CHARS: usize = 40;

/// running → exited (it ended by itself; `exit_code` says how) or stopped
/// (the person, the agent or Halterio ended it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatProgramState {
    Running,
    Exited,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatProgram {
    /// The managed terminal it runs in: SubscribeTerminal, WriteTerminal,
    /// ResizeTerminal and CloseTerminal take this id.
    pub terminal_id: String,
    pub chat_id: String,
    /// Short label for its tab ("backend"); the agent's, or made from the
    /// command ([`default_name`]).
    pub name: String,
    /// The command line, cut at [`COMMAND_MAX_CHARS`] characters.
    pub command: String,
    /// Absolute folder it runs in, on the host.
    pub cwd: String,
    /// Basename of the shell that runs it ("zsh", "powershell.exe").
    pub shell: String,
    pub state: ChatProgramState,
    /// Only when `state` is `exited` (and the code is known).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Unix milliseconds.
    pub started_at: u64,
    /// Unix milliseconds; set once it is no longer running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<u64>,
}

impl ChatProgram {
    pub fn is_running(&self) -> bool {
        self.state == ChatProgramState::Running
    }

    /// It ended by itself with a non-zero exit code.
    pub fn failed(&self) -> bool {
        self.state == ChatProgramState::Exited && matches!(self.exit_code, Some(code) if code != 0)
    }
}

/// One `WatchChatPrograms` item: every program of the chat the host still
/// keeps (running ones and ended ones until their output is dropped), oldest
/// first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatProgramsSnapshot {
    #[serde(default)]
    pub programs: Vec<ChatProgram>,
}

/// `ReadChatProgramOutput`'s answer. `output` is plain text (escape
/// sequences removed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatProgramOutput {
    pub output: String,
    /// Pass back as `offset` to read on.
    pub next_offset: u64,
    /// Output before `offset` was already dropped (the log keeps the last
    /// part only); reading started at the oldest byte kept.
    #[serde(default)]
    pub truncated: bool,
    /// With `waitFor`: whether the text appeared (false: it timed out or the
    /// program ended first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched: Option<bool>,
    pub program: ChatProgram,
}

/// A tab label made from a command when the agent gives none: the first
/// line's first three words, without leading `KEY=value` assignments and
/// without the first word's folder (`./node_modules/.bin/vite` → `vite`),
/// at most [`NAME_MAX_CHARS`] characters. `"Program"` when nothing is left.
pub fn default_name(command: &str) -> String {
    let first_line = command.lines().next().unwrap_or("");
    let mut words = words(first_line).skip_while(|word| is_env_assignment(word));
    let Some(first) = words.next() else {
        return "Program".to_string();
    };
    let first = match first.rsplit(['/', '\\']).next() {
        Some(base) if !base.is_empty() => base,
        _ => first,
    };
    let label = std::iter::once(first)
        .chain(words.take(2))
        .collect::<Vec<_>>()
        .join(" ");
    cut_with_ellipsis(&label, NAME_MAX_CHARS)
}

/// A name as the agent gave it, made fit for a tab: whitespace and control
/// characters collapsed to single spaces, trimmed, at most
/// [`NAME_MAX_CHARS`] characters. `None` when nothing is left.
pub fn clean_name(name: &str) -> Option<String> {
    let joined = words(name).collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        None
    } else {
        Some(cut_with_ellipsis(&joined, NAME_MAX_CHARS))
    }
}

/// The command cut at [`COMMAND_MAX_CHARS`] characters (no ellipsis).
pub fn cut_command(command: &str) -> String {
    match command.char_indices().nth(COMMAND_MAX_CHARS) {
        Some((end, _)) => command[..end].to_string(),
        None => command.to_string(),
    }
}

/// Words split on whitespace and control characters.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
}

/// `NODE_ENV=dev`: a shell variable name, then `=`.
fn is_env_assignment(word: &str) -> bool {
    let Some((key, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = key.chars();
    matches!(chars.next(), Some(c) if c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// At most `max` characters; when cut, the last one is `…`.
fn cut_with_ellipsis(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn program(state: ChatProgramState, exit_code: Option<i32>) -> ChatProgram {
        ChatProgram {
            terminal_id: "term-1".into(),
            chat_id: "chat-1".into(),
            name: "backend".into(),
            command: "pnpm dev".into(),
            cwd: "/work/app".into(),
            shell: "zsh".into(),
            state,
            exit_code,
            started_at: 1_700_000_000_000,
            ended_at: None,
        }
    }

    #[test]
    fn serde_field_names() {
        let running = program(ChatProgramState::Running, None);
        assert_eq!(
            serde_json::to_value(&running).unwrap(),
            json!({
                "terminalId": "term-1",
                "chatId": "chat-1",
                "name": "backend",
                "command": "pnpm dev",
                "cwd": "/work/app",
                "shell": "zsh",
                "state": "running",
                "startedAt": 1_700_000_000_000u64,
            })
        );

        let mut exited = program(ChatProgramState::Exited, Some(1));
        exited.ended_at = Some(1_700_000_005_000);
        let value = serde_json::to_value(&exited).unwrap();
        assert_eq!(value["state"], "exited");
        assert_eq!(value["exitCode"], 1);
        assert_eq!(value["endedAt"], 1_700_000_005_000u64);
        assert_eq!(
            serde_json::from_value::<ChatProgram>(value).unwrap(),
            exited
        );

        assert_eq!(
            serde_json::to_value(ChatProgramState::Stopped).unwrap(),
            "stopped"
        );

        let output = ChatProgramOutput {
            output: "ready\n".into(),
            next_offset: 6,
            truncated: false,
            matched: Some(true),
            program: running.clone(),
        };
        let value = serde_json::to_value(&output).unwrap();
        assert_eq!(value["nextOffset"], 6);
        assert_eq!(value["truncated"], false);
        assert_eq!(value["matched"], true);
        assert_eq!(value["program"]["terminalId"], "term-1");
        assert_eq!(
            serde_json::from_value::<ChatProgramOutput>(value).unwrap(),
            output
        );

        // Missing optional and defaulted fields read back.
        let read: ChatProgramOutput = serde_json::from_value(json!({
            "output": "",
            "nextOffset": 0,
            "program": serde_json::to_value(&running).unwrap(),
        }))
        .unwrap();
        assert!(!read.truncated);
        assert_eq!(read.matched, None);

        let snapshot: ChatProgramsSnapshot = serde_json::from_value(json!({})).unwrap();
        assert_eq!(snapshot, ChatProgramsSnapshot::default());
        assert_eq!(
            serde_json::to_value(ChatProgramsSnapshot {
                programs: vec![running]
            })
            .unwrap()["programs"][0]["state"],
            "running"
        );
    }

    #[test]
    fn failed_and_running() {
        assert!(program(ChatProgramState::Running, None).is_running());
        assert!(!program(ChatProgramState::Running, None).failed());
        assert!(program(ChatProgramState::Exited, Some(1)).failed());
        assert!(program(ChatProgramState::Exited, Some(-1)).failed());
        assert!(!program(ChatProgramState::Exited, Some(0)).failed());
        assert!(!program(ChatProgramState::Exited, None).failed());
        assert!(!program(ChatProgramState::Stopped, Some(137)).failed());
        assert!(!program(ChatProgramState::Stopped, None).is_running());
    }

    #[test]
    fn default_names() {
        let long_word = "a".repeat(60);
        let long_cut = format!("{}…", "a".repeat(NAME_MAX_CHARS - 1));
        let cases: &[(&str, &str)] = &[
            ("docker compose up -d --build", "docker compose up"),
            (
                "NODE_ENV=dev  pnpm   start --port 4200",
                "pnpm start --port",
            ),
            ("./node_modules/.bin/vite", "vite"),
            (r"C:\tools\pnpm.exe install", "pnpm.exe install"),
            ("  cargo watch -x run\nsecond line here", "cargo watch -x"),
            ("A=1 B_2=x npm run dev", "npm run dev"),
            ("FOO=1", "Program"),
            ("=x ls", "=x ls"),
            ("", "Program"),
            ("   \n  ", "Program"),
            (&long_word, &long_cut),
        ];
        for (command, expected) in cases {
            assert_eq!(default_name(command), *expected, "command {command:?}");
        }
        assert_eq!(default_name(&long_word).chars().count(), NAME_MAX_CHARS);
    }

    #[test]
    fn clean_names() {
        assert_eq!(clean_name("  backend  "), Some("backend".into()));
        assert_eq!(clean_name("web\t\x07 server\n"), Some("web server".into()));
        assert_eq!(clean_name(" \n\t "), None);
        assert_eq!(clean_name(""), None);
        let long = "é".repeat(50);
        let cleaned = clean_name(&long).unwrap();
        assert_eq!(cleaned.chars().count(), NAME_MAX_CHARS);
        assert_eq!(cleaned, format!("{}…", "é".repeat(NAME_MAX_CHARS - 1)));
        assert_eq!(
            clean_name("日本語 サーバー"),
            Some("日本語 サーバー".into())
        );
    }

    #[test]
    fn cut_commands() {
        assert_eq!(cut_command("pnpm dev"), "pnpm dev");
        let exact = "ü".repeat(COMMAND_MAX_CHARS);
        assert_eq!(cut_command(&exact), exact);
        let long = "🙂".repeat(COMMAND_MAX_CHARS + 10);
        let cut = cut_command(&long);
        assert_eq!(cut.chars().count(), COMMAND_MAX_CHARS);
        assert!(long.starts_with(&cut));
    }
}
