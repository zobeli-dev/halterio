//! Continue a session on another computer (DAN-130,
//! docs/design/continue-on-another-computer.md): the session menu's row and
//! the command palette open this dialog. It asks the session's computer
//! whether the session can go on elsewhere, lists the person's computers and
//! runs `ContinueChat` on this computer's engine, which does the work and
//! repeats every check. What stops it comes back as a sentence of its own
//! (`halterio_proto::chat_continuation`), shown as it is, with the button
//! that helps.
//!
//! Opening it first settles an earlier attempt whose answer got lost
//! (`ContinueChat` without a computer), whatever the session looks like now.

use halterio_proto::capabilities;
use halterio_proto::chat_continuation::{
    AGENT_CANT_PUSH, ContinuationAnswer, ContinuationPlan, ContinuationRefusal,
    ContinueChatRequest, ContinuedChat, PreparedChatContinuation, PushBy, RefusalCode, not_linked,
};
use halterio_proto::{Device, HarnessId, SandboxLevel};

use super::*;
use crate::rail::truncate_preview;
use crate::remote_access::{RemoteHost, Scope};

/// Longest a computer's name is on the button.
const BUTTON_NAME_CHARS: usize = 28;
/// The computers' list scrolls past this.
const LIST_HEIGHT: f32 = 204.0;
/// Where that list is among the parts of the text.
const LIST_IN_BODY: usize = 1;
/// Room above and below the card in a low window; past it the text scrolls.
const CARD_MARGIN: f32 = 24.0;
/// After a stop, how often a session that still works is looked at again,
/// and how long between: an agent takes a moment to end.
const STOP_RECHECKS: u8 = 20;
const STOP_RECHECK_AFTER: Duration = Duration::from_millis(500);

/// "Ask the agent to commit and push", as the person's own message.
const PUSH_PROMPT: &str = "Commit the work in this checkout and push it to origin. If it’s on main or another default branch, or on no branch, make a new branch first. Leave out files that look like secrets or build output, and tell me about them. Don’t open a pull request.";
/// The same while other sessions use the folder.
const PUSH_PROMPT_SHARED: &str = "Commit the work in this checkout and push it to origin. Other sessions use this folder, so don’t switch branches, and ask me before you commit changes that aren’t yours. Leave out files that look like secrets or build output, and tell me about them. Don’t open a pull request.";

fn push_prompt(push: PushBy) -> &'static str {
    match push {
        PushBy::AgentInSharedFolder => PUSH_PROMPT_SHARED,
        PushBy::Agent | PushBy::Person => PUSH_PROMPT,
    }
}

/// A computer the session can go on on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    /// Its device id, or its `CloudComputers` id while it has no engine here.
    id: String,
    name: SharedString,
    glyph: &'static str,
    /// What the row says at its end: "Online".
    detail: SharedString,
    /// It can't be picked now.
    off: bool,
    /// A Cloud computer, by its `CloudComputers` id when that is known.
    computer_id: Option<String>,
    /// Paired with this computer, and not on the person's Halterio account.
    outside_account: bool,
}

const ASLEEP: &str = "Asleep — starts when you continue";

/// The person's other computers: online ones first, then by name. A heartbeat
/// only orders and dims them; the engine finds out who answers.
fn targets(state: &AppState, source_device: &str, now: DateTime<Utc>) -> Vec<Target> {
    let ordinary = |device: &&Device| {
        super::copy_project::is_copyable_computer(device, state) && device.platform != "web"
    };
    let computers = state.devices.iter().filter(ordinary).map(|device| {
        let online = state.device_online(&device.id, now);
        Target {
            id: device.id.clone(),
            name: state
                .device_name(&device.id)
                .unwrap_or(&device.name)
                .to_owned()
                .into(),
            glyph: crate::cloud::device_glyph(&device.id, &device.platform),
            detail: if online { "Online" } else { "Offline" }.into(),
            off: !online,
            computer_id: None,
            outside_account: device.supports(capabilities::DIRECT_LINK_HOST)
                && !super::wsl_machines::is_distro(device),
        }
    });
    let cloud = state.cloud_run_on_rows().into_iter().map(|row| {
        let listed = state
            .cloud_computer_list
            .iter()
            .find(|c| c.id == row.id || c.device_id.as_deref() == Some(row.id.as_str()));
        Target {
            name: row.name.into(),
            glyph: icons::CLOUD,
            detail: match row.detail.as_deref() {
                None => "Online".into(),
                Some("Asleep") => ASLEEP.into(),
                Some(detail) => detail.to_owned().into(),
            },
            off: row.refusal.is_some(),
            computer_id: listed.map(|c| c.id.clone()),
            outside_account: false,
            id: row.id,
        }
    });
    let mut targets: Vec<Target> = computers
        .chain(cloud)
        .filter(|target| target.id != source_device)
        .collect();
    targets.sort_by_key(|t| {
        (
            t.off,
            t.detail != "Online",
            t.name.to_lowercase(),
            t.id.clone(),
        )
    });
    targets
}

/// What the new session starts from.
fn plan_copy(plan: &ContinuationPlan) -> String {
    let commit = plan.commit.get(..7).unwrap_or(&plan.commit);
    format!(
        "Starts a new session there with this conversation, on commit {commit} in a new branch and worktree. This session stays as it is."
    )
}

fn level_name(level: SandboxLevel) -> &'static str {
    match level {
        SandboxLevel::DangerFullAccess => "Full access",
        level => halterio_proto::run_errors::level_mode(level),
    }
}

