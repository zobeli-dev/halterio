//! The session card's git row, under the branch: the one thing to do with
//! the checkout now (Commit & push its changes, Pull what its remote has,
//! Push what it has committed), and a chevron listing Pull, Commit, Push and
//! Create PR. A clean checkout level with its remote shows no row.
//!
//! The host answers `GetCheckoutUpstream` (behind / ahead, fetching at most
//! every [`FETCH_EVERY`] while the card shows) and runs `PullCheckout`
//! (fast-forward only). Commit, and Push or Create PR with uncommitted
//! changes, open the Changes pane's commit dialog over the checkout; Push and
//! Create PR on a clean tree send what is committed straight away. Before
//! the first send, on the canvas, the same row acts on the checkout the
//! draft will run in, by folder.

use std::time::{Duration, Instant};

use halterio_proto::commit_checkout::{
    CheckoutUpstream, CommitFollowUp, PullCheckoutOutcome, is_default_branch_name,
};

use super::*;
use crate::changes::CommitWorkingTreeRequest;

/// How often the card re-reads the counts while it shows.
const POLL: Duration = Duration::from_secs(20);
/// How often those reads fetch the remote first.
const FETCH_EVERY: Duration = Duration::from_secs(3 * 60);

/// The checkout the row acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GitTarget {
    /// The open chat; `None` on the canvas, which names the folder.
    pub chat_id: Option<String>,
    /// The checkout's host when it isn't this device.
    pub target_device_id: Option<String>,
    pub cwd: String,
    /// The branch the card shows, until the host says.
    pub branch: Option<String>,
}

#[derive(Default)]
pub(super) struct SessionGit {
    /// The host and folder the poll reads.
    key: Option<(Option<String>, String)>,
    /// Re-read now, keeping the counts shown meanwhile.
    stale: bool,
    status: Option<CheckoutUpstream>,
    /// What runs ("Pulling…"): the row says so and takes no clicks.
    busy: Option<&'static str>,
    expanded: bool,
    _poll: Option<Task<()>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GitAction {
    Pull,
    Commit,
    CommitAndPush,
    Push,
    CreatePr,
}

impl GitAction {
    fn label(self) -> &'static str {
        match self {
            Self::Pull => "Pull",
            Self::Commit => "Commit",
            Self::CommitAndPush => "Commit & push",
            Self::Push => "Push",
            Self::CreatePr => "Create PR",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Self::Pull => icons::CLOUD_DOWNLOAD,
            Self::Commit => icons::GIT_COMMIT,
            Self::CommitAndPush | Self::Push => icons::CLOUD_UPLOAD,
            Self::CreatePr => icons::PULL_REQUEST,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Pull => "pull",
            Self::Commit => "commit",
            Self::CommitAndPush => "commit-push",
            Self::Push => "push",
            Self::CreatePr => "create-pr",
        }
    }
}

/// What the row knows about the checkout.
#[derive(Debug, Clone, Copy)]
struct GitFacts<'a> {
    dirty: bool,
    status: Option<&'a CheckoutUpstream>,
    branch: Option<&'a str>,
}

impl GitFacts<'_> {
    fn behind(&self) -> u32 {
        self.status.map_or(0, |status| status.behind)
    }

    fn ahead(&self) -> u32 {
        self.status.map_or(0, |status| status.ahead)
    }

    /// Halterio won't push this branch: the host says, else by name.
    fn push_refused(&self) -> bool {
        match self.status {
            Some(status) => status.push_refused || status.branch.is_none(),
            None => self.branch.is_none_or(is_default_branch_name),
        }
    }
}

/// The row's main action; `None` hides the row.
fn primary_action(facts: &GitFacts) -> Option<GitAction> {
    if facts.dirty {
        return Some(if facts.push_refused() {
            GitAction::Commit
        } else {
            GitAction::CommitAndPush
        });
    }
    if facts.behind() > 0 {
        return Some(GitAction::Pull);
    }
    (facts.ahead() > 0 && !facts.push_refused()).then_some(GitAction::Push)
}

