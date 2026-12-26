//! IM38: run a command or call a URL when a notification fires
//! (docs/design/notify-hook.md).
//!
//! Settings → Notifications → "When a notification fires" stores one hook for
//! this computer, with the engine (`notify-hook.json` in its data folder, mode
//! 0600), never synced. It fires exactly when a desktop banner is posted —
//! every banner goes through [`post`] — so the banner settings, a session's
//! notification level and "not for the session you’re viewing" all apply to
//! it. Only desktop engines post banners ([`crate::desktop_notify::enable`]),
//! so servers and Cloud computers never fire it, and refuse to store one.
//!
//! The hook runs code on this computer, so:
//!
//! - its RPCs ([`GET_METHOD`], [`SET_METHOD`], [`TEST_METHOD`]) are local
//!   only: denied over Direct Link (policy), refused over the account relay
//!   ([`refuse_over_relay`]), never forwarded to another device and not an
//!   MCP tool. No paired device, web app or agent tool can set it.
//! - the command is split into a program and its arguments here
//!   ([`split_command`]) and started directly, never through a shell. The
//!   notification reaches it only as data: `HALTERIO_NOTIFY_*` variables and
//!   one line of JSON on standard input. Nothing of the notification is ever
//!   put on its command line.
//! - it has [`COMMAND_TIMEOUT`] to finish and is killed (its process group on
//!   Unix) after; at most [`MAX_RUNNING`] run at once, and a notification that
//!   finds them busy skips the command. Its output goes to the engine log.
//! - the URL gets the same JSON in a POST: `https`, or `http` to this computer
//!   only; [`URL_TIMEOUT`], no redirects, no retry, no credentials added.
//! - a settings file that others can write (group or world writable, or not
//!   owned by this user) is not run.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, PoisonError};
use std::time::Duration;

use halterio_rpc::{RpcError, RpcReply};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;

use crate::EngineError;

/// `GetNotifyHook`.
pub const GET_METHOD: &str = halterio_rpc::methods::GET_NOTIFY_HOOK;
/// `SetNotifyHook`.
pub const SET_METHOD: &str = halterio_rpc::methods::SET_NOTIFY_HOOK;
/// `TestNotifyHook`: run the saved hook once with a test notification.
pub const TEST_METHOD: &str = halterio_rpc::methods::TEST_NOTIFY_HOOK;

/// The settings file, in the engine's data folder.
pub const FILE: &str = "notify-hook.json";
/// How long the command may run before it is killed.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the URL may take to answer.
pub const URL_TIMEOUT: Duration = Duration::from_secs(10);
/// Commands (and, separately, URL calls) running at once.
pub const MAX_RUNNING: usize = 2;
/// How much of the command's output the log keeps.
const OUTPUT_TAIL_BYTES: usize = 2 * 1024;
/// Longest command or URL the setting takes.
const MAX_SETTING_LEN: usize = 4 * 1024;

/// What fired: the session's state, or a notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A run finished.
    Done,
    /// An agent is waiting on the person.
    Request,
    /// A run failed, or the connection went away.
    Attention,
    /// Anything else: agent updates, automations, Halterio itself.
    Notice,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Request => "request",
            Self::Attention => "attention",
            Self::Notice => "notice",
        }
    }
}

impl From<crate::desktop_notify::Ping> for Kind {
    fn from(ping: crate::desktop_notify::Ping) -> Self {
        match ping {
            crate::desktop_notify::Ping::Done => Self::Done,
            crate::desktop_notify::Ping::Request => Self::Request,
            crate::desktop_notify::Ping::Attention => Self::Attention,
        }
    }
}

/// One notification, as the hook receives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub kind: Kind,
    pub title: String,
    pub body: String,
    /// The session it is about, if any.
    pub chat_id: Option<String>,
    /// What clicking the banner opens: `halterio://notification/<target>`.
    pub link: Option<String>,
    /// Sent by "Send test", not by a real notification.
    #[serde(default)]
    pub test: bool,
}

