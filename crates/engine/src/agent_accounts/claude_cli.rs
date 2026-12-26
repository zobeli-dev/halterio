//! Claude Code signs itself in: Settings → Accounts → Sign in runs
//! `claude auth login` (docs/design/agent-sign-in.md §3.1). Halterio never
//! acts as Claude's OAuth client. It only shows the CLI's pages and hands a
//! pasted code to the CLI's own prompt.
//!
//! - **The CLI's two pages.** It opens the browser on its automatic page,
//!   whose redirect is its own `http://localhost:<port>/callback`, and prints
//!   the manual page (Anthropic shows a code there) above its
//!   `Paste code here if prompted >` prompt. A recording `$BROWSER` catches
//!   the automatic page, so the app opens the one tab, on the requesting
//!   device for a remote login, whose callback port is then tunnelled like
//!   any loopback sign-in. The printed page is the start's `paste_url`.
//! - **A pasted code** goes to the CLI's stdin ([`AgentAccounts::complete_login`]).
//! - **Where it lands.** In the account's own config home
//!   ([`super::claude_homes`]): a new home for Add account, the row's home
//!   for Sign in again (the device's own login included). The CLI keeps the
//!   login there; Halterio only reads which account it is. A new home is
//!   removed, Keychain item and all, when the sign-in doesn't finish.

use tokio::io::AsyncWriteExt as _;

use super::*;

/// The hosts Claude Code's sign-in pages are on.
pub(super) const CLAUDE_LOGIN_HOSTS: &[&str] = &["claude.com", "claude.ai", "anthropic.com"];
/// How long the start waits for the CLI to print its page. A first run
/// after an update can be slow.
const START_WAIT: Duration = Duration::from_secs(20);
/// How long the recording browser may lag the printed page.
const BROWSER_GRACE: Duration = Duration::from_millis(1500);
/// How long a pasted code may take to be redeemed by the CLI.
const PASTE_WAIT: Duration = Duration::from_secs(60);
/// The CLI's prompt for a pasted code (2.1.x).
const PASTE_PROMPT: &str = "Paste code here if prompted >";

/// The paste half of a running CLI sign-in that takes a pasted code at its
/// prompt: `claude auth login`, Pi's ChatGPT login.
pub(super) struct CliPaste {
    /// The `state` of the sign-in's page. A pasted `code#state`, or a pasted
    /// redirect address, must carry it.
    pub(super) state: Option<String>,
    /// Lines for the CLI's stdin.
    pub(super) stdin: tokio::sync::mpsc::UnboundedSender<String>,
    /// The CLI, named when it is slow to finish.
    pub(super) cli: &'static str,
}

/// The CLI's pages, as far as the start saw them.
#[derive(Default)]
struct CliPages {
    /// The automatic page the CLI asked the browser to open.
    browser: Option<String>,
    /// The manual page it printed.
    paste: Option<String>,
}

