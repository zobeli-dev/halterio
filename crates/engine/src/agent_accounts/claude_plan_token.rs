//! A Claude plan for every Cloud machine (docs/design/agent-sign-in.md §3.6).
//!
//! A Cloud machine an agent starts has nobody to sign it in, so a Claude plan
//! reaches it as a plan token: `claude setup-token`, run here on the user's
//! own computer, prints a one-year token that only runs inference. The vault
//! keeps it and Cloud machines give it to Claude Code as
//! `CLAUDE_CODE_OAUTH_TOKEN` ([`crate::credentials::claude_grant_env`]).
//!
//! - **The CLI does the sign-in.** It opens its page in the browser (a
//!   recording `$BROWSER` hands the page to the app, as for
//!   `claude auth login`), takes the browser's callback on its own loopback
//!   port, or a pasted code at its prompt, and prints the token. Halterio is
//!   never Claude's OAuth client.
//! - **It needs a terminal**, so it runs in a pseudo-terminal of its own, in
//!   a throwaway `CLAUDE_CONFIG_DIR`. No terminal session can attach to it,
//!   and its output is never logged or shown: it carries the token.
//! - **Where the token goes.** Straight to `save` (the vault upload), with
//!   the plan this device's own Claude login reports. It is not written to
//!   disk here, and the logins on this device are untouched.
//!
//! Unix only: the pseudo-terminal's command comes from the harness's tokio
//! command. On Windows the token is pasted where an API key goes.

use std::future::Future;
use std::pin::Pin;

use super::*;

/// What a finished run hands over: the token and, when known, the plan.
pub type PlanTokenSave = Box<
    dyn FnOnce(String, Option<String>) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>>
        + Send,
>;

/// What the caller is told where the token can't be made for them.
#[cfg(not(unix))]
const PLAN_TOKEN_BY_HAND: &str = "Run `claude setup-token` in a terminal on this computer, \
     then paste the token it prints with Add API key.";

/// How long the start waits for the CLI's page.
#[cfg(unix)]
const START_WAIT: Duration = Duration::from_secs(20);
/// How long the printed page (which takes a pasted code) may come after the
/// one the CLI asked the browser to open. 2.1.x prints it about 3 s later.
#[cfg(unix)]
const PASTE_PAGE_WAIT: Duration = Duration::from_secs(6);
#[cfg(unix)]
const TICK: Duration = Duration::from_millis(150);
/// The pseudo-terminal's output kept for [`screen_text`]. A sign-in prints a
/// few KB, mostly its spinner.
#[cfg(unix)]
const MAX_OUTPUT: usize = 1 << 20;
/// Wide enough that the CLI never wraps the token.
#[cfg(unix)]
const COLUMNS: u16 = 1000;

