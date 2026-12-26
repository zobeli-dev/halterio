//! The words and the matching for a session's programs, pure and tested
//! without a window: what the line above the composer says, a tab's state
//! mark, its tooltip and its last line, and the transcript rows of the
//! agent's `terminal_*` calls.

use std::collections::{HashMap, HashSet};

use halterio_proto::chat_programs::{clean_name, cut_command, default_name};
use halterio_proto::{ChatProgram, ChatProgramState, ToolCall};

/// The MCP server the agent's terminal tools are on.
pub const SERVER: &str = "halterio";
pub const RUN_TOOL: &str = "terminal_run";
pub const OUTPUT_TOOL: &str = "terminal_output";
pub const STOP_TOOL: &str = "terminal_stop";
pub const LIST_TOOL: &str = "terminal_list";

/// The line cuts a command at this many characters.
pub const LINE_COMMAND_CHARS: usize = 60;
/// The line names at most this many running programs, then "+N".
pub const LINE_NAMES: usize = 3;
/// A tooltip's command is cut at this many characters.
const TOOLTIP_COMMAND_CHARS: usize = 120;

// ── Times ───────────────────────────────────────────────────────────────────

/// How long something took or has run: "12 s", "4 min", "1 h 12 min".
pub fn duration(ms: u64) -> String {
    crate::cloud_sandbox::model::format_duration(ms)
}

/// A program's age for the line and the tab strip: "just now" under a
/// minute (it ticks every 15 s, so seconds would jump), else "4 min".
pub fn age(started_at: u64, now_ms: u64) -> String {
    let ms = now_ms.saturating_sub(started_at);
    if ms < 60_000 {
        "just now".into()
    } else {
        duration(ms)
    }
}

/// "4 min ago", "just now".
pub fn age_ago(started_at: u64, now_ms: u64) -> String {
    let age = age(started_at, now_ms);
    if age == "just now" {
        age
    } else {
        format!("{age} ago")
    }
}

/// How long a program ran: until it ended, else until now.
fn ran_for(program: &ChatProgram, now_ms: u64) -> u64 {
    program
        .ended_at
        .unwrap_or(now_ms)
        .saturating_sub(program.started_at)
}

// ── Text ────────────────────────────────────────────────────────────────────

/// `text` on one line, at most `max` characters, the last one `…` when cut.
pub fn cut(text: &str, max: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max {
        return single;
    }
    let kept: String = single.chars().take(max.saturating_sub(1)).collect();
    format!("{}\u{2026}", kept.trim_end())
}

/// A shell as people know it: "zsh", "PowerShell", "cmd" (no `.exe`).
pub fn shell_label(shell: &str) -> String {
    let base = crate::terminal::panel::shell_title(shell);
    let base = match base.len().checked_sub(4) {
        Some(at) if base.is_char_boundary(at) && base[at..].eq_ignore_ascii_case(".exe") => {
            base[..at].to_string()
        }
        _ => base,
    };
    if base.eq_ignore_ascii_case("powershell") || base.eq_ignore_ascii_case("pwsh") {
        "PowerShell".into()
    } else {
        base
    }
}

/// Paths compared the way both hosts write them: `\` as `/`, no trailing
/// separator, and case-blind for a Windows path (a drive letter or a `\`).
fn path_key(path: &str) -> (String, bool) {
    let windows = path.contains('\\') || path.as_bytes().get(1) == Some(&b':');
    let mut key = path.replace('\\', "/");
    while key.len() > 1 && key.ends_with('/') {
        key.pop();
    }
    if windows {
        key = key.to_lowercase();
    }
    (key, windows)
}

/// The last part of a folder path ("admin" for `C:\work\apps\admin`).
fn folder_name(path: &str) -> String {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_string()
}

/// Where a program runs, for its tooltip: relative to the session's folder
/// when inside it ("apps/admin"), else the folder's name.
pub fn place(cwd: &str, session_folder: Option<&str>) -> String {
    if let Some(folder) = session_folder.filter(|f| !f.trim().is_empty()) {
        let (cwd_key, _) = path_key(cwd);
        let (folder_key, _) = path_key(folder);
        if let Some(rest) = cwd_key.strip_prefix(&folder_key)
            && let Some(rest) = rest.strip_prefix('/')
            && !rest.is_empty()
        {
            // The original spelling of the rest (the key may be lowercased).
            let original = cwd.replace('\\', "/");
            let original = original.trim_end_matches('/');
            let rest = rest.trim_end_matches('/');
            let start = original.len().saturating_sub(rest.len());
            return original.get(start..).unwrap_or(rest).to_string();
        }
    }
    folder_name(cwd)
}

// ── A program's state ───────────────────────────────────────────────────────

