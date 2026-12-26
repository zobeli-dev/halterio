//! OpenCode and Pi sign themselves in (docs/design/agent-sign-in.md §3.3,
//! SI4). Halterio runs the agent's own login on the machine the agent runs
//! on, opens the page it prints and carries what the user types. It never
//! acts as the provider's OAuth client: no client id, no code exchange, no
//! token request of its own.
//!
//! - **OpenCode**: `opencode auth login --provider <p> [--method <m>]` with
//!   its XDG data, config and state homes in a throwaway dir.
//!   - ChatGPT on this device: the browser method. OpenCode waits on its own
//!     `localhost:1455` callback.
//!   - ChatGPT for another device: the headless method, a device code, since
//!     OpenCode takes no pasted code and so has no way back when a tunnelled
//!     callback fails.
//!   - GitHub Copilot: GitHub's device code. The CLI's deployment prompt is
//!     answered with its first option, github.com.
//! - **Pi**: Pi's own `pi-ai login <provider>` (its `/login` providers,
//!   headless, from the user's Pi install; see
//!   `halterio_harness::pi::login`), working in a throwaway agent dir.
//!   - ChatGPT: the browser method, its own `localhost:1455` callback, which
//!     a remote device tunnels like any loopback sign-in. When the browser
//!     can't reach it, the address the browser ended on (or the code) is
//!     pasted to the CLI's prompt.
//!   - GitHub Copilot: GitHub's device code (the enterprise prompt is left
//!     blank, for github.com).
//! - **Where it lands.** The entry the CLI writes into its throwaway
//!   `auth.json` is saved as the account's slot, which goes live the way
//!   every new login does ([`AgentAccounts::save_new_login`]). The throwaway
//!   home is shredded on every exit path.

use tokio::io::AsyncWriteExt as _;

use super::claude_cli::{CliPaste, query_param};
use super::stores::{Upstream, openai_detected, upstream_of};
use super::*;

/// How long the start waits for the CLI's page. OpenCode's first run in a
/// fresh home migrates its database first.
const START_WAIT: Duration = Duration::from_secs(30);
/// How long a device code may lag the page it belongs to.
const CODE_GRACE: Duration = Duration::from_millis(2000);
const OPENAI_HOSTS: &[&str] = &["auth.openai.com"];
const GITHUB_HOSTS: &[&str] = &["github.com"];
/// OpenCode's ChatGPT login methods (1.19).
const OPENCODE_CHATGPT_BROWSER: &str = "ChatGPT Pro/Plus (browser)";
const OPENCODE_CHATGPT_HEADLESS: &str = "ChatGPT Pro/Plus (headless)";

/// How one agent's login of one provider runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct KeyedLogin {
    pub(super) harness: HarnessId,
    pub(super) store_key: &'static str,
    /// OpenCode's `--method`.
    pub(super) method: Option<&'static str>,
    /// The CLI's prompts, answered in order as each appears: (text the
    /// prompt shows, what to type).
    pub(super) answers: &'static [(&'static str, &'static str)],
    /// The CLI takes a pasted redirect address or code at its prompt.
    pub(super) paste: bool,
    /// The FIXED loopback port the CLI's callback holds (ChatGPT's 1455).
    pub(super) port: Option<u16>,
    /// Where its sign-in page may be.
    pub(super) hosts: &'static [&'static str],
}

/// The login for `harness`'s `provider` (`None`: the agent's default), for
/// this device or, `remote`, another one. Pure.
pub(super) fn keyed_login(
    harness: HarnessId,
    provider: Option<&str>,
    remote: bool,
) -> Result<KeyedLogin, EngineError> {
    let login = |store_key, method, answers, paste, port, hosts| KeyedLogin {
        harness,
        store_key,
        method,
        answers,
        paste,
        port,
        hosts,
    };
    Ok(match (harness, provider) {
        (HarnessId::Opencode, None | Some("openai")) if remote => login(
            "openai",
            Some(OPENCODE_CHATGPT_HEADLESS),
            &[],
            false,
            None,
            OPENAI_HOSTS,
        ),
        (HarnessId::Opencode, None | Some("openai")) => login(
            "openai",
            Some(OPENCODE_CHATGPT_BROWSER),
            &[],
            false,
            Some(OPENAI_LOOPBACK_PORT),
            OPENAI_HOSTS,
        ),
        (HarnessId::Opencode, Some("github-copilot")) => login(
            "github-copilot",
            None,
            // A clack select: Enter takes the first option, GitHub.com.
            &[("Select GitHub deployment type", "\r")],
            false,
            None,
            GITHUB_HOSTS,
        ),
        (HarnessId::Pi, None | Some("openai-codex")) => login(
            "openai-codex",
            None,
            &[("Enter number (1-", "1\n")],
            true,
            Some(OPENAI_LOOPBACK_PORT),
            OPENAI_HOSTS,
        ),
        (HarnessId::Pi, Some("github-copilot")) => login(
            "github-copilot",
            None,
            &[("GitHub Enterprise URL/domain", "\n")],
            false,
            None,
            GITHUB_HOSTS,
        ),
        (_, provider) => {
            return Err(stores::unsupported_login(
                harness,
                provider.unwrap_or_default(),
            ));
        }
    })
}

