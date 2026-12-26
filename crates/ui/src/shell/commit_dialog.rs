//! Commit from the Changes pane (docs/design/quality-of-life.md, Q9). The
//! dialog opens over the working tree the person is looking at, asks the
//! chat's host to draft a message with the chat's harness, and commits,
//! pushes or opens a pull request with the message as edited. The host
//! checks that the tree is still the one shown, and refuses while an agent
//! is working in it.

use halterio_proto::commit_checkout::{
    CommitCheckoutOutcome, CommitCheckoutRequest, CommitFollowUp, CommitMessageDraft,
    DraftCommitMessageRequest,
};

use super::*;
use crate::changes::CommitWorkingTreeRequest;

/// Lines of message visible before the field scrolls.
const MESSAGE_HEIGHT: f32 = 118.0;

pub(super) struct CommitDialog {
    request: CommitWorkingTreeRequest,
    input: Entity<ComposerInput>,
    focus_pending: bool,
    drafting: bool,
    /// Why there is no drafted message.
    draft_note: Option<SharedString>,
    phase: CommitPhase,
    _events: Subscription,
    _draft: Option<Task<()>>,
}

#[derive(Clone)]
enum CommitPhase {
    Editing {
        error: Option<SharedString>,
    },
    Running(CommitFollowUp),
    /// The commit landed, then the push or the pull request failed.
    Partial {
        title: SharedString,
        error: SharedString,
    },
}

/// An engine message as a sentence: its first letter capitalised.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// How far a commit got before `error`: "Committed 3f2a9c1 and pushed it".
fn partial_title(outcome: &CommitCheckoutOutcome) -> String {
    let sha = short(&outcome.sha);
    if outcome.pushed {
        format!("Committed {sha} and pushed it")
    } else {
        format!("Committed {sha}")
    }
}

/// A branch to push, and not the default one: the engine refuses those
/// before committing, so the dialog doesn't offer them.
fn can_push(request: &CommitWorkingTreeRequest) -> bool {
    request
        .branch
        .as_deref()
        .is_some_and(|branch| !halterio_proto::commit_checkout::is_default_branch_name(branch))
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn running_copy(then: CommitFollowUp) -> &'static str {
    match then {
        CommitFollowUp::Commit => "Committing…",
        CommitFollowUp::Push => "Committing and pushing…",
        CommitFollowUp::PullRequest => "Committing, pushing and opening a pull request…",
    }
}

/// "3 files, +12 −4 on halterio/swift".
fn summary(request: &CommitWorkingTreeRequest) -> String {
    let files = match request.file_count {
        1 => "1 file".to_owned(),
        n => format!("{n} files"),
    };
    let mut text = format!("{files}, +{} −{}", request.additions, request.deletions);
    if let Some(branch) = &request.branch {
        text.push_str(" on ");
        text.push_str(branch);
    }
    text
}

/// What a finished commit says in a toast, and the pull request to open
/// from it.
fn success_copy(then: CommitFollowUp, outcome: &CommitCheckoutOutcome) -> (String, Option<String>) {
    let sha = short(&outcome.sha);
    let branch = outcome.branch.as_deref().unwrap_or("HEAD");
    match (then, &outcome.pull_request_url) {
        (CommitFollowUp::PullRequest, Some(url)) if outcome.pull_request_existed => (
            format!("Pushed {sha} to the open pull request"),
            Some(url.clone()),
        ),
        (CommitFollowUp::PullRequest, Some(url)) => (
            format!("Opened a pull request for {branch}"),
            Some(url.clone()),
        ),
        (CommitFollowUp::Push | CommitFollowUp::PullRequest, _)
            if outcome.pushed && outcome.commit_skipped =>
        {
            (format!("Pushed {branch}"), None)
        }
        (CommitFollowUp::Push | CommitFollowUp::PullRequest, _) if outcome.pushed => {
            (format!("Committed and pushed {sha} to {branch}"), None)
        }
        _ => (format!("Committed {sha} on {branch}"), None),
    }
}