/// The mark in front of a program's tab title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// A small busy dot.
    Running,
    /// Ended with exit code 0: the check, in success.
    Passed,
    /// Ended with another code: a danger dot.
    Failed,
    /// Stopped, or ended with no known code: a faint dot.
    Stopped,
}

pub fn mark(program: &ChatProgram) -> Mark {
    match program.state {
        ChatProgramState::Running => Mark::Running,
        ChatProgramState::Exited => match program.exit_code {
            Some(0) => Mark::Passed,
            Some(_) => Mark::Failed,
            None => Mark::Stopped,
        },
        ChatProgramState::Stopped => Mark::Stopped,
    }
}

/// The dim last line a program's tab prints once its terminal ends, in
/// place of the generic "[process exited N]": "Ended · exit code 0 · 12 s",
/// "Stopped · 4 min". `exit_code` is the terminal's own, for a program the
/// host still calls running (its record is behind the stream).
pub fn end_line(program: &ChatProgram, exit_code: Option<i32>, now_ms: u64) -> String {
    let ran = duration(ran_for(program, now_ms));
    match program.state {
        ChatProgramState::Stopped => format!("Stopped \u{b7} {ran}"),
        ChatProgramState::Exited | ChatProgramState::Running => {
            match program.exit_code.or(exit_code) {
                Some(code) => format!("Ended \u{b7} exit code {code} \u{b7} {ran}"),
                None => format!("Ended \u{b7} {ran}"),
            }
        }
    }
}

/// [`end_line`] as terminal bytes: on its own line, dim.
pub fn end_line_bytes(text: &str) -> Vec<u8> {
    format!("\r\n\x1b[90m{text}\x1b[0m\r\n").into_bytes()
}

/// The tab strip's meta text while a program tab is active: "Started by
/// the agent · 4 min" while it runs (the age ticks), "Started by the agent
/// 4 min ago" once it has ended, so the minutes don't read as a run time.
pub fn tab_meta(program: &ChatProgram, now_ms: u64) -> String {
    if program.is_running() {
        format!(
            "Started by the agent \u{b7} {}",
            age(program.started_at, now_ms)
        )
    } else {
        format!(
            "Started by the agent {}",
            age_ago(program.started_at, now_ms)
        )
    }
}

/// A program tab's tooltip: name and command, then who started it, when,
/// where and in what ("Started by the agent 4 min ago in apps/admin ·
/// PowerShell").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tooltip {
    pub name: String,
    pub command: String,
    pub detail: String,
}

pub fn tooltip(program: &ChatProgram, session_folder: Option<&str>, now_ms: u64) -> Tooltip {
    let mut detail = format!(
        "Started by the agent {} in {}",
        age_ago(program.started_at, now_ms),
        place(&program.cwd, session_folder)
    );
    let shell = shell_label(&program.shell);
    if !program.shell.trim().is_empty() {
        detail.push_str(&format!(" \u{b7} {shell}"));
    }
    Tooltip {
        name: program.name.clone(),
        command: cut(&program.command, TOOLTIP_COMMAND_CHARS),
        detail,
    }
}

// ── The line above the composer ─────────────────────────────────────────────

/// What the programs line says, if anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineView {
    /// One program runs: "Running `pnpm dev` · 4 min", with Stop.
    One {
        terminal_id: String,
        command: String,
        age: String,
    },
    /// Several run: "3 programs running · backend · portal · worker +2".
    Several {
        count: usize,
        names: Vec<String>,
        more: usize,
        /// The newest running one, which a click on the line opens.
        newest: String,
    },
    /// One ended with a non-zero code and nobody looked yet: "portal
    /// ended with exit code 1", with Show. It takes the line over.
    Failed {
        terminal_id: String,
        name: String,
        code: i32,
    },
}

impl LineView {
    /// The tab a click on the line opens.
    pub fn target(&self) -> &str {
        match self {
            Self::One { terminal_id, .. } | Self::Failed { terminal_id, .. } => terminal_id,
            Self::Several { newest, .. } => newest,
        }
    }
}