impl Event {
    pub fn new(kind: Kind, title: &str, body: &str, target: Option<&str>) -> Self {
        Self {
            kind,
            title: title.to_owned(),
            body: body.to_owned(),
            chat_id: target
                .filter(|target| {
                    *target != halterio_notify::AGENT_UPDATES_TARGET
                        && *target != halterio_notify::ACCOUNT_DEVICES_TARGET
                })
                .map(str::to_owned),
            link: target.map(halterio_notify::link),
            test: false,
        }
    }

    fn test() -> Self {
        Self {
            test: true,
            ..Self::new(
                Kind::Notice,
                "Halterio",
                "A test notification from Settings",
                None,
            )
        }
    }

    /// The variables the command gets. Values are data: they never pass
    /// through a shell here. A NUL (which no variable can hold) is dropped.
    pub fn env(&self) -> Vec<(&'static str, String)> {
        let clean = |s: &str| s.replace('\0', "");
        let mut env = vec![
            ("HALTERIO_NOTIFY_KIND", self.kind.name().to_owned()),
            ("HALTERIO_NOTIFY_TITLE", clean(&self.title)),
            ("HALTERIO_NOTIFY_BODY", clean(&self.body)),
            (
                "HALTERIO_NOTIFY_CHAT_ID",
                clean(self.chat_id.as_deref().unwrap_or("")),
            ),
            (
                "HALTERIO_NOTIFY_LINK",
                clean(self.link.as_deref().unwrap_or("")),
            ),
        ];
        if self.test {
            env.push(("HALTERIO_NOTIFY_TEST", "1".to_owned()));
        }
        env
    }

    fn json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }
}

/// The stored hook. An empty field is off; both empty (the default) is off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NotifyHookSettings {
    /// A program and its arguments, as typed: see [`split_command`].
    pub command: String,
    /// Where to POST the JSON.
    pub url: String,
}

impl NotifyHookSettings {
    pub fn is_off(&self) -> bool {
        self.command.trim().is_empty() && self.url.trim().is_empty()
    }

    /// Trimmed, or why it can't be saved.
    pub fn validated(self) -> Result<Self, String> {
        let settings = Self {
            command: self.command.trim().to_owned(),
            url: self.url.trim().to_owned(),
        };
        if settings.command.len() > MAX_SETTING_LEN || settings.url.len() > MAX_SETTING_LEN {
            return Err("That’s too long.".into());
        }
        if !settings.command.is_empty() {
            split_command(&settings.command, cfg!(windows))?;
        }
        if !settings.url.is_empty() {
            checked_url(&settings.url)?;
        }
        Ok(settings)
    }
}

/// `GetNotifyHook` / `SetNotifyHook` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyHookStatus {
    #[serde(flatten)]
    pub settings: NotifyHookSettings,
    /// False where no banners are posted (servers, Cloud computers).
    pub supported: bool,
}

/// How one delivery went.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub ok: bool,
    /// The command's exit code, or the URL's HTTP status.
    pub code: Option<i32>,
    pub timed_out: bool,
    /// The end of the command's output, or of the URL's answer.
    pub output: String,
    pub error: Option<String>,
}

impl Outcome {
    fn failed(error: impl Into<String>) -> Self {
        Self {
            error: Some(error.into()),
            ..Self::default()
        }
    }
}

/// `TestNotifyHook` reply: one outcome per configured target.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestReply {
    pub command: Option<Outcome>,
    pub url: Option<Outcome>,
}

pub(crate) fn handles(method: &str) -> bool {
    matches!(method, GET_METHOD | SET_METHOD | TEST_METHOD)
}

/// Post a desktop banner and fire the hook for it. Every banner the engine
/// posts goes through here.
pub fn post(data_dir: &Path, kind: Kind, title: &str, body: &str, target: Option<&str>) {
    halterio_notify::post(title, body, target);
    fire(data_dir, Event::new(kind, title, body, target));
}

