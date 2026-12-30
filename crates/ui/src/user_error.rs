//! Errors a user can read.
//!
//! Every failure the desktop UI shows goes through here: a short description
//! of the action ("rename the session") and the raw error become one plain
//! sentence ("Couldn’t rename the session because the connection dropped. Try
//! again in a moment."), and the raw error goes to the log. Text an engine or
//! provider already wrote for people (Boat's capacity message, a harness's own
//! sign-in error) is kept; Rust and RPC internals are not shown.
//!
//! When there is no engine at all, [`engine_unavailable`] says why: Halterio
//! is still starting, is reconnecting, or its background service stopped.

use std::fmt::Display;

use gpui::{App, Entity};
use halterio_proto::view::ConnectionStatus;
use halterio_rpc::RpcError;

use crate::state::AppState;

/// Halterio has no engine yet: the window opened before the background
/// service answered (first launch, a profile switch).
pub const STARTING: &str = "Halterio is still starting. Try again in a moment.";
/// The engine connection dropped after it was up; Halterio is reconnecting.
pub const RECONNECTING: &str = "Halterio is reconnecting. Try again in a moment.";
/// The engine stopped and Halterio gave up reconnecting (the startup screen
/// shows Retry).
pub const STOPPED: &str = "Halterio’s background service stopped. Click Retry or restart Halterio.";

/// Why an action failed, as far as the user is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// The connection to the engine or a remote computer dropped.
    NotConnected,
    /// The other side took too long to answer.
    TimedOut,
    /// A remote computer is offline; its name when the error carries one.
    Offline(Option<String>),
    /// Halterio's servers (or the internet) couldn't be reached.
    NoInternet,
    /// The user has to sign in (again).
    SignIn,
    /// The operating system or a service refused.
    Permission,
    /// The other side doesn't know the request: an older Halterio.
    Outdated,
    /// Another app holds the port.
    PortInUse,
    /// A file or folder isn't there.
    NotFound,
    /// Text already written for people; shown as it is.
    Readable(String),
    /// Anything else. The details stay in the log.
    Other,
}

/// "Couldn’t {action} …" for an RPC failure. Logs the raw error.
pub fn rpc(action: &str, err: &RpcError) -> String {
    log(action, err);
    sentence(action, &classify_rpc(err))
}

/// "Couldn’t {action} …" for any other error (anyhow chains, io errors, an
/// error a task already turned into a string). Logs the raw error.
pub fn describe(action: &str, err: impl Display) -> String {
    let raw = format!("{err:#}");
    log(action, &raw);
    sentence(action, &classify(&raw))
}

/// [`describe`] without logging, for text built while rendering (an error a
/// view keeps showing would otherwise be logged every frame). The raw error
/// must already be in the log, or come from the engine's.
pub fn quiet(action: &str, err: impl Display) -> String {
    sentence(action, &classify(&format!("{err:#}")))
}

/// A hand-written `message` for a failure whose raw error only goes to the
/// log (a platform helper that couldn't start, with what to do about it).
pub fn logged(message: &str, err: impl Display) -> String {
    tracing::warn!(error = %format_args!("{err:#}"), "{message}");
    message.to_string()
}

/// Log a failure whose message is written by hand.
pub fn log(action: &str, err: impl Display) {
    tracing::warn!(action, error = %format_args!("{err:#}"), "action failed");
}

/// What to say when a click needs the engine and there is none.
pub fn engine_unavailable(state: &AppState) -> &'static str {
    engine_unavailable_for(&state.connection)
}

fn engine_unavailable_for(connection: &ConnectionStatus) -> &'static str {
    match connection {
        ConnectionStatus::Connecting => STARTING,
        // Ready without an engine: the connection dropped and is coming back.
        ConnectionStatus::Ready => RECONNECTING,
        ConnectionStatus::Failed(_) => STOPPED,
    }
}

/// Whether `message` is one of the missing-engine messages (the composer
/// shows those as a warning, not an error).
pub fn is_engine_unavailable(message: &str) -> bool {
    [STARTING, RECONNECTING, STOPPED].contains(&message)
}