/// The line for a session's programs (oldest first, as the host sends
/// them): the newest unseen failure first, else what runs; none when
/// nothing runs and nothing failed unseen.
pub fn line_view(
    programs: &[ChatProgram],
    looked_at: &HashSet<String>,
    now_ms: u64,
) -> Option<LineView> {
    let failed = programs
        .iter()
        .filter(|p| p.failed() && !looked_at.contains(&p.terminal_id))
        .max_by_key(|p| (p.ended_at.unwrap_or(p.started_at), p.started_at));
    if let Some(program) = failed {
        return Some(LineView::Failed {
            terminal_id: program.terminal_id.clone(),
            name: program.name.clone(),
            code: program.exit_code.unwrap_or_default(),
        });
    }
    let running: Vec<&ChatProgram> = programs.iter().filter(|p| p.is_running()).collect();
    match running.as_slice() {
        [] => None,
        [program] => Some(LineView::One {
            terminal_id: program.terminal_id.clone(),
            command: cut(&program.command, LINE_COMMAND_CHARS),
            age: age(program.started_at, now_ms),
        }),
        several => {
            let newest = several
                .iter()
                .max_by_key(|p| p.started_at)
                .map(|p| p.terminal_id.clone())
                .unwrap_or_default();
            Some(LineView::Several {
                count: several.len(),
                names: several
                    .iter()
                    .take(LINE_NAMES)
                    .map(|p| p.name.clone())
                    .collect(),
                more: several.len().saturating_sub(LINE_NAMES),
                newest,
            })
        }
    }
}

/// "3 programs running".
pub fn running_count(count: usize) -> String {
    format!("{count} programs running")
}

/// "ended with exit code 1".
pub fn failed_text(code: i32) -> String {
    format!("ended with exit code {code}")
}

// ── Transcript rows ─────────────────────────────────────────────────────────

/// One of the agent's terminal calls, from the synced transcript (which
/// keeps only these inputs; outputs never enter it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgramCall {
    Run {
        command: String,
        name: Option<String>,
        cwd: Option<String>,
    },
    /// `terminal_output`: `terminal` is a terminal id or a program name.
    Output {
        terminal: Option<String>,
    },
    Stop {
        terminal: Option<String>,
    },
    List,
}

pub fn program_call(call: &ToolCall) -> Option<ProgramCall> {
    let ToolCall::Mcp {
        server,
        tool,
        input,
    } = call
    else {
        return None;
    };
    if server != SERVER {
        return None;
    }
    let text = |field: &str| {
        input
            .as_ref()
            .and_then(|input| input.get(field))
            .and_then(|value| value.as_str())
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    };
    match tool.as_str() {
        RUN_TOOL => Some(ProgramCall::Run {
            command: text("command").unwrap_or_default(),
            name: text("name"),
            cwd: text("cwd"),
        }),
        OUTPUT_TOOL => Some(ProgramCall::Output {
            terminal: text("terminal"),
        }),
        STOP_TOOL => Some(ProgramCall::Stop {
            terminal: text("terminal"),
        }),
        LIST_TOOL => Some(ProgramCall::List),
        _ => None,
    }
}

/// Whether a call is one of the terminal tools.
pub fn is_program_call(call: &ToolCall) -> bool {
    program_call(call).is_some()
}

/// The tab name a `terminal_run` gives: the agent's, else one made from
/// the command (as the host does).
pub fn run_name(command: &str, name: Option<&str>) -> String {
    name.and_then(clean_name)
        .unwrap_or_else(|| default_name(command))
}

/// The program a `terminal` argument names: by terminal id, else the
/// newest with that name.
pub fn resolve<'a>(terminal: &str, programs: &'a [ChatProgram]) -> Option<&'a ChatProgram> {
    programs
        .iter()
        .find(|p| p.terminal_id == terminal)
        .or_else(|| {
            programs
                .iter()
                .filter(|p| p.name == terminal)
                .max_by_key(|p| p.started_at)
        })
}

/// A row's words, with the program's name apart so it can be bold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowLabel {
    pub before: String,
    pub name: Option<String>,
    pub after: String,
}

impl RowLabel {
    fn plain(text: &str) -> Self {
        Self {
            before: text.into(),
            name: None,
            after: String::new(),
        }
    }

    fn named(before: &str, name: String, after: &str) -> Self {
        Self {
            before: before.into(),
            name: Some(name),
            after: after.into(),
        }
    }

    pub fn text(&self) -> String {
        format!(
            "{}{}{}",
            self.before,
            self.name.as_deref().unwrap_or_default(),
            self.after
        )
    }

    /// Where the name sits in [`Self::text`], in bytes.
    pub fn name_range(&self) -> Option<std::ops::Range<usize>> {
        let name = self.name.as_ref()?;
        Some(self.before.len()..self.before.len() + name.len())
    }
}