fn agent_name(harness: HarnessId) -> &'static str {
    crate::fork_marker::harness_name(Some(harness.as_str()))
}

/// "Runs Codex with Full access on Studio."
fn runs_copy(plan: &ContinuationPlan, computer: &str) -> String {
    let runs = plan.runs_as();
    format!(
        "Runs {} with {} on {computer}.",
        agent_name(runs.harness),
        level_name(runs.sandbox)
    )
}

/// Who else can read it, on a computer that isn't on the account.
fn outside_copy(plan: &ContinuationPlan, computer: &str) -> String {
    let agent = agent_name(plan.runs_as().harness);
    format!(
        "{computer} isn’t on your Halterio account. Whoever uses it can read this conversation, and it runs on their {agent} sign-in."
    )
}

/// What will be different there, and what stays here.
fn notes(plan: &ContinuationPlan) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(number) = plan.pull_request {
        notes.push(format!(
            "Pushing from the new session won’t update pull request #{number}."
        ));
    }
    if plan.submodules {
        notes.push("Submodules will be empty there.".into());
    }
    match plan.hidden_edits {
        0 => {}
        1 => notes
            .push("Git is set to ignore changes in 1 file here. It may be different there.".into()),
        n => notes.push(format!(
            "Git is set to ignore changes in {n} files here. They may be different there."
        )),
    }
    notes.push("Attached files and files git ignores, such as .env, stay here. Anything shown in the conversation goes along.".into());
    notes
}

const NO_COMPUTER: &str =
    "No other computer yet. Pair one in Settings → Devices, or sign in to Halterio on it.";

/// Whether a refusal is about the computer that was picked, so another one
/// can be: the session itself passed.
fn about_the_target(code: RefusalCode) -> bool {
    use RefusalCode as C;
    matches!(
        code,
        C::SameComputer
            | C::TargetOffline
            | C::CloudComputer
            | C::TargetTooOld
            | C::NotAllowedThere
            | C::AgentNotInstalled
            | C::AgentTurnedOff
            | C::AgentSignedOut
            | C::AgentUnknown
            | C::LevelNotHeld
            | C::NotOnGithub
            | C::CloneFailed
            | C::FetchFailed
            | C::CommitNotFound
            | C::WorktreeFailed
            | C::StartFailed
            | C::StillGettingProject
            | C::NewerThere
            | C::Unfinished
    )
}

/// What a button on a refusal does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Help {
    AskToPush(PushBy),
    SignIn,
    Stop,
    ContinueAnyway,
    TryAgain,
    RestartEngine,
}

impl Help {
    fn label(self, computer: &str) -> String {
        match self {
            Help::AskToPush(_) => "Ask the agent to commit and push".into(),
            Help::SignIn => format!(
                "Sign in on {}",
                truncate_preview(computer, BUTTON_NAME_CHARS)
            ),
            Help::Stop => "Stop the session".into(),
            Help::ContinueAnyway => "Continue anyway".into(),
            Help::TryAgain => "Try again".into(),
            Help::RestartEngine => "Restart background service".into(),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Help::AskToPush(_) => "continue-chat-ask-to-push",
            Help::SignIn => "continue-chat-sign-in",
            Help::Stop => "continue-chat-stop",
            Help::ContinueAnyway => "continue-chat-anyway",
            Help::TryAgain => "continue-chat-try-again",
            Help::RestartEngine => "continue-chat-restart-engine",
        }
    }
}

/// The buttons under `refusal`, the main one last. `may_sign_in`: this
/// computer may change sign-ins on the one that was picked.
fn help_for(refusal: &ContinuationRefusal, may_sign_in: bool) -> Vec<Help> {
    match (refusal.code, refusal.push) {
        // They push it themselves, and come back.
        (_, Some(PushBy::Person)) => vec![Help::TryAgain],
        (RefusalCode::Uncommitted | RefusalCode::NotPushed, Some(push)) => {
            vec![Help::AskToPush(push)]
        }
        (RefusalCode::AgentSignedOut, _) if may_sign_in => vec![Help::SignIn],
        (RefusalCode::Working, _) => vec![Help::Stop],
        (RefusalCode::Unfinished, _) => vec![Help::ContinueAnyway, Help::TryAgain],
        _ => vec![Help::TryAgain],
    }
}