/// The startup screen's text when Halterio's background service couldn't
/// start (it shows Retry under it). Logs the raw error.
pub fn startup_failure(raw: &str) -> String {
    tracing::error!(error = raw, "engine bootstrap failed");
    if raw.contains("already running") {
        return "Another copy of Halterio is using this profile. Quit it, then click Retry.".into();
    }
    match classify(raw) {
        Cause::Readable(message) if !starts_like_failure(&message) => {
            format!("Halterio couldn’t start. {}", with_period(&message))
        }
        Cause::Readable(message) => with_period(&message),
        Cause::Permission => "Halterio couldn’t start because it doesn’t have permission to use \
             its data folder. Details are in Halterio’s log."
            .into(),
        _ => "Halterio couldn’t start. Click Retry, or restart Halterio. Details are in \
              Halterio’s log."
            .into(),
    }
}

/// A click that needs the engine, with none: say why in a toast instead of
/// doing nothing.
pub fn toast_engine_unavailable(state: &Entity<AppState>, cx: &mut App) {
    let message = engine_unavailable(state.read(cx));
    crate::toast::error(cx, message);
}

/// The action a sidebar `Mutate` op stands for, for its failure message.
pub fn sidebar_action(params: &serde_json::Value) -> &'static str {
    let flag = |key: &str| params.get(key).and_then(serde_json::Value::as_bool);
    let set = |key: &str| params.get(key).is_some_and(|value| !value.is_null());
    match params.get("op").and_then(serde_json::Value::as_str) {
        Some("renameChat") => "rename the session",
        Some("deleteChat" | "trashChat" | "purgeChat") => "delete the session",
        Some("restoreChat") => "restore the session",
        Some("setChatArchived") if flag("archived") == Some(false) => "restore the session",
        Some("setChatArchived") => "archive the session",
        Some("setChatSnooze") if set("until") => "snooze the session",
        Some("setChatSnooze") => "wake the session",
        Some("setChatNotifyLevel") => "change the notifications",
        Some("setHiveBug") => "change the Hive",
        Some("removeHiveBug") => "take it out of the Hive",
        Some("setHivePullRequestNews") => "change pull request news",
        Some("setHivePaused") if flag("paused") == Some(false) => "resume the bug",
        Some("setHivePaused") => "pause the bug",
        Some("setHivePurpose") => "change what it’s for",
        Some("setHiveThread") => "start the conversation",
        Some("snoozeHiveNeed") if flag("restore") == Some(true) => "bring the line back",
        Some("snoozeHiveNeed") => "put the line off",
        Some("saveHiveTemplate") => "save the template",
        Some("removeHiveTemplate") => "remove the template",
        Some("setHiveTidyNotes") => "change the notes tidy-up",
        Some("adoptIntoCrew") => "move the session to the crew",
        Some("releaseFromCrew") => "release the session from its crew",
        Some("createSpace") => "add the project",
        Some("renameSpace") => "rename the project",
        Some("deleteSpace") => "remove the project",
        Some("linkChatPullRequest") => "link the pull request",
        Some("unlinkChatPullRequest") => "unlink the pull request",
        Some("changeSidebarPin") => "change the pin",
        Some("setChatContinuedTo") => "dismiss the line",
        Some("setChatAutoFixCi") => "change “Fix failing checks”",
        _ => "update the sidebar",
    }
}

pub fn classify_rpc(err: &RpcError) -> Cause {
    match err {
        RpcError::Closed => Cause::NotConnected,
        RpcError::UnknownMethod(_) => Cause::Outdated,
        // An engine older than this app doesn't know a newer op on a
        // tagged request (`unknown variant `setHiveBug``): it needs the update.
        RpcError::BadParams(message) if message.contains("unknown variant") => Cause::Outdated,
        // Other bad params are a bug on our side, never something to act on.
        RpcError::BadParams(_) => Cause::Other,
        RpcError::Capability(code) => {
            if code.ends_with(".authentication") {
                Cause::SignIn
            } else if code.ends_with(".timeout") {
                Cause::TimedOut
            } else {
                Cause::Other
            }
        }
        RpcError::Transport(message) | RpcError::Failed(message) => classify(message),
    }
}

