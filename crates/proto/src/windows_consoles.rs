//! What an agent on Windows is told about starting programs in the background.
//!
//! Agents run with a hidden console, and a program they start the ordinary
//! way shares it. A plain `Start-Process` or `start` gives a console program a
//! console of its own, and Windows shows that one: a terminal window opens
//! (in Windows Terminal when it is the default terminal) for every dev server,
//! fixture or app the agent launches. Nothing at process creation can stop a
//! descendant asking for a new console, so the agent is asked not to, and is
//! pointed at Halterio's `terminal_run` instead (DAN-113,
//! docs/design/agent-terminals.md): the program runs in a terminal tab of the
//! session, where the person sees it and can stop it, and the agent reads its
//! log with `terminal_output`. `Start-Process -NoNewWindow` stays as the
//! fallback for when the tool isn't offered (a session held to a sandbox, an
//! older background service).
//!
//! Plain text without `<`, `>`, `"`, `%`, `^`, `|` or `&`: it rides on a
//! command line that may pass through `cmd.exe`.

/// One paragraph, ending in a blank line.
pub const WINDOWS_BACKGROUND_PROGRAMS: &str = "\
On Windows, start a long-running program (a dev server, `docker compose up`, a watcher, an app or a test window) \
with Halterio's `terminal_run` tool (in Claude Code `mcp__halterio__terminal_run`): it runs in a \
Halterio terminal tab that the user can see and stop, and `terminal_output` reads its log. \
Never start one with a plain `Start-Process`, `start` or `wt`, which open a terminal window \
outside Halterio. Only if `terminal_run` isn't available, use `Start-Process -NoNewWindow` with \
`-RedirectStandardOutput` and `-RedirectStandardError` for its log.\n\n";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_cmd_command_line() {
        assert!(!WINDOWS_BACKGROUND_PROGRAMS.contains(['<', '>', '"', '%', '^', '|', '&']));
        assert!(WINDOWS_BACKGROUND_PROGRAMS.ends_with("\n\n"));
        assert_eq!(WINDOWS_BACKGROUND_PROGRAMS.trim_end().lines().count(), 1, "one paragraph");
    }
}