/// Fire the hook saved in `data_dir` for `event`, in the background. Reads
/// the file each time, so a change applies to the next notification.
pub fn fire(data_dir: &Path, event: Event) {
    RUNNER.fire(data_dir, event);
}

static RUNNER: LazyLock<Runner> = LazyLock::new(|| Runner::new(COMMAND_TIMEOUT, URL_TIMEOUT));

/// Runs hooks, at most [`MAX_RUNNING`] commands and URL calls at once.
#[derive(Clone)]
pub(crate) struct Runner {
    commands: Arc<Semaphore>,
    urls: Arc<Semaphore>,
    command_timeout: Duration,
    url_timeout: Duration,
}

impl Runner {
    pub(crate) fn new(command_timeout: Duration, url_timeout: Duration) -> Self {
        Self {
            commands: Arc::new(Semaphore::new(MAX_RUNNING)),
            urls: Arc::new(Semaphore::new(MAX_RUNNING)),
            command_timeout,
            url_timeout,
        }
    }

    fn fire(&self, data_dir: &Path, event: Event) {
        let settings = match load(data_dir) {
            Ok(settings) if !settings.is_off() => settings,
            Ok(_) => return,
            Err(error) => {
                tracing::warn!(%error, "notification hook not run");
                return;
            }
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::warn!("notification hook not run: no runtime");
            return;
        };
        if !settings.command.is_empty() {
            match self.commands.clone().try_acquire_owned() {
                Ok(permit) => {
                    let (runner, command, event) =
                        (self.clone(), settings.command.clone(), event.clone());
                    runtime.spawn(async move {
                        let outcome = runner.command(&command, &event).await;
                        log("command", event.kind, &outcome);
                        drop(permit);
                    });
                }
                Err(_) => tracing::warn!(
                    kind = event.kind.name(),
                    "notification hook command skipped: {MAX_RUNNING} are still running"
                ),
            }
        }
        if !settings.url.is_empty() {
            match self.urls.clone().try_acquire_owned() {
                Ok(permit) => {
                    let (runner, url) = (self.clone(), settings.url.clone());
                    runtime.spawn(async move {
                        let outcome = runner.url(&url, &event).await;
                        log("URL", event.kind, &outcome);
                        drop(permit);
                    });
                }
                Err(_) => tracing::warn!(
                    kind = event.kind.name(),
                    "notification hook URL skipped: {MAX_RUNNING} calls are still waiting"
                ),
            }
        }
    }

    /// "Send test": run the saved hook now and say how it went.
    async fn test(&self, data_dir: &Path) -> Result<TestReply, String> {
        let settings = load(data_dir)?;
        if settings.is_off() {
            return Err("There’s no command or URL to test.".into());
        }
        let event = Event::test();
        let command = async {
            if settings.command.is_empty() {
                return None;
            }
            let Ok(_permit) = self.commands.try_acquire() else {
                return Some(Outcome::failed("Two commands are still running."));
            };
            Some(self.command(&settings.command, &event).await)
        };
        let url = async {
            if settings.url.is_empty() {
                return None;
            }
            let Ok(_permit) = self.urls.try_acquire() else {
                return Some(Outcome::failed("Two URL calls are still waiting."));
            };
            Some(self.url(&settings.url, &event).await)
        };
        let (command, url) = tokio::join!(command, url);
        if let Some(outcome) = &command {
            log("command", event.kind, outcome);
        }
        if let Some(outcome) = &url {
            log("URL", event.kind, outcome);
        }
        Ok(TestReply { command, url })
    }