impl AgentAccounts {
    /// Start `claude auth login` into an account's config home: a new one
    /// (`account_id` `None`), or the home of the row `account_id` names.
    pub(super) async fn start_claude_cli_login(
        &self,
        account_id: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        let login_id = new_id();
        let target = match account_id {
            None => self.extra_claude_home(&slot_id_for(HarnessId::ClaudeCode, &login_id))?,
            Some(claude_homes::DEFAULT_HOME_ID) => self.default_claude_home(),
            Some(id) => {
                if !self
                    .read_homes()
                    .accounts
                    .iter()
                    .any(|record| record.id == id)
                {
                    return Err(EngineError::Other(
                        "That account no longer exists — refresh and try again.".into(),
                    ));
                }
                self.extra_claude_home(id)?
            }
        };
        // A home this sign-in creates goes again unless it finishes.
        let new_home = !target.is_default() && !target.config_dir.exists();
        let mut guard = claude_homes::NewHomeGuard::new(new_home.then(|| target.clone()));
        if !target.is_default() {
            private_dir(&target.config_dir)?;
            self.link_shared_entries(&target);
        }
        // The recording browser's file lives apart from the account, and
        // goes on every exit path.
        let home = self.login_home(&login_id)?;
        let shred = ShredOnDrop(home.clone());
        let url_file = home.join("browser-url");
        create_private_file(&url_file)?;

        let cli = lock(&self.inner.cli_overrides)
            .get(&HarnessId::ClaudeCode)
            .cloned();
        let mut command = match cli {
            Some(cli) => {
                let mut command = halterio_harness::process::Command::new(cli);
                halterio_harness::claude::apply_login_args(&mut command, target.env_dir.as_deref());
                command
            }
            None => halterio_harness::claude::login_command(target.env_dir.as_deref()).map_err(
                |err| {
                    EngineError::Other(match err {
                        halterio_harness::HarnessError::NotInstalled(hint) => format!(
                            "The `claude` CLI was not found on this device — install Claude Code \
                         first. ({hint})"
                        ),
                        other => format!("Could not resolve the claude CLI for sign-in: {other}"),
                    })
                },
            )?,
        };
        command
            .stdin(halterio_harness::process::Stdio::piped())
            .stdout(halterio_harness::process::Stdio::piped())
            .stderr(halterio_harness::process::Stdio::piped());
        #[cfg(unix)]
        if let Some(browser) = ensure_recording_browser(&self.inner.config.root_dir()) {
            command
                .env("BROWSER", browser)
                .env("HALTERIO_LOGIN_URL_FILE", &url_file);
        }
        let mut child = command.spawn().map_err(|err| {
            EngineError::Other(if err.kind() == std::io::ErrorKind::NotFound {
                "The `claude` CLI was not found on this device — install Claude Code first.".into()
            } else {
                format!("Could not start the Claude Code sign-in: {err}")
            })
        })?;
        let stdin = child.stdin.take();
        let (child, output, exit) = wire_login_child(child);
        let kill = KillOnDrop(child);
        let (paste_tx, mut paste_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        if let Some(mut stdin) = stdin {
            tokio::spawn(async move {
                while let Some(line) = paste_rx.recv().await {
                    if stdin.write_all(line.as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = stdin.flush().await;
                }
            });
        }

        let pages = await_cli_pages(&output, &exit, &url_file).await;
        if pages.browser.is_none() && pages.paste.is_none() {
            return Err(EngineError::Other(match *lock(&exit) {
                Some(code) => cli_failure(code, &output),
                None => "Claude Code didn't show a sign-in page — try again.".into(),
            }));
        }
        let state = Arc::new(Mutex::new(TaskLoginState {
            url: pages.browser.clone(),
            paste: Some(CliPaste {
                state: pages
                    .paste
                    .as_deref()
                    .and_then(|url| query_param(url, "state")),
                stdin: paste_tx,
                cli: "Claude Code",
            }),
            ..Default::default()
        }));
        let task_state = state.clone();
        let this = self.clone();
        let handle = tokio::spawn(async move {
            let outcome = match wait_for_exit(&exit, FLOW_TTL).await {
                None => Err("The sign-in timed out — start again.".to_string()),
                Some(Some(0)) => {
                    let _ops = this.inner.ops.lock().await;
                    this.record_claude_sign_in(&target, &mut guard)
                        .map_err(|e| e.to_string())
                }
                Some(code) => Err(cli_failure(code, &output)),
            };
            drop(kill);
            drop(guard);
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
                // The task's guards clean up; a plain remove here could beat
                // them to the files.
                home: None,
                port: None,
            },
        );
        Ok(AgentLoginStart {
            login_id,
            // Empty when the CLI opened the browser itself (no recording
            // browser on Windows): the tab is already open.
            url: pages.browser.unwrap_or_default(),
            mode: AgentLoginMode::Browser,
            callback_port: None,
            paste_url: pages.paste,
            user_code: None,
        })
    }

    /// Hand a pasted code to a running CLI sign-in ([`CliPaste`]), then wait
    /// for it to finish. `None`: `login_id` isn't such a sign-in.
    pub(super) async fn paste_cli_code(
        &self,
        login_id: &str,
        code: &str,
    ) -> Option<Result<(), EngineError>> {
        let state = match lock(&self.inner.flows).get(login_id) {
            Some(LoginFlow::Task { state, .. }) => state.clone(),
            _ => return None,
        };
        let (expected, stdin, cli) = {
            let state = lock(&state);
            let paste = state.paste.as_ref()?;
            (paste.state.clone(), paste.stdin.clone(), paste.cli)
        };
        // A code has no whitespace; a paste often brings a newline along.
        let code: String = code.split_whitespace().collect();
        let fail = |message: &str| Some(Err(EngineError::Other(message.into())));
        let auth_code = code.split_once('#').map_or(code.as_str(), |(c, _)| c);
        if auth_code.is_empty() {
            return fail("That code looks empty — paste the whole code.");
        }
        // The browser's address after the redirect carries `state` as a
        // query parameter; a code shown on a page carries it after `#`.
        let pasted_state = match reqwest::Url::parse(&code) {
            Ok(url) => url
                .query_pairs()
                .find(|(key, _)| key == "state")
                .map(|(_, value)| value.into_owned()),
            Err(_) => code.split_once('#').map(|(_, state)| state.to_string()),
        };
        if let (Some(pasted), Some(expected)) = (pasted_state, expected)
            && pasted != expected
        {
            return fail("That code belongs to a different sign-in — start again.");
        }
        if stdin.send(format!("{code}\n")).is_err() {
            return fail("This sign-in already ended — start again.");
        }
        let deadline = Instant::now() + PASTE_WAIT;
        loop {
            if let Some(outcome) = lock(&state).outcome.clone() {
                self.remove_flow(login_id);
                return Some(outcome.map_err(|message| {
                    EngineError::Other(halterio_harness::redact::redact_output(&message))
                }));
            }
            if Instant::now() > deadline {
                return Some(Err(EngineError::Other(format!(
                    "{cli} is still finishing the sign-in — try again in a moment."
                ))));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// The account a Claude Code `oauthAccount` names: its key (the account
/// uuid, else the email) and profile.
pub(super) fn claude_identity(oauth_account: &serde_json::Value) -> Option<(String, SlotProfile)> {
    let email = str_field(oauth_account, "emailAddress")?;
    let account_key = str_field(oauth_account, "accountUuid").unwrap_or_else(|| email.clone());
    let profile = SlotProfile {
        email,
        display_name: str_field(oauth_account, "displayName"),
        organization: str_field(oauth_account, "organizationName"),
        plan: claude_plan(
            str_field(oauth_account, "organizationType").as_deref(),
            str_field(oauth_account, "organizationRateLimitTier").as_deref(),
        ),
        auth_kind: AgentAuthKind::Oauth,
    };
    Some((account_key, profile))
}

/// Wait for the CLI's printed page, and for the page it asked the browser to
/// open (recorded in `url_file`), which comes just before it.
async fn await_cli_pages(
    output: &Mutex<String>,
    exit: &Mutex<Option<Option<i32>>>,
    url_file: &Path,
) -> CliPages {
    let browser = || {
        std::fs::read_to_string(url_file)
            .ok()
            .and_then(|text| scan_https_url(&text, CLAUDE_LOGIN_HOSTS))
    };
    let deadline = Instant::now() + START_WAIT;
    let mut pages = CliPages::default();
    let mut printed_at = None;
    loop {
        // Read before checking exit: the CLI may print and exit in one tick.
        let exited = lock(exit).is_some();
        if pages.paste.is_none() {
            pages.paste = scan_https_url(&lock(output), CLAUDE_LOGIN_HOSTS);
            if pages.paste.is_some() {
                printed_at = Some(Instant::now());
            }
        }
        if pages.browser.is_none() {
            pages.browser = browser();
        }
        let grace_over = printed_at.is_some_and(|at| at.elapsed() > BROWSER_GRACE);
        if (pages.paste.is_some() && (pages.browser.is_some() || grace_over))
            || exited
            || Instant::now() > deadline
        {
            return pages;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The child's exit code once it exits (`Some(None)`: killed by a signal),
/// or `None` after `limit`.
async fn wait_for_exit(exit: &Mutex<Option<Option<i32>>>, limit: Duration) -> Option<Option<i32>> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(code) = *lock(exit) {
            return Some(code);
        }
        if Instant::now() > deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Why the CLI exited without a login: its last line, without the paste
/// prompt it shares a line with.
fn cli_failure(code: Option<i32>, output: &Mutex<String>) -> String {
    let message = login_child_failure(code, output);
    let message = message
        .trim_start()
        .strip_prefix(PASTE_PROMPT)
        .unwrap_or(&message)
        .trim();
    if message.is_empty() {
        "The Claude Code sign-in ended without signing in — try again.".into()
    } else {
        message.to_string()
    }
}

pub(super) fn query_param(url: &str, name: &str) -> Option<String> {
    reqwest::Url::parse(url)
        .ok()?
        .query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

/// An empty owner-only file, for the recording browser to write into.
pub(super) fn create_private_file(path: &Path) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map(drop)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const AUTO_PORT: u16 = 54545;

    fn config(root: &Path) -> AgentAccountsConfig {
        AgentAccountsConfig::isolated(root)
    }

    /// How the stand-in CLI ends: the browser lands (`auto`), it fails
    /// (`fail`), or it waits for a pasted code (`paste`).
    #[derive(Clone, Copy)]
    enum Mode {
        Auto,
        Fail,
        Paste,
    }

    /// A stand-in `claude auth login` with the real CLI's shape: it hands
    /// `$BROWSER` its loopback page, prints the manual page and the paste
    /// prompt, then signs `uuid`/`email` in with access token `token`.
    fn fake_claude(root: &Path, mode: Mode, uuid: &str, email: &str, token: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let claude_json = serde_json::json!({
            "oauthAccount": {
                "accountUuid": uuid,
                "emailAddress": email,
                "organizationName": "Acme",
                "organizationType": "claude_max",
            }
        });
        let credentials = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": token,
                "refreshToken": "fresh-refresh",
                "expiresAt": now_ms() + 3_600_000,
                "scopes": ["user:inference"],
            }
        });
        let ending = match mode {
            Mode::Auto => "sleep 0.3; signin",
            Mode::Fail => "sleep 0.3; echo 'Login failed: Anthropic said no.'; exit 1",
            Mode::Paste => {
                "read code; [ \"$code\" = \"good-code#STATE1\" ] && signin; \
                 echo \"Login failed: That code wasn't accepted.\"; exit 1"
            }
        };
        let script = format!(
            r#"#!/bin/sh
[ "$1 $2" = "auth login" ] || {{ echo "unexpected args: $*"; exit 2; }}
auto="https://claude.com/cai/oauth/authorize?code=true&redirect_uri=http%3A%2F%2Flocalhost%3A{AUTO_PORT}%2Fcallback&state=STATE1"
manual="https://claude.com/cai/oauth/authorize?code=true&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback&state=STATE1"
echo "Opening browser to sign in…"
[ -n "$BROWSER" ] && "$BROWSER" "$auto"
echo "If the browser didn't open, visit: $manual"
printf 'Paste code here if prompted > '
signin() {{
  printf '%s' '{claude_json}' > "$CLAUDE_CONFIG_DIR/.claude.json"
  printf '%s' '{credentials}' > "$CLAUDE_CONFIG_DIR/.credentials.json"
  echo "Login successful."
  exit 0
}}
{ending}
"#
        );
        let path = root.join(format!("fake-claude-{uuid}"));
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn accounts(root: &Path, mode: Mode, uuid: &str, email: &str) -> AgentAccounts {
        let accounts = AgentAccounts::new(config(root));
        accounts.override_cli(
            HarnessId::ClaudeCode,
            fake_claude(root, mode, uuid, email, "fresh"),
        );
        accounts
    }

    /// The device's own login (the default config home), as the CLI left it.
    fn write_live_claude(root: &Path, uuid: &str, email: &str, token: &str) {
        let config = config(root);
        std::fs::create_dir_all(&config.claude_config_dir).unwrap();
        std::fs::write(
            &config.claude_config_file,
            serde_json::json!({
                "oauthAccount": { "accountUuid": uuid, "emailAddress": email },
                "projects": { "/keep/me": {} },
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            config.claude_creds_file(),
            serde_json::json!({
                "claudeAiOauth": { "accessToken": token, "refreshToken": "rt", "expiresAt": 1 },
                "mcpOAuth": { "server": "keep" },
            })
            .to_string(),
        )
        .unwrap();
    }

    /// A pre-SI2 saved login: a slot file holding a token copy.
    fn write_old_slot(root: &Path, uuid: &str, email: &str, created_at: i64) -> String {
        let id = slot_id_for(HarnessId::ClaudeCode, uuid);
        let dir = config(root)
            .root_dir()
            .join(harness_slug(HarnessId::ClaudeCode));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{id}.json")),
            serde_json::json!({
                "id": id,
                "harness": "claude-code",
                "accountKey": uuid,
                "profile": { "email": email, "plan": "Max 5×", "authKind": "oauth" },
                "credentials": { "claudeAiOauth": {
                    "accessToken": format!("copy-{uuid}"),
                    "refreshToken": format!("refresh-{uuid}"),
                    "expiresAt": now_ms() + 3_600_000,
                }},
                "savedAt": created_at,
                "createdAt": created_at,
            })
            .to_string(),
        )
        .unwrap();
        id
    }

    fn claude_rows(snapshot: &AgentAccountsSnapshot) -> Vec<&AgentAccount> {
        snapshot
            .accounts
            .iter()
            .filter(|a| a.harness == HarnessId::ClaudeCode)
            .collect()
    }

    fn row<'a>(snapshot: &'a AgentAccountsSnapshot, email: &str) -> &'a AgentAccount {
        snapshot
            .accounts
            .iter()
            .find(|a| a.email.as_deref() == Some(email))
            .unwrap_or_else(|| panic!("{email} listed"))
    }

    fn homes_dir(root: &Path) -> PathBuf {
        config(root)
            .root_dir()
            .join(harness_slug(HarnessId::ClaudeCode))
            .join("homes")
    }

    fn homes(root: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(homes_dir(root))
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    async fn settle(accounts: &AgentAccounts, login_id: &str) -> AgentLoginPoll {
        for _ in 0..200 {
            let poll = accounts.poll_login(login_id).await.unwrap();
            if poll.status != AgentLoginStatus::Pending {
                return poll;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the sign-in never settled");
    }

    async fn sign_in(accounts: &AgentAccounts, account_id: Option<&str>) -> AgentLoginPoll {
        let start = accounts
            .start_account_login(HarnessId::ClaudeCode, None, account_id, None)
            .await
            .unwrap();
        settle(accounts, &start.login_id).await
    }

    /// No sign-in home is left, waiting a moment for an aborted task.
    async fn no_sign_in_homes_left(root: &Path) -> bool {
        let left = || {
            std::fs::read_dir(config(root).root_dir())
                .map(|entries| {
                    entries
                        .flatten()
                        .any(|e| e.file_name().to_string_lossy().starts_with(".login-"))
                })
                .unwrap_or(false)
        };
        for _ in 0..40 {
            if !left() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    #[tokio::test]
    async fn the_cli_signs_a_first_account_into_its_own_home_which_goes_into_use() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = accounts(tmp.path(), Mode::Auto, "acct-new", "new@example.com");
        // The user's own settings and transcripts, in the default home.
        let default = config(tmp.path()).claude_config_dir;
        std::fs::create_dir_all(&default).unwrap();
        std::fs::write(default.join("settings.json"), "{\"theme\":\"dark\"}").unwrap();
        let start = accounts.start_login(HarnessId::ClaudeCode).await.unwrap();
        // The CLI's own pages: its loopback one opens (and would tunnel),
        // its manual one is the way to paste a code.
        assert_eq!(start.mode, AgentLoginMode::Browser);
        assert!(start.url.contains("localhost%3A54545"), "{}", start.url);
        assert_eq!(start.callback_port, Some(AUTO_PORT));
        let paste = start.paste_url.as_deref().unwrap();
        assert!(paste.contains("platform.claude.com"), "{paste}");

        let poll = settle(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Done, "{:?}", poll.message);
        let snapshot = accounts.list(false).await.unwrap();
        let rows = claude_rows(&snapshot);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].email.as_deref(), Some("new@example.com"));
        assert!(rows[0].active && rows[0].switchable && !rows[0].sign_in_needed);
        assert!(!rows[0].device_login);

        // The login stays where the CLI put it: that account's home, which
        // Claude runs now use. Nothing was copied into the default home.
        let home = homes_dir(tmp.path()).join(&rows[0].id);
        assert_eq!(homes(tmp.path()), vec![rows[0].id.clone()]);
        let creds = read_json(&home.join(".credentials.json")).unwrap();
        assert_eq!(creds["claudeAiOauth"]["accessToken"], "fresh");
        assert!(!config(tmp.path()).claude_creds_file().exists());
        assert_eq!(
            accounts.run_config_dir(HarnessId::ClaudeCode),
            Some(home.clone())
        );
        assert_eq!(accounts.run_config_dir(HarnessId::Codex), None);
        // Shared configuration is linked in; transcripts go to one place.
        assert_eq!(
            std::fs::read_link(home.join("settings.json")).unwrap(),
            default.join("settings.json")
        );
        assert_eq!(
            std::fs::read_link(home.join("projects")).unwrap(),
            default.join("projects")
        );
        assert!(default.join("projects").is_dir());
        assert!(no_sign_in_homes_left(tmp.path()).await);

        // A restarted engine still runs Claude in that home.
        let again = AgentAccounts::new(config(tmp.path()));
        assert_eq!(again.run_config_dir(HarnessId::ClaudeCode), Some(home));
    }

    #[tokio::test]
    async fn renewing_the_devices_own_login_runs_the_cli_in_its_home() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = accounts(tmp.path(), Mode::Auto, "acct-new", "new@example.com");
        write_live_claude(tmp.path(), "acct-new", "new@example.com", "dead");
        let snapshot = accounts.list(false).await.unwrap();
        let own = claude_rows(&snapshot)[0].clone();
        assert!(own.device_login && own.active);
        assert_eq!(own.id, claude_homes::DEFAULT_HOME_ID);

        let poll = sign_in(&accounts, Some(&own.id)).await;
        assert_eq!(poll.status, AgentLoginStatus::Done, "{:?}", poll.message);
        // The CLI renewed its own login in place; no other home appeared.
        let creds = read_json(&config(tmp.path()).claude_creds_file()).unwrap();
        assert_eq!(creds["claudeAiOauth"]["accessToken"], "fresh");
        assert!(homes(tmp.path()).is_empty());
        let snapshot = accounts.list(false).await.unwrap();
        let rows = claude_rows(&snapshot);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].active && rows[0].device_login);
        assert_eq!(accounts.run_config_dir(HarnessId::ClaudeCode), None);
    }

    #[tokio::test]
    async fn switching_accounts_changes_the_home_runs_use_and_writes_no_login() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = accounts(tmp.path(), Mode::Auto, "acct-new", "new@example.com");
        write_live_claude(tmp.path(), "acct-bob", "bob@example.com", "bob-token");
        let bob_files = || {
            let config = config(tmp.path());
            (
                std::fs::read(&config.claude_config_file).unwrap(),
                std::fs::read(config.claude_creds_file()).unwrap(),
            )
        };
        let before = bob_files();
        accounts.list(false).await.unwrap();

        // Adding an account leaves the one in use alone.
        let poll = sign_in(&accounts, None).await;
        assert_eq!(poll.status, AgentLoginStatus::Done, "{:?}", poll.message);
        let snapshot = accounts.list(false).await.unwrap();
        assert!(!row(&snapshot, "new@example.com").active);
        assert!(row(&snapshot, "bob@example.com").active);
        assert_eq!(accounts.run_config_dir(HarnessId::ClaudeCode), None);
        let new_id = row(&snapshot, "new@example.com").id.clone();
        let home = homes_dir(tmp.path()).join(&new_id);
        let new_creds = std::fs::read(home.join(".credentials.json")).unwrap();

        // Switching only picks the home; no login moves.
        let snapshot = accounts
            .activate(HarnessId::ClaudeCode, &new_id)
            .await
            .unwrap();
        assert!(row(&snapshot, "new@example.com").active);
        assert!(!row(&snapshot, "bob@example.com").active);
        assert_eq!(
            accounts.run_config_dir(HarnessId::ClaudeCode),
            Some(home.clone())
        );
        assert_eq!(bob_files(), before);
        assert_eq!(
            std::fs::read(home.join(".credentials.json")).unwrap(),
            new_creds
        );
        let snapshot = accounts
            .activate(HarnessId::ClaudeCode, claude_homes::DEFAULT_HOME_ID)
            .await
            .unwrap();
        assert!(row(&snapshot, "bob@example.com").active);
        assert_eq!(accounts.run_config_dir(HarnessId::ClaudeCode), None);

        // Removing the other account takes its home along, never the
        // device's own login or the files the homes share.
        accounts
            .activate(HarnessId::ClaudeCode, &new_id)
            .await
            .unwrap();
        let snapshot = accounts
            .forget(HarnessId::ClaudeCode, &new_id)
            .await
            .unwrap();
        assert_eq!(claude_rows(&snapshot).len(), 1);
        assert!(row(&snapshot, "bob@example.com").active);
        assert!(homes(tmp.path()).is_empty());
        assert_eq!(accounts.run_config_dir(HarnessId::ClaudeCode), None);
        assert_eq!(bob_files(), before);
        assert!(
            config(tmp.path())
                .claude_config_dir
                .join("projects")
                .is_dir()
        );
        let refused = accounts
            .forget(HarnessId::ClaudeCode, claude_homes::DEFAULT_HOME_ID)
            .await
            .unwrap_err();
        assert!(
            refused.to_string().contains("claude auth logout"),
            "{refused}"
        );
        assert_eq!(bob_files(), before);
    }

    #[tokio::test]
    async fn adding_an_account_that_is_already_here_keeps_one_row() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = accounts(tmp.path(), Mode::Auto, "acct-new", "new@example.com");
        // Twice into new homes: the newer home replaces the older one.
        assert_eq!(
            sign_in(&accounts, None).await.status,
            AgentLoginStatus::Done
        );
        let first = accounts.run_config_dir(HarnessId::ClaudeCode).unwrap();
        assert_eq!(
            sign_in(&accounts, None).await.status,
            AgentLoginStatus::Done
        );
        let snapshot = accounts.list(false).await.unwrap();
        let rows = claude_rows(&snapshot);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].active);
        assert_eq!(homes(tmp.path()), vec![rows[0].id.clone()]);
        let second = accounts.run_config_dir(HarnessId::ClaudeCode).unwrap();
        assert_ne!(first, second);
        assert!(!first.exists());

        // The device's own account: no second home for it.
        write_live_claude(tmp.path(), "acct-new", "new@example.com", "own");
        accounts
            .forget(HarnessId::ClaudeCode, &rows[0].id)
            .await
            .unwrap();
        assert_eq!(
            sign_in(&accounts, None).await.status,
            AgentLoginStatus::Done
        );
        let snapshot = accounts.list(false).await.unwrap();
        let rows = claude_rows(&snapshot);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].device_login && rows[0].active);
        assert!(homes(tmp.path()).is_empty());
    }

    #[tokio::test]
    async fn an_upgrade_keeps_the_live_login_and_asks_to_sign_the_others_in_again() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = accounts(tmp.path(), Mode::Auto, "acct-bob", "bob@example.com");
        write_live_claude(tmp.path(), "acct-alice", "alice@example.com", "alice-token");
        let live_creds = std::fs::read(config(tmp.path()).claude_creds_file()).unwrap();
        write_old_slot(tmp.path(), "acct-alice", "alice@example.com", 10);
        let bob_id = write_old_slot(tmp.path(), "acct-bob", "bob@example.com", 20);

        let snapshot = accounts.list(false).await.unwrap();
        let rows = claude_rows(&snapshot);
        assert_eq!(rows.len(), 2);
        let alice = row(&snapshot, "alice@example.com");
        assert!(alice.active && alice.switchable && alice.device_login && !alice.sign_in_needed);
        let bob = row(&snapshot, "bob@example.com");
        assert_eq!(bob.id, bob_id);
        assert!(!bob.active && !bob.switchable && bob.sign_in_needed && !bob.device_login);
        assert_eq!(bob.plan_label.as_deref(), Some("Max 5×"));
        // Every token copy is gone; the live login wasn't touched.
        assert!(accounts.read_slots(HarnessId::ClaudeCode).is_empty());
        let slot_files = std::fs::read_dir(
            config(tmp.path())
                .root_dir()
                .join(harness_slug(HarnessId::ClaudeCode)),
        )
        .unwrap()
        .flatten()
        .filter(|e| e.file_name() != "accounts.json" && e.file_name() != "homes")
        .count();
        assert_eq!(slot_files, 0);
        assert_eq!(
            std::fs::read(config(tmp.path()).claude_creds_file()).unwrap(),
            live_creds
        );
        let refused = accounts
            .activate(HarnessId::ClaudeCode, &bob_id)
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("sign in"), "{refused}");

        // A sign-in that fails leaves the row asking, and no home behind.
        let failing = AgentAccounts::new(config(tmp.path()));
        failing.override_cli(
            HarnessId::ClaudeCode,
            fake_claude(tmp.path(), Mode::Fail, "acct-x", "x@example.com", "x"),
        );
        assert_eq!(
            sign_in(&failing, Some(&bob_id)).await.status,
            AgentLoginStatus::Error
        );
        assert!(homes(tmp.path()).is_empty());
        let snapshot = accounts.list(false).await.unwrap();
        assert!(row(&snapshot, "bob@example.com").sign_in_needed);

        // Sign in again: the CLI signs bob into the row's own home.
        let poll = sign_in(&accounts, Some(&bob_id)).await;
        assert_eq!(poll.status, AgentLoginStatus::Done, "{:?}", poll.message);
        let snapshot = accounts.list(false).await.unwrap();
        let bob = row(&snapshot, "bob@example.com");
        assert_eq!(bob.id, bob_id);
        assert!(bob.switchable && !bob.sign_in_needed && !bob.active);
        assert_eq!(homes(tmp.path()), vec![bob_id.clone()]);
        // A second list doesn't migrate again.
        let snapshot = accounts.list(false).await.unwrap();
        assert_eq!(claude_rows(&snapshot).len(), 2);
    }

    #[tokio::test]
    async fn a_pasted_code_reaches_the_clis_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = accounts(tmp.path(), Mode::Paste, "acct-new", "new@example.com");
        let start = accounts.start_login(HarnessId::ClaudeCode).await.unwrap();
        // A pasted code often brings whitespace along.
        let snapshot = accounts
            .complete_login(&start.login_id, " good-code#STATE1\n")
            .await
            .unwrap();
        assert!(
            snapshot
                .accounts
                .iter()
                .any(|a| a.email.as_deref() == Some("new@example.com") && a.active)
        );
        assert!(
            accounts.poll_login(&start.login_id).await.is_err(),
            "the flow is over"
        );
        assert!(no_sign_in_homes_left(tmp.path()).await);
    }

    #[tokio::test]
    async fn a_code_for_another_sign_in_never_reaches_the_cli() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = accounts(tmp.path(), Mode::Paste, "acct-new", "new@example.com");
        let start = accounts.start_login(HarnessId::ClaudeCode).await.unwrap();
        for (code, says) in [("abc#ANOTHER", "different sign-in"), ("#STATE1", "empty")] {
            let error = accounts
                .complete_login(&start.login_id, code)
                .await
                .unwrap_err();
            assert!(error.to_string().contains(says), "{error}");
        }
        let poll = accounts.poll_login(&start.login_id).await.unwrap();
        assert_eq!(
            poll.status,
            AgentLoginStatus::Pending,
            "the CLI still waits"
        );

        // A code the CLI refuses ends the sign-in with the CLI's reason.
        let error = accounts
            .complete_login(&start.login_id, "bad-code#STATE1")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("wasn't accepted"), "{error}");
        assert!(no_sign_in_homes_left(tmp.path()).await);
        assert!(homes(tmp.path()).is_empty());
        assert!(claude_rows(&accounts.list(false).await.unwrap()).is_empty());
    }

    #[tokio::test]
    async fn a_failed_cli_sign_in_reports_its_last_line() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = accounts(tmp.path(), Mode::Fail, "acct-new", "new@example.com");
        let start = accounts.start_login(HarnessId::ClaudeCode).await.unwrap();
        let poll = settle(&accounts, &start.login_id).await;
        assert_eq!(poll.status, AgentLoginStatus::Error);
        assert_eq!(
            poll.message.as_deref(),
            Some("Login failed: Anthropic said no.")
        );
        assert!(no_sign_in_homes_left(tmp.path()).await);
        assert!(homes(tmp.path()).is_empty());
    }

    #[tokio::test]
    async fn a_home_left_by_an_unfinished_sign_in_goes_at_startup() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = accounts(tmp.path(), Mode::Auto, "acct-new", "new@example.com");
        assert_eq!(
            sign_in(&accounts, None).await.status,
            AgentLoginStatus::Done
        );
        let kept = homes(tmp.path());
        let orphan = homes_dir(tmp.path()).join("00000000000000aa");
        std::fs::create_dir_all(&orphan).unwrap();
        std::fs::write(orphan.join(".credentials.json"), "{}").unwrap();
        AgentAccounts::new(config(tmp.path()));
        assert_eq!(homes(tmp.path()), kept);
    }

    /// Answers every request with `status`/`body`, counting them.
    async fn usage_server(
        status: &'static str,
        body: &'static str,
    ) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::AsyncReadExt as _;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = vec![0u8; 16 * 1024];
                let _ = socket.read(&mut request).await;
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = socket
                    .write_all(
                        http_response(status, &[("Content-Type", "application/json")], body)
                            .as_bytes(),
                    )
                    .await;
            }
        });
        (url, hits)
    }

    /// A Claude account signed in at `home` with an access token expiring at
    /// `expires_at`, plus the device's own login.
    async fn two_accounts_against(
        root: &Path,
        url: String,
        expires_at: i64,
    ) -> (AgentAccounts, String) {
        let accounts = AgentAccounts::with_endpoints(
            config(root),
            ProbeEndpoints {
                claude_usage: url,
                ..Default::default()
            },
            Default::default(),
        );
        accounts.override_cli(
            HarnessId::ClaudeCode,
            fake_claude(root, Mode::Auto, "acct-new", "new@example.com", "fresh"),
        );
        write_live_claude(root, "acct-own", "own@example.com", "own-token");
        assert_eq!(
            sign_in(&accounts, None).await.status,
            AgentLoginStatus::Done
        );
        let snapshot = accounts.list(false).await.unwrap();
        let id = row(&snapshot, "new@example.com").id.clone();
        let creds = homes_dir(root).join(&id).join(".credentials.json");
        let mut doc = read_json(&creds).unwrap();
        doc["claudeAiOauth"]["expiresAt"] = serde_json::json!(expires_at);
        std::fs::write(&creds, doc.to_string()).unwrap();
        (accounts, id)
    }

    #[tokio::test]
    async fn usage_reads_each_homes_own_token_and_never_refreshes_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (url, hits) = usage_server(
            "200 OK",
            r#"{"five_hour":{"utilization":40.0,"resets_at":"2030-01-01T00:00:00Z"}}"#,
        )
        .await;
        let (accounts, id) = two_accounts_against(tmp.path(), url, now_ms() + 3_600_000).await;
        let creds = homes_dir(tmp.path()).join(&id).join(".credentials.json");
        let before = std::fs::read(&creds).unwrap();
        let snapshot = accounts.list(true).await.unwrap();
        let new = row(&snapshot, "new@example.com");
        assert_eq!(new.usage_windows.len(), 1);
        assert!((new.usage_windows[0].used_fraction - 0.4).abs() < 1e-6);
        // The device's own token expired (`expiresAt: 1`): it isn't sent.
        let own = row(&snapshot, "own@example.com");
        assert!(own.usage_windows.is_empty());
        assert_eq!(
            own.usage_error.as_deref(),
            Some("Usage updates the next time Claude Code runs")
        );
        assert!(!own.sign_in_needed);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(std::fs::read(&creds).unwrap(), before);
    }

    #[tokio::test]
    async fn an_expired_token_waits_for_the_cli_and_a_rejected_one_asks_to_sign_in() {
        let tmp = tempfile::tempdir().unwrap();
        let (url, hits) = usage_server("401 Unauthorized", r#"{"error":"nope"}"#).await;
        let (accounts, id) = two_accounts_against(tmp.path(), url.clone(), 5).await;
        let snapshot = accounts.list(true).await.unwrap();
        let new = row(&snapshot, "new@example.com");
        assert_eq!(
            new.usage_error.as_deref(),
            Some("Usage updates once you switch to it and Claude Code runs")
        );
        assert!(!new.sign_in_needed);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);

        // A token Anthropic refuses before its expiry: the login is gone.
        lock(&accounts.inner.usage).clear();
        let creds = homes_dir(tmp.path()).join(&id).join(".credentials.json");
        let mut doc = read_json(&creds).unwrap();
        doc["claudeAiOauth"]["expiresAt"] = serde_json::json!(now_ms() + 3_600_000);
        doc["claudeAiOauth"]["accessToken"] = serde_json::json!("revoked");
        std::fs::write(&creds, doc.to_string()).unwrap();
        let snapshot = accounts.list(true).await.unwrap();
        let new = row(&snapshot, "new@example.com");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(new.sign_in_needed, "{new:?}");
        assert_eq!(
            new.usage_error.as_deref(),
            Some("Signed out — sign in again")
        );
        // Still switchable: the CLI may know better than the usage view.
        assert!(new.switchable);
    }

    #[tokio::test]
    async fn a_login_for_another_device_publishes_its_callback_until_it_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let routes = halterio_preview::login::CallbackRoutes::default();
        let accounts = AgentAccounts::with_callback_routes(config(tmp.path()), routes.clone());
        accounts.override_cli(
            HarnessId::ClaudeCode,
            fake_claude(
                tmp.path(),
                Mode::Paste,
                "acct-new",
                "new@example.com",
                "fresh",
            ),
        );
        // A local login publishes nothing.
        let local = accounts.start_login(HarnessId::ClaudeCode).await.unwrap();
        assert!(!routes.is_registered(&local.login_id));
        accounts.cancel_login(&local.login_id);
        // A login started for device-a serves the CLI's port to device-a only.
        let remote = accounts
            .start_login_for(HarnessId::ClaudeCode, Some("device-a"))
            .await
            .unwrap();
        assert_eq!(remote.callback_port, Some(AUTO_PORT));
        assert!(routes.is_registered(&remote.login_id));
        accounts.cancel_login(&remote.login_id);
        assert!(!routes.is_registered(&remote.login_id));
        // Cancelling stops the CLI and reclaims its homes.
        assert!(no_sign_in_homes_left(tmp.path()).await);
        for _ in 0..40 {
            if homes(tmp.path()).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(homes(tmp.path()).is_empty());
    }

    #[tokio::test]
    async fn a_missing_cli_says_to_install_claude_code() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        accounts.override_cli(HarnessId::ClaudeCode, tmp.path().join("no-such-claude"));
        let error = accounts
            .start_login(HarnessId::ClaudeCode)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("install Claude Code"), "{error}");
        assert!(no_sign_in_homes_left(tmp.path()).await);
        assert!(homes(tmp.path()).is_empty());
    }

    #[tokio::test]
    async fn only_config_home_agents_sign_a_row_in_again() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        let error = accounts
            .start_account_login(HarnessId::Cursor, None, Some("0123456789abcdef"), None)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("Only Claude Code and Codex"),
            "{error}"
        );
        let error = accounts
            .start_account_login(HarnessId::ClaudeCode, None, Some("0123456789abcdef"), None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no longer exists"), "{error}");
        for bad in ["../../etc", "ABCDEF0123456789"] {
            assert!(accounts.forget(HarnessId::ClaudeCode, bad).await.is_err());
        }
    }

    /// Against the installed `claude` (run with `--ignored` after a Claude
    /// Code update): its sign-in still shows both pages and a loopback
    /// port, and a cancelled one leaves nothing behind. Opens no browser
    /// and signs nothing in.
    #[tokio::test]
    #[ignore = "runs the installed claude CLI"]
    async fn live_the_installed_cli_shows_both_pages() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(config(tmp.path()));
        let start = accounts.start_login(HarnessId::ClaudeCode).await.unwrap();
        assert!(start.url.contains("redirect_uri=http%3A%2F%2Flocalhost"), "{}", start.url);
        assert!(start.callback_port.is_some());
        let paste = start.paste_url.clone().unwrap();
        assert!(paste.contains("oauth%2Fcode%2Fcallback"), "{paste}");
        assert_eq!(
            query_param(&start.url, "state"),
            query_param(&paste, "state"),
            "one sign-in behind both pages"
        );
        let poll = accounts.poll_login(&start.login_id).await.unwrap();
        assert_eq!(poll.status, AgentLoginStatus::Pending);
        accounts.cancel_login(&start.login_id);
        assert!(no_sign_in_homes_left(tmp.path()).await);
    }

    #[test]
    fn the_devices_own_keychain_item_is_never_deleted() {
        // A no-op elsewhere; on macOS it returns before running `security`.
        claude_homes::delete_keychain_item(&claude_keychain_service(None));
        assert!(
            claude_keychain_service(Some(Path::new("/tmp/home")))
                .starts_with("Claude Code-credentials-")
        );
    }
}