/// A terminal call's row label. `is_error`: the call failed.
pub fn row_label(call: &ProgramCall, is_error: bool, programs: &[ChatProgram]) -> RowLabel {
    let resolved = |terminal: &Option<String>| {
        terminal
            .as_deref()
            .and_then(|terminal| resolve(terminal, programs))
            .map(|program| program.name.clone())
    };
    match call {
        ProgramCall::Run { command, name, .. } => {
            let name = run_name(command, name.as_deref());
            if is_error {
                RowLabel::named("Couldn\u{2019}t start ", name, " in a terminal")
            } else {
                RowLabel::named("Started ", name, " in a terminal")
            }
        }
        ProgramCall::Output { terminal } => match (resolved(terminal), is_error) {
            (Some(name), false) => RowLabel::named("Read the output of ", name, ""),
            (Some(name), true) => RowLabel::named("Couldn\u{2019}t read the output of ", name, ""),
            (None, false) => RowLabel::plain("Read a program\u{2019}s output"),
            (None, true) => RowLabel::plain("Couldn\u{2019}t read a program\u{2019}s output"),
        },
        ProgramCall::Stop { terminal } => match (resolved(terminal), is_error) {
            (Some(name), false) => RowLabel::named("Stopped ", name, ""),
            (Some(name), true) => RowLabel::named("Couldn\u{2019}t stop ", name, ""),
            (None, false) => RowLabel::plain("Stopped a program"),
            (None, true) => RowLabel::plain("Couldn\u{2019}t stop a program"),
        },
        ProgramCall::List if is_error => {
            RowLabel::plain("Couldn\u{2019}t list the session\u{2019}s programs")
        }
        ProgramCall::List => RowLabel::plain("Listed the session\u{2019}s programs"),
    }
}

/// What a `terminal_run` row says at its right about its program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    /// A busy dot and "Running".
    Running,
    /// "Ended" (exit code 0, or no code).
    Ended,
    /// "Exit code 1", in danger.
    Failed(i32),
    Stopped,
}

impl RowState {
    pub fn of(program: &ChatProgram) -> Self {
        match program.state {
            ChatProgramState::Running => Self::Running,
            ChatProgramState::Stopped => Self::Stopped,
            ChatProgramState::Exited => match program.exit_code {
                Some(code) if code != 0 => Self::Failed(code),
                _ => Self::Ended,
            },
        }
    }

    pub fn text(self) -> String {
        match self {
            Self::Running => "Running".into(),
            Self::Ended => "Ended".into(),
            Self::Failed(code) => format!("Exit code {code}"),
            Self::Stopped => "Stopped".into(),
        }
    }
}

/// One `terminal_run` call of a message, for [`match_runs`].
#[derive(Debug, Clone)]
pub struct RunCall {
    pub part_id: String,
    pub command: String,
    pub is_error: bool,
}

/// The program each `terminal_run` call of a message started (by part id),
/// among the session's programs: one with the same command (both cut at
/// 500 characters) that started at or after the message (`created_at`,
/// ms) and before the next message (`until`). Several calls of one command
/// take the newest such programs, in order; a call that failed started
/// nothing. Calls with no program are left out.
pub fn match_runs(
    created_at: i64,
    until: Option<i64>,
    calls: &[RunCall],
    programs: &[ChatProgram],
) -> HashMap<String, String> {
    let mut by_command: Vec<(String, Vec<&RunCall>)> = Vec::new();
    for call in calls.iter().filter(|call| !call.is_error) {
        let command = cut_command(&call.command);
        match by_command.iter_mut().find(|(c, _)| *c == command) {
            Some((_, calls)) => calls.push(call),
            None => by_command.push((command, vec![call])),
        }
    }
    let created_at = created_at.max(0) as u64;
    let until = until.map(|until| until.max(0) as u64);
    let mut matched = HashMap::new();
    for (command, calls) in by_command {
        let mut candidates: Vec<&ChatProgram> = programs
            .iter()
            .filter(|p| {
                cut_command(&p.command) == command
                    && p.started_at >= created_at
                    && until.is_none_or(|until| p.started_at < until)
            })
            .collect();
        candidates.sort_by_key(|p| p.started_at);
        // More programs than calls: the newest ones are the calls'.
        let skip = candidates.len().saturating_sub(calls.len());
        for (call, program) in calls.into_iter().zip(candidates.into_iter().skip(skip)) {
            matched.insert(call.part_id.clone(), program.terminal_id.clone());
        }
    }
    matched
}

/// The invocation a `terminal_run` row opens to: the command, and where.
pub fn run_block(call: &ProgramCall) -> Option<String> {
    let ProgramCall::Run { command, cwd, .. } = call else {
        return None;
    };
    Some(match cwd {
        Some(cwd) => format!("{command}\nin {cwd}"),
        None => command.clone(),
    })
}