    /// Run `command` for `event`: no shell, the event as variables and as
    /// JSON on standard input, killed after the timeout.
    pub(crate) async fn command(&self, command: &str, event: &Event) -> Outcome {
        let mut argv = match split_command(command, cfg!(windows)) {
            Ok(argv) => argv,
            Err(error) => return Outcome::failed(error),
        };
        argv[0] = expand_home(&argv[0], home_dir().as_deref());
        let mut cmd = tokio::process::Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .envs(event.env())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(home) = home_dir() {
            cmd.current_dir(home);
        }
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW: no console flashes up.
            cmd.as_std_mut().creation_flags(0x08000000);
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) => return Outcome::failed(format!("Couldn’t start {}: {error}", argv[0])),
        };
        let pid = child.id();
        if let Some(mut stdin) = child.stdin.take() {
            let mut line = event.json();
            line.push('\n');
            // A command that doesn't read its input closes the pipe early.
            tokio::spawn(async move {
                let _ = stdin.write_all(line.as_bytes()).await;
            });
        }
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let output = tokio::spawn(read_tail(stdout, stderr));
        let mut outcome = Outcome::default();
        match tokio::time::timeout(self.command_timeout, child.wait()).await {
            Ok(Ok(status)) => {
                outcome.code = status.code();
                outcome.ok = status.success();
            }
            Ok(Err(error)) => outcome.error = Some(format!("Couldn’t wait for it: {error}")),
            Err(_) => {
                outcome.timed_out = true;
                outcome.error = Some(format!(
                    "Stopped after {} seconds",
                    self.command_timeout.as_secs()
                ));
                kill_tree(&mut child, pid).await;
            }
        }
        // Something it left running with the pipes open doesn't hold this up.
        if let Ok(Ok(text)) = tokio::time::timeout(Duration::from_secs(2), output).await {
            outcome.output = text;
        }
        outcome
    }

    /// POST `event` to `url`.
    pub(crate) async fn url(&self, url: &str, event: &Event) -> Outcome {
        let (url, loopback) = match checked_url(url) {
            Ok(checked) => checked,
            Err(error) => return Outcome::failed(error),
        };
        let mut client = reqwest::Client::builder()
            .timeout(self.url_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("Halterio/", env!("CARGO_PKG_VERSION")));
        if loopback {
            client = client.no_proxy();
        }
        let client = match client.build() {
            Ok(client) => client,
            Err(error) => return Outcome::failed(format!("Couldn’t call it: {error}")),
        };
        let reply = client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(event.json())
            .send()
            .await;
        match reply {
            Ok(reply) => {
                let status = reply.status();
                let text = reply.text().await.unwrap_or_default();
                Outcome {
                    ok: status.is_success(),
                    code: Some(i32::from(status.as_u16())),
                    timed_out: false,
                    output: tail(text.as_bytes()),
                    error: (!status.is_success()).then(|| format!("It answered {status}")),
                }
            }
            Err(error) => Outcome {
                timed_out: error.is_timeout(),
                ..Outcome::failed(if error.is_timeout() {
                    format!("No answer within {} seconds", self.url_timeout.as_secs())
                } else {
                    format!("Couldn’t reach it: {}", without_url(error))
                })
            },
        }
    }
}

/// `error` with the URL left out but its origin and causes kept. A webhook
/// URL often carries its secret in the path or query (Slack, Discord, ntfy),
/// and this text goes to the log and back to the Settings card.
fn without_url(error: reqwest::Error) -> String {
    use std::error::Error as _;
    let origin = error.url().map(|url| url.origin().ascii_serialization());
    let error = error.without_url();
    let mut message = match origin {
        Some(origin) => format!("{origin}: {error}"),
        None => error.to_string(),
    };
    let mut source = error.source();
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}

