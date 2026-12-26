//! Where a "Cloud" chat runs (HC11, docs/design/cloud-computer.md §2): on one
//! of the person's Cloud computers, with that machine's own agent sign-ins,
//! never on a new machine. Shared by the engine (which places the chat) and
//! the app (whose composer lists the computer's agents before the send), so
//! both pick the same computer.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{HarnessId, WorktreeSpec};

/// No Cloud computer on the account. Only an agent's or a paired device's
/// Cloud chat says this: the person's own first Cloud chat sets one up, once
/// they agreed to it ([`FirstComputer`]).
pub const NO_CLOUD_COMPUTER: &str =
    "You don't have a Cloud computer yet. Add one in Settings → Cloud, then start the chat again.";

/// The sentence every refusal the app answers with "Connect Claude plan"
/// carries ([`needs_claude_plan`]): Claude Code can't run in Cloud yet, and a
/// Claude plan token in the vault (docs/design/agent-sign-in.md §3.6) would
/// let it run on every Cloud computer.
pub const CONNECT_CLAUDE_PLAN: &str =
    "Connect your Claude plan once and every Cloud computer uses it";

/// Claude Code picked for the person's first Cloud chat, with no Claude plan
/// or Anthropic key saved for Cloud and no computer anyone could have signed
/// in on yet. Refused before the computer is waited for, so the person signs
/// in while it is being set up.
pub const CLAUDE_PLAN_NEEDED: &str = "Claude Code needs your Claude plan in Cloud. Connect your Claude plan once and every Cloud computer uses it (Settings → Providers → Claude Code → Use my Claude plan), then send again.";

/// Whether `message` (as the send failed with it, maybe wrapped) is one the
/// app answers with "Connect Claude plan".
pub fn needs_claude_plan(message: &str) -> bool {
    message.contains(CONNECT_CLAUDE_PLAN)
}

/// This computer can't reach Cloud: it isn't signed in to Halterio, or the
/// account has no Cloud (`CloudComputers` answered `available: false`).
pub const CLOUD_UNAVAILABLE: &str =
    "Cloud isn't available on this computer. Sign in to Halterio here, then start the chat again.";

/// Cloud computers exist, but this computer isn't connected to any of them.
pub const CLOUD_COMPUTER_NOT_CONNECTED: &str = "This computer isn't connected to your Cloud computer yet. Connect it in Settings → Cloud, then start the chat again.";

/// The composer's Cloud row while there's no Cloud computer: the send sets
/// one up.
pub const ADD_CLOUD_COMPUTER_HINT: &str = "Set up when you send";

/// `createChat {cloud: true}`'s parameter that says the person agreed to
/// their first Cloud computer ([`FirstComputer`]). Without it a send that
/// finds no computer is refused with [`FIRST_COMPUTER_NEEDED`].
pub const FIRST_COMPUTER_PARAM: &str = "firstComputer";

/// What the person agreed to: this send may make their first Cloud computer,
/// which their cloud provider bills them for.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstComputer {
    /// The cloud provider they were told it is made at. `None` when the app
    /// couldn't name one: it goes to the account's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

/// The person's send found no Cloud computer, and nobody asked them about
/// making one: the app's list was out of date, or not read yet. The app asks
/// and sends again with [`FIRST_COMPUTER_PARAM`].
pub const FIRST_COMPUTER_NEEDED: &str = "You have no Cloud computer now. Sending can make one in your cloud provider account, which bills you for it, but only once you agree to that.";

/// Whether `message` (maybe wrapped) is [`FIRST_COMPUTER_NEEDED`].
pub fn needs_first_computer(message: &str) -> bool {
    message.contains(FIRST_COMPUTER_NEEDED)
}

/// The name the first-computer setup is serialized under, per engine: two
/// sends at once make one computer, not two.
pub const FIRST_COMPUTER_LOCK: &str = "first-cloud-computer";

/// A forwarded catalog read that may start an asleep Cloud computer
/// (`{wakeCloudComputer: true}`): the new-chat composer listing the agents of
/// the computer a Cloud chat goes to. Other reads never wake one.
pub const WAKE_CLOUD_COMPUTER_PARAM: &str = "wakeCloudComputer";

