//! What a run's error means for the person reading it: the provider needs a
//! sign-in, its usage limit was reached, or something else. Both the desktop
//! and the phone read the same error text the harnesses and engine write, and
//! offer the same fix (signing in to that provider) for the first two.

/// A provider-side reason a turn couldn't run that signing in can fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderProblem {
    /// Not signed in, signed out, or a dead/expired login.
    SignedOut,
    /// The account's usage or rate limit was hit (another account helps).
    LimitReached,
}

impl ProviderProblem {
    /// The button that fixes it.
    pub fn action_label(self) -> &'static str {
        "Sign in"
    }
}

const SIGNED_OUT: &[&str] = &[
    "isn't signed in",
    "is not signed in",
    "not signed in",
    "not logged in",
    "please run /login",
    "run `claude login`",
    "run codex login",
    "authentication failed",
    "authentication_error",
    "sign in to claude again",
    "sign in again",
    "log in again",
    "invalid api key",
    "invalid x-api-key",
    "oauth token has expired",
    "token has expired",
    "token expired",
    "refresh token",
    "unauthorized",
    "http 401",
    "status 401",
    "(401)",
    "401 ",
    "logged out",
    // ACP agents (Antigravity, Grok, Devin, Cursor) refusing an unauthenticated
    // session, and multi-provider agents with no provider set up yet.
    "authentication required",
    "no authentication method",
    "auth_required",
    "login required",
    "please log in",
    "please login",
    "please sign in",
    "not authenticated",
    "unauthenticated",
    "no api key",
    "missing api key",
    "hermes auth add",
    "hermes setup",
];

const LIMIT_REACHED: &[&str] = &[
    "usage limit",
    "limit reached",
    "rate limit",
    "rate-limit",
    "you've hit your",
    "you have hit your",
    "hit your limit",
    "quota",
    "http 429",
    "status 429",
    "(429)",
    "too many requests",
];

/// The problem `message` reports, if signing in can fix it.
pub fn provider_problem(message: &str) -> Option<ProviderProblem> {
    let text = message.to_ascii_lowercase();
    // A cloud provider's refusal quotes it (`cloud_providers`), and credits
    // were Halterio's: neither is about the agent's own account.
    if ["cloud provider", "out of credits", "cloud credits"]
        .iter()
        .any(|needle| text.contains(needle))
    {
        return None;
    }
    if SIGNED_OUT.iter().any(|needle| text.contains(needle)) {
        return Some(ProviderProblem::SignedOut);
    }
    if LIMIT_REACHED.iter().any(|needle| text.contains(needle)) {
        return Some(ProviderProblem::LimitReached);
    }
    None
}

/// A harness process dying, with whatever it last printed
/// (`halterio_harness::crash_message`): the words in that stderr tail aren't
/// the provider's, so they say nothing about a limit.
pub fn is_crash_report(message: &str) -> bool {
    message.contains(" exited unexpectedly (")
}

/// What a session's run said about the access level it asked for (DAN-118):
/// its agent can't hold that level on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelProblem {
    /// The run was refused, and the person may run it at another level:
    /// the error card offers Full access.
    Refused,
    /// The host ran it with Full access by itself, as [`FullAccessBy`] says:
    /// a notice, not an error.
    FellBack,
}

/// The `ui-settings.json` key for what a host does when a run's agent can't
/// hold its level: [`UNHELD_ASK`] (absent means this) or
/// [`UNHELD_FULL_ACCESS`]. Device-local, read by the engine at each run.
pub const UNHELD_ACCESS_SETTING: &str = "unheldAccess";
pub const UNHELD_ASK: &str = "ask";
pub const UNHELD_FULL_ACCESS: &str = "fullAccess";

/// The refusal's wording ([`level_refused`]): the engine writes it, the
/// apps recognize it. Refusals for a session held to its level (an
/// automation, or a held agent's) say something else, and get no button.
pub const LEVEL_REFUSED_MARK: &str = ", so this session can’t run with ";
/// The fallback notice's opening ([`level_fell_back`]).
pub const LEVEL_FELL_BACK_MARK: &str = "Ran with Full access: ";

/// The sentence a refusal or fallback gives for `mode` ("Read only" or
/// "Can edit"): `cause` is why the agent can't hold it ("Cursor doesn’t
/// enforce a sandbox").
pub fn level_refused(cause: &str, mode: &str, alternatives: &[&str]) -> String {
    let others = match alternatives {
        [] => String::new(),
        [one] => format!(", or switch it to {one}"),
        [rest @ .., last] => format!(", or switch it to {} or {last}", rest.join(", ")),
    };
    format!(
        "{cause}{LEVEL_REFUSED_MARK}{mode}: the agent would have full access. \
         Run it with Full access{others}."
    )
}

/// Who chose Full access for a run whose agent can't hold its level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullAccessBy {
    /// Settings ([`UNHELD_ACCESS_SETTING`]).
    Settings,
    /// The person, on the automation (DAN-120).
    Automation,
    /// The session that started this one runs with Full access itself, so
    /// this one has nothing it doesn't (DAN-120).
    Parent,
}