fn log(what: &str, kind: Kind, outcome: &Outcome) {
    if outcome.ok {
        tracing::info!(
            kind = kind.name(),
            code = ?outcome.code,
            output = %outcome.output,
            "notification hook {what} ran"
        );
    } else {
        tracing::warn!(
            kind = kind.name(),
            code = ?outcome.code,
            timed_out = outcome.timed_out,
            error = ?outcome.error,
            output = %outcome.output,
            "notification hook {what} failed"
        );
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// `~/bin/hook` as the program: in the home folder, as a shell would have
/// it. Only the program, and only a leading `~/`.
fn expand_home(program: &str, home: Option<&Path>) -> String {
    match (program.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
        _ => program.to_owned(),
    }
}

/// Split a typed command into a program and its arguments, the way a shell
/// would quote but without anything else a shell does: no variables, no
/// globs, no pipes, no `;`. On Unix (`windows` false), single quotes keep
/// everything, double quotes and a backslash escape. On Windows, double
/// quotes group and a backslash is an ordinary character, so paths work.
pub fn split_command(command: &str, windows: bool) -> Result<Vec<String>, String> {
    if command.contains('\0') {
        return Err("The command can’t contain a NUL character.".into());
    }
    let mut args = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        None => return Err("A quote in the command isn’t closed.".into()),
                        Some('"') => break,
                        Some('\\') if !windows => match chars.next() {
                            Some(next @ ('"' | '\\' | '$' | '`')) => current.push(next),
                            Some(next) => {
                                current.push('\\');
                                current.push(next);
                            }
                            None => return Err("A quote in the command isn’t closed.".into()),
                        },
                        Some(c) => current.push(c),
                    }
                }
            }
            '\'' if !windows => {
                started = true;
                loop {
                    match chars.next() {
                        None => return Err("A quote in the command isn’t closed.".into()),
                        Some('\'') => break,
                        Some(c) => current.push(c),
                    }
                }
            }
            '\\' if !windows => {
                started = true;
                match chars.next() {
                    Some(next) => current.push(next),
                    None => current.push('\\'),
                }
            }
            c => {
                started = true;
                current.push(c);
            }
        }
    }
    if started {
        args.push(current);
    }
    if args.first().is_none_or(|program| program.is_empty()) {
        return Err("Name a program to run.".into());
    }
    Ok(args)
}

/// The URL, if the hook may call it, and whether it is this computer: `https`
/// anywhere, `http` only to loopback.
fn checked_url(url: &str) -> Result<(reqwest::Url, bool), String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "That isn’t a URL.".to_string())?;
    let host = parsed
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| "The URL needs a host.".to_string())?;
    // The parser writes IP addresses out in full ("127.1" is 127.0.0.1) and
    // IPv6 ones in brackets.
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let loopback = match bare.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => bare.eq_ignore_ascii_case("localhost"),
    };
    match parsed.scheme() {
        "https" => Ok((parsed, loopback)),
        "http" if loopback => Ok((parsed, loopback)),
        "http" => Err("Use https, or http to this computer only (localhost).".into()),
        _ => Err("Use an https URL.".into()),
    }
}

/// The saved hook. A missing file is off; a corrupt one, or one that someone
/// else could have written, is an error (and nothing runs).
fn load(data_dir: &Path) -> Result<NotifyHookSettings, String> {
    let path = data_dir.join(FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(NotifyHookSettings::default());
        }
        Err(error) => return Err(format!("couldn’t read {FILE}: {error}")),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(&path).map_err(|e| format!("couldn’t read {FILE}: {e}"))?;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        if meta.mode() & 0o022 != 0 || meta.uid() != me {
            return Err(format!(
                "{FILE} can be changed by other users; save the hook again in Settings"
            ));
        }
    }
    serde_json::from_slice::<NotifyHookSettings>(&bytes)
        .map_err(|error| format!("{FILE} is unreadable: {error}"))
}

/// The settings for `data_dir`, as a reply. Something wrong with the file
/// reads as off, so Settings can save over it.
pub fn status(data_dir: &Path) -> NotifyHookStatus {
    NotifyHookStatus {
        settings: load(data_dir).unwrap_or_default(),
        supported: crate::desktop_notify::enabled(),
    }
}