impl Shell {
    pub(super) fn open_commit_dialog(
        &mut self,
        request: CommitWorkingTreeRequest,
        cx: &mut Context<Self>,
    ) {
        if self.commit_dialog.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            ComposerInput::new("Commit message", cx)
                .with_viewport_height(MESSAGE_HEIGHT)
                .with_accessibility_role(gpui::Role::TextInput)
        });
        let events = cx.subscribe(&input, |this: &mut Shell, _, event, cx| match event {
            ComposerInputEvent::Submitted => this.submit_commit(CommitFollowUp::Commit, cx),
            ComposerInputEvent::Edited => cx.notify(),
            _ => {}
        });
        let draft = self.draft_commit_message(&request, cx);
        self.commit_dialog = Some(CommitDialog {
            request,
            input,
            focus_pending: true,
            drafting: draft.is_some(),
            draft_note: draft.is_none().then(|| crate::user_error::engine_unavailable(self.state.read(cx)).into()),
            phase: CommitPhase::Editing { error: None },
            _events: events,
            _draft: draft,
        });
        cx.notify();
    }

    fn draft_commit_message(
        &mut self,
        request: &CommitWorkingTreeRequest,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        let engine = self.state.read(cx).engine().cloned()?;
        let mut params = serde_json::to_value(DraftCommitMessageRequest {
            chat_id: request.chat_id.clone(),
            checkout_id: request.checkout_id.clone(),
            cwd: request.cwd.clone(),
        })
        .ok()?;
        if let Some(target) = &request.target_device_id {
            params["targetDeviceId"] = target.clone().into();
        }
        let checkout = request.checkout_id.clone();
        Some(cx.spawn(async move |this, cx| {
            let reply = engine
                .client()
                .call_as::<CommitMessageDraft>(methods::DRAFT_COMMIT_MESSAGE, params)
                .await;
            this.update(cx, |this, cx| {
                let Some(dialog) = this
                    .commit_dialog
                    .as_mut()
                    .filter(|dialog| dialog.request.checkout_id == checkout)
                else {
                    return;
                };
                dialog.drafting = false;
                match reply {
                    // Whatever the person typed meanwhile stays.
                    Ok(draft) if dialog.input.read(cx).text().trim().is_empty() => {
                        dialog
                            .input
                            .update(cx, |input, cx| input.set_text(draft.message, cx));
                    }
                    Ok(_) => {}
                    Err(error) => {
                        dialog.draft_note = Some(
                            crate::user_error::describe("write a commit message", &error).into(),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        }))
    }

    pub(super) fn close_commit_dialog(&mut self, cx: &mut Context<Self>) {
        self.commit_dialog = None;
        cx.notify();
    }

    fn submit_commit(&mut self, then: CommitFollowUp, cx: &mut Context<Self>) {
        let Some(dialog) = self.commit_dialog.as_mut() else {
            return;
        };
        if matches!(
            dialog.phase,
            CommitPhase::Running(_) | CommitPhase::Partial { .. }
        ) {
            return;
        }
        if then.pushes() && !can_push(&dialog.request) {
            return;
        }
        let message = dialog.input.read(cx).text().trim().to_owned();
        if message.is_empty() {
            dialog.phase = CommitPhase::Editing {
                error: Some("Write a commit message first.".into()),
            };
            cx.notify();
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            dialog.phase = CommitPhase::Editing {
                error: Some(crate::user_error::engine_unavailable(self.state.read(cx)).into()),
            };
            cx.notify();
            return;
        };
        let request = &dialog.request;
        let Ok(mut params) = serde_json::to_value(CommitCheckoutRequest {
            chat_id: request.chat_id.clone(),
            checkout_id: request.checkout_id.clone(),
            cwd: request.cwd.clone(),
            expected_checksum: request.expected_checksum.clone(),
            message,
            then,
            push_committed: false,
        }) else {
            return;
        };
        if let Some(target) = &request.target_device_id {
            params["targetDeviceId"] = target.clone().into();
        }
        dialog.phase = CommitPhase::Running(then);
        cx.notify();
        // Detached: a dismissed dialog doesn't stop a commit or a push
        // halfway, and its result still arrives as a toast.
        cx.spawn(async move |this, cx| {
            let reply = engine
                .client()
                .call_as::<CommitCheckoutOutcome>(methods::COMMIT_CHECKOUT, params)
                .await;
            this.update(cx, |this, cx| this.finish_commit(then, reply, cx))
                .ok();
        })
        .detach();
    }

    /// Push what is already committed, and with `PullRequest` open one,
    /// without the dialog: the session card's Push and Create PR on a clean
    /// working tree. The result arrives as a toast.
    pub(super) fn push_committed(
        &mut self,
        request: CommitWorkingTreeRequest,
        then: CommitFollowUp,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            return;
        };
        let Ok(mut params) = serde_json::to_value(CommitCheckoutRequest {
            chat_id: request.chat_id.clone(),
            checkout_id: request.checkout_id.clone(),
            cwd: request.cwd.clone(),
            expected_checksum: request.expected_checksum.clone(),
            message: String::new(),
            then,
            push_committed: true,
        }) else {
            return;
        };
        if let Some(target) = &request.target_device_id {
            params["targetDeviceId"] = target.clone().into();
        }
        self.set_session_git_busy(Some(match then {
            CommitFollowUp::PullRequest => "Opening a pull request…",
            _ => "Pushing…",
        }));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = engine
                .client()
                .call_as::<CommitCheckoutOutcome>(methods::COMMIT_CHECKOUT, params)
                .await;
            this.update(cx, |this, cx| this.finish_commit(then, reply, cx))
                .ok();
        })
        .detach();
    }

    fn finish_commit(
        &mut self,
        then: CommitFollowUp,
        reply: Result<CommitCheckoutOutcome, halterio_rpc::RpcError>,
        cx: &mut Context<Self>,
    ) {
        use crate::toast::{self, ToastKind};
        // The card's Pull and Push counts move with a commit or a push.
        self.set_session_git_busy(None);
        self.refresh_session_git(cx);
        let open = self
            .commit_dialog
            .as_ref()
            .is_some_and(|dialog| matches!(dialog.phase, CommitPhase::Running(_)));
        match reply {
            Ok(outcome) => {
                if let Some(error) = outcome.error.clone() {
                    let title = partial_title(&outcome);
                    if open && let Some(dialog) = self.commit_dialog.as_mut() {
                        dialog.phase = CommitPhase::Partial {
                            title: title.into(),
                            error: sentence(&error).into(),
                        };
                    } else {
                        toast::show(cx, ToastKind::Error, format!("{title}, but {error}"));
                    }
                } else {
                    if open {
                        self.commit_dialog = None;
                    }
                    let (copy, url) = success_copy(then, &outcome);
                    match url {
                        Some(url) => toast::show_with_action(
                            cx,
                            ToastKind::Success,
                            copy,
                            "Open",
                            move |_, cx| cx.open_url(&url),
                        ),
                        None => toast::show(cx, ToastKind::Success, copy),
                    }
                }
            }
            Err(error) => {
                let error: SharedString = crate::user_error::describe("commit", &error).into();
                if open && let Some(dialog) = self.commit_dialog.as_mut() {
                    dialog.phase = CommitPhase::Editing { error: Some(error) };
                } else {
                    toast::show(cx, ToastKind::Error, error);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn render_commit_dialog(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let dialog = self.commit_dialog.as_mut()?;
        if std::mem::take(&mut dialog.focus_pending) {
            window.focus(&dialog.input.focus_handle(cx), cx);
        }
        let phase = dialog.phase.clone();
        if let CommitPhase::Partial { title, error } = phase {
            let card = popover::dialog_card(&theme)
                .w(px(480.0))
                .child(popover::dialog_title(&theme, &title))
                .child(div().mt(px(6.0)).child(popover::dialog_body(&theme, error)))
                .child(
                    div().mt(px(16.0)).flex().justify_end().child(
                        popover::btn_primary(&theme, "Close")
                            .id("commit-dialog-partial-close")
                            .on_click(cx.listener(|this, _, _, cx| this.close_commit_dialog(cx))),
                    ),
                )
                .into_any_element();
            return Some(popover::modal("commit-dialog", viewport, card));
        }

        let running = matches!(phase, CommitPhase::Running(_));
        let empty = dialog.input.read(cx).text().trim().is_empty();
        let can_push = can_push(&dialog.request);
        let note: Option<(SharedString, bool)> = match &phase {
            CommitPhase::Running(then) => Some((running_copy(*then).into(), false)),
            CommitPhase::Editing { error: Some(error) } => Some((error.clone(), true)),
            _ if dialog.drafting => Some(("Writing a message…".into(), false)),
            _ => dialog.draft_note.clone().map(|note| (note, false)),
        };
        let input = dialog.input.clone();
        let subtitle = summary(&dialog.request);

        let action =
            |id: &'static str, label: &'static str, then: CommitFollowUp, primary: bool| {
                let enabled = !running && !empty && (can_push || !then.pushes());
                let button = if primary {
                    popover::btn_primary(&theme, label)
                } else {
                    popover::btn_ghost(&theme, label, id)
                }
                .id(id)
                .debug_selector(move || id.into());
                if enabled {
                    button
                        .on_click(cx.listener(move |this, _, _, cx| this.submit_commit(then, cx)))
                        .into_any_element()
                } else {
                    button.opacity(0.4).cursor_default().into_any_element()
                }
            };
        let open_pr = can_push.then(|| {
            action(
                "commit-dialog-pull-request",
                "Commit and open PR",
                CommitFollowUp::PullRequest,
                false,
            )
        });
        let push = can_push.then(|| {
            action(
                "commit-dialog-push",
                "Commit and push",
                CommitFollowUp::Push,
                false,
            )
        });
        let commit = action(
            "commit-dialog-commit",
            "Commit",
            CommitFollowUp::Commit,
            true,
        );

        let card = popover::dialog_card(&theme)
            .w(px(480.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_commit_dialog(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "Commit changes"))
            .child(
                div()
                    .mt(px(4.0))
                    .child(popover::dialog_body(&theme, subtitle)),
            )
            .child(
                div()
                    .mt(px(12.0))
                    .when(running, |field| field.opacity(0.6))
                    .child(
                        popover::dialog_field(input.into_any_element())
                            // The field keeps its size while the draft is
                            // on its way, so the dialog doesn't jump.
                            .min_h(px(MESSAGE_HEIGHT + 16.0)),
                    ),
            )
            .children(note.map(|(copy, error)| {
                div()
                    .mt(px(8.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .line_height(px(17.0))
                    .text_color(if error {
                        theme.danger
                    } else {
                        theme.text_muted
                    })
                    .child(copy)
            }))
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "commit-dialog-cancel")
                            .id("commit-dialog-cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_commit_dialog(cx))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .children(open_pr)
                            .children(push)
                            .child(commit),
                    ),
            )
            .into_any_element();
        Some(popover::modal("commit-dialog", viewport, card))
    }
}

impl Shell {
    /// Fixture hook: the commit dialog over a three-file working tree.
    /// `state` is `drafting`, `drafted`, `running`, `error`, `partial` or
    /// `detached` (no branch, so no push).
    pub fn fixture_commit_dialog(&mut self, state: &str, cx: &mut Context<Self>) {
        let chat_id = self
            .state
            .read(cx)
            .selected_chat
            .clone()
            .unwrap_or_default();
        let request = CommitWorkingTreeRequest {
            chat_id,
            checkout_id: "fixture-checkout".into(),
            cwd: None,
            expected_checksum: "fixture".into(),
            target_device_id: None,
            file_count: 3,
            additions: 48,
            deletions: 9,
            branch: (state != "detached").then(|| "halterio/commit-button".into()),
        };
        let input = cx.new(|cx| {
            ComposerInput::new("Commit message", cx).with_viewport_height(MESSAGE_HEIGHT)
        });
        if state != "drafting" {
            input.update(cx, |input, cx| {
                input.set_text(
                    "feat(ui): commit from the Changes pane\n\nAdd a Commit button to the working tree scope. The message is\nwritten by the chat's harness in the repo's own style, and the\ndialog can also push the branch and open a pull request.",
                    cx,
                )
            });
        }
        let events = cx.subscribe(&input, |_: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                cx.notify();
            }
        });
        let phase = match state {
            "running" => CommitPhase::Running(CommitFollowUp::PullRequest),
            "error" => CommitPhase::Editing {
                error: Some(
                    sentence("the working tree changed since you opened the commit dialog").into(),
                ),
            },
            "partial" => CommitPhase::Partial {
                title: "Committed 3f2a9c1".into(),
                error: "The push failed: ! [rejected] halterio/commit-button -> halterio/commit-button (fetch first)".into(),
            },
            _ => CommitPhase::Editing { error: None },
        };
        self.commit_dialog = Some(CommitDialog {
            request,
            input,
            focus_pending: true,
            drafting: state == "drafting",
            draft_note: None,
            phase,
            _events: events,
            _draft: None,
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(branch: Option<&str>) -> CommitWorkingTreeRequest {
        CommitWorkingTreeRequest {
            chat_id: "c".into(),
            checkout_id: "k".into(),
            cwd: None,
            expected_checksum: "s".into(),
            target_device_id: None,
            file_count: 3,
            additions: 12,
            deletions: 4,
            branch: branch.map(str::to_owned),
        }
    }

    fn outcome(pushed: bool, url: Option<&str>, existed: bool) -> CommitCheckoutOutcome {
        CommitCheckoutOutcome {
            sha: "0123456789abcdef".into(),
            commit_skipped: false,
            branch: Some("halterio/swift".into()),
            pushed,
            pull_request_url: url.map(str::to_owned),
            pull_request_existed: existed,
            error: None,
        }
    }

    #[test]
    fn the_summary_names_files_lines_and_branch() {
        assert_eq!(
            summary(&request(Some("halterio/swift"))),
            "3 files, +12 −4 on halterio/swift"
        );
        let mut one = request(None);
        one.file_count = 1;
        assert_eq!(summary(&one), "1 file, +12 −4");
    }

    #[test]
    fn the_default_branch_offers_no_push() {
        assert!(can_push(&request(Some("halterio/swift"))));
        assert!(!can_push(&request(Some("main"))));
        assert!(!can_push(&request(None)));
    }

    #[test]
    fn partial_failures_say_what_landed() {
        let mut pushed = outcome(true, None, false);
        pushed.error = Some("the pull request failed: no auth".into());
        assert_eq!(partial_title(&pushed), "Committed 0123456 and pushed it");
        assert_eq!(
            partial_title(&outcome(false, None, false)),
            "Committed 0123456"
        );
        assert_eq!(sentence("the push failed: x"), "The push failed: x");
        assert_eq!(sentence(""), "");
    }

    #[test]
    fn toasts_say_how_far_the_commit_went() {
        assert_eq!(
            success_copy(CommitFollowUp::Commit, &outcome(false, None, false)).0,
            "Committed 0123456 on halterio/swift"
        );
        assert_eq!(
            success_copy(CommitFollowUp::Push, &outcome(true, None, false)).0,
            "Committed and pushed 0123456 to halterio/swift"
        );
        let url = "https://github.com/o/r/pull/7";
        assert_eq!(
            success_copy(
                CommitFollowUp::PullRequest,
                &outcome(true, Some(url), false)
            ),
            (
                "Opened a pull request for halterio/swift".into(),
                Some(url.into())
            )
        );
        assert_eq!(
            success_copy(CommitFollowUp::PullRequest, &outcome(true, Some(url), true)).0,
            "Pushed 0123456 to the open pull request"
        );
    }
}