/// Classify an error from its text: `RpcError`'s display ("transport: …"),
/// an anyhow chain, or an engine's message.
pub fn classify(raw: &str) -> Cause {
    let text = strip_prefixes(raw.trim());
    let lower = text.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| lower.contains(needle));

    // A paired host older than this app refuses a method it doesn't know
    // as one only its own computer may call (`halterio_remote::Denied`):
    // this app forwards only what its own policy lets a paired device call.
    if lower.starts_with("unknown method")
        || lower.contains("host does not support")
        || lower.contains("is not available to paired devices")
    {
        return Cause::Outdated;
    }
    if lower.starts_with("bad params") {
        return Cause::Other;
    }
    if let Some(name) = offline_name(text) {
        return Cause::Offline(name);
    }
    if has(&["host_offline", "(offline)", "device is offline"]) {
        return Cause::Offline(None);
    }
    if has(&[
        "address already in use",
        "address in use",
        "only one usage of each socket",
    ]) {
        return Cause::PortInUse;
    }
    if lower.ends_with(".authentication") {
        return Cause::SignIn;
    }
    if has(&["timed out", "timeout", "deadline has elapsed"]) {
        return Cause::TimedOut;
    }
    if has(&[
        "connection closed",
        "connection reset",
        "connection refused",
        "connection lost",
        "broken pipe",
        "channel closed",
        "not connected",
        "connection unavailable",
    ]) {
        return Cause::NotConnected;
    }
    if has(&[
        "edge is unreachable",
        "error sending request",
        "dns error",
        "failed to lookup address",
        "network is unreachable",
        "no route to host",
    ]) {
        return Cause::NoInternet;
    }
    // Raw codes and OS errors first: "HTTP 403 Forbidden" reads like a
    // sentence but says nothing a person can use.
    if has(&[
        "unauthorized",
        "unauthenticated",
        "(401",
        " 401 ",
        "token expired",
        "expired token",
    ]) {
        return Cause::SignIn;
    }
    if has(&[
        "permission denied",
        "operation not permitted",
        "access is denied",
        "forbidden",
        "(403",
        " 403 ",
    ]) {
        return Cause::Permission;
    }
    // A provider's own sign-in message ("Sign in to Claude again") is kept.
    if is_readable(text) {
        return Cause::Readable(text.to_string());
    }
    if has(&["not signed in", "sign in again", "signed out"]) {
        return Cause::SignIn;
    }
    if has(&[
        "no such file or directory",
        "cannot find the path",
        "cannot find the file",
        "(os error 2)",
        "file not found",
        "(os error 3)",
    ]) {
        return Cause::NotFound;
    }
    Cause::Other
}

/// The sentence for `cause`. `action` is a lowercase verb phrase: "save the
/// setting", "stop the session".
pub fn sentence(action: &str, cause: &Cause) -> String {
    match cause {
        Cause::NotConnected => {
            format!("Couldn’t {action} because the connection dropped. Try again in a moment.")
        }
        Cause::TimedOut => format!("Couldn’t {action} because it took too long. Try again."),
        Cause::Offline(Some(name)) => format!("Couldn’t {action} because {name} is offline."),
        Cause::Offline(None) => format!("Couldn’t {action} because that computer is offline."),
        Cause::NoInternet => format!(
            "Couldn’t {action} because Halterio’s servers can’t be reached. Check your internet connection."
        ),
        Cause::SignIn => format!("Couldn’t {action}. Sign in and try again."),
        Cause::Permission => {
            format!("Couldn’t {action} because Halterio doesn’t have permission.")
        }
        Cause::Outdated => {
            format!("Couldn’t {action}. Halterio on that computer needs an update.")
        }
        Cause::NotFound => format!("Couldn’t {action} because it wasn’t found."),
        Cause::PortInUse => {
            format!("Couldn’t {action} because another app is using that port.")
        }
        Cause::Readable(message) => {
            let message = with_period(message);
            if starts_like_failure(&message) {
                message
            } else {
                format!("Couldn’t {action}. {message}")
            }
        }
        Cause::Other => format!("Couldn’t {action}. Details are in Halterio’s log."),
    }
}

/// `RpcError`'s own prefixes, which say how the error travelled, not what
/// happened.
fn strip_prefixes(mut text: &str) -> &str {
    for prefix in [
        "transport: ",
        "capability error: ",
        "workspace request failed: ",
    ] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim_start();
        }
    }
    text
}

/// "Mac mini is offline (Direct Link)" → `Some(Some("Mac mini"))`; "peer
/// abc: device is offline" → `Some(None)` (an id, not a name).
fn offline_name(text: &str) -> Option<Option<String>> {
    // Already a sentence ("Couldn’t … because Studio is offline."): kept.
    if starts_like_failure(text) && is_readable(text) {
        return None;
    }
    let (name, _) = text.split_once(" is offline")?;
    let name = name.trim();
    let named = !name.is_empty()
        && name.chars().count() <= 60
        && !name.contains(':')
        && !name.eq_ignore_ascii_case("device")
        && !name.to_ascii_lowercase().starts_with("peer ");
    Some(named.then(|| name.to_string()))
}