static SAVE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Save the hook, readable and writable by this user only.
pub fn save(
    data_dir: &Path,
    settings: NotifyHookSettings,
) -> Result<NotifyHookSettings, EngineError> {
    let settings = settings.validated().map_err(EngineError::Other)?;
    let _save = SAVE.lock().unwrap_or_else(PoisonError::into_inner);
    let path = data_dir.join(FILE);
    let tmp = path.with_extension("json.tmp");
    let bytes =
        serde_json::to_vec_pretty(&settings).map_err(|e| EngineError::Other(e.to_string()))?;
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&tmp)
        .and_then(|mut file| std::io::Write::write_all(&mut file, &bytes))
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| EngineError::Other(format!("saving {FILE}: {e}")))?;
    tracing::info!(
        command = !settings.command.is_empty(),
        url = !settings.url.is_empty(),
        "notification hook changed"
    );
    Ok(settings)
}

/// The RPCs, for this computer's own app only (see the module docs).
pub(crate) async fn dispatch(
    data_dir: Option<&Path>,
    method: &str,
    params: Json,
) -> Result<RpcReply, RpcError> {
    let Some(data_dir) = data_dir else {
        return Err(RpcError::Failed(
            "notification hooks are not available".into(),
        ));
    };
    match method {
        SET_METHOD => {
            if !crate::desktop_notify::enabled() {
                return Err(RpcError::Failed(
                    "Only a computer that shows notifications runs a notification hook.".into(),
                ));
            }
            let settings: NotifyHookSettings =
                serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?;
            save(data_dir, settings).map_err(|e| RpcError::Failed(e.to_string()))?;
            RpcReply::value(&status(data_dir))
        }
        TEST_METHOD => {
            let reply = RUNNER.test(data_dir).await.map_err(RpcError::Failed)?;
            RpcReply::value(&reply)
        }
        _ => RpcReply::value(&status(data_dir)),
    }
}

/// Wrap a service other devices reach (the account relay, Direct Link): the
/// hook runs code here, so it is only ever managed on this computer.
pub fn refuse_over_relay(
    inner: Arc<dyn halterio_rpc::RpcService>,
) -> Arc<dyn halterio_rpc::RpcService> {
    struct LocalOnly(Arc<dyn halterio_rpc::RpcService>);

    #[async_trait::async_trait]
    impl halterio_rpc::RpcService for LocalOnly {
        async fn handle(&self, method: &str, params: Json) -> Result<RpcReply, RpcError> {
            if handles(method) {
                return Err(RpcError::Failed(
                    "The notification hook is only managed on the computer itself".into(),
                ));
            }
            self.0.handle(method, params).await
        }
    }

    Arc::new(LocalOnly(inner))
}

async fn read_some<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut Option<R>,
    buf: &mut [u8],
) -> Option<usize> {
    match reader {
        Some(reader) => match reader.read(buf).await {
            Ok(0) | Err(_) => None,
            Ok(n) => Some(n),
        },
        None => std::future::pending().await,
    }
}

async fn read_tail(
    mut out: Option<tokio::process::ChildStdout>,
    mut err: Option<tokio::process::ChildStderr>,
) -> String {
    let mut kept = Vec::new();
    let (mut a, mut b) = ([0u8; 4096], [0u8; 4096]);
    while out.is_some() || err.is_some() {
        let n = tokio::select! {
            n = read_some(&mut out, &mut a) => match n {
                Some(n) => Some(&a[..n]),
                None => { out = None; None }
            },
            n = read_some(&mut err, &mut b) => match n {
                Some(n) => Some(&b[..n]),
                None => { err = None; None }
            },
        };
        if let Some(bytes) = n {
            kept.extend_from_slice(bytes);
            if kept.len() > OUTPUT_TAIL_BYTES * 2 {
                kept.drain(..kept.len() - OUTPUT_TAIL_BYTES);
            }
        }
    }
    tail(&kept)
}

fn tail(bytes: &[u8]) -> String {
    let start = bytes.len().saturating_sub(OUTPUT_TAIL_BYTES);
    String::from_utf8_lossy(&bytes[start..]).trim().to_string()
}

/// Stop the command and what it started.
async fn kill_tree(child: &mut tokio::process::Child, pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        // SAFETY: signals the process group this module's spawn created.
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

#[cfg(test)]
#[path = "notify_hook_tests.rs"]
mod tests;