impl AgentAccounts {
    /// Start the agent's own login of `provider` into a throwaway home.
    pub(super) async fn start_keyed_cli_login(
        &self,
        harness: HarnessId,
        provider: Option<&str>,
        requester: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        let spec = keyed_login(harness, provider, requester.is_some())?;
        debug_assert!(upstream_of(harness, spec.store_key).is_some());
        // A new start supersedes this agent's earlier sign-in, and any
        // sign-in (codex login's too) holding the same fixed port.
        self.reap_spawned_flows(harness);
        if let Some(port) = spec.port {
            self.reap_port_flows(port);
        }
        let login_id = new_id();
        let home = self.login_home(&login_id)?;
        // Every exit path from here shreds the home.
        let shred = ShredOnDrop(home.clone());
        let (mut command, auth_file) = self.keyed_login_command(&spec, &home)?;
        #[cfg(unix)]
        if let Some(noop) = ensure_noop_browser(&self.inner.config.root_dir()) {
            command.env("BROWSER", noop);
        }
        command
            .stdin(halterio_harness::process::Stdio::piped())
            .stdout(halterio_harness::process::Stdio::piped())
            .stderr(halterio_harness::process::Stdio::piped());
        let cli = stores::cli_name(harness);
        let mut child = command.spawn().map_err(|err| {
            EngineError::Other(if err.kind() == std::io::ErrorKind::NotFound {
                format!("The `{cli}` CLI was not found on this device — install it first.")
            } else {
                format!("Could not start the {cli} sign-in: {err}")
            })
        })?;
        let stdin = child.stdin.take();
        let (child, output, exit) = wire_login_child(child);
        let kill = KillOnDrop(child);
        let (stdin_tx, mut stdin_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        if let Some(mut stdin) = stdin {
            tokio::spawn(async move {
                while let Some(text) = stdin_rx.recv().await {
                    if stdin.write_all(text.as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = stdin.flush().await;
                }
            });
        }
        // Held until the sign-in ends: a closed stdin cancels the CLIs'
        // prompts (clack, readline), even ones that only wait for a paste.
        let keep_stdin_open = stdin_tx.clone();
        let answers = tokio::spawn(answer_prompts(
            spec.answers,
            output.clone(),
            exit.clone(),
            stdin_tx.clone(),
        ));

        let page = await_page(&spec, &output, &exit).await;
        let Some(url) = page.url.clone() else {
            answers.abort();
            return Err(EngineError::Other(match *lock(&exit) {
                Some(code) => cli_last_words(code, &output, cli),
                None => format!("{cli} didn't show a sign-in page — try again."),
            }));
        };
        let state = Arc::new(Mutex::new(TaskLoginState {
            url: Some(url.clone()),
            message: page.code.as_deref().map(code_message),
            user_code: page.code.clone(),
            requester: requester.map(str::to_string),
            paste: spec.paste.then(|| CliPaste {
                state: query_param(&url, "state"),
                stdin: stdin_tx,
                cli,
            }),
            ..Default::default()
        }));
        let task_state = state.clone();
        let this = self.clone();
        let task_spec = spec.clone();
        let handle = tokio::spawn(async move {
            let outcome =
                match await_entry(&task_spec, &auth_file, &output, &exit, &task_state).await {
                    Ok(entry) => this
                        .save_keyed_cli_login(&task_spec, entry)
                        .await
                        .map_err(|e| e.to_string()),
                    Err(message) => Err(message),
                };
            answers.abort();
            drop(keep_stdin_open);
            drop(kill);
            drop(shred);
            lock(&task_state).outcome = Some(outcome);
        });
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Task {
                harness,
                started_at: Instant::now(),
                state,
                handle,
                // The task's guards clean up.
                home: None,
                port: spec.port,
            },
        );
        Ok(AgentLoginStart {
            login_id,
            paste_url: spec.paste.then(|| url.clone()),
            user_code: page.code,
            url,
            mode: AgentLoginMode::Browser,
            callback_port: None,
        })
    }

    /// The agent's login command for `spec` signing into `home`, and the
    /// `auth.json` it will write there.
    fn keyed_login_command(
        &self,
        spec: &KeyedLogin,
        home: &Path,
    ) -> Result<(halterio_harness::process::Command, PathBuf), EngineError> {
        let cli = lock(&self.inner.cli_overrides).get(&spec.harness).cloned();
        let not_found = |err: halterio_harness::HarnessError| {
            EngineError::Other(match err {
                halterio_harness::HarnessError::NotInstalled(hint) => format!(
                    "The `{}` CLI was not found on this device — install it first. ({hint})",
                    stores::cli_name(spec.harness)
                ),
                other => format!(
                    "Could not resolve the {} CLI for sign-in: {other}",
                    stores::cli_name(spec.harness)
                ),
            })
        };
        match spec.harness {
            HarnessId::Opencode => {
                use halterio_harness::opencode::login;
                for dir in ["data", "config", "state"] {
                    private_dir(&home.join(dir))?;
                }
                let command = match cli {
                    Some(cli) => {
                        let mut command = halterio_harness::process::Command::new(cli);
                        login::apply_login_args(&mut command, home, spec.store_key, spec.method);
                        command
                    }
                    None => login::login_command(home, spec.store_key, spec.method)
                        .map_err(not_found)?,
                };
                Ok((command, login::login_auth_file(home)))
            }
            _ => {
                use halterio_harness::pi::login;
                let agent_dir = home.join("agent");
                private_dir(&agent_dir)?;
                let command = match cli {
                    Some(cli) => {
                        let mut command = halterio_harness::process::Command::new(cli);
                        login::apply_login_args(&mut command, &agent_dir, spec.store_key);
                        command
                    }
                    None => login::login_command(&agent_dir, spec.store_key).map_err(not_found)?,
                };
                Ok((command, agent_dir.join("auth.json")))
            }
        }
    }

    /// Save the entry the CLI wrote as the account's slot, live when it
    /// should be.
    async fn save_keyed_cli_login(
        &self,
        spec: &KeyedLogin,
        entry: serde_json::Value,
    ) -> Result<(), EngineError> {
        let detected = match upstream_of(spec.harness, spec.store_key) {
            Some(Upstream::OpenAi) => {
                openai_detected(spec.store_key, &entry, None).ok_or_else(|| {
                    EngineError::Other("Could not identify the signed-in ChatGPT account.".into())
                })?
            }
            Some(Upstream::Copilot) => {
                // Both agents keep the GitHub token in `refresh`.
                let token = str_field(&entry, "refresh").ok_or_else(|| {
                    EngineError::Other("The GitHub sign-in left no token — try again.".into())
                })?;
                let (account_key, profile) = self
                    .github_identity(spec.store_key, &token, &entry)
                    .await
                    .ok_or_else(|| {
                        EngineError::Other(
                            "Could not identify the signed-in GitHub account.".into(),
                        )
                    })?;
                Detected::known(account_key, profile, entry).keyed(spec.store_key)
            }
            _ => return Err(stores::unsupported_login(spec.harness, spec.store_key)),
        };
        self.save_new_login(spec.harness, &detected).await
    }
}

/// The page (and device code) the start saw.
#[derive(Default)]
struct Page {
    url: Option<String>,
    code: Option<String>,
}

/// Wait for the CLI's sign-in page and, for a device-code login, its code,
/// which comes just after.
async fn await_page(
    spec: &KeyedLogin,
    output: &Mutex<String>,
    exit: &Mutex<Option<Option<i32>>>,
) -> Page {
    let deadline = Instant::now() + START_WAIT;
    let mut page = Page::default();
    let mut found_at = None;
    loop {
        // Read before checking exit: the CLI may print and exit in one tick.
        let exited = lock(exit).is_some();
        {
            let output = lock(output);
            if page.url.is_none() {
                page.url = scan_https_url(&output, spec.hosts);
                if page.url.is_some() {
                    found_at = Some(Instant::now());
                }
            }
            if page.code.is_none() && spec.port.is_none() {
                page.code = scan_device_code(&output);
            }
        }
        let waiting_for_code = spec.port.is_none()
            && page.code.is_none()
            && found_at.is_some_and(|at| at.elapsed() < CODE_GRACE);
        if (page.url.is_some() && !waiting_for_code) || exited || Instant::now() > deadline {
            return page;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Type each answer once its prompt shows up, in order.
async fn answer_prompts(
    answers: &'static [(&'static str, &'static str)],
    output: Arc<Mutex<String>>,
    exit: Arc<Mutex<Option<Option<i32>>>>,
    stdin: tokio::sync::mpsc::UnboundedSender<String>,
) {
    let mut seen = 0;
    for (prompt, answer) in answers {
        loop {
            if lock(&exit).is_some() {
                return;
            }
            let text = strip_ansi(&lock(&output));
            if let Some(at) = text.get(seen..).and_then(|rest| rest.find(prompt)) {
                seen += at + prompt.len();
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if stdin.send((*answer).to_string()).is_err() {
            return;
        }
    }
}

/// Wait until the CLI has written an OAuth entry under the spec's store key
/// (or exits without one), re-reporting a page or code printed after the
/// start.
async fn await_entry(
    spec: &KeyedLogin,
    auth_file: &Path,
    output: &Mutex<String>,
    exit: &Mutex<Option<Option<i32>>>,
    state: &Mutex<TaskLoginState>,
) -> Result<serde_json::Value, String> {
    let deadline = Instant::now() + FLOW_TTL;
    loop {
        // Read before checking exit: the CLI may write and exit in one tick.
        let exited = *lock(exit);
        if let Some(entry) = read_json(auth_file)
            .and_then(|auth| auth.get(spec.store_key).cloned())
            .filter(|entry| {
                str_field(entry, "type").as_deref() == Some("oauth")
                    && str_field(entry, "access").is_some()
            })
        {
            return Ok(entry);
        }
        if let Some(code) = exited {
            return Err(cli_last_words(code, output, stores::cli_name(spec.harness)));
        }
        if Instant::now() > deadline {
            return Err("The sign-in timed out — start again.".into());
        }
        if spec.port.is_none() {
            let code = scan_device_code(&lock(output));
            let mut state = lock(state);
            if state.user_code.is_none() && code.is_some() {
                // The line older apps show; newer ones show the code itself.
                state.message = code.as_deref().map(code_message);
                state.user_code = code;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn code_message(code: &str) -> String {
    format!("Enter the code {code} when asked.")
}

/// Why the CLI ended without a login: its last line that says something,
/// without the spinner frames and box drawing of OpenCode's prompts,
/// redacted (a CLI's last words can carry a page or a code).
fn cli_last_words(code: Option<i32>, output: &Mutex<String>, cli: &str) -> String {
    if code == Some(0) {
        return format!("The {cli} sign-in finished without a login — try again.");
    }
    let text = strip_ansi(&lock(output));
    let line = text
        .lines()
        .rev()
        .map(|line| {
            line.trim_start_matches(|c: char| !c.is_alphanumeric())
                .trim()
        })
        .find(|line| !line.is_empty() && !line.starts_with("Waiting for authorization"))
        .unwrap_or_default()
        .to_string();
    if line.is_empty() {
        format!("The {cli} sign-in ended without signing in — try again.")
    } else {
        halterio_harness::redact::redact_output(&line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_agent_runs_its_own_login_method_per_device() {
        let local = keyed_login(HarnessId::Opencode, None, false).unwrap();
        assert_eq!(local.method, Some(OPENCODE_CHATGPT_BROWSER));
        assert_eq!(local.port, Some(OPENAI_LOOPBACK_PORT));
        let remote = keyed_login(HarnessId::Opencode, Some("openai"), true).unwrap();
        assert_eq!(remote.method, Some(OPENCODE_CHATGPT_HEADLESS));
        assert_eq!(remote.port, None, "a device code needs no tunnel");
        let pi = keyed_login(HarnessId::Pi, None, true).unwrap();
        assert_eq!(pi.store_key, "openai-codex");
        assert!(pi.paste && pi.port == Some(OPENAI_LOOPBACK_PORT));
        let copilot = keyed_login(HarnessId::Pi, Some("github-copilot"), false).unwrap();
        assert_eq!(copilot.port, None);
        for refused in [
            (HarnessId::Pi, Some("anthropic")),
            (HarnessId::Opencode, Some("anthropic")),
            (HarnessId::Opencode, Some("openai-codex")),
        ] {
            assert!(
                keyed_login(refused.0, refused.1, false).is_err(),
                "{refused:?}"
            );
        }
    }

    /// Each installed CLI still shows its page (and code) headless: starts
    /// the real logins, checks what Halterio would open, cancels. Signs
    /// nothing in; the device-code logins ask the provider for a code.
    #[tokio::test]
    #[ignore = "runs the installed opencode and pi CLIs"]
    async fn live_the_installed_clis_show_their_pages() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(tmp.path()));
        /// (agent, provider, requesting device, page, device code)
        type Case = (
            HarnessId,
            Option<&'static str>,
            Option<&'static str>,
            &'static str,
            bool,
        );
        let cases: [Case; 5] = [
            (
                HarnessId::Opencode,
                Some("openai"),
                None,
                "https://auth.openai.com/oauth/authorize?",
                false,
            ),
            (
                HarnessId::Opencode,
                Some("openai"),
                Some("phone"),
                "https://auth.openai.com/codex/device",
                true,
            ),
            (
                HarnessId::Opencode,
                Some("github-copilot"),
                None,
                "https://github.com/login/device",
                true,
            ),
            (
                HarnessId::Pi,
                Some("openai-codex"),
                None,
                "https://auth.openai.com/oauth/authorize?",
                false,
            ),
            (
                HarnessId::Pi,
                Some("github-copilot"),
                None,
                "https://github.com/login/device",
                true,
            ),
        ];
        for (harness, provider, requester, page, device) in cases {
            let what = format!("{harness:?} {provider:?} {requester:?}");
            let start = accounts
                .start_login_with(harness, provider, requester)
                .await
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(start.url.starts_with(page), "{what}: {}", start.url);
            if device {
                assert_eq!(start.callback_port, None, "{what}");
                assert!(start.user_code.is_some(), "{what}");
                let poll = accounts.poll_login(&start.login_id).await.unwrap();
                assert_eq!(poll.status, AgentLoginStatus::Pending, "{what}");
                assert!(
                    poll.message
                        .as_deref()
                        .is_some_and(|m| m.starts_with("Enter the code ")),
                    "{what}: {poll:?}"
                );
            } else {
                assert_eq!(start.callback_port, Some(OPENAI_LOOPBACK_PORT), "{what}");
                assert!(start.url.contains("state="), "{what}");
                assert_eq!(start.user_code, None, "{what}");
                assert_eq!(
                    start.paste_url.is_some(),
                    harness == HarnessId::Pi,
                    "{what}"
                );
                let poll = accounts.poll_login(&start.login_id).await.unwrap();
                assert_eq!(poll.status, AgentLoginStatus::Pending, "{what}");
            }
            // Still waiting a moment later: nothing closed its prompt.
            tokio::time::sleep(Duration::from_secs(3)).await;
            let later = accounts.poll_login(&start.login_id).await.unwrap();
            assert_eq!(later.status, AgentLoginStatus::Pending, "{what}: {later:?}");
            accounts.cancel_login(&start.login_id);
        }
        // A pasted address reaches Pi's own prompt: a bogus code with the
        // page's state gets as far as Pi's token exchange, which refuses it.
        let start = accounts
            .start_login_with(HarnessId::Pi, Some("openai-codex"), None)
            .await
            .unwrap();
        let state = query_param(&start.url, "state").unwrap();
        let pasted = format!("http://localhost:1455/auth/callback?code=bogus&state={state}");
        let refused = accounts
            .complete_login(&start.login_id, &pasted)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            !refused.contains("different sign-in") && !refused.contains("still finishing"),
            "{refused}"
        );
        eprintln!("Pi refused the bogus code: {refused}");
    }

    #[test]
    fn last_words_skip_spinners_and_box_drawing() {
        let output = Mutex::new(
            "\u{1b}[0m\n┌  Add credential\n│\n◒  Waiting for authorization\u{1b}[999D\u{1b}[J◐  \
             Waiting for authorization.\n■  Failed to authorize\n"
                .to_string(),
        );
        assert_eq!(
            cli_last_words(Some(1), &output, "opencode"),
            "Failed to authorize"
        );
        let silent = Mutex::new(String::new());
        assert!(cli_last_words(Some(1), &silent, "pi").contains("pi sign-in"));
        assert!(cli_last_words(Some(0), &silent, "pi").contains("without a login"));
    }
}