/// Text that reads as a sentence for people: starts with a capital letter and
/// carries none of the marks of a Rust or OS error.
fn is_readable(text: &str) -> bool {
    let len = text.chars().count();
    if !(3..=240).contains(&len) || text.contains('\n') {
        return false;
    }
    if !text.chars().next().is_some_and(char::is_uppercase) {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    ![
        "::",
        "{",
        "os error",
        "error:",
        "error(",
        " at line ",
        "panicked",
        "errno",
        "0x",
    ]
    .iter()
    .any(|mark| lower.contains(mark))
}

fn with_period(message: &str) -> String {
    let message = message.trim();
    if message.ends_with(['.', '!', '?']) {
        message.to_string()
    } else {
        format!("{message}.")
    }
}

/// Engine text that already says what failed ("Couldn't start …").
fn starts_like_failure(message: &str) -> bool {
    [
        "Couldn’t",
        "Couldn't",
        "Could not",
        "Can’t",
        "Can't",
        "Cannot",
        "Unable to",
    ]
    .iter()
    .any(|lead| message.starts_with(lead))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_connection_says_it_dropped() {
        assert_eq!(classify_rpc(&RpcError::Closed), Cause::NotConnected);
        assert_eq!(
            classify_rpc(&RpcError::Transport("connection reset by peer".into())),
            Cause::NotConnected
        );
        assert_eq!(
            rpc("rename the session", &RpcError::Closed),
            "Couldn’t rename the session because the connection dropped. Try again in a moment."
        );
    }

    /// What the edge says about cloud providers is written for people: none
    /// of it is taken for a code or a dropped connection.
    #[test]
    fn the_cloud_provider_refusals_are_kept() {
        for text in [
            "Halterio still has machines in your Fly.io Sprites account. Delete them first, or disconnect and keep them there: running ones keep running, and Fly.io Sprites bills you for them.",
            "A machine is being made in your Boat account. Try again in a minute.",
            "Boat didn’t accept that key.",
            "Couldn’t check that with Boat. Try again.",
            halterio_proto::CLOUD_NOT_OFFERED,
            halterio_proto::CLOUD_PROVIDER_NEEDED,
        ] {
            assert_eq!(classify(text), Cause::Readable(text.into()));
        }
    }

    /// Every refusal to continue a session elsewhere (DAN-130) is shown as
    /// it is, also when it comes back as an error.
    #[test]
    fn the_continuation_refusals_are_kept() {
        use halterio_proto::chat_continuation::{
            AGENT_CANT_PUSH, ContinuationRefusal as R, PushBy,
        };
        use halterio_proto::{HarnessId, SandboxLevel};
        let (codex, studio) = (HarnessId::Codex, "Studio");
        for refusal in [
            R::same_computer(),
            R::source_offline(studio),
            R::source_too_old("iMac"),
            R::not_its_own_session(),
            R::waiting_for_answer(),
            R::working(),
            R::queued_message(),
            R::watching("CI"),
            R::active_goal(),
            R::about_to_retry(),
            R::fixing_checks(42),
            R::side_chat_working(),
            R::automation_messages("Nightly"),
            R::nothing_yet(),
            R::folder_gone(),
            R::not_git(),
            R::no_commits(),
            R::git_in_progress("rebase"),
            R::uncommitted(3, PushBy::Agent),
            R::uncommitted_while_shared("Fix login"),
            R::folder_not_committed(),
            R::no_origin(),
            R::origin_unreachable(studio),
            R::not_pushed(Some("main"), 2, PushBy::Agent),
            R::not_pushed(None, 2, PushBy::Agent),
            R::checkout_unreadable("fatal: bad object HEAD"),
            R::target_offline(studio),
            R::target_too_old(studio),
            R::not_allowed_there(studio),
            R::agent_not_installed(HarnessId::Opencode, studio),
            R::agent_turned_off(codex, studio),
            R::agent_signed_out(codex, studio),
            R::agent_unknown(codex, studio),
            R::level_not_held(codex, SandboxLevel::ReadOnly, studio, false),
            R::level_not_held(codex, SandboxLevel::ReadOnly, studio, true),
            R::not_on_github("Cloud computer"),
            R::clone_failed(studio, "fatal: repository not found"),
            R::fetch_failed(studio, "fatal: repository not found"),
            R::commit_not_found(studio, "a1b2c3d4"),
            R::worktree_failed("a1b2c3d4", studio, "fatal: disk full"),
            R::start_failed(studio, "disk full"),
            R::unfinished(studio),
            R::already_continuing(),
            R::checkout_changed(),
            R::run_changed(),
            R::still_getting_project(studio),
            R::newer_there(studio),
        ] {
            assert_eq!(
                classify(&refusal.message),
                Cause::Readable(refusal.message.clone())
            );
        }
        assert_eq!(
            classify(AGENT_CANT_PUSH),
            Cause::Readable(AGENT_CANT_PUSH.into())
        );
    }

    #[test]
    fn timeouts_are_timeouts() {
        assert_eq!(
            classify_rpc(&RpcError::Transport("peer abc: connect timed out".into())),
            Cause::TimedOut
        );
        assert_eq!(
            classify_rpc(&RpcError::Capability("pull_requests.timeout".into())),
            Cause::TimedOut
        );
        assert_eq!(classify("deadline has elapsed"), Cause::TimedOut,);
    }

    #[test]
    fn an_offline_computer_is_named_when_the_error_names_it() {
        assert_eq!(
            classify_rpc(&RpcError::Transport(
                "Mac mini is offline (Direct Link)".into()
            )),
            Cause::Offline(Some("Mac mini".into()))
        );
        assert_eq!(
            classify("transport: Studio is offline (Mac mini isn't connected)"),
            Cause::Offline(Some("Studio".into()))
        );
        assert_eq!(
            classify("transport: peer dev_123: device is offline (no recent presence)"),
            Cause::Offline(None)
        );
        assert_eq!(
            classify("cannot reach device x: remote routing unavailable (offline)"),
            Cause::Offline(None)
        );
        assert_eq!(
            sentence("open the folder", &Cause::Offline(Some("Mac mini".into()))),
            "Couldn’t open the folder because Mac mini is offline."
        );
    }

    #[test]
    fn sign_in_and_permission() {
        assert_eq!(classify("transport: not signed in"), Cause::SignIn);
        assert_eq!(
            classify_rpc(&RpcError::Capability("pull_requests.authentication".into())),
            Cause::SignIn
        );
        assert_eq!(
            classify("write /x/y: Permission denied (os error 13)"),
            Cause::Permission
        );
        assert_eq!(classify("HTTP 403 Forbidden"), Cause::Permission);
    }

    #[test]
    fn a_missing_file_says_so() {
        assert_eq!(
            describe(
                "open the file",
                "open /x/y: No such file or directory (os error 2)"
            ),
            "Couldn’t open the file because it wasn’t found."
        );
    }

    #[test]
    fn a_taken_port_says_so() {
        assert_eq!(
            quiet(
                "listen for connections",
                "bind 0.0.0.0:7777: Address already in use (os error 48)"
            ),
            "Couldn’t listen for connections because another app is using that port."
        );
    }

    #[test]
    fn no_internet() {
        assert_eq!(
            classify("the edge is unreachable: error sending request for url"),
            Cause::NoInternet
        );
    }

    #[test]
    fn unknown_methods_mean_an_older_halterio() {
        assert_eq!(
            classify_rpc(&RpcError::UnknownMethod("SetFoo".into())),
            Cause::Outdated
        );
        assert_eq!(classify("unknown method: SetFoo"), Cause::Outdated);
        // An older paired host (a Cloud computer) that predates the method.
        assert_eq!(
            classify("forbidden: HiveFiles is not available to paired devices"),
            Cause::Outdated
        );
    }

    /// Over 240 characters it read "Try again", and the composer, which looks
    /// for it, never offered to connect the plan.
    #[test]
    fn an_agent_not_signed_in_on_a_cloud_computer_says_so() {
        use halterio_proto::cloud_chats;
        let refusal = cloud_chats::harness_refusal(
            halterio_proto::HarnessId::ClaudeCode,
            &[],
            "Cloud computer 2",
        )
        .unwrap();
        let shown = rpc("send the message", &RpcError::Failed(refusal));
        assert!(cloud_chats::needs_claude_plan(&shown), "{shown}");
        let shown = rpc(
            "send the message",
            &RpcError::Failed(cloud_chats::no_repository("demo", "Cloud computer")),
        );
        assert!(shown.contains("demo has no GitHub repository"), "{shown}");
    }

    #[test]
    fn engine_sentences_are_kept() {
        let boat = "Boat is at capacity right now. Try again in a few minutes";
        assert_eq!(
            classify_rpc(&RpcError::Failed(boat.into())),
            Cause::Readable(boat.into())
        );
        assert_eq!(
            rpc("start the Cloud computer", &RpcError::Failed(boat.into())),
            "Couldn’t start the Cloud computer. Boat is at capacity right now. Try again in a few minutes."
        );
        // A message that already says what failed is not prefixed again.
        assert_eq!(
            rpc(
                "stop",
                &RpcError::Failed("Couldn't stop: the agent is busy".into())
            ),
            "Couldn't stop: the agent is busy."
        );
    }

    #[test]
    fn internals_stay_in_the_log() {
        for raw in [
            "bad params: missing field `chatId`",
            "invalid type: string \"x\", expected u64 at line 1 column 5",
            "auth unavailable",
            "Io(Custom { kind: Other, error: \"x\" })",
        ] {
            assert_eq!(classify(raw), Cause::Other, "{raw}");
        }
        assert_eq!(classify_rpc(&RpcError::BadParams("x".into())), Cause::Other);
        // An older engine refusing a newer op is version skew, not a bug.
        assert_eq!(
            classify_rpc(&RpcError::BadParams(
                "unknown variant `setHiveBug`, expected one of `createChat`".into()
            )),
            Cause::Outdated
        );
        assert_eq!(
            describe("save the setting", "auth unavailable"),
            "Couldn’t save the setting. Details are in Halterio’s log."
        );
    }

    /// `crates/engine/src/terminals/shell_start.rs` says which program Windows
    /// refused, instead of "Halterio doesn’t have permission".
    #[test]
    fn a_terminal_windows_refused_names_the_step_and_program() {
        for (raw, shown) in [
            (
                r"Windows refused to start C:\Users\dana\AppData\Local\Microsoft\WindowsApps\pwsh.exe (access denied). Windows PowerShell didn’t start either. Choose another shell in Settings → General → Terminal.",
                r"Couldn’t run the action. Windows refused to start C:\Users\dana\AppData\Local\Microsoft\WindowsApps\pwsh.exe (access denied). Windows PowerShell didn’t start either. Choose another shell in Settings → General → Terminal.",
            ),
            (
                r"Windows refused to create the process group for C:\Windows\system32\cmd.exe (access denied).",
                r"Couldn’t run the action. Windows refused to create the process group for C:\Windows\system32\cmd.exe (access denied).",
            ),
        ] {
            assert_eq!(rpc("run the action", &RpcError::Failed(raw.into())), shown);
        }
    }

    #[test]
    fn a_windows_update_refusal_is_shown_as_written() {
        assert_eq!(
            describe(
                "install the update",
                halterio_update::WINDOWS_UPDATE_REPLACE_DENIED
            ),
            "Couldn't replace Halterio's program file. Restart your PC (or end halterio.exe in Task Manager) and try again. If it still fails, rerun the installer for your user account, not under Program Files."
        );
        assert_eq!(
            describe(
                "install the update",
                halterio_update::WINDOWS_UPDATE_NOT_WRITABLE
            ),
            halterio_update::WINDOWS_UPDATE_NOT_WRITABLE
        );
    }

    #[test]
    fn anyhow_chains_are_classified_whole() {
        let err = anyhow::anyhow!("Permission denied (os error 13)").context("write settings");
        assert_eq!(
            describe("save the setting", &err),
            "Couldn’t save the setting because Halterio doesn’t have permission."
        );
    }

    #[test]
    fn startup_failures_read_as_sentences() {
        assert_eq!(
            startup_failure(
                "another halterio engine is already running on /x (pid 4); quit it first"
            ),
            "Another copy of Halterio is using this profile. Quit it, then click Retry."
        );
        assert_eq!(
            startup_failure("store failed: database disk image is malformed"),
            "Halterio couldn’t start. Click Retry, or restart Halterio. Details are in Halterio’s log."
        );
        assert_eq!(
            startup_failure("create dir: Permission denied (os error 13)"),
            "Halterio couldn’t start because it doesn’t have permission to use its data folder. \
             Details are in Halterio’s log."
        );
    }

    #[test]
    fn missing_engine_messages_follow_the_connection() {
        assert_eq!(
            engine_unavailable_for(&ConnectionStatus::Connecting),
            STARTING
        );
        assert_eq!(
            engine_unavailable_for(&ConnectionStatus::Ready),
            RECONNECTING
        );
        assert_eq!(
            engine_unavailable_for(&ConnectionStatus::Failed("x".into())),
            STOPPED
        );
    }
}