/// What the pseudo-terminal shows, rebuilt from its raw output: cursor moves
/// and line clears applied, colours and hyperlinks dropped. Claude Code
/// repaints by moving the cursor and skips characters already on screen, so
/// a token is only whole here, never in the raw bytes.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn screen_text(output: &str) -> String {
    const MAX_ROWS: usize = 4096;
    const MAX_COLS: usize = 4096;
    let mut rows: Vec<Vec<char>> = Vec::new();
    let (mut row, mut col) = (0usize, 0usize);
    let mut chars = output.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    let mut params = String::new();
                    let mut command = None;
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            command = Some(c);
                            break;
                        }
                        params.push(c);
                    }
                    let n = params.parse::<usize>().ok().filter(|n| *n > 0).unwrap_or(1);
                    match command {
                        Some('G') => col = n - 1,
                        Some('C') => col = col.saturating_add(n),
                        Some('D') => col = col.saturating_sub(n),
                        Some('A') => row = row.saturating_sub(n),
                        Some('B') => row = row.saturating_add(n),
                        Some('K') => {
                            if let Some(line) = rows.get_mut(row) {
                                if params == "2" {
                                    line.clear();
                                } else {
                                    line.truncate(col);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                // OSC (hyperlinks, titles): up to BEL or ESC \.
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                // A two-character escape; a charset choice has one more.
                Some(next) => {
                    chars.next();
                    if matches!(next, '(' | ')' | '*' | '+') {
                        chars.next();
                    }
                }
                None => {}
            },
            '\r' => col = 0,
            '\n' => row = row.saturating_add(1),
            c if c >= ' ' => {
                row = row.min(MAX_ROWS - 1);
                col = col.min(MAX_COLS - 1);
                if rows.len() <= row {
                    rows.resize_with(row + 1, Vec::new);
                }
                let line = &mut rows[row];
                if line.len() <= col {
                    line.resize(col + 1, ' ');
                }
                line[col] = c;
                col += 1;
            }
            _ => {}
        }
        row = row.min(MAX_ROWS - 1);
        col = col.min(MAX_COLS - 1);
    }
    rows.iter()
        .map(|line| line.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The plan token on `screen`, once it is whole: something follows it, or
/// the CLI has `ended`.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn plan_token_on(screen: &str, ended: bool) -> Option<String> {
    const PREFIX: &str = "sk-ant-oat";
    let rest = &screen[screen.find(PREFIX)?..];
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(rest.len());
    let whole = end < rest.len() || ended;
    (whole && end >= PREFIX.len() + 20).then(|| rest[..end].to_string())
}

/// A plan as Claude Code names it (`max`, `pro`, `team`, …): one plain word.
#[cfg_attr(not(unix), allow(dead_code))]
fn plan_word(plan: &str) -> Option<String> {
    (!plan.is_empty()
        && plan.len() <= 32
        && plan.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
    .then(|| plan.to_string())
}

impl AgentAccounts {
    /// Run `claude setup-token` on this device and hand its token to `save`.
    /// The reply is a sign-in like any other: `PollAgentLogin`,
    /// `CompleteAgentLogin` (a pasted code) and `CancelAgentLogin` drive it,
    /// and it reads `Done` once `save` returned.
    #[cfg(not(unix))]
    pub async fn start_claude_plan_token(
        &self,
        _save: PlanTokenSave,
    ) -> Result<AgentLoginStart, EngineError> {
        Err(EngineError::Other(PLAN_TOKEN_BY_HAND.into()))
    }

    /// Run `claude setup-token` on this device and hand its token to `save`.
    /// The reply is a sign-in like any other: `PollAgentLogin`,
    /// `CompleteAgentLogin` (a pasted code) and `CancelAgentLogin` drive it,
    /// and it reads `Done` once `save` returned.
    #[cfg(unix)]
    pub async fn start_claude_plan_token(
        &self,
        save: PlanTokenSave,
    ) -> Result<AgentLoginStart, EngineError> {
        self.sweep_flows();
        let login_id = new_id();
        let home = self.login_home(&login_id)?;
        let shred = ShredOnDrop(home.clone());
        let url_file = home.join("browser-url");
        claude_cli::create_private_file(&url_file)?;
        let config_dir = home.join("config");
        private_dir(&config_dir)?;

        let cli = lock(&self.inner.cli_overrides)
            .get(&HarnessId::ClaudeCode)
            .cloned();
        let mut command = match &cli {
            Some(cli) => {
                let mut command = halterio_harness::process::Command::new(cli);
                halterio_harness::claude::apply_setup_token_args(&mut command, &config_dir);
                command
            }
            None => halterio_harness::claude::setup_token_command(&config_dir).map_err(|err| {
                EngineError::Other(match err {
                    halterio_harness::HarnessError::NotInstalled(hint) => format!(
                        "The `claude` CLI was not found on this device — install Claude Code \
                         first. ({hint})"
                    ),
                    other => format!("Could not resolve the claude CLI: {other}"),
                })
            })?,
        };
        command.env("TERM", "xterm-256color");
        if let Some(browser) = ensure_recording_browser(&self.inner.config.root_dir()) {
            command
                .env("BROWSER", browser)
                .env("HALTERIO_LOGIN_URL_FILE", &url_file);
        }
        let (paste_tx, paste_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let run = pty::PtyRun::spawn(&command, paste_rx).map_err(|err| {
            EngineError::Other(if err.kind() == std::io::ErrorKind::NotFound {
                "The `claude` CLI was not found on this device — install Claude Code first.".into()
            } else {
                format!("Could not start Claude Code: {err}")
            })
        })?;

        let browser = || {
            std::fs::read_to_string(&url_file)
                .ok()
                .and_then(|text| scan_https_url(&text, claude_cli::CLAUDE_LOGIN_HOSTS))
        };
        let started = Instant::now();
        let mut pages: (Option<String>, Option<String>) = (None, None);
        let mut browser_at = None;
        loop {
            let ended = run.exit().is_some();
            if pages.0.is_none() {
                pages.0 = browser();
                if pages.0.is_some() {
                    browser_at = Some(Instant::now());
                }
            }
            if pages.1.is_none() {
                pages.1 = scan_https_url(&run.screen(), claude_cli::CLAUDE_LOGIN_HOSTS);
            }
            let paste_late = browser_at.is_some_and(|at| at.elapsed() > PASTE_PAGE_WAIT);
            if (pages.0.is_some() && (pages.1.is_some() || paste_late))
                || ended
                || started.elapsed() > START_WAIT
            {
                break;
            }
            tokio::time::sleep(TICK).await;
        }
        let (browser_page, paste_page) = pages;
        if browser_page.is_none() && paste_page.is_none() {
            return Err(EngineError::Other(
                if run.exit().is_some() {
                    "Claude Code ended before it showed a sign-in page — try again."
                } else {
                    "Claude Code didn't show a sign-in page — try again."
                }
                .into(),
            ));
        }

        let state = Arc::new(Mutex::new(TaskLoginState {
            url: browser_page.clone(),
            paste: Some(claude_cli::CliPaste {
                state: paste_page
                    .as_deref()
                    .and_then(|url| claude_cli::query_param(url, "state")),
                stdin: paste_tx,
                cli: "Claude Code",
            }),
            ..Default::default()
        }));
        let task_state = state.clone();
        let this = self.clone();
        let handle = tokio::spawn(async move {
            let outcome = match watch_for_token(&run).await {
                Ok(token) => {
                    // The CLI has nothing more to do, and its screen holds
                    // the token.
                    drop(run);
                    let plan = this.device_claude_plan(cli.as_deref()).await;
                    save(token, plan).await
                }
                Err(message) => {
                    drop(run);
                    Err(message)
                }
            };
            drop(shred);
            lock(&task_state).outcome = Some(outcome);
        });
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Task {
                harness: HarnessId::ClaudeCode,
                started_at: Instant::now(),
                state,
                handle,
                // The task's guards clean up.
                home: None,
                port: None,
            },
        );
        Ok(AgentLoginStart {
            login_id,
            url: browser_page.unwrap_or_default(),
            mode: AgentLoginMode::Browser,
            callback_port: None,
            paste_url: paste_page,
            user_code: None,
        })
    }

    /// The plan of this device's own Claude login (`claude auth status`), for
    /// the token made here. Best effort: Claude Code can't read the plan with
    /// the token itself, and hides plan-only models without one.
    #[cfg(unix)]
    async fn device_claude_plan(&self, cli: Option<&Path>) -> Option<String> {
        let mut command = match cli {
            Some(cli) => {
                let mut command = halterio_harness::process::Command::new(cli);
                command.args(["auth", "status", "--json"]);
                command
            }
            None => halterio_harness::claude::auth_status_command().ok()?,
        };
        command
            .stdin(halterio_harness::process::Stdio::null())
            .stdout(halterio_harness::process::Stdio::piped())
            .stderr(halterio_harness::process::Stdio::null())
            .kill_on_drop(true);
        // Signed out exits 1 with valid JSON.
        let output = tokio::time::timeout(Duration::from_secs(10), command.output())
            .await
            .ok()?
            .ok()?;
        let status: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
        if status["loggedIn"].as_bool() != Some(true) {
            return None;
        }
        plan_word(status["subscriptionType"].as_str()?)
    }
}

/// Wait for the CLI to print its token. `Err` says why there is none; it
/// never quotes the CLI's screen.
#[cfg(unix)]
async fn watch_for_token(run: &pty::PtyRun) -> Result<String, String> {
    let started = Instant::now();
    let mut last: Option<String> = None;
    loop {
        let ended = run.exit().is_some();
        let screen = run.screen();
        match plan_token_on(&screen, ended) {
            // Two reads alike: the CLI finished printing it.
            Some(token) if ended || last.as_deref() == Some(token.as_str()) => return Ok(token),
            token => last = token,
        }
        if screen.contains("OAuth error") {
            return Err("Claude didn't accept that code — start again.".into());
        }
        if ended {
            return Err("Claude Code ended without a token — start again.".into());
        }
        if started.elapsed() > FLOW_TTL {
            return Err("The sign-in timed out — start again.".into());
        }
        tokio::time::sleep(TICK).await;
    }
}

#[cfg(unix)]
mod pty {
    use std::io::{Read as _, Write as _};
    use std::sync::{Arc, Mutex};

    use portable_pty::{CommandBuilder, PtySize, native_pty_system};

    use super::super::lock;
    use super::{COLUMNS, MAX_OUTPUT, screen_text};

    /// A CLI running in a pseudo-terminal nothing else can attach to. Killed
    /// when dropped.
    pub(super) struct PtyRun {
        output: Arc<Mutex<String>>,
        exit: Arc<Mutex<Option<Option<i32>>>>,
        killer: Mutex<Box<dyn portable_pty::ChildKiller + Send + Sync>>,
        /// Closing it ends the terminal, so it lives as long as the run.
        _master: Mutex<Box<dyn portable_pty::MasterPty + Send>>,
    }

    impl PtyRun {
        /// Spawn `command` (its program, arguments, environment and working
        /// directory). Each line from `input` is typed and entered.
        pub(super) fn spawn(
            command: &halterio_harness::process::Command,
            mut input: tokio::sync::mpsc::UnboundedReceiver<String>,
        ) -> std::io::Result<Self> {
            let other = |error: anyhow::Error| match error.downcast::<std::io::Error>() {
                Ok(io) => io,
                Err(error) => std::io::Error::other(error.to_string()),
            };
            let std = command.as_std();
            let mut builder = CommandBuilder::new(std.get_program());
            builder.args(std.get_args());
            for (name, value) in std.get_envs() {
                match value {
                    Some(value) => builder.env(name, value),
                    None => builder.env_remove(name),
                }
            }
            builder.cwd(
                std.get_current_dir()
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_else(crate::repos::home_dir),
            );
            let pair = native_pty_system()
                .openpty(PtySize {
                    rows: 50,
                    cols: COLUMNS,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(other)?;
            let mut child = pair.slave.spawn_command(builder).map_err(other)?;
            drop(pair.slave);
            let killer = child.clone_killer();
            let mut reader = pair.master.try_clone_reader().map_err(other)?;
            let mut writer = pair.master.take_writer().map_err(other)?;

            let output = Arc::new(Mutex::new(String::new()));
            let exit = Arc::new(Mutex::new(None));
            let sink = output.clone();
            std::thread::spawn(move || {
                let mut buffer = [0u8; 8192];
                while let Ok(read) = reader.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    let mut output = lock(&sink);
                    output.push_str(&String::from_utf8_lossy(&buffer[..read]));
                    if output.len() > MAX_OUTPUT {
                        let mut cut = output.len() - MAX_OUTPUT;
                        while !output.is_char_boundary(cut) {
                            cut += 1;
                        }
                        output.drain(..cut);
                    }
                }
            });
            let exited = exit.clone();
            std::thread::spawn(move || {
                let code = child
                    .wait()
                    .ok()
                    .map(|status| i32::try_from(status.exit_code()).unwrap_or(i32::MAX));
                *lock(&exited) = Some(code);
            });
            std::thread::spawn(move || {
                while let Some(line) = input.blocking_recv() {
                    // Enter is a carriage return to a program reading keys.
                    let typed = format!("{}\r", line.trim_end_matches(['\r', '\n']));
                    if writer.write_all(typed.as_bytes()).is_err() || writer.flush().is_err() {
                        break;
                    }
                }
            });
            Ok(Self {
                output,
                exit,
                killer: Mutex::new(killer),
                _master: Mutex::new(pair.master),
            })
        }

        /// `Some(code)` once the CLI exited (`None` code: no status).
        pub(super) fn exit(&self) -> Option<Option<i32>> {
            *lock(&self.exit)
        }

        /// What the terminal shows now. Holds the token once printed: never
        /// log it.
        pub(super) fn screen(&self) -> String {
            screen_text(&lock(&self.output))
        }
    }

    impl Drop for PtyRun {
        fn drop(&mut self) {
            let _ = lock(&self.killer).kill();
            // The screen may hold the token: overwrite it in place (best
            // effort), then drop it.
            let mut output = lock(&self.output);
            let len = output.len();
            output.clear();
            output.extend(std::iter::repeat_n('\0', len));
            output.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_is_rebuilt_from_cursor_moves_and_line_clears() {
        // Plain text, then a carriage return and an overwrite.
        assert_eq!(screen_text("hello\rj"), "jello");
        // Cursor forward leaves what was there (Claude Code skips unchanged
        // characters), cursor back overwrites.
        assert_eq!(screen_text("a-c\r\u{1b}[2Cz"), "a-z");
        assert_eq!(screen_text("abc\u{1b}[2Dx"), "axc");
        // Column, rows up and down, erase to the end of the line.
        assert_eq!(screen_text("one\r\ntwo\u{1b}[1A\u{1b}[1GO"), "One\ntwo");
        assert_eq!(screen_text("keep this\r\u{1b}[4C\u{1b}[K"), "keep");
        assert_eq!(screen_text("gone\u{1b}[2K\rnew"), "new");
        // Colours, hyperlinks and charset escapes leave no trace.
        assert_eq!(
            screen_text(
                "\u{1b}[1;32mok\u{1b}[0m \u{1b}]8;;https://x.test\u{7}link\u{1b}]8;;\u{1b}\\\u{1b}(B!"
            ),
            "ok link!"
        );
    }

    #[test]
    fn a_token_painted_in_pieces_reads_whole() {
        let token = "sk-ant-oat01-ABCDEFGHIJKLMNOPQRSTUVWXYZ_abc-123";
        // First paint leaves a gap the repaint fills, skipping what's there.
        let (head, tail) = token.split_at(20);
        let painted = format!(
            "Your token:\r\n{head}\u{1b}[5C{}\r\u{1b}[20C{}\r\nStore it safely.",
            &tail[5..],
            &tail[..5]
        );
        let screen = screen_text(&painted);
        assert_eq!(plan_token_on(&screen, false).as_deref(), Some(token));
    }

    #[test]
    fn a_token_counts_only_once_something_follows_it_or_the_cli_ended() {
        let token = "sk-ant-oat01-ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        // Still being printed: nothing after it yet.
        assert_eq!(plan_token_on(token, false), None);
        assert_eq!(plan_token_on(token, true).as_deref(), Some(token));
        assert_eq!(
            plan_token_on(&format!("{token}\nnext line"), false).as_deref(),
            Some(token)
        );
        // Too short to be one, and an API key is not one.
        assert_eq!(plan_token_on("sk-ant-oat01-short ", true), None);
        assert_eq!(
            plan_token_on("sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ ", true),
            None
        );
    }

    #[test]
    fn a_plan_is_one_plain_word() {
        assert_eq!(plan_word("max").as_deref(), Some("max"));
        assert_eq!(plan_word("team_premium").as_deref(), Some("team_premium"));
        assert_eq!(plan_word("Max 20x"), None);
        assert_eq!(plan_word(""), None);
    }
}

#[cfg(all(test, unix))]
mod cli_tests {
    use super::*;

    const TOKEN: &str = "sk-ant-oat01-FAKEFAKEFAKEFAKEFAKEFAKEFAKE_1234";

    #[derive(Clone, Copy)]
    enum Mode {
        /// The browser's callback finishes the sign-in.
        Auto,
        /// A pasted code does.
        Paste,
        /// The CLI gives up.
        Fail,
    }

    fn config(root: &Path) -> AgentAccountsConfig {
        AgentAccountsConfig::isolated(root)
    }

    /// Whether any file under `dir` holds `needle`.
    fn on_disk(dir: &Path, needle: &str) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let path = entry.path();
            if path.is_dir() {
                on_disk(&path, needle)
            } else {
                std::fs::read(&path)
                    .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(needle))
            }
        })
    }

    /// A `claude` whose `setup-token` prints its token the way the real one
    /// does (a first paint with a gap, then the rest), and whose `auth
    /// status` reports a Max plan.
    fn fake_claude(root: &Path, mode: Mode) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let (head, tail) = TOKEN.split_at(20);
        let print = format!(
            "printf 'Your OAuth token (valid for 1 year):\\r\\n{head}\\033[5C{}\\r\\033[20C{}\\r\\n\\r\\nStore this token securely.\\r\\n'; sleep 5",
            &tail[5..],
            &tail[..5]
        );
        let ending = match mode {
            Mode::Auto => format!("sleep 0.3; {print}"),
            Mode::Paste => format!(
                "IFS= read -r code; code=$(printf '%s' \"$code\" | tr -d '\\r'); \
                 if [ \"$code\" = \"good-code#STATE1\" ]; then {print}; else \
                 printf 'OAuth error: That code was not accepted. Press Enter to retry.'; sleep 5; fi"
            ),
            Mode::Fail => "sleep 0.3; echo 'Something went wrong.'; exit 1".into(),
        };
        let script = format!(
            r#"#!/bin/sh
if [ "$1 $2 $3" = "auth status --json" ]; then
  printf '{{"loggedIn":true,"subscriptionType":"max"}}'
  exit 0
fi
[ "$1" = "setup-token" ] || {{ echo "unexpected args: $*"; exit 2; }}
[ -t 1 ] || {{ echo "not a terminal"; exit 3; }}
[ -n "$ANTHROPIC_API_KEY$CLAUDE_CODE_OAUTH_TOKEN" ] && {{ echo "inherited a login"; exit 4; }}
auto="https://claude.com/cai/oauth/authorize?code=true&redirect_uri=http%3A%2F%2Flocalhost%3A59092%2Fcallback&scope=user%3Ainference&state=STATE1"
manual="https://claude.com/cai/oauth/authorize?code=true&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback&scope=user%3Ainference&state=STATE1"
echo "Opening browser to sign in…"
[ -n "$BROWSER" ] && "$BROWSER" "$auto"
printf 'Browser did not open? Use the url below to sign in\r\n'
printf '\033]8;id=1;%s\033\\%s\033]8;;\033\\\r\n' "$manual" "$manual"
printf 'Paste code here if prompted > '
{ending}
"#
        );
        let path = root.join("fake-claude");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    type Saved = Arc<Mutex<Vec<(String, Option<String>)>>>;

    fn saving(saved: &Saved, result: Result<(), String>) -> PlanTokenSave {
        let saved = saved.clone();
        Box::new(move |token, plan| {
            Box::pin(async move {
                lock(&saved).push((token, plan));
                result
            })
        })
    }

    async fn settle(accounts: &AgentAccounts, login_id: &str) -> AgentLoginPoll {
        for _ in 0..200 {
            let poll = accounts.poll_login(login_id).await.unwrap();
            if poll.status != AgentLoginStatus::Pending {
                return poll;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the plan token sign-in never settled");
    }

    fn accounts(root: &Path, mode: Mode) -> AgentAccounts {
        let accounts = AgentAccounts::new(config(root));
        accounts.override_cli(HarnessId::ClaudeCode, fake_claude(root, mode));
        accounts
    }

    /// Whether a sign-in's throwaway home (`.login-<id>`) is still anywhere
    /// under `dir`.
    fn login_home_left(dir: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let path = entry.path();
            path.is_dir()
                && (entry.file_name().to_string_lossy().starts_with(".login-")
                    || login_home_left(&path))
        })
    }

    #[tokio::test]
    async fn the_clis_token_and_this_devices_plan_go_to_save_and_nowhere_else() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = accounts(dir.path(), Mode::Auto);
        let saved = Saved::default();

        let start = accounts
            .start_claude_plan_token(saving(&saved, Ok(())))
            .await
            .unwrap();
        // The app opens the CLI's own page; the printed one takes a code.
        assert!(start.url.contains("localhost%3A59092"), "{}", start.url);
        assert!(
            start
                .paste_url
                .as_deref()
                .is_some_and(|url| url.contains("platform.claude.com")),
            "{:?}",
            start.paste_url
        );
        assert_eq!(start.mode, AgentLoginMode::Browser);

        let poll = settle(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Done, "{:?}", poll.message);
        assert_eq!(*lock(&saved), vec![(TOKEN.to_string(), Some("max".into()))]);

        // Nothing of it stays on this device: no file holds the token, and
        // the throwaway home is gone.
        for _ in 0..100 {
            if !login_home_left(dir.path()) {
                assert!(!on_disk(dir.path(), TOKEN), "the token was written to disk");
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the sign-in's throwaway home is still there");
    }

    #[tokio::test]
    async fn a_pasted_code_is_typed_at_the_clis_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = accounts(dir.path(), Mode::Paste);
        let saved = Saved::default();
        let start = accounts
            .start_claude_plan_token(saving(&saved, Ok(())))
            .await
            .unwrap();

        // A code for another sign-in never reaches the CLI.
        let error = accounts
            .complete_login(&start.login_id, "good-code#OTHER")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("different sign-in"), "{error}");
        assert!(lock(&saved).is_empty());

        accounts
            .complete_login(&start.login_id, " good-code#STATE1\n")
            .await
            .unwrap();
        assert_eq!(lock(&saved).len(), 1);
        assert_eq!(lock(&saved)[0].0, TOKEN);
    }

    #[tokio::test]
    async fn a_refused_code_ends_the_sign_in_without_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = accounts(dir.path(), Mode::Paste);
        let saved = Saved::default();
        let start = accounts
            .start_claude_plan_token(saving(&saved, Ok(())))
            .await
            .unwrap();
        let error = accounts
            .complete_login(&start.login_id, "bad-code#STATE1")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("didn't accept"), "{error}");
        assert!(lock(&saved).is_empty());
    }

    #[tokio::test]
    async fn a_failed_cli_or_a_failed_save_reports_without_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let failing = accounts(dir.path(), Mode::Fail);
        let saved = Saved::default();
        // The CLI may give up before or after the start reply.
        match failing
            .start_claude_plan_token(saving(&saved, Ok(())))
            .await
        {
            Ok(start) => {
                let poll = settle(&failing, &start.login_id).await;
                assert_eq!(poll.status, AgentLoginStatus::Error);
            }
            Err(error) => assert!(error.to_string().contains("try again"), "{error}"),
        }
        assert!(lock(&saved).is_empty());

        let dir = tempfile::tempdir().unwrap();
        let accounts = accounts(dir.path(), Mode::Auto);
        let start = accounts
            .start_claude_plan_token(saving(&saved, Err("The vault said no.".into())))
            .await
            .unwrap();
        let poll = settle(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Error);
        let message = poll.message.unwrap_or_default();
        assert_eq!(message, "The vault said no.");
        assert!(!message.contains("sk-ant-oat"));
    }

    /// The installed CLI still shows both pages for one sign-in, in a
    /// pseudo-terminal, and refuses a wrong code the way the watcher expects.
    /// Run it after a Claude Code update. It opens no browser and makes no
    /// token.
    #[tokio::test]
    #[ignore = "runs the installed claude CLI"]
    async fn live_the_installed_cli_shows_both_pages_and_refuses_a_wrong_code() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(dir.path()));
        let saved = Saved::default();
        let start = accounts
            .start_claude_plan_token(saving(&saved, Ok(())))
            .await
            .unwrap();
        assert!(
            start.url.contains("redirect_uri=http%3A%2F%2Flocalhost"),
            "{}",
            start.url
        );
        assert!(
            start.url.contains("scope=user%3Ainference"),
            "{}",
            start.url
        );
        let paste = start.paste_url.clone().unwrap();
        assert!(paste.contains("oauth%2Fcode%2Fcallback"), "{paste}");
        let state = claude_cli::query_param(&paste, "state").unwrap();
        assert_eq!(
            claude_cli::query_param(&start.url, "state").as_deref(),
            Some(state.as_str()),
            "one sign-in behind both pages"
        );
        let poll = accounts.poll_login(&start.login_id).await.unwrap();
        assert_eq!(poll.status, AgentLoginStatus::Pending);

        let error = accounts
            .complete_login(&start.login_id, &format!("not-a-real-code#{state}"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("didn't accept"), "{error}");
        assert!(lock(&saved).is_empty());
    }

    #[tokio::test]
    async fn cancelling_stops_the_cli() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = accounts(dir.path(), Mode::Paste);
        let saved = Saved::default();
        let start = accounts
            .start_claude_plan_token(saving(&saved, Ok(())))
            .await
            .unwrap();
        accounts.cancel_login(&start.login_id);
        assert!(
            accounts
                .complete_login(&start.login_id, "good-code#STATE1")
                .await
                .is_err()
        );
        assert!(lock(&saved).is_empty());
    }
}