/// The refusal's own words. They never go through `user_error`'s reading of
/// raw errors: a branch or an automation can be named “timeout”.
fn refusal_copy(refusal: &ContinuationRefusal) -> String {
    match refusal.push {
        Some(PushBy::Person) => format!("{} {AGENT_CANT_PUSH}", refusal.message),
        _ => refusal.message.clone(),
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    /// Asking the session's computer.
    Checking,
    /// It can go on: the person picks where.
    Picking,
    /// `ContinueChat` runs.
    Continuing,
    /// Stopping the session, to ask again.
    Stopping,
    Refused(ContinuationRefusal),
    Failed(SharedString),
    /// The background service is older than this app and can't do it.
    EngineBehind(SharedString),
}

pub(super) struct ContinueDialog {
    chat_id: String,
    source_device: String,
    title: String,
    /// The session's own checks passed, as of this.
    plan: Option<ContinuationPlan>,
    picked: Option<Target>,
    phase: Phase,
    /// This computer may change sign-ins on the picked one.
    may_sign_in: bool,
    /// Takes Escape, the arrows and Enter; focused on the first paint.
    focus: FocusHandle,
    focus_pending: bool,
    /// Looks that are left after a stop ([`STOP_RECHECKS`]).
    rechecks: u8,
    /// The text above the buttons, and the computers in it.
    body_scroll: gpui::ScrollHandle,
    list_scroll: gpui::ScrollHandle,
    /// The check, or the stop. Dropping it forgets the answer.
    task: Option<Task<()>>,
}

impl ContinueDialog {
    fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Checking | Phase::Continuing | Phase::Stopping
        )
    }

    /// What happens or went wrong is the last of the text, which a low
    /// window scrolls.
    fn show_status(&self) {
        self.body_scroll.scroll_to_bottom();
    }

    /// The buttons besides Cancel, the main one last. Empty while Continue
    /// itself is the button, and when nothing here would help.
    fn help(&self) -> Vec<Help> {
        match &self.phase {
            Phase::Refused(refusal) => help_for(refusal, self.may_sign_in),
            Phase::Failed(_) => vec![Help::TryAgain],
            Phase::EngineBehind(_) => vec![Help::RestartEngine],
            Phase::Checking | Phase::Picking | Phase::Continuing | Phase::Stopping => Vec::new(),
        }
    }
}

/// Why the session's own computer couldn't be asked, `elsewhere` by its
/// name, in the sentence `ContinueChat` has for it too. Not when it is this
/// app's own background service that didn't answer: that error never came
/// over a wire.
fn source_refusal(
    elsewhere: Option<&str>,
    error: &halterio_rpc::RpcError,
) -> Option<ContinuationRefusal> {
    use halterio_rpc::RpcError as E;
    if matches!(error, E::Transport(_) | E::Closed) {
        return None;
    }
    ContinuationRefusal::from_source_error(elsewhere?, &error.to_string())
}

type Answered<T> = Result<ContinuationAnswer<T>, halterio_rpc::RpcError>;

impl Shell {
    /// Whether the session's menu and the palette offer it: a session of its
    /// own, not a side chat (a bug's crew are), and not one of the Hive's. A
    /// working one is offered: the dialog says why it has to wait.
    pub(super) fn can_continue_elsewhere(&self, chat_id: &str, cx: &App) -> bool {
        let state = self.state.read(cx);
        let hive = &state.sidebar_preferences;
        let thread = halterio_proto::hive::bug_of(&hive.hive_threads, &hive.hive, chat_id);
        !state.is_hive_bug(chat_id)
            && thread.is_none()
            && state
                .chats
                .iter()
                .any(|chat| chat.id == chat_id && chat.is_top_level())
    }

    pub(super) fn render_continue_chat_row(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.can_continue_elsewhere(chat_id, cx) {
            return None;
        }
        let id = chat_id.to_owned();
        Some(
            popover::menu_row(theme, false, format!("chat-menu-continue-{chat_id}"))
                .id("chat-menu-continue")
                .debug_selector(|| "chat-menu-continue".into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_chat_menu(cx);
                    this.open_continue_chat(&id, cx);
                }))
                .child(
                    icon(icons::MONITOR)
                        .size(px(16.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .child(SharedString::from("Continue on another computer…"))
                .into_any_element(),
        )
    }

    pub(super) fn open_continue_chat(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if !self.can_continue_elsewhere(chat_id, cx) {
            return;
        }
        let (source_device, title) = {
            let state = self.state.read(cx);
            let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
                return;
            };
            let title = chat.title.as_deref().unwrap_or_default();
            (
                chat.device_id.clone(),
                crate::continued::title_or_new(title),
            )
        };
        self.state
            .update(cx, |state, cx| state.refresh_cloud_computers_if_stale(cx));
        self.continue_chat = Some(ContinueDialog {
            chat_id: chat_id.to_owned(),
            source_device,
            title,
            plan: None,
            picked: None,
            phase: Phase::Checking,
            may_sign_in: false,
            focus: cx.focus_handle(),
            focus_pending: true,
            rechecks: 0,
            body_scroll: gpui::ScrollHandle::new(),
            list_scroll: gpui::ScrollHandle::new(),
            task: None,
        });
        self.check_continue_chat(false, cx);
    }

    pub(super) fn close_continue_chat(&mut self, cx: &mut Context<Self>) {
        self.continue_chat = None;
        cx.notify();
    }