/// `ResolveCloudComputer`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudComputerTarget {
    /// The computer's engine device id (a paired Direct Link host).
    pub device_id: String,
    pub name: String,
    /// Agents that can run there now: signed in on the machine, or with an
    /// API key saved for Cloud. Empty when the machine wasn't asked (asleep
    /// and `wake: false`).
    #[serde(default)]
    pub ready_harnesses: Vec<HarnessId>,
}

/// What `createChat {cloud: true}` adds to its reply for a chat placed on a
/// Cloud computer: the computer's own project for the repository and the
/// worktree the chat's first run creates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudChatPlacement {
    pub device_id: String,
    /// The clone on the computer (the chat's folder until its worktree exists).
    pub cwd: String,
    /// The computer's project for the repository.
    pub space_id: String,
    /// A fresh `halterio/<name>` worktree of the clone, off the picked branch
    /// as just fetched.
    pub worktree: WorktreeSpec,
}

/// One Cloud computer as the picker sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerCandidate {
    pub device_id: String,
    pub name: String,
    /// Its Direct Link is up now (no wake needed).
    pub online: bool,
    /// Turns running on it now.
    pub running: usize,
    /// Its newest chat activity.
    pub last_used: Option<DateTime<Utc>>,
    /// It already has a clone of the repository the chat is for.
    pub has_repo: bool,
}

/// The computer a chat goes to: `named` (a device id, a unique id prefix of
/// 6+ characters, or a name, case-insensitive) when given; else the least
/// busy: online first, then one that has the repository, then fewest running
/// turns, then the one used last, then by name. `Err` says why none fits.
pub fn pick_computer<'a>(
    candidates: &'a [ComputerCandidate],
    named: Option<&str>,
) -> Result<&'a ComputerCandidate, String> {
    if candidates.is_empty() {
        return Err(NO_CLOUD_COMPUTER.into());
    }
    if let Some(named) = named.map(str::trim).filter(|n| !n.is_empty()) {
        if let Some(found) = candidates.iter().find(|c| c.device_id == named) {
            return Ok(found);
        }
        let by_name: Vec<_> = candidates
            .iter()
            .filter(|c| c.name.eq_ignore_ascii_case(named))
            .collect();
        if let [one] = by_name.as_slice() {
            return Ok(one);
        }
        let by_prefix: Vec<_> = candidates
            .iter()
            .filter(|c| named.len() >= 6 && c.device_id.starts_with(named))
            .collect();
        if let [one] = by_prefix.as_slice() {
            return Ok(one);
        }
        let names: Vec<&str> = candidates.iter().map(|c| c.name.as_str()).collect();
        return Err(format!(
            "{named:?} isn't one of your Cloud computers ({}).",
            names.join(", ")
        ));
    }
    Ok(candidates
        .iter()
        .min_by(|a, b| {
            (!a.online, !a.has_repo, a.running)
                .cmp(&(!b.online, !b.has_repo, b.running))
                // Newest use first.
                .then_with(|| b.last_used.cmp(&a.last_used))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.device_id.cmp(&b.device_id))
        })
        .expect("candidates is not empty"))
}

/// Refuse a chat whose agent can't run on the computer: `None` when
/// `harness` is in `ready`. Under the 240 characters past which the apps take
/// an error for a technical one and say only "Try again".
pub fn harness_refusal(harness: HarnessId, ready: &[HarnessId], computer: &str) -> Option<String> {
    if ready.contains(&harness) {
        return None;
    }
    let agent = crate::providers::provider_name(harness);
    if harness == HarnessId::ClaudeCode {
        // The phones read " isn't signed in on " and "Settings → Cloud".
        return Some(format!(
            "{agent} isn't signed in on {computer}. {CONNECT_CLAUDE_PLAN}, or sign in on it in Settings → Cloud or add an API key in Settings → Providers, then try again."
        ));
    }
    Some(format!(
        "{agent} isn't signed in on {computer}. Sign in once in Settings → Cloud, or in Settings → Providers with it picked, or add an API key there, then try again."
    ))
}

/// [`harness_refusal`] for an agent: it can't fix this itself.
pub fn harness_refusal_for_agent(
    harness: HarnessId,
    ready: &[HarnessId],
    computer: &str,
) -> Option<String> {
    harness_refusal(harness, ready, computer)
        .map(|refusal| format!("{refusal} An agent can't sign in for the person."))
}

/// A Cloud computer that is running but didn't answer.
pub fn unreachable(computer: &str) -> String {
    format!(
        "{computer} didn't answer. It may still be starting: try again in a moment, or check it in Settings → Cloud."
    )
}