/// The notice a run gets when the host ran it with Full access in place of
/// `mode`, as `by` chose.
pub fn level_fell_back(cause: &str, mode: &str, by: FullAccessBy) -> String {
    let why = match by {
        FullAccessBy::Settings => "Settings → General → Side chats changes this.",
        FullAccessBy::Automation => "You chose this on its automation.",
        FullAccessBy::Parent => {
            "The session that started it has Full access too. It was told to stay within what \
             was asked, but nothing enforces that."
        }
    };
    format!("{LEVEL_FELL_BACK_MARK}{cause}, so this session couldn’t run with {mode}. {why}")
}

/// A level that isn't Full access, as the pickers name it.
pub fn level_mode(level: crate::SandboxLevel) -> &'static str {
    match level {
        crate::SandboxLevel::ReadOnly => "Read only",
        _ => "Can edit",
    }
}

/// Why an agent can't hold a level on a computer. Claude Code and Codex hold
/// one on macOS and Linux, but their sandboxes don't run on Windows.
pub fn unheld_cause(harness: crate::HarnessId, name: &str, windows: bool) -> String {
    match harness {
        crate::HarnessId::ClaudeCode | crate::HarnessId::Codex if windows => {
            format!("{name}’s sandbox doesn’t run on Windows")
        }
        _ => format!("{name} doesn’t enforce a sandbox"),
    }
}

/// Whether `message` is a run's level refusal or fallback notice.
pub fn level_problem(message: &str) -> Option<LevelProblem> {
    if message.starts_with(LEVEL_FELL_BACK_MARK) {
        return Some(LevelProblem::FellBack);
    }
    // An older engine's wording carried the same clause after a
    // "harness protocol error: " prefix.
    message
        .contains(LEVEL_REFUSED_MARK)
        .then_some(LevelProblem::Refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_errors_the_harnesses_and_engine_write() {
        for signed_out in [
            "Claude Code isn't signed in on this Cloud machine. Run `claude auth login` in its terminal, or add an Anthropic API key in Settings → Providers → Cloud, then send again.",
            "Codex isn't signed in on this Cloud machine. Run `codex login` in its terminal, or add an OpenAI API key in Settings → Providers → Cloud, then send again.",
            "Authentication failed — sign in to Claude again.",
            "Invalid API key · Please run /login",
            "OAuth token has expired. Please obtain a new token or refresh your existing token.",
            "Not logged in · Please run /login",
            "harness protocol error: session/new: Authentication required (code -32000): {\"message\":\"No authentication method selected.\"}",
            "Authentication required. Please run 'agent login' first.",
            "No API key found for anthropic.",
            "Run 'hermes setup' to configure API keys",
        ] {
            assert_eq!(
                provider_problem(signed_out),
                Some(ProviderProblem::SignedOut),
                "{signed_out}"
            );
        }
        for limited in [
            "Claude usage limit reached — try again after the limit resets.",
            "Claude 5-hour limit reached — the turn was blocked. Try again after it resets.",
            "You've hit your usage limit. Upgrade to Pro or try again later.",
            "429 Too Many Requests",
        ] {
            assert_eq!(
                provider_problem(limited),
                Some(ProviderProblem::LimitReached),
                "{limited}"
            );
        }
        for other in [
            "Claude is overloaded right now — try again shortly.",
            "The selected model isn't available.",
            "You're out of Cloud credits. Add credits to keep going.",
            "Harness exited with status 1",
            "Listening on port 4012",
        ] {
            assert_eq!(provider_problem(other), None, "{other}");
        }
    }

    #[test]
    fn reads_level_refusals_and_fallbacks() {
        let refused = level_refused(
            "Claude Code’s sandbox doesn’t run on Windows",
            "Read only",
            &[],
        );
        assert_eq!(
            refused,
            "Claude Code’s sandbox doesn’t run on Windows, so this session can’t run with \
             Read only: the agent would have full access. Run it with Full access."
        );
        assert_eq!(level_problem(&refused), Some(LevelProblem::Refused));
        let cursor = level_refused(
            "Cursor doesn’t enforce a sandbox",
            "Can edit",
            &["Claude Code", "Codex"],
        );
        assert!(cursor.ends_with("Run it with Full access, or switch it to Claude Code or Codex."));
        // What engines before DAN-118 wrote.
        let old = "harness protocol error: Claude Code doesn’t enforce a sandbox, so this \
                   session can’t run with Read only: the agent would have full access. Choose \
                   Full access, or use Claude Code or Codex.";
        assert_eq!(level_problem(old), Some(LevelProblem::Refused));
        assert_eq!(provider_problem(&refused), None);
        for by in [
            FullAccessBy::Settings,
            FullAccessBy::Automation,
            FullAccessBy::Parent,
        ] {
            let fell_back = level_fell_back("Cursor doesn’t enforce a sandbox", "Read only", by);
            assert_eq!(level_problem(&fell_back), Some(LevelProblem::FellBack));
            assert_eq!(provider_problem(&fell_back), None);
        }
        for other in [
            "A Read only or Can edit session can only start and run sessions on its own agent",
            "Cursor doesn’t enforce a sandbox, and this session is held to Read only, so it \
             can’t run on it.",
        ] {
            assert_eq!(level_problem(other), None, "{other}");
        }
    }
}