/// The export's summary for a terminal call: its row label and, for a
/// run, the command.
pub fn export_title(call: &ToolCall, is_error: bool) -> Option<(String, String)> {
    let program_call = program_call(call)?;
    let label = row_label(&program_call, is_error, &[]).text();
    let target = match &program_call {
        ProgramCall::Run { command, .. } => halterio_proto::view::single_line(command),
        ProgramCall::Output { terminal } | ProgramCall::Stop { terminal } => {
            terminal.clone().unwrap_or_default()
        }
        ProgramCall::List => String::new(),
    };
    Some((label, target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MIN: u64 = 60_000;
    const NOW: u64 = 1_800_000_000_000;

    fn program(id: &str, name: &str, state: ChatProgramState) -> ChatProgram {
        ChatProgram {
            terminal_id: id.into(),
            chat_id: "chat".into(),
            name: name.into(),
            command: format!("run {name}"),
            cwd: "/work/app".into(),
            shell: "zsh".into(),
            state,
            exit_code: None,
            started_at: NOW - 4 * MIN,
            ended_at: None,
        }
    }

    fn exited(id: &str, name: &str, code: i32, ended_min_ago: u64) -> ChatProgram {
        ChatProgram {
            exit_code: Some(code),
            ended_at: Some(NOW - ended_min_ago * MIN),
            ..program(id, name, ChatProgramState::Exited)
        }
    }

    #[test]
    fn ages_at_their_boundaries() {
        assert_eq!(age(NOW, NOW), "just now");
        assert_eq!(age(NOW - 59_999, NOW), "just now");
        assert_eq!(age(NOW - MIN, NOW), "1 min");
        assert_eq!(age(NOW - 4 * MIN - 59_000, NOW), "4 min");
        assert_eq!(age(NOW - 60 * MIN, NOW), "1 h");
        assert_eq!(age(NOW - 72 * MIN, NOW), "1 h 12 min");
        // A clock behind the host's never reads negative.
        assert_eq!(age(NOW + 5_000, NOW), "just now");
        assert_eq!(age_ago(NOW - 4 * MIN, NOW), "4 min ago");
        assert_eq!(age_ago(NOW - 1_000, NOW), "just now");
        assert_eq!(duration(12_000), "12 s");
        assert_eq!(duration(400), "1 s");
        assert_eq!(duration(0), "0 s");
    }

    #[test]
    fn cut_keeps_one_line_and_ends_in_an_ellipsis() {
        assert_eq!(cut("pnpm  dev\n--port 3000", 60), "pnpm dev --port 3000");
        let long = "x".repeat(70);
        let cutted = cut(&long, LINE_COMMAND_CHARS);
        assert_eq!(cutted.chars().count(), LINE_COMMAND_CHARS);
        assert!(cutted.ends_with('\u{2026}'));
        assert_eq!(cut(&"é".repeat(60), 60), "é".repeat(60));
    }

    #[test]
    fn shells_read_as_people_know_them() {
        assert_eq!(shell_label("powershell.exe"), "PowerShell");
        assert_eq!(
            shell_label("C:\\Program Files\\PowerShell\\7\\pwsh.exe"),
            "PowerShell"
        );
        assert_eq!(shell_label("cmd.exe"), "cmd");
        assert_eq!(shell_label("CMD.EXE"), "CMD");
        assert_eq!(shell_label("/bin/zsh"), "zsh");
        assert_eq!(shell_label("bash"), "bash");
    }

    #[test]
    fn places_are_relative_to_the_session_folder() {
        assert_eq!(
            place("/work/app/apps/admin", Some("/work/app")),
            "apps/admin"
        );
        assert_eq!(
            place("/work/app/apps/admin/", Some("/work/app/")),
            "apps/admin"
        );
        assert_eq!(place("/work/app", Some("/work/app")), "app");
        assert_eq!(place("/work/application", Some("/work/app")), "application");
        assert_eq!(place("/elsewhere/tools", Some("/work/app")), "tools");
        assert_eq!(place("/work/app/api", None), "api");
        assert_eq!(
            place(r"C:\Work\App\apps\Admin", Some(r"c:\work\app")),
            "apps/Admin"
        );
        assert_eq!(place(r"D:\other", Some(r"C:\work\app")), "other");
    }

    #[test]
    fn marks_follow_the_state() {
        assert_eq!(
            mark(&program("t", "a", ChatProgramState::Running)),
            Mark::Running
        );
        assert_eq!(mark(&exited("t", "a", 0, 1)), Mark::Passed);
        assert_eq!(mark(&exited("t", "a", 1, 1)), Mark::Failed);
        assert_eq!(mark(&exited("t", "a", -1, 1)), Mark::Failed);
        assert_eq!(
            mark(&program("t", "a", ChatProgramState::Exited)),
            Mark::Stopped
        );
        assert_eq!(
            mark(&program("t", "a", ChatProgramState::Stopped)),
            Mark::Stopped
        );
    }

    #[test]
    fn end_lines() {
        let mut passed = exited("t", "migrate", 0, 0);
        passed.started_at = NOW - 12_000;
        passed.ended_at = Some(NOW);
        assert_eq!(
            end_line(&passed, None, NOW),
            "Ended \u{b7} exit code 0 \u{b7} 12 s"
        );
        let mut failed = exited("t", "portal", 1, 0);
        failed.started_at = NOW - 3_000;
        failed.ended_at = Some(NOW);
        assert_eq!(
            end_line(&failed, Some(0), NOW),
            "Ended \u{b7} exit code 1 \u{b7} 3 s"
        );
        let stopped = ChatProgram {
            ended_at: Some(NOW),
            ..program("t", "worker", ChatProgramState::Stopped)
        };
        assert_eq!(end_line(&stopped, Some(137), NOW), "Stopped \u{b7} 4 min");
        // The stream ended before the record did: the terminal's code.
        let running = program("t", "api", ChatProgramState::Running);
        assert_eq!(
            end_line(&running, Some(2), NOW),
            "Ended \u{b7} exit code 2 \u{b7} 4 min"
        );
        assert_eq!(end_line(&running, None, NOW), "Ended \u{b7} 4 min");
        let bytes = String::from_utf8(end_line_bytes("Stopped \u{b7} 4 min")).unwrap();
        assert!(bytes.starts_with("\r\n\x1b[90m") && bytes.ends_with("\x1b[0m\r\n"));
    }

    #[test]
    fn tooltip_and_meta() {
        let mut admin = program("t", "portal admin :4200", ChatProgramState::Running);
        admin.command = "pnpm start --port 4200".into();
        admin.cwd = r"C:\work\app\apps\admin".into();
        admin.shell = "powershell.exe".into();
        assert_eq!(
            tooltip(&admin, Some(r"C:\work\app"), NOW),
            Tooltip {
                name: "portal admin :4200".into(),
                command: "pnpm start --port 4200".into(),
                detail: "Started by the agent 4 min ago in apps/admin \u{b7} PowerShell".into(),
            }
        );
        admin.shell = String::new();
        assert_eq!(
            tooltip(&admin, None, NOW).detail,
            "Started by the agent 4 min ago in admin"
        );
        assert_eq!(tab_meta(&admin, NOW), "Started by the agent \u{b7} 4 min");
        admin.state = ChatProgramState::Exited;
        admin.exit_code = Some(0);
        assert_eq!(tab_meta(&admin, NOW), "Started by the agent 4 min ago");
    }

    #[test]
    fn line_forms() {
        let none: HashSet<String> = HashSet::new();
        assert_eq!(line_view(&[], &none, NOW), None);

        let mut one = program("t1", "backend", ChatProgramState::Running);
        one.command = "docker compose up".into();
        assert_eq!(
            line_view(std::slice::from_ref(&one), &none, NOW),
            Some(LineView::One {
                terminal_id: "t1".into(),
                command: "docker compose up".into(),
                age: "4 min".into(),
            })
        );
        one.command = "y".repeat(80);
        let Some(LineView::One { command, .. }) = line_view(&[one.clone()], &none, NOW) else {
            panic!("one running");
        };
        assert_eq!(command.chars().count(), LINE_COMMAND_CHARS);

        // Several: at most three names, then +N; a click opens the newest.
        let mut programs: Vec<ChatProgram> = (0..5)
            .map(|ix| {
                let mut p = program(
                    &format!("t{ix}"),
                    &format!("p{ix}"),
                    ChatProgramState::Running,
                );
                p.started_at = NOW - (10 - ix) * MIN;
                p
            })
            .collect();
        programs.push(exited("t9", "migrate", 0, 1));
        let view = line_view(&programs, &none, NOW).unwrap();
        assert_eq!(
            view,
            LineView::Several {
                count: 5,
                names: vec!["p0".into(), "p1".into(), "p2".into()],
                more: 2,
                newest: "t4".into(),
            }
        );
        assert_eq!(view.target(), "t4");
        assert_eq!(running_count(5), "5 programs running");

        // Exit 0 and stopped leave silently.
        let quiet = vec![
            exited("t1", "migrate", 0, 1),
            program("t2", "worker", ChatProgramState::Stopped),
        ];
        assert_eq!(line_view(&quiet, &none, NOW), None);
    }

    #[test]
    fn an_unseen_failure_takes_the_line_over_until_looked_at() {
        let programs = vec![
            program("run", "backend", ChatProgramState::Running),
            exited("old", "lint", 2, 9),
            exited("new", "portal", 1, 1),
        ];
        let mut looked_at = HashSet::new();
        let view = line_view(&programs, &looked_at, NOW).unwrap();
        assert_eq!(
            view,
            LineView::Failed {
                terminal_id: "new".into(),
                name: "portal".into(),
                code: 1,
            }
        );
        assert_eq!(view.target(), "new");
        assert_eq!(failed_text(1), "ended with exit code 1");
        // The newer one seen: the older failure still shouts.
        looked_at.insert("new".to_string());
        assert!(matches!(
            line_view(&programs, &looked_at, NOW),
            Some(LineView::Failed { code: 2, .. })
        ));
        // Both seen: back to what runs.
        looked_at.insert("old".to_string());
        assert!(matches!(
            line_view(&programs, &looked_at, NOW),
            Some(LineView::One { .. })
        ));
    }

    fn mcp(tool: &str, input: serde_json::Value) -> ToolCall {
        ToolCall::Mcp {
            server: SERVER.into(),
            tool: tool.into(),
            input: Some(input),
        }
    }

    #[test]
    fn calls_read_from_the_transcript() {
        assert_eq!(
            program_call(&mcp(
                RUN_TOOL,
                json!({"command": "pnpm dev", "name": " web ", "cwd": "apps/web"})
            )),
            Some(ProgramCall::Run {
                command: "pnpm dev".into(),
                name: Some(" web ".into()),
                cwd: Some("apps/web".into()),
            })
        );
        assert_eq!(
            program_call(&mcp(OUTPUT_TOOL, json!({"terminal": "backend"}))),
            Some(ProgramCall::Output {
                terminal: Some("backend".into())
            })
        );
        assert_eq!(
            program_call(&mcp(STOP_TOOL, json!({}))),
            Some(ProgramCall::Stop { terminal: None })
        );
        assert_eq!(
            program_call(&ToolCall::Mcp {
                server: SERVER.into(),
                tool: LIST_TOOL.into(),
                input: None
            }),
            Some(ProgramCall::List)
        );
        // Another server's tool of the same name, and other halterio tools.
        assert_eq!(
            program_call(&ToolCall::Mcp {
                server: "other".into(),
                tool: RUN_TOOL.into(),
                input: None
            }),
            None
        );
        assert_eq!(
            program_call(&mcp("sandbox_run", json!({"command": "x"}))),
            None
        );
        assert!(!is_program_call(&ToolCall::Exec {
            command: "ls".into()
        }));
        assert_eq!(
            run_block(&ProgramCall::Run {
                command: "pnpm dev".into(),
                name: None,
                cwd: Some("apps/web".into())
            }),
            Some("pnpm dev\nin apps/web".into())
        );
    }

    #[test]
    fn row_labels_and_name_resolution() {
        let mut backend = program("term-1", "backend", ChatProgramState::Running);
        backend.started_at = NOW - 9 * MIN;
        let mut newer = program("term-2", "backend", ChatProgramState::Running);
        newer.started_at = NOW - MIN;
        let programs = vec![
            backend,
            newer,
            program("term-3", "admin", ChatProgramState::Running),
        ];
        assert_eq!(resolve("term-3", &programs).unwrap().name, "admin");
        assert_eq!(resolve("backend", &programs).unwrap().terminal_id, "term-2");
        assert!(resolve("nope", &programs).is_none());

        let run = ProgramCall::Run {
            command: "docker compose up -d".into(),
            name: None,
            cwd: None,
        };
        let label = row_label(&run, false, &programs);
        assert_eq!(label.text(), "Started docker compose up in a terminal");
        assert_eq!(
            &label.text()[label.name_range().unwrap()],
            "docker compose up"
        );
        let named = ProgramCall::Run {
            command: "pnpm start".into(),
            name: Some("  portal\tadmin ".into()),
            cwd: None,
        };
        assert_eq!(
            row_label(&named, true, &programs).text(),
            "Couldn\u{2019}t start portal admin in a terminal"
        );
        let output = ProgramCall::Output {
            terminal: Some("term-3".into()),
        };
        assert_eq!(
            row_label(&output, false, &programs).text(),
            "Read the output of admin"
        );
        let unknown = ProgramCall::Output {
            terminal: Some("gone".into()),
        };
        let label = row_label(&unknown, false, &programs);
        assert_eq!(label.text(), "Read a program\u{2019}s output");
        assert_eq!(label.name_range(), None);
        assert_eq!(
            row_label(
                &ProgramCall::Stop {
                    terminal: Some("backend".into())
                },
                false,
                &programs
            )
            .text(),
            "Stopped backend"
        );
        assert_eq!(
            row_label(&ProgramCall::Stop { terminal: None }, false, &programs).text(),
            "Stopped a program"
        );
        assert_eq!(
            row_label(&ProgramCall::List, false, &programs).text(),
            "Listed the session\u{2019}s programs"
        );
    }

    #[test]
    fn row_states() {
        assert_eq!(
            RowState::of(&program("t", "a", ChatProgramState::Running)).text(),
            "Running"
        );
        assert_eq!(RowState::of(&exited("t", "a", 0, 1)).text(), "Ended");
        assert_eq!(RowState::of(&exited("t", "a", 1, 1)), RowState::Failed(1));
        assert_eq!(RowState::Failed(1).text(), "Exit code 1");
        assert_eq!(
            RowState::of(&program("t", "a", ChatProgramState::Stopped)).text(),
            "Stopped"
        );
    }

    fn run_call(part: &str, command: &str, is_error: bool) -> RunCall {
        RunCall {
            part_id: part.into(),
            command: command.into(),
            is_error,
        }
    }

    fn started(id: &str, command: &str, at: u64) -> ChatProgram {
        ChatProgram {
            command: command.into(),
            started_at: at,
            ..program(id, id, ChatProgramState::Running)
        }
    }

    #[test]
    fn runs_match_programs_by_command_and_time() {
        let message = (NOW - 10 * MIN) as i64;
        let programs = vec![
            // Before the message: another message's.
            started("early", "pnpm dev", NOW - 20 * MIN),
            started("dev-1", "pnpm dev", NOW - 9 * MIN),
            started("api", "docker compose up", NOW - 8 * MIN),
            started("dev-2", "pnpm dev", NOW - 7 * MIN),
            // After the next message: that one's.
            started("late", "docker compose up", NOW - MIN),
        ];
        let calls = vec![
            run_call("p1", "pnpm dev", false),
            run_call("p2", "docker compose up", false),
            run_call("p3", "pnpm dev", false),
            run_call("p4", "cargo watch", false),
        ];
        let matched = match_runs(message, Some((NOW - 2 * MIN) as i64), &calls, &programs);
        assert_eq!(matched.get("p1").map(String::as_str), Some("dev-1"));
        assert_eq!(matched.get("p2").map(String::as_str), Some("api"));
        assert_eq!(matched.get("p3").map(String::as_str), Some("dev-2"));
        // No program: nothing (it was closed or forgotten).
        assert_eq!(matched.get("p4"), None);

        // The last message has no end: the later one is its own.
        let matched = match_runs(message, None, &calls[1..2], &programs);
        assert_eq!(matched.get("p2").map(String::as_str), Some("late"));
    }

    #[test]
    fn duplicates_take_the_newest_in_order_and_failed_calls_start_nothing() {
        let message = (NOW - 10 * MIN) as i64;
        let programs = vec![
            started("a", "pnpm dev", NOW - 9 * MIN),
            started("b", "pnpm dev", NOW - 8 * MIN),
            started("c", "pnpm dev", NOW - 7 * MIN),
        ];
        // One call, three candidates: the newest.
        let one = match_runs(
            message,
            None,
            &[run_call("p1", "pnpm dev", false)],
            &programs,
        );
        assert_eq!(one.get("p1").map(String::as_str), Some("c"));
        // Two calls: the two newest, in order.
        let two = match_runs(
            message,
            None,
            &[
                run_call("p1", "pnpm dev", false),
                run_call("p2", "pnpm dev", false),
            ],
            &programs,
        );
        assert_eq!(two.get("p1").map(String::as_str), Some("b"));
        assert_eq!(two.get("p2").map(String::as_str), Some("c"));
        // A failed call started nothing.
        let failed = match_runs(
            message,
            None,
            &[
                run_call("p1", "pnpm dev", true),
                run_call("p2", "pnpm dev", false),
            ],
            &programs[..1],
        );
        assert_eq!(failed.get("p1"), None);
        assert_eq!(failed.get("p2").map(String::as_str), Some("a"));
        // Commands compare cut at 500 characters.
        let long = "x".repeat(600);
        let mut cut_program = started("long", &long[..500], NOW - 5 * MIN);
        cut_program.command = long[..500].to_string();
        let matched = match_runs(
            message,
            None,
            &[run_call("p1", &long, false)],
            &[cut_program],
        );
        assert_eq!(matched.get("p1").map(String::as_str), Some("long"));
        // At the message's own millisecond counts.
        let at = started("at", "pnpm dev", NOW - 10 * MIN);
        let matched = match_runs(message, None, &[run_call("p1", "pnpm dev", false)], &[at]);
        assert_eq!(matched.get("p1").map(String::as_str), Some("at"));
    }

    #[test]
    fn export_titles() {
        let run = mcp(
            RUN_TOOL,
            json!({"command": "pnpm dev\n--host", "name": "web"}),
        );
        assert_eq!(
            export_title(&run, false),
            Some(("Started web in a terminal".into(), "pnpm dev --host".into()))
        );
        assert_eq!(
            export_title(&mcp(LIST_TOOL, json!({})), false),
            Some(("Listed the session\u{2019}s programs".into(), String::new()))
        );
        assert_eq!(export_title(&mcp("sandbox_run", json!({})), false), None);
    }
}