/// A project that isn't a GitHub checkout, so the Cloud computer has nothing
/// to clone. Never starts with the project's name: most are lowercase, and the
/// apps show only what reads as a sentence. The phones read
/// " has no GitHub repository for ".
pub fn no_repository(project: &str, computer: &str) -> String {
    format!(
        "Couldn\u{2019}t start the chat: {project} has no GitHub repository for {computer} to clone."
    )
}

/// Why a Cloud computer couldn't clone `repo`, for the person. `error` is the
/// computer's own answer. Git asking for a username with nothing said about
/// GitHub access means the computer never asked the vault: its Halterio is
/// older than Cloud chats with a repository, or it has no vault identity yet.
/// Both are fixed by a start, which updates it and enrolls it.
pub fn clone_refusal(computer: &str, repo: &str, error: &str) -> String {
    let error = error.trim();
    let unauthenticated = [
        "could not read Username",
        "terminal prompts disabled",
        "Authentication failed",
    ]
    .iter()
    .any(|sign| error.contains(sign));
    if unauthenticated && !error.contains("no GitHub access") {
        return format!(
            "{computer} can't reach {repo} on GitHub yet. Stop it and start it again in Settings → Cloud (a start updates it and gives it access to your repositories), then start the chat again."
        );
    }
    format!("{computer} couldn't clone {repo}: {error}")
}

/// The ref a Cloud chat's worktree starts from in the computer's clone,
/// right after a fetch: the picked branch as GitHub has it, else the
/// repository's default branch.
pub fn worktree_base(branch: Option<&str>) -> String {
    match branch.map(str::trim).filter(|b| !b.is_empty()) {
        Some(branch) => format!("origin/{branch}"),
        None => "origin/HEAD".into(),
    }
}

/// `owner/name` of a github.com clone URL (`https://github.com/o/n(.git)`,
/// `git@github.com:o/n.git`), else `None`.
pub fn github_full_name(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))?;
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, name) = rest.split_once('/')?;
    let valid = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (valid(owner) && valid(name)).then(|| format!("{owner}/{name}"))
}

/// `https://github.com/{owner/name}.git`, for an `owner/name` that is one.
pub fn github_clone_url(full_name: &str) -> Option<String> {
    let (owner, name) = full_name.trim().split_once('/')?;
    let valid = |part: &str| {
        !part.is_empty()
            && !part.starts_with('.')
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (valid(owner) && valid(name)).then(|| format!("https://github.com/{owner}/{name}.git"))
}

/// A Cloud chat on a GitHub repository the person has no project for
/// (`createChat {githubRepo}`), when GitHub isn't connected for Cloud.
pub fn github_not_connected(repo: &str) -> String {
    format!(
        "Couldn\u{2019}t open {repo}: GitHub isn\u{2019}t connected. Connect it in Settings \u{2192} Cloud, then try again."
    )
}

/// The Halterio GitHub App's installation doesn't reach `repo`.
pub fn github_unreachable(repo: &str) -> String {
    format!(
        "Couldn\u{2019}t open {repo}: the Halterio GitHub App can\u{2019}t reach it. Add the repository to the app\u{2019}s installation on GitHub, then try again."
    )
}

/// What a Cloud chat does about its computer's state before it can be
/// placed (docs/design/cloud-computer.md §2): a computer that isn't up yet is
/// a valid target, and only a failed or departing one, or its cloud provider
/// saying no (the edge refuses the start), refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BringUp {
    /// Running: dial it.
    Ready,
    /// Stopped (asleep): start it, then wait.
    Start,
    /// A lifecycle step is in flight (`provisioning`, `starting`,
    /// `updating`, `stopping`): wait for it to settle.
    Wait,
    /// `error` or `deleting`: refuse, with [`computer_refusal`].
    Refuse,
}

/// [`BringUp`] for a computer's `state`. An unknown state waits: the edge
/// may know steps this build doesn't.
pub fn bring_up(state: &str) -> BringUp {
    match state {
        "ready" => BringUp::Ready,
        "stopped" => BringUp::Start,
        "error" | "deleting" => BringUp::Refuse,
        _ => BringUp::Wait,
    }
}