    /// Ask again whether the session can go on: first how an earlier attempt
    /// ended (`start_over` gives up on it), then its own computer.
    fn check_continue_chat(&mut self, start_over: bool, cx: &mut Context<Self>) {
        let engine = self.state.read(cx).engine().cloned();
        let behind = engine.as_ref().is_some_and(|engine| {
            !engine
                .engine_info()
                .supports(capabilities::CONTINUE_CHAT_V1)
        });
        let state = self.state.read(cx);
        let unavailable = match &engine {
            None => Some(Phase::Failed(
                crate::user_error::engine_unavailable(state).into(),
            )),
            Some(_) if behind => {
                let what = "it can’t continue sessions on another computer yet";
                Some(Phase::EngineBehind(
                    state.engine_behind_message(what).into(),
                ))
            }
            Some(_) => None,
        };
        let Some(dialog) = self.continue_chat.as_mut() else {
            return;
        };
        // Another computer's session, and what the app calls that computer.
        let elsewhere = (state.local_device_id.as_deref() != Some(dialog.source_device.as_str()))
            .then(|| {
                let name = state.device_name(&dialog.source_device);
                name.unwrap_or_default().to_owned()
            });
        cx.notify();
        dialog.plan = None;
        if let Some(phase) = unavailable {
            return self.set_continue_phase(phase, cx);
        }
        let Some(engine) = engine else { return };
        dialog.phase = match dialog.rechecks {
            0 => Phase::Checking,
            _ => Phase::Stopping,
        };
        let settle = ContinueChatRequest {
            chat_id: dialog.chat_id.clone(),
            start_over,
            ..Default::default()
        };
        let mut look = serde_json::json!({ "chatId": dialog.chat_id, "history": false });
        if elsewhere.is_some() {
            look["targetDeviceId"] = dialog.source_device.clone().into();
        }
        dialog.task = Some(cx.spawn(async move |this, cx| {
            let params = serde_json::json!(settle);
            let settled: Answered<ContinuedChat> = engine
                .client()
                .call_as(methods::CONTINUE_CHAT, params)
                .await;
            // Nothing to settle, and no computer picked yet.
            let open = matches!(
                &settled,
                Ok(ContinuationAnswer::Refused { refusal })
                    if refusal.code == RefusalCode::SameComputer
            );
            if !open {
                this.update(cx, |shell, cx| match settled {
                    Ok(answer) => match answer.into_result() {
                        Ok(continued) => {
                            shell.continue_chat = None;
                            shell.show_continuation(continued, cx);
                        }
                        Err(refusal) => shell.set_continue_phase(Phase::Refused(refusal), cx),
                    },
                    Err(error) => shell.fail_continue_chat(&error, cx),
                })
                .ok();
                return;
            }
            let looked: Answered<PreparedChatContinuation> = engine
                .client()
                .call_as(methods::PREPARE_CHAT_CONTINUATION, look)
                .await;
            this.update(cx, |shell, cx| match looked {
                Ok(answer) => match answer.into_result() {
                    Ok(prepared) => {
                        if let Some(dialog) = shell.continue_chat.as_mut() {
                            dialog.plan = Some(prepared.plan);
                        }
                        shell.set_continue_phase(Phase::Picking, cx);
                    }
                    Err(refusal) => shell.source_refused(refusal, cx),
                },
                Err(error) => match source_refusal(elsewhere.as_deref(), &error) {
                    Some(refusal) => shell.source_refused(refusal, cx),
                    None => shell.fail_continue_chat(&error, cx),
                },
            })
            .ok();
        }));
    }