/// The chevron's list: each action, a count beside it, and why it's off.
fn menu_actions(facts: &GitFacts) -> Vec<(GitAction, Option<String>, Option<String>)> {
    let branch = facts
        .status
        .and_then(|status| status.branch.as_deref())
        .or(facts.branch)
        .unwrap_or("this branch");
    let refused = facts.push_refused().then(|| match facts.status {
        Some(status) if status.branch.is_none() => {
            "HEAD is detached, so there is no branch to push".to_owned()
        }
        _ => format!("Halterio never pushes {branch}"),
    });
    let upstream = facts.status.and_then(|status| status.upstream.as_deref());
    let pull_off = match (upstream, facts.behind()) {
        (None, _) => Some(format!("{branch} has no upstream to pull from")),
        (Some(upstream), 0) => Some(format!("Up to date with {upstream}")),
        _ => None,
    };
    let push_off = refused
        .clone()
        .or_else(|| (!facts.dirty && facts.ahead() == 0).then(|| "Nothing to push".to_owned()));
    vec![
        (
            GitAction::Pull,
            (facts.behind() > 0).then(|| format!("↓{}", facts.behind())),
            pull_off,
        ),
        (
            GitAction::Commit,
            None,
            (!facts.dirty).then(|| "Nothing to commit".to_owned()),
        ),
        (
            GitAction::Push,
            (facts.ahead() > 0).then(|| format!("↑{}", facts.ahead())),
            push_off,
        ),
        (GitAction::CreatePr, None, refused),
    ]
}

/// The count beside the main action: what Pull or Push moves.
fn primary_detail(action: GitAction, facts: &GitFacts) -> Option<String> {
    match action {
        GitAction::Pull => Some(format!("↓{}", facts.behind())),
        GitAction::Push => Some(format!("↑{}", facts.ahead())),
        _ => None,
    }
}

/// A finished pull, as a toast.
fn pull_copy(outcome: &PullCheckoutOutcome) -> String {
    match outcome.commits {
        0 => format!("{} is already up to date", outcome.branch),
        1 => format!("Pulled 1 commit from {}", outcome.upstream),
        n => format!("Pulled {n} commits from {}", outcome.upstream),
    }
}