/// Why a chat can't go to a computer in `state` (`error`, `deleting`).
pub fn computer_refusal(name: &str, state: &str, error: Option<&str>) -> String {
    match state {
        "deleting" => format!("Couldn\u{2019}t start the chat: {name} is being deleted."),
        _ => match error.map(str::trim).filter(|e| !e.is_empty()) {
            Some(error) => format!(
                "Couldn\u{2019}t start {name}: {error}. Check it in Settings \u{2192} Cloud, then try again."
            ),
            None => format!(
                "Couldn\u{2019}t start {name}. Check it in Settings \u{2192} Cloud, then try again."
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_without_a_repository_reads_as_a_sentence() {
        assert_eq!(
            no_repository("demo", "Cloud computer"),
            "Couldn\u{2019}t start the chat: demo has no GitHub repository for Cloud computer to clone."
        );
    }

    #[test]
    fn only_a_failed_or_departing_computer_refuses_a_chat() {
        assert_eq!(bring_up("ready"), BringUp::Ready);
        assert_eq!(bring_up("stopped"), BringUp::Start);
        for state in ["provisioning", "starting", "updating", "stopping", "new"] {
            assert_eq!(bring_up(state), BringUp::Wait, "{state}");
        }
        assert_eq!(bring_up("error"), BringUp::Refuse);
        assert_eq!(bring_up("deleting"), BringUp::Refuse);
        let refusal = computer_refusal("Cloud computer", "error", Some("boat said no"));
        assert!(refusal.starts_with("Couldn\u{2019}t start Cloud computer: boat said no."));
        assert!(github_unreachable("acme/app").starts_with("Couldn\u{2019}t open acme/app"));
    }

    fn computer(id: &str, name: &str) -> ComputerCandidate {
        ComputerCandidate {
            device_id: id.into(),
            name: name.into(),
            online: true,
            running: 0,
            last_used: None,
            has_repo: false,
        }
    }

    #[test]
    fn a_clone_with_no_github_access_says_to_restart_the_computer() {
        let old = clone_refusal(
            "Cloud computer",
            "acme/app",
            "git: Cloning into '/home/user/.halterio/repos/app'...\nfatal: could not read Username for 'https://github.com': No such device or address",
        );
        assert!(old.contains("Settings → Cloud"), "{old}");
        assert!(!old.contains("fatal"), "{old}");
        // The vault answered: its reason is what the person needs.
        let refused = clone_refusal(
            "Cloud computer",
            "acme/app",
            "git: fatal: could not read Username for 'https://github.com' (no GitHub access: GitHub isn't connected)",
        );
        assert!(refused.contains("GitHub isn't connected"), "{refused}");
        let other = clone_refusal("Cloud computer", "acme/app", "disk full");
        assert_eq!(other, "Cloud computer couldn't clone acme/app: disk full");
    }

    #[test]
    fn no_computer_says_where_to_add_one() {
        let err = pick_computer(&[], None).unwrap_err();
        assert!(err.contains("Settings → Cloud"), "{err}");
    }

    #[test]
    fn a_named_computer_is_found_by_id_name_or_prefix() {
        let list = [
            computer("dev-aaaaaaaa", "Cloud computer"),
            computer("dev-bbbbbbbb", "Cloud computer 2"),
        ];
        assert_eq!(
            pick_computer(&list, Some("dev-bbbbbbbb")).unwrap().name,
            "Cloud computer 2"
        );
        assert_eq!(
            pick_computer(&list, Some("cloud COMPUTER"))
                .unwrap()
                .device_id,
            "dev-aaaaaaaa"
        );
        assert_eq!(
            pick_computer(&list, Some("dev-bbb")).unwrap().device_id,
            "dev-bbbbbbbb"
        );
        // Too short to be a prefix, and ambiguous anyway.
        let err = pick_computer(&list, Some("dev")).unwrap_err();
        assert!(err.contains("Cloud computer 2"), "{err}");
    }

    #[test]
    fn the_least_busy_online_computer_wins() {
        let now = Utc::now();
        let mut a = computer("a", "A");
        let mut b = computer("b", "B");
        let mut c = computer("c", "C");
        a.running = 2;
        b.running = 1;
        c.online = false;
        assert_eq!(
            pick_computer(&[a.clone(), b.clone(), c.clone()], None)
                .unwrap()
                .device_id,
            "b"
        );
        // Same load: the one used last.
        a.running = 1;
        a.last_used = Some(now);
        b.last_used = Some(now - chrono::Duration::minutes(5));
        assert_eq!(
            pick_computer(&[a.clone(), b.clone(), c.clone()], None)
                .unwrap()
                .device_id,
            "a"
        );
        // One that already has the repository beats a busier fresh one.
        b.has_repo = true;
        b.running = 3;
        assert_eq!(
            pick_computer(&[a.clone(), b.clone(), c.clone()], None)
                .unwrap()
                .device_id,
            "b"
        );
        // Nothing online: the one used last is woken.
        a.online = false;
        b.online = false;
        b.has_repo = false;
        c.last_used = Some(now + chrono::Duration::minutes(1));
        assert_eq!(pick_computer(&[a, b, c], None).unwrap().device_id, "c");
    }

    #[test]
    fn a_harness_without_a_sign_in_is_refused_with_what_to_do() {
        assert!(
            harness_refusal(
                HarnessId::ClaudeCode,
                &[HarnessId::ClaudeCode],
                "Cloud computer"
            )
            .is_none()
        );
        let refusal =
            harness_refusal(HarnessId::Codex, &[HarnessId::ClaudeCode], "Cloud computer").unwrap();
        assert!(
            refusal.contains("Codex") && refusal.contains("Settings → Providers"),
            "{refusal}"
        );
        // Codex has no plan for Cloud: no "Connect Claude plan" there.
        assert!(!needs_claude_plan(&refusal), "{refusal}");
    }

    #[test]
    fn claude_code_without_a_sign_in_is_offered_the_claude_plan() {
        let refusal =
            harness_refusal(HarnessId::ClaudeCode, &[HarnessId::Codex], "Cloud computer").unwrap();
        assert!(needs_claude_plan(&refusal), "{refusal}");
        // What the phones match a sign-in refusal by.
        assert!(
            refusal.contains(" isn't signed in on ") && refusal.contains("Settings → Cloud"),
            "{refusal}"
        );
        assert!(needs_claude_plan(CLAUDE_PLAN_NEEDED));
        assert!(needs_claude_plan(&format!(
            "Couldn’t send: {CLAUDE_PLAN_NEEDED}"
        )));
        assert!(!needs_claude_plan(NO_CLOUD_COMPUTER));
    }

    #[test]
    fn a_sign_in_refusal_is_short_enough_to_be_shown() {
        // Longer, and the apps say only "Try again" (user_error.rs, the web's
        // errors.ts), so no "Connect Claude plan" either.
        let name = "Ada's build machine in Frankfurt";
        for harness in [HarnessId::ClaudeCode, HarnessId::Codex, HarnessId::Opencode] {
            let refusal = harness_refusal(harness, &[], name).unwrap();
            assert!(refusal.chars().count() <= 240, "{refusal}");
            let agent = harness_refusal_for_agent(harness, &[], name).unwrap();
            assert_eq!(
                agent,
                format!("{refusal} An agent can't sign in for the person.")
            );
        }
    }

    #[test]
    fn a_send_nobody_agreed_to_a_computer_for_is_told_apart() {
        let wrapped = format!("Couldn’t send: {FIRST_COMPUTER_NEEDED}");
        assert!(needs_first_computer(&wrapped));
        assert!(!needs_first_computer(NO_CLOUD_COMPUTER));
        // Not a provider's refusal, nor the agent's own account, nor a retry.
        assert_eq!(crate::cloud_provider_problem(&wrapped), None);
        assert!(!needs_claude_plan(&wrapped));
        assert_eq!(crate::run_errors::provider_problem(&wrapped), None);
        assert_eq!(crate::turn_retry::transient_cause(&wrapped), None);
    }

    #[test]
    fn worktrees_start_from_the_fetched_branch() {
        assert_eq!(worktree_base(Some("feature/x")), "origin/feature/x");
        assert_eq!(worktree_base(Some(" ")), "origin/HEAD");
        assert_eq!(worktree_base(None), "origin/HEAD");
    }

    #[test]
    fn clone_urls_only_for_plain_owner_name() {
        assert_eq!(
            github_clone_url("acme/app").as_deref(),
            Some("https://github.com/acme/app.git")
        );
        assert_eq!(
            github_clone_url("acme/app.js").as_deref(),
            Some("https://github.com/acme/app.js.git")
        );
        assert!(github_clone_url("acme").is_none());
        assert!(github_clone_url("acme/../x").is_none());
        assert!(github_clone_url("acme/a b").is_none());
        assert!(github_clone_url("--upload-pack=x/y").is_none());
    }
}