    /// The session's own checks say no. Just after a stop the agent can still
    /// be on its way out, which the session's status doesn't show: look again.
    fn source_refused(&mut self, refusal: ContinuationRefusal, cx: &mut Context<Self>) {
        let Some(dialog) = self.continue_chat.as_mut() else {
            return;
        };
        if refusal.code != RefusalCode::Working || dialog.rechecks <= 1 {
            return self.set_continue_phase(Phase::Refused(refusal), cx);
        }
        dialog.rechecks -= 1;
        dialog.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STOP_RECHECK_AFTER).await;
            this.update(cx, |shell, cx| shell.check_continue_chat(false, cx))
                .ok();
        }));
    }

    fn set_continue_phase(&mut self, phase: Phase, cx: &mut Context<Self>) {
        if let Some(dialog) = self.continue_chat.as_mut() {
            // However the looks after a stop ended, they are over.
            if phase != Phase::Stopping {
                dialog.rechecks = 0;
            }
            dialog.phase = phase;
        }
        cx.notify();
    }

    fn fail_continue_chat(&mut self, error: &halterio_rpc::RpcError, cx: &mut Context<Self>) {
        let message = crate::user_error::rpc("continue the session", error);
        self.set_continue_phase(Phase::Failed(message.into()), cx);
    }

    fn pick_continue_target(&mut self, target: Target, cx: &mut Context<Self>) {
        if let Some(dialog) = self.continue_chat.as_mut()
            && dialog.plan.is_some()
            && !dialog.busy()
            && !target.off
        {
            dialog.picked = Some(target);
            // What was wrong was about the computer picked before.
            dialog.phase = Phase::Picking;
            cx.notify();
        }
    }

    /// Up and Down in the list.
    fn step_continue_target(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(dialog) = self.continue_chat.as_ref() else {
            return;
        };
        let listed = targets(self.state.read(cx), &dialog.source_device, Utc::now());
        let mut open = listed.clone();
        open.retain(|target| !target.off);
        if open.is_empty() {
            return;
        }
        let at = dialog
            .picked
            .as_ref()
            .and_then(|picked| open.iter().position(|target| target.id == picked.id));
        let next = match (at, down) {
            (None, true) => 0,
            (None, false) => open.len() - 1,
            (Some(at), true) => (at + 1) % open.len(),
            (Some(at), false) => (at + open.len() - 1) % open.len(),
        };
        let next = open.swap_remove(next);
        if let Some(row) = listed.iter().position(|target| target.id == next.id) {
            dialog.list_scroll.scroll_to_item(row);
            dialog.body_scroll.scroll_to_item(LIST_IN_BODY);
        }
        self.pick_continue_target(next, cx);
    }

    /// Continue: this computer's engine does all of it.
    fn submit_continue_chat(&mut self, start_over: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let local = self.state.read(cx).local_device_id.clone();
        let Some(dialog) = self.continue_chat.as_mut() else {
            return;
        };
        let Some(target) = dialog.picked.clone() else {
            return;
        };
        if dialog.busy() || dialog.plan.is_none() {
            return;
        }
        dialog.phase = Phase::Continuing;
        dialog.show_status();
        let (chat_id, title) = (dialog.chat_id.clone(), dialog.title.clone());
        let params = serde_json::json!(ContinueChatRequest {
            chat_id: chat_id.clone(),
            to_device_id: Some(target.id.clone()),
            to_computer_id: target.computer_id.clone(),
            start_over,
            shown: dialog.plan.as_ref().map(ContinuationPlan::runs_as),
        });
        cx.notify();
        // Detached: closing the dialog doesn't stop the engine halfway, and
        // how it ended still arrives as a toast.
        cx.spawn(async move |this, cx| {
            let answer: Answered<ContinuedChat> = engine
                .client()
                .call_as(methods::CONTINUE_CHAT, params)
                .await;
            let signed_out = matches!(
                &answer,
                Ok(ContinuationAnswer::Refused { refusal })
                    if refusal.code == RefusalCode::AgentSignedOut
            );
            let may_sign_in = signed_out
                && (local.as_deref() == Some(target.id.as_str())
                    || may_sign_in_on(&engine, &target).await);
            this.update(cx, |shell, cx| {
                shell.finish_continue_chat(&chat_id, &title, answer, may_sign_in, cx)
            })
            .ok();
        })
        .detach();
    }

    fn finish_continue_chat(
        &mut self,
        chat_id: &str,
        title: &str,
        answer: Answered<ContinuedChat>,
        may_sign_in: bool,
        cx: &mut Context<Self>,
    ) {
        use crate::toast::{self, ToastKind};
        let open = self
            .continue_chat
            .as_mut()
            .filter(|dialog| dialog.chat_id == chat_id && dialog.phase == Phase::Continuing);
        let (phase, message) = match answer.map(ContinuationAnswer::into_result) {
            Ok(Ok(continued)) => {
                if open.is_some() {
                    self.continue_chat = None;
                    self.show_continuation(continued, cx);
                    return;
                }
                let shell = cx.weak_entity();
                let computer = self.continuation_computer(&continued, cx);
                toast::show_with_action(
                    cx,
                    ToastKind::Success,
                    format!("“{title}” continues on {computer}"),
                    "Open",
                    move |_, cx| {
                        let continued = continued.clone();
                        shell
                            .update(cx, |shell, cx| shell.show_continuation(continued, cx))
                            .ok();
                    },
                );
                return;
            }
            Ok(Err(refusal)) => {
                let message = refusal_copy(&refusal);
                (Phase::Refused(refusal), message)
            }
            Err(error) => {
                let message = crate::user_error::rpc("continue the session", &error);
                (Phase::Failed(message.clone().into()), message)
            }
        };
        if let Some(dialog) = open {
            // The session itself doesn't pass any more: from the start.
            if matches!(&phase, Phase::Refused(refusal) if !about_the_target(refusal.code)) {
                dialog.plan = None;
            }
            dialog.may_sign_in = may_sign_in;
            dialog.phase = phase;
            dialog.show_status();
            cx.notify();
            return;
        }
        let shell = cx.weak_entity();
        let chat_id = chat_id.to_owned();
        toast::show_with_action(cx, ToastKind::Error, message, "Try again", move |_, cx| {
            shell
                .update(cx, |shell, cx| shell.open_continue_chat(&chat_id, cx))
                .ok();
        });
    }

    fn continuation_computer(&self, continued: &ContinuedChat, cx: &App) -> String {
        let name = self.state.read(cx).device_name(&continued.chat.device_id);
        crate::continued::computer_or_another(name.unwrap_or_default())
    }

    /// Open the new session. Its row may be on its way still.
    fn show_continuation(&mut self, continued: ContinuedChat, cx: &mut Context<Self>) {
        self.tell_if_not_linked(&continued, cx);
        let chat_id = continued.chat.id.clone();
        self.state
            .update(cx, |state, cx| state.select_new_chat(continued.chat, cx));
        self.open_chat(chat_id, cx);
    }

    /// The original couldn't be marked: said with a button that tries only
    /// that again (`ContinueChat` finds the session it already made), when
    /// that can work.
    fn tell_if_not_linked(&mut self, continued: &ContinuedChat, cx: &mut Context<Self>) {
        use crate::toast::{self, ToastKind};
        if continued.linked {
            return;
        }
        let message = not_linked(&self.continuation_computer(continued, cx));
        let original = continued.chat.continued_from.clone();
        let Some(original) = original.filter(|_| continued.link_again) else {
            return toast::error(cx, message);
        };
        let shell = cx.weak_entity();
        toast::show_with_action(cx, ToastKind::Error, message, "Try again", move |_, cx| {
            shell
                .update(cx, |shell, cx| shell.mark_original(&original.chat_id, cx))
                .ok();
        });
    }

    fn mark_original(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = serde_json::json!(ContinueChatRequest {
            chat_id: chat_id.to_owned(),
            ..Default::default()
        });
        cx.spawn(async move |this, cx| {
            let answer: Answered<ContinuedChat> = engine
                .client()
                .call_as(methods::CONTINUE_CHAT, params)
                .await;
            this.update(cx, |shell, cx| match answer {
                Ok(ContinuationAnswer::Done(continued)) => shell.tell_if_not_linked(&continued, cx),
                // Nothing is open any more: it was marked meanwhile.
                Ok(ContinuationAnswer::Refused { refusal })
                    if refusal.code == RefusalCode::SameComputer => {}
                Ok(ContinuationAnswer::Refused { refusal }) => {
                    crate::toast::error(cx, refusal.message)
                }
                Err(error) => {
                    let message = crate::user_error::rpc("mark the original session", &error);
                    crate::toast::error(cx, message)
                }
            })
            .ok();
        })
        .detach();
    }

    fn help_continue_chat(&mut self, help: Help, cx: &mut Context<Self>) {
        let Some(dialog) = self.continue_chat.as_ref() else {
            return;
        };
        let ready = dialog.plan.is_some() && dialog.picked.is_some();
        match help {
            Help::TryAgain if ready => self.submit_continue_chat(false, cx),
            Help::TryAgain => self.check_continue_chat(false, cx),
            Help::ContinueAnyway if ready => self.submit_continue_chat(true, cx),
            Help::ContinueAnyway => self.check_continue_chat(true, cx),
            Help::Stop => self.stop_to_continue(cx),
            Help::AskToPush(push) => self.ask_to_push(push, cx),
            Help::SignIn => {
                let harness = dialog.plan.as_ref().map(|plan| plan.runs_as().harness);
                let device = dialog
                    .picked
                    .as_ref()
                    .map(|target| self.device_of(target, cx));
                self.close_continue_chat(cx);
                if let Some(harness) = harness {
                    self.sign_in_to_provider(device, harness, cx);
                }
            }
            Help::RestartEngine => {
                self.close_continue_chat(cx);
                self.state
                    .update(cx, |state, cx| state.restart_background_engine(cx));
            }
        }
    }

    /// The device `target` is by now: a Cloud computer that was only just
    /// paired has one.
    fn device_of(&self, target: &Target, cx: &App) -> String {
        let state = self.state.read(cx);
        target
            .computer_id
            .as_ref()
            .and_then(|id| state.cloud_computer_list.iter().find(|c| c.id == *id))
            .and_then(|computer| computer.device_id.clone())
            .unwrap_or_else(|| target.id.clone())
    }

    /// Stop the session; [`Self::recheck_stopped_chat`] asks again once it
    /// did.
    fn stop_to_continue(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let Some(dialog) = self.continue_chat.as_mut() else {
            return;
        };
        dialog.phase = Phase::Stopping;
        dialog.rechecks = STOP_RECHECKS;
        let params = crate::composer::interrupt_params(&dialog.chat_id);
        dialog.task = Some(cx.spawn(async move |this, cx| {
            let stopped = engine.client().call(methods::QUEUE_COMMAND, params).await;
            this.update(cx, |shell, cx| {
                match stopped {
                    Ok(_) => {
                        if let Some(dialog) = shell.continue_chat.as_mut() {
                            dialog.task = None;
                        }
                        shell.recheck_stopped_chat(cx);
                    }
                    Err(error) => {
                        let message = crate::user_error::rpc("stop the session", &error);
                        shell.set_continue_phase(Phase::Failed(message.into()), cx);
                    }
                };
            })
            .ok();
        }));
        cx.notify();
    }

    /// The stop was delivered and the session isn't working any more. Called
    /// with every change of the app's state.
    pub(super) fn recheck_stopped_chat(&mut self, cx: &mut Context<Self>) {
        let stopped = self.continue_chat.as_ref().is_some_and(|dialog| {
            dialog.phase == Phase::Stopping
                && dialog.task.is_none()
                && !matches!(
                    self.state
                        .read(cx)
                        .indicator_for(&dialog.chat_id, Utc::now()),
                    Indicator::Working | Indicator::AwaitingInput
                )
        });
        if stopped {
            self.check_continue_chat(false, cx);
        }
    }

    /// Open the session and send the request as the person's own message.
    /// Nothing continues by itself afterwards.
    fn ask_to_push(&mut self, push: PushBy, cx: &mut Context<Self>) {
        let Some(dialog) = self.continue_chat.take() else {
            return;
        };
        self.open_chat(dialog.chat_id.clone(), cx);
        let shell = cx.weak_entity();
        // Once the composer has the session that was just opened.
        cx.defer(move |cx| {
            shell
                .update(cx, |shell, cx| {
                    let here = shell.state.read(cx).selected_chat.as_deref()
                        == Some(dialog.chat_id.as_str());
                    let sent = here
                        && shell.composer.update(cx, |composer, cx| {
                            composer.send_starter(push_prompt(push), cx)
                        });
                    if sent {
                        crate::toast::info(cx, "Continue the session again when the agent is done.");
                    } else {
                        crate::toast::error(
                            cx,
                            "Couldn’t ask the agent to commit and push. Send it the message yourself.",
                        );
                    }
                })
                .ok();
        });
        cx.notify();
    }

    pub(super) fn render_continue_chat(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.continue_chat.as_mut()?;
        if std::mem::take(&mut dialog.focus_pending) {
            window.focus(&dialog.focus, cx);
        }
        let dialog = self.continue_chat.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let small = |copy: SharedString, color: gpui::Hsla| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(px(17.0))
                .text_color(color)
                .child(copy)
        };
        let title = format!("Continue “{}” on another computer", dialog.title);
        let computer: SharedString = dialog
            .picked
            .as_ref()
            .map_or_else(|| "that computer".into(), |target| target.name.clone());
        let wrong: Option<SharedString> = match &dialog.phase {
            Phase::Refused(refusal) => Some(refusal_copy(refusal).into()),
            Phase::Failed(message) | Phase::EngineBehind(message) => Some(message.clone()),
            _ => None,
        };
        let picking = dialog.plan.is_some();
        let targets = targets(self.state.read(cx), &dialog.source_device, Utc::now());
        // Nowhere to go on: that is all there is to say.
        let alone = dialog.phase == Phase::Picking && targets.is_empty();
        let body = match (&dialog.plan, &wrong) {
            _ if alone => popover::dialog_body(&theme, NO_COMPUTER)
                .debug_selector(|| "continue-chat-no-computer".into()),
            (Some(plan), _) => popover::dialog_body(&theme, plan_copy(plan)),
            (None, Some(wrong)) => popover::dialog_body(&theme, wrong.clone())
                .debug_selector(|| "continue-chat-refusal".into())
                .text_color(theme.danger),
            (None, None) if dialog.phase == Phase::Stopping => {
                popover::dialog_body(&theme, "Stopping this session…")
            }
            (None, None) => popover::dialog_body(&theme, "Checking this session…"),
        };
        let computers =
            (picking && !alone).then(|| self.render_continue_targets(dialog, targets, &theme, cx));
        let details = dialog.plan.as_ref().filter(|_| !alone).map(|plan| {
            let runs = (dialog.picked.as_ref()).map(|target| runs_copy(plan, &target.name));
            let outside = dialog
                .picked
                .as_ref()
                .filter(|target| target.outside_account)
                .map(|target| outside_copy(plan, &target.name));
            div()
                .mt(px(12.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(runs.map(|copy| small(copy.into(), theme.text)))
                .children(outside.map(|copy| {
                    small(copy.into(), theme.warning)
                        .debug_selector(|| "continue-chat-outside".into())
                }))
                .children(
                    notes(plan)
                        .into_iter()
                        .map(|copy| small(copy.into(), theme.text_muted)),
                )
        });
        let status = match (&wrong, &dialog.phase) {
            (Some(wrong), _) if picking => Some(
                small(wrong.clone(), theme.danger)
                    .debug_selector(|| "continue-chat-refusal".into()),
            ),
            (_, Phase::Continuing) => Some(small(
                format!("This can take a few minutes if {computer} has to clone the project.")
                    .into(),
                theme.text,
            )),
            _ => None,
        };

        let continuing = dialog.phase == Phase::Continuing;
        let ready = dialog.phase == Phase::Picking && dialog.picked.is_some();
        let help = dialog.help();
        let last = help.len().saturating_sub(1);
        let mut buttons: Vec<AnyElement> = help
            .iter()
            .enumerate()
            .map(|(ix, &help)| {
                let label = help.label(&computer);
                let button = if ix == last {
                    popover::btn_primary(&theme, &label)
                } else {
                    popover::btn_ghost(&theme, &label, help.id())
                };
                button
                    .id(help.id())
                    .debug_selector(move || help.id().into())
                    .on_click(cx.listener(move |this, _, _, cx| this.help_continue_chat(help, cx)))
                    .into_any_element()
            })
            .collect();
        if help.is_empty() && !alone && (picking || dialog.busy()) {
            let label = match &dialog.picked {
                _ if continuing => "Continuing…".into(),
                Some(target) => format!(
                    "Continue on {}",
                    truncate_preview(&target.name, BUTTON_NAME_CHARS)
                ),
                None => "Continue".into(),
            };
            let button = popover::btn_primary(&theme, &label)
                .id("continue-chat-submit")
                .debug_selector(|| "continue-chat-submit".into());
            buttons.push(if ready {
                button
                    .on_click(cx.listener(|this, _, _, cx| this.submit_continue_chat(false, cx)))
                    .into_any_element()
            } else {
                button.opacity(0.4).cursor_default().into_any_element()
            });
        }

        let focus = dialog.focus.clone();
        let card = popover::dialog_card(&theme)
            .id("continue-chat-card")
            .debug_selector(|| "continue-chat-dialog".into())
            .role(gpui::Role::Dialog)
            .aria_label(SharedString::from(title.clone()))
            .w(px(480.0))
            .max_h(viewport.height - px(2.0 * CARD_MARGIN))
            .track_focus(&focus)
            .on_key_down(
                cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" => this.close_continue_chat(cx),
                        "down" => this.step_continue_target(true, cx),
                        "up" => this.step_continue_target(false, cx),
                        // A focused button takes its own Enter.
                        "enter" if focus.is_focused(window) => {
                            let ready = this
                                .continue_chat
                                .as_ref()
                                .is_some_and(|dialog| dialog.phase == Phase::Picking);
                            if ready {
                                this.submit_continue_chat(false, cx)
                            }
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }),
            )
            .child(popover::dialog_title(&theme, &title).flex_none())
            .child(
                div()
                    .id("continue-chat-body")
                    .debug_selector(|| "continue-chat-body".into())
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&dialog.body_scroll)
                    // The computers' rows reach past the text.
                    .mx(px(-8.0))
                    .px(px(8.0))
                    .flex()
                    .flex_col()
                    // Not a margin, which isn't counted in what scrolls.
                    .child(div().flex_none().pt(px(6.0)).child(body))
                    .children(computers)
                    .children(details.map(|details| details.flex_none()))
                    .children(status.map(|status| div().flex_none().mt(px(12.0)).child(status))),
            )
            .child(
                div()
                    .flex_none()
                    .mt(px(16.0))
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(
                            &theme,
                            // It goes on without the dialog.
                            if continuing || alone {
                                "Close"
                            } else {
                                "Cancel"
                            },
                            "continue-chat-cancel",
                        )
                        .id("continue-chat-cancel")
                        .debug_selector(|| "continue-chat-cancel".into())
                        .on_click(cx.listener(|this, _, _, cx| this.close_continue_chat(cx))),
                    )
                    .children(buttons),
            )
            .into_any_element();
        Some(popover::modal("continue-chat-dialog", viewport, card))
    }

    /// The computers, as a list to pick one from.
    fn render_continue_targets(
        &self,
        dialog: &ContinueDialog,
        targets: Vec<Target>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = dialog.busy();
        let rows =
            targets.into_iter().map(|target| {
                let picked = dialog
                    .picked
                    .as_ref()
                    .is_some_and(|picked| picked.id == target.id);
                let id = format!("continue-chat-to-{}", target.id);
                let row = popover::menu_row(theme, picked, id.clone())
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .role(gpui::Role::RadioButton)
                    .aria_label(target.name.clone())
                    .aria_toggled(picked.into())
                    .child(
                        icon(target.glyph)
                            .size(px(16.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(target.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_muted)
                            .child(target.detail.clone()),
                    )
                    .child(div().w(px(16.0)).flex_none().when(picked, |slot| {
                        slot.child(icon(icons::CHECK).size(px(16.0)).text_color(theme.text))
                    }));
                if target.off {
                    row.opacity(0.5).cursor_default().into_any_element()
                } else if busy {
                    row.cursor_default().into_any_element()
                } else {
                    row.on_click(cx.listener(move |this, _, _, cx| {
                        this.pick_continue_target(target.clone(), cx)
                    }))
                    .into_any_element()
                }
            });
        let rows: Vec<AnyElement> = rows.collect();
        div()
            .id("continue-chat-computers")
            .role(gpui::Role::RadioGroup)
            .aria_label("Computers")
            .mt(px(12.0))
            // The rows' text lines up with the dialog's.
            .mx(px(-8.0))
            .flex_none()
            .max_h(px(LIST_HEIGHT))
            .overflow_y_scroll()
            .track_scroll(&dialog.list_scroll)
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(rows)
            .into_any_element()
    }
}

/// Whether this computer holds `admin` on `target`, which changing a sign-in
/// there needs. Only the computers it paired with say what they gave it; on
/// one of the account that isn't known, and by default it's no.
async fn may_sign_in_on(engine: &crate::state::EngineHandle, target: &Target) -> bool {
    #[derive(serde::Deserialize)]
    struct Hosts {
        hosts: Vec<RemoteHost>,
    }
    let client = engine.client();
    let hosts = client
        .call_as::<Hosts>(methods::LIST_REMOTE_HOSTS, serde_json::json!({}))
        .await;
    // A Cloud computer that was paired just now has its device id there.
    let device = match &target.computer_id {
        Some(id) if *id == target.id => client
            .call_as::<halterio_proto::CloudComputers>(
                methods::CLOUD_COMPUTERS,
                serde_json::json!({}),
            )
            .await
            .ok()
            .and_then(|list| list.computers.into_iter().find(|c| c.id == *id))
            .and_then(|computer| computer.device_id),
        _ => Some(target.id.clone()),
    };
    hosts.is_ok_and(|hosts| {
        hosts
            .hosts
            .iter()
            .any(|host| Some(&host.id) == device.as_ref() && host.scopes.contains(Scope::Admin))
    })
}

/// Fixture hook (`continue-chat-fixture`): what the dialog shows, without an
/// engine asked.
#[cfg(any(test, feature = "ui-fixture"))]
impl Shell {
    /// The dialog on `chat_id` with `plan` (none while it is checked) and
    /// `picked`; `refusal` over it, or `continuing`.
    pub fn fixture_continue_chat(
        &mut self,
        chat_id: &str,
        plan: Option<ContinuationPlan>,
        picked: Option<&str>,
        refusal: Option<ContinuationRefusal>,
        continuing: bool,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
            return;
        };
        let source_device = chat.device_id.clone();
        let picked = targets(state, &source_device, Utc::now())
            .into_iter()
            .find(|target| Some(target.id.as_str()) == picked);
        let title = crate::continued::title_or_new(chat.title.as_deref().unwrap_or_default());
        self.continue_chat = Some(ContinueDialog {
            chat_id: chat_id.to_owned(),
            source_device,
            title,
            phase: match refusal {
                Some(refusal) => Phase::Refused(refusal),
                None if continuing => Phase::Continuing,
                None if plan.is_some() => Phase::Picking,
                None => Phase::Checking,
            },
            plan,
            may_sign_in: true,
            picked,
            focus: cx.focus_handle(),
            focus_pending: true,
            rechecks: 0,
            body_scroll: gpui::ScrollHandle::new(),
            list_scroll: gpui::ScrollHandle::new(),
            task: None,
        });
        cx.notify();
    }

    /// The session's menu, with its row.
    pub fn fixture_continue_chat_menu(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        self.chat_menu.open(ChatMenuState {
            chat_id: chat_id.to_owned(),
            tab: None,
            position: gpui::point(px(120.0), px(120.0)),
            page: ChatMenuPage::Root,
            bulk: Vec::new(),
        });
        cx.notify();
    }

    pub fn fixture_close_continue_chat(&mut self, cx: &mut Context<Self>) {
        self.close_chat_menu(cx);
        self.close_continue_chat(cx);
    }
}

#[cfg(test)]
#[path = "continue_chat_tests.rs"]
pub(super) mod tests;