impl Shell {
    /// Start reading `target`'s counts (idempotent per host and folder),
    /// again every [`POLL`] while the card shows.
    fn ensure_session_git(&mut self, target: &GitTarget, cx: &mut Context<Self>) {
        let key = (target.target_device_id.clone(), target.cwd.clone());
        if self.session_git.key.as_ref() == Some(&key) && !self.session_git.stale {
            return;
        }
        // Engine still booting: the next render retries.
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        if self.session_git.key.as_ref() != Some(&key) {
            self.session_git.status = None;
            self.session_git.expanded = false;
            self.session_git.busy = None;
        }
        self.session_git.key = Some(key.clone());
        self.session_git.stale = false;
        self.session_git._poll = Some(cx.spawn(async move |this, cx| {
            let mut fetched: Option<Instant> = None;
            loop {
                let fetch = fetched.is_none_or(|at| at.elapsed() >= FETCH_EVERY);
                let mut params = serde_json::json!({ "cwd": key.1, "fetch": fetch });
                if let Some(target) = &key.0 {
                    params["targetDeviceId"] = target.clone().into();
                }
                let reply = engine
                    .client()
                    .call_as::<CheckoutUpstream>(methods::GET_CHECKOUT_UPSTREAM, params)
                    .await;
                if fetch {
                    fetched = Some(Instant::now());
                }
                let alive = this.update(cx, |this, cx| {
                    // An older host without the method: no Pull, no counts.
                    let status = reply
                        .inspect_err(|error| tracing::debug!(%error, "session git status"))
                        .ok();
                    if this.session_git.status != status {
                        this.session_git.status = status;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }

    /// Re-read the counts now (after a commit, push or pull).
    pub(super) fn refresh_session_git(&mut self, cx: &mut Context<Self>) {
        self.session_git.stale = true;
        cx.notify();
    }

    pub(super) fn set_session_git_busy(&mut self, busy: Option<&'static str>) {
        self.session_git.busy = busy;
    }

    /// Stop reading: nothing shows the row.
    pub(super) fn release_session_git(&mut self) {
        self.session_git = SessionGit::default();
    }

    /// The git row and, while its chevron is open, the list under it.
    pub(super) fn session_info_git_rows(
        &mut self,
        target: GitTarget,
        dirty: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.ensure_session_git(&target, cx);
        let status = self.session_git.status.clone();
        let facts = GitFacts {
            dirty,
            status: status.as_ref(),
            branch: target.branch.as_deref(),
        };
        let busy = self.session_git.busy;
        let expanded = self.session_git.expanded;
        let primary = primary_action(&facts);
        if primary.is_none() && !expanded && busy.is_none() {
            return Vec::new();
        }
        let (glyph, label, detail) = match (busy, primary) {
            (Some(busy), _) => (icons::REFRESH, busy.to_owned(), None),
            (None, Some(action)) => (
                action.glyph(),
                action.label().to_owned(),
                primary_detail(action, &facts),
            ),
            (None, None) => (icons::GIT_BRANCH, "Up to date".to_owned(), None),
        };
        let count = |text: String| {
            div()
                .flex_none()
                .font_family(theme.font_mono.clone())
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(SharedString::from(text))
        };
        let mut row = popover::picker_row(theme, false, false, "session-info-git")
            .id("session-info-git")
            .debug_selector(|| "session-info-git".into())
            .child(popover::picker_icon_slot(
                icon(glyph)
                    .size(px(15.0))
                    .text_color(theme.text_muted)
                    .into_any_element(),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(label)),
            )
            .children(detail.map(count));
        match (busy, primary) {
            (None, Some(action)) => {
                let target = target.clone();
                row = row.on_click(cx.listener(move |this, _, _, cx| {
                    this.session_git.expanded = false;
                    this.close_session_info_overlay(cx);
                    this.run_git_action(action, target.clone(), cx);
                }));
            }
            _ => row = row.opacity(0.6).cursor_default(),
        }
        let row = row.child(
            div()
                .id("session-info-git-more")
                .debug_selector(|| "session-info-git-more".into())
                .size(px(22.0))
                .mr(px(-4.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .cursor_pointer()
                .hover(|style| style.bg(crate::theme::ink(0.08)))
                .role(gpui::Role::Button)
                .aria_label("More git actions")
                .tooltip(crate::settings::widgets::text_tooltip("More git actions"))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.session_git.expanded = !this.session_git.expanded;
                    cx.notify();
                }))
                .child(
                    icon(if expanded {
                        icons::ALT_ARROW_UP
                    } else {
                        icons::ALT_ARROW_DOWN
                    })
                    .size(px(14.0))
                    .text_color(theme.text_muted),
                ),
        );
        let mut rows = vec![row.into_any_element()];
        if expanded {
            let mut list = div()
                .id("session-info-git-list")
                .debug_selector(|| "session-info-git-list".into())
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p(px(4.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme.border)
                .bg(crate::theme::ink(0.03));
            for (action, detail, off) in menu_actions(&facts) {
                let id = SharedString::from(format!("session-info-git-{}", action.key()));
                let enabled = off.is_none() && busy.is_none();
                let target = target.clone();
                let item = popover::picker_row(theme, false, false, id.clone())
                    .id(id.clone())
                    .debug_selector(move || id.to_string())
                    .child(popover::picker_icon_slot(
                        icon(action.glyph())
                            .size(px(15.0))
                            .text_color(theme.text_muted)
                            .into_any_element(),
                    ))
                    .child(div().flex_1().min_w_0().truncate().child(action.label()))
                    .children(detail.map(count))
                    .when_some(off, |item, off| {
                        item.opacity(0.45)
                            .cursor_default()
                            .tooltip(crate::settings::widgets::text_tooltip(off))
                    })
                    .when(enabled, |item| {
                        item.on_click(cx.listener(move |this, _, _, cx| {
                            this.session_git.expanded = false;
                            this.close_session_info_overlay(cx);
                            this.run_git_action(action, target.clone(), cx);
                        }))
                    });
                list = list.child(item);
            }
            rows.push(list.into_any_element());
        }
        rows
    }

    fn run_git_action(&mut self, action: GitAction, target: GitTarget, cx: &mut Context<Self>) {
        if self.session_git.busy.is_some() {
            return;
        }
        match action {
            GitAction::Pull => self.pull_session_checkout(target, cx),
            GitAction::Commit | GitAction::CommitAndPush => {
                self.commit_session_checkout(target, None, cx)
            }
            GitAction::Push => self.commit_session_checkout(target, Some(CommitFollowUp::Push), cx),
            GitAction::CreatePr => {
                self.commit_session_checkout(target, Some(CommitFollowUp::PullRequest), cx)
            }
        }
    }

    /// `PullCheckout` on the row's checkout; the result is a toast.
    fn pull_session_checkout(&mut self, target: GitTarget, cx: &mut Context<Self>) {
        use crate::toast::{self, ToastKind};
        let Some(checkout_id) = self
            .session_git
            .status
            .as_ref()
            .map(|status| status.checkout_id.clone())
        else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_notice(ToastKind::Error, message, cx);
            return;
        };
        let mut params = serde_json::json!({ "cwd": target.cwd, "checkoutId": checkout_id });
        if let Some(device) = &target.target_device_id {
            params["targetDeviceId"] = device.clone().into();
        }
        self.session_git.busy = Some("Pulling…");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = engine
                .client()
                .call_as::<PullCheckoutOutcome>(methods::PULL_CHECKOUT, params)
                .await;
            this.update(cx, |this, cx| {
                this.session_git.busy = None;
                this.refresh_session_git(cx);
                match reply {
                    Ok(outcome) => toast::show(cx, ToastKind::Success, pull_copy(&outcome)),
                    Err(error) => toast::show(
                        cx,
                        ToastKind::Error,
                        crate::user_error::describe("pull", &error),
                    ),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Read the working tree the person is about to commit (its checksum
    /// pins it), then: with changes, the commit dialog; without, and with a
    /// push asked for, push what is committed (and open a pull request).
    fn commit_session_checkout(
        &mut self,
        target: GitTarget,
        then: Option<CommitFollowUp>,
        cx: &mut Context<Self>,
    ) {
        use crate::toast::ToastKind;
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_notice(ToastKind::Error, message, cx);
            return;
        };
        let mut params = serde_json::json!({ "cwd": target.cwd });
        if let Some(device) = &target.target_device_id {
            params["targetDeviceId"] = device.clone().into();
        }
        let branch = self
            .session_git
            .status
            .as_ref()
            .and_then(|status| status.branch.clone())
            .or_else(|| target.branch.clone());
        cx.spawn(async move |this, cx| {
            let diff = engine
                .client()
                .call_as::<halterio_proto::CheckoutDiff>(methods::GET_CHECKOUT_DIFF, params)
                .await;
            this.update(cx, |this, cx| {
                let diff = match diff {
                    Ok(diff) => diff,
                    Err(error) => {
                        let message = crate::user_error::describe("read the changes", &error);
                        this.show_notice(ToastKind::Error, message, cx);
                        return;
                    }
                };
                let clean = diff.files.is_empty();
                let request = CommitWorkingTreeRequest {
                    chat_id: target.chat_id.clone().unwrap_or_default(),
                    checkout_id: diff.checkout_id,
                    cwd: target.chat_id.is_none().then(|| target.cwd.clone()),
                    expected_checksum: diff.checksum,
                    target_device_id: target.target_device_id.clone(),
                    file_count: diff.files.len(),
                    additions: diff.additions,
                    deletions: diff.deletions,
                    branch,
                };
                match then {
                    Some(then) if clean => this.push_committed(request, then, cx),
                    None if clean => {
                        this.show_notice(ToastKind::Info, "There is nothing to commit", cx);
                        this.refresh_session_git(cx);
                    }
                    _ => this.open_commit_dialog(request, cx),
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(branch: &str, behind: u32, ahead: u32) -> CheckoutUpstream {
        CheckoutUpstream {
            checkout_id: "k".into(),
            branch: Some(branch.into()),
            upstream: Some(format!("origin/{branch}")),
            behind,
            ahead,
            push_refused: is_default_branch_name(branch),
            fetch_error: None,
        }
    }

    fn facts(dirty: bool, status: Option<&CheckoutUpstream>) -> GitFacts<'_> {
        GitFacts {
            dirty,
            status,
            branch: status.and_then(|s| s.branch.as_deref()),
        }
    }

    #[test]
    fn the_row_offers_what_the_checkout_needs_next() {
        let feature_behind = status("halterio/x", 3, 0);
        let feature_ahead = status("halterio/x", 0, 2);
        let main_behind = status("main", 2, 0);
        let main_ahead = status("main", 0, 1);
        let even = status("halterio/x", 0, 0);
        // Changes come first; main commits only.
        assert_eq!(
            primary_action(&facts(true, Some(&feature_behind))),
            Some(GitAction::CommitAndPush)
        );
        assert_eq!(
            primary_action(&facts(true, Some(&main_behind))),
            Some(GitAction::Commit)
        );
        // Clean: pull what origin has, else push what it lacks.
        assert_eq!(
            primary_action(&facts(false, Some(&main_behind))),
            Some(GitAction::Pull)
        );
        assert_eq!(
            primary_action(&facts(false, Some(&feature_ahead))),
            Some(GitAction::Push)
        );
        // Nothing to do (and main never pushes): no row.
        assert_eq!(primary_action(&facts(false, Some(&main_ahead))), None);
        assert_eq!(primary_action(&facts(false, Some(&even))), None);
        // Before the host answers, the branch name decides.
        let unknown = GitFacts {
            dirty: true,
            status: None,
            branch: Some("main"),
        };
        assert_eq!(primary_action(&unknown), Some(GitAction::Commit));
    }

    #[test]
    fn the_list_says_why_an_action_is_off() {
        let main = status("main", 2, 0);
        let actions = menu_actions(&facts(false, Some(&main)));
        let find = |wanted| {
            actions
                .iter()
                .find(|(action, ..)| *action == wanted)
                .unwrap()
        };
        assert_eq!(find(GitAction::Pull).1.as_deref(), Some("↓2"));
        assert_eq!(find(GitAction::Pull).2, None);
        assert_eq!(
            find(GitAction::Commit).2.as_deref(),
            Some("Nothing to commit")
        );
        assert_eq!(
            find(GitAction::Push).2.as_deref(),
            Some("Halterio never pushes main")
        );
        assert_eq!(
            find(GitAction::CreatePr).2.as_deref(),
            Some("Halterio never pushes main")
        );

        let level = status("halterio/x", 0, 0);
        let actions = menu_actions(&facts(false, Some(&level)));
        let find = |wanted| {
            actions
                .iter()
                .find(|(action, ..)| *action == wanted)
                .unwrap()
        };
        assert_eq!(
            find(GitAction::Pull).2.as_deref(),
            Some("Up to date with origin/halterio/x")
        );
        assert_eq!(find(GitAction::Push).2.as_deref(), Some("Nothing to push"));
        assert_eq!(find(GitAction::CreatePr).2, None);
    }

    #[test]
    fn a_pull_reads_as_what_it_brought() {
        let outcome = |commits| PullCheckoutOutcome {
            branch: "main".into(),
            upstream: "origin/main".into(),
            from: "a".into(),
            to: "b".into(),
            commits,
        };
        assert_eq!(pull_copy(&outcome(0)), "main is already up to date");
        assert_eq!(pull_copy(&outcome(1)), "Pulled 1 commit from origin/main");
        assert_eq!(pull_copy(&outcome(4)), "Pulled 4 commits from origin/main");
    }
}

/// Native visual QA: the git row with its list open or shut, re-read now.
#[cfg(feature = "ui-fixture")]
impl Shell {
    pub fn fixture_session_git(&mut self, expanded: bool, cx: &mut Context<Self>) {
        self.session_git.expanded = expanded;
        self.refresh_session_git(cx);
    }
}
