//! The source's side through a real engine: what would start the session by
//! itself, what the plan says, and that looking changes nothing.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use halterio_doc::{
    MessagePart, MessageStatus, QueuedMessage, SessionCommandEntry, SessionCommandPayload,
    SessionCommandStatus,
};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::chat_continuation::RefusalCode;
use halterio_proto::session_pull_requests::PullRequestLinkSource;
use halterio_proto::{
    AgentEvent, ChangeRequestState, ChangeRequestSummary, ChatConfig, HarnessId, Model,
    ReasoningLevel, RunRequest, SteeringMode,
};
use serde_json::json;

use super::super::test_git::{self, Origin, commit, git, refs};
use super::*;
use crate::EngineCore;

const PR: &str = "https://github.com/acme/app/pull/42";

/// An agent whose turn doesn't end, or, asked to "park", ends and leaves the
/// agent running.
struct Busy;

#[async_trait]
impl Harness for Busy {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Busy"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let stays = futures::stream::pending();
        if request.prompt != "park" {
            return Ok(stays.boxed());
        }
        let done = AgentEvent::Done {
            status: halterio_proto::DoneStatus::Completed,
            result: None,
            error: None,
            session_id: Some("native".into()),
        };
        Ok(futures::stream::iter([Ok(done)]).chain(stays).boxed())
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    core: EngineCore,
    origin: Origin,
}

fn config(sandbox: SandboxLevel) -> ChatConfig {
    ChatConfig {
        harness: HarnessId::Mock,
        model: Some("large".into()),
        reasoning: None,
        model_options: Default::default(),
        sandbox,
        account: Some("work".into()),
    }
}

fn message(id: &str, role: MessageRole, text: &str) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: format!("{id}-text"),
            text: text.into(),
        }],
        created_at: 1,
        device_id: "device".into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

/// "main", an idle session in a clean, pushed checkout.
fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let origin = test_git::origin(dir.path());
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Busy));
    let core = EngineCore::assemble(
        &dir.path().join("data"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .rename_device(&core.device_id, "Mac mini")
        .unwrap();
    let path = origin.project.to_string_lossy().into_owned();
    core.workspace
        .create_space("project", &core.device_id, &path, None, true)
        .unwrap();
    let rig = Rig {
        _dir: dir,
        core,
        origin,
    };
    rig.chat("main", None, SandboxLevel::WorkspaceWrite);
    rig.core.workspace.rename_chat("main", "Fix login").unwrap();
    rig.say("main", &message("u1", MessageRole::User, "fix it"));
    rig.say("main", &message("a1", MessageRole::Assistant, "fixed"));
    rig
}

impl Rig {
    fn chat(&self, id: &str, parent: Option<&str>, sandbox: SandboxLevel) {
        self.core
            .workspace
            .create_chat_with_parent(
                id,
                Some("project"),
                Some(&self.core.device_id),
                Some(config(sandbox)),
                Some(self.origin.project.to_string_lossy().into_owned()),
                parent.map(str::to_owned),
            )
            .unwrap();
    }

    fn say(&self, chat: &str, entry: &SessionMessageEntry) {
        let doc = self.core.doc_host.open(chat).unwrap();
        doc.doc().push_message(entry).unwrap();
    }

    fn source(&self) -> ContinuationSource<'_> {
        ContinuationSource {
            workspace: &self.core.workspace,
            doc_host: &self.core.doc_host,
            sessions: &self.core.sessions,
            registry: &self.core.registry,
            repos: &self.core.repos,
            automations: &self.core.automations,
            agent_dialogs: &self.core.agent_dialogs,
            parent_wake: &self.core.parent_wake,
            bot_tasks: &self.core.bot_tasks,
        }
    }

    /// What must not change by looking.
    fn state(&self) -> (Option<Chat>, Vec<SessionMessageEntry>, String, String) {
        let doc = self.core.doc_host.open("main").unwrap();
        // The engine notes a checkout's id and branch by itself.
        let row = self.core.workspace.chat("main").unwrap().map(|chat| Chat {
            checkout_id: None,
            branch: None,
            ..chat
        });
        (
            row,
            doc.doc().read_entries().unwrap(),
            refs(&self.origin.project),
            git(&self.origin.project, &["status", "--porcelain"]),
        )
    }

    async fn ask(
        &self,
        expected_commit: Option<String>,
        history: bool,
    ) -> Result<Prepared, ContinuationRefusal> {
        self.source()
            .prepare(&PrepareChatContinuationRequest {
                chat_id: "main".into(),
                expected_commit,
                history,
            })
            .await
            .unwrap()
    }

    /// [`Self::ask`], which must leave everything as it was.
    async fn look(&self) -> Result<Prepared, ContinuationRefusal> {
        let before = self.state();
        let answer = self.ask(None, false).await;
        assert_eq!(before, self.state(), "the source is as it was");
        answer
    }

    async fn refused(&self) -> ContinuationRefusal {
        self.look().await.expect_err("refused")
    }

    /// Start a turn that doesn't end.
    async fn work(&self, chat: &str) {
        let mut statuses = self.core.sessions.watch_sessions();
        let request = RunRequest {
            harness: Some(HarnessId::Mock),
            ..run_request(&self.origin.project)
        };
        self.core
            .sessions
            .dispatch(chat, HarnessId::Mock, request, None)
            .await
            .unwrap();
        statuses
            .wait_for(|sessions| {
                sessions
                    .iter()
                    .any(|s| s.chat_id == chat && s.status == SessionStatus::Working)
            })
            .await
            .unwrap();
    }
}

fn run_request(cwd: &Path) -> RunRequest {
    serde_json::from_value(json!({
        "prompt": "go",
        "cwd": cwd,
        "sandbox": "workspace-write",
        "autoApprove": false,
    }))
    .unwrap()
}

/// A prompt in the ledger that no turn has taken yet.
fn prompt_on_its_way(rig: &Rig, chat: &str) {
    let doc = rig.core.doc_host.open(chat).unwrap();
    doc.doc()
        .queue_command(&SessionCommandEntry {
            id: "c1".into(),
            payload: SessionCommandPayload::Run {
                request: run_request(&rig.origin.project),
                message_id: "u9".into(),
            },
            issued_by: "device".into(),
            issued_at: Utc::now().timestamp_millis(),
            based_on: None,
            expires_at: None,
            status: SessionCommandStatus::Pending,
            resolution: None,
            agent: None,
        })
        .unwrap();
}

#[tokio::test]
async fn an_idle_session_answers_with_its_plan_and_later_its_history() {
    let rig = rig();
    let head = git(&rig.origin.project, &["rev-parse", "HEAD"]);
    let first = rig.look().await.unwrap();
    let project = rig.origin.project.to_string_lossy().into_owned();
    assert_eq!(
        first,
        Prepared {
            plan: ContinuationPlan {
                chat_id: "main".into(),
                device_id: rig.core.device_id.clone(),
                device_name: "Mac mini".into(),
                title: "Fix login".into(),
                // No account: it names a sign-in on this computer.
                config: Some(ChatConfig {
                    account: None,
                    ..config(SandboxLevel::WorkspaceWrite)
                }),
                held_at: None,
                root: project.clone(),
                cwd: project,
                subfolder: None,
                branch: Some("main".into()),
                commit: head.clone(),
                origin_url: rig.origin.bare.to_string_lossy().into_owned(),
                github_repo: None,
                pull_request: None,
                submodules: false,
                hidden_edits: 0,
            },
            entries: None,
            omitted: 0,
        }
    );
    let before = rig.state();
    let second = rig.ask(Some(head), true).await.unwrap();
    assert_eq!(before, rig.state());
    assert_eq!(second.plan, first.plan);
    assert_eq!(second.entries.as_ref(), Some(&before.1));

    // The commit moved since: also to one that is pushed.
    commit(&rig.origin.project, "two", "2");
    git(&rig.origin.project, &["push", "-q"]);
    let moved = rig.ask(Some(first.plan.commit), true).await.unwrap_err();
    assert_eq!(moved.code, RefusalCode::CheckoutChanged);
    rig.core.shutdown().await;
}

#[tokio::test]
async fn the_plan_names_what_the_target_and_the_dialog_need() {
    let rig = rig();
    let p = &rig.origin.project;
    commit(p, ".gitmodules", "");
    git(p, &["push", "-q"]);
    git(p, &["update-index", "--assume-unchanged", "README.md"]);
    let workspace = &rig.core.workspace;
    workspace
        .link_pull_request("main", PR, PullRequestLinkSource::Created)
        .unwrap();
    assert_eq!(rig.look().await.unwrap().plan.pull_request, None, "unread");
    workspace
        .set_pull_request_summary("main", PR, &pull_request(ChangeRequestState::Open))
        .unwrap();
    rig.core
        .sessions
        .enforcement()
        .hold("main", SandboxLevel::WorkspaceWrite);
    let plan = rig.look().await.unwrap().plan;
    assert_eq!(plan.pull_request, Some(42));
    assert_eq!(plan.held_at, Some(SandboxLevel::WorkspaceWrite));
    assert!(plan.submodules);
    assert_eq!(plan.hidden_edits, 1);

    // Held or Read only: only the person can push what is missing.
    std::fs::write(p.join("new"), "x").unwrap();
    assert_eq!(rig.refused().await.push, Some(PushBy::Person));
    rig.core.shutdown().await;
}

/// The address goes over the wire without its credentials, and `owner/name`
/// is still known. SSH here is a script that answers from the bare
/// repository, whatever the host.
#[cfg(unix)]
#[tokio::test]
async fn credentials_in_the_origin_never_leave() {
    use std::os::unix::fs::PermissionsExt;
    let rig = rig();
    let p = &rig.origin.project;
    let ssh = rig.origin.bare.with_file_name("ssh");
    let bare = rig.origin.bare.display();
    std::fs::write(&ssh, format!("#!/bin/sh\nexec git-upload-pack '{bare}'\n")).unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(p, &["config", "core.sshCommand", ssh.to_str().unwrap()]);
    git(p, &["config", "ssh.variant", "simple"]);
    let url = "ssh://git:hunter2@github.com/acme/app.git";
    git(p, &["remote", "set-url", "origin", url]);
    let answer = rig.look().await.unwrap();
    assert_eq!(answer.plan.origin_url, "ssh://git@github.com/acme/app.git");
    assert_eq!(answer.plan.github_repo.as_deref(), Some("acme/app"));
    let wire = serde_json::to_string(&answer).unwrap();
    assert!(!wire.contains("hunter2"), "{wire}");
    rig.core.shutdown().await;
}

/// A Cloud computer's GitHub access.
#[cfg(unix)]
struct Access(PathBuf);

#[cfg(unix)]
#[async_trait]
impl crate::registry::RunEnvironment for Access {
    async fn prepare(&self, _: HarnessId, _: &mut RunRequest) -> Result<(), String> {
        Ok(())
    }
    async fn github_access(&self, repo: &str) -> Result<(), String> {
        std::fs::write(&self.0, repo).map_err(|error| error.to_string())
    }
}

/// It lasts an hour, so it is renewed before origin is asked.
#[cfg(unix)]
#[tokio::test]
async fn github_access_is_renewed_before_origin_is_asked() {
    use std::os::unix::fs::PermissionsExt;
    let rig = rig();
    let p = &rig.origin.project;
    let (ssh, pass) = (
        rig.origin.bare.with_file_name("ssh"),
        rig.origin.bare.with_file_name("pass"),
    );
    let bare = rig.origin.bare.display();
    let script = format!(
        "#!/bin/sh\ntest -f '{}' && exec git-upload-pack '{bare}'\n",
        pass.display()
    );
    std::fs::write(&ssh, script).unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(p, &["config", "core.sshCommand", ssh.to_str().unwrap()]);
    git(p, &["config", "ssh.variant", "simple"]);
    let url = "git@github.com:acme/app.git";
    git(p, &["remote", "set-url", "origin", url]);
    assert_eq!(rig.refused().await.code, RefusalCode::OriginUnreachable);
    let access = Arc::new(Access(pass.clone()));
    rig.core.registry.set_run_environment(access);
    rig.look().await.unwrap();
    assert_eq!(std::fs::read_to_string(pass).unwrap(), "acme/app");
    rig.core.shutdown().await;
}

fn pull_request(state: ChangeRequestState) -> ChangeRequestSummary {
    ChangeRequestSummary {
        provider: "github".into(),
        number: 42,
        title: "Fix login".into(),
        url: PR.into(),
        state,
        base_ref: "main".into(),
        head_ref: "feat/x".into(),
    }
}

#[tokio::test]
async fn only_a_session_of_its_own_continues() {
    let rig = rig();
    let row = rig.core.workspace.chat("main").unwrap().unwrap();
    rig.chat("other", None, SandboxLevel::WorkspaceWrite);
    let side = Chat {
        parent_chat_id: Some("other".into()),
        ..row.clone()
    };
    rig.core.workspace.import_chat_row(&side).unwrap();
    assert_eq!(rig.refused().await.code, RefusalCode::NotItsOwnSession);
    rig.core.workspace.import_chat_row(&row).unwrap();
    rig.look().await.unwrap();
    rig.core
        .workspace
        .set_hive_bug("main", halterio_proto::hive::Species::Bee, &[], &[])
        .unwrap();
    assert_eq!(rig.refused().await.code, RefusalCode::NotItsOwnSession);

    // Another computer's session is that computer's to check.
    rig.core
        .workspace
        .import_chat_row(&Chat {
            id: "theirs".into(),
            device_id: "studio".into(),
            ..row
        })
        .unwrap();
    for id in ["theirs", "nobody"] {
        let request = PrepareChatContinuationRequest {
            chat_id: id.into(),
            expected_commit: None,
            history: false,
        };
        assert!(rig.source().prepare(&request).await.is_err(), "{id}");
    }
    rig.core.shutdown().await;
}

#[tokio::test]
async fn an_open_question_refuses() {
    let rig = rig();
    let dialog = serde_json::from_value(json!({
        "title": "Which one?",
        "blocks": [{ "type": "text", "text": "Pick" }],
    }))
    .unwrap();
    let id = rig.core.agent_dialogs.ask("main", dialog).unwrap();
    assert_eq!(rig.refused().await.code, RefusalCode::WaitingForAnswer);
    rig.core.agent_dialogs.withdraw("main", Some(&id)).unwrap();
    rig.look().await.unwrap();

    rig.work("main").await;
    rig.core.sessions.set_awaiting_user("main", true);
    assert_eq!(rig.refused().await.code, RefusalCode::WaitingForAnswer);
    rig.core.shutdown().await;
}

#[tokio::test]
async fn a_turn_running_or_on_its_way_refuses() {
    let rig = rig();
    prompt_on_its_way(&rig, "main");
    // Before the host has looked at the ledger: the status is still idle.
    assert_eq!(rig.core.sessions.session_status("main"), None);
    let refusal = rig.ask(None, false).await.unwrap_err();
    assert_eq!(refusal.code, RefusalCode::Working);
    rig.core.shutdown().await;

    let rig = self::rig();
    rig.work("main").await;
    assert_eq!(rig.refused().await.code, RefusalCode::Working);
    rig.core.shutdown().await;
}

/// 6, between two turns: the agent listens, although nothing runs.
#[tokio::test]
async fn a_voice_call_refuses_until_it_ends() {
    let rig = rig();
    let request = RunRequest {
        harness: Some(HarnessId::Mock),
        prompt: "park".into(),
        ..run_request(&rig.origin.project)
    };
    let sessions = &rig.core.sessions;
    let mut statuses = sessions.watch_sessions();
    let run = sessions.dispatch("main", HarnessId::Mock, request, None);
    run.await.unwrap();
    while sessions.turn_in_flight("main") {
        statuses.changed().await.unwrap();
    }
    rig.look().await.expect("an agent that waits isn’t working");
    let call = sessions.test_voice_call("main").expect("it still runs");
    assert_eq!(rig.refused().await.code, RefusalCode::Working);
    drop(call);
    rig.look().await.unwrap();
    rig.core.shutdown().await;
}

/// Deleted meanwhile: there is nothing to say a sentence about.
#[tokio::test]
async fn a_deleted_session_isnt_checked() {
    let rig = rig();
    rig.look().await.unwrap();
    rig.core.workspace.delete_chat("main").unwrap();
    let request = PrepareChatContinuationRequest {
        chat_id: "main".into(),
        expected_commit: None,
        history: true,
    };
    let error = rig.source().prepare(&request).await.unwrap_err();
    assert!(error.to_string().contains("no longer exists"), "{error}");
    rig.core.shutdown().await;
}

fn queued(send_at: Option<i64>) -> QueuedMessage {
    QueuedMessage {
        id: "q1".into(),
        text: "and then".into(),
        attachments: Vec::new(),
        hold_for_turn_end: false,
        issued_by: "device".into(),
        issued_at: 1,
        edited_at: None,
        delivery_gate: None,
        send_at,
        seal: None,
    }
}

#[tokio::test]
async fn a_queued_or_a_scheduled_message_refuses() {
    for send_at in [None, Some(Utc::now().timestamp_millis() + 3_600_000)] {
        let rig = rig();
        let doc = rig.core.doc_host.open("main").unwrap();
        doc.doc().push_queued(&queued(send_at)).unwrap();
        let refusal = rig.ask(None, false).await.unwrap_err();
        assert_eq!(refusal.code, RefusalCode::QueuedMessage, "{send_at:?}");
        rig.core.shutdown().await;
    }
}

#[tokio::test]
async fn a_watcher_refuses_until_it_is_dismissed() {
    let rig = rig();
    rig.core
        .automations
        .start_watcher(crate::automations::WatchSpec {
            chat_id: "main".into(),
            on: "the nightly build".into(),
            triggers: vec![
                serde_json::from_value(json!({
                    "kind": "schedule", "preset": "once", "tz": "UTC",
                    "at": Utc::now() + chrono::Duration::hours(1),
                }))
                .unwrap(),
            ],
            ..Default::default()
        })
        .unwrap();
    let refusal = rig.refused().await;
    assert_eq!(refusal.code, RefusalCode::Watching);
    assert!(
        refusal.message.contains("waiting on the nightly build."),
        "{refusal:?}"
    );
    let watcher = rig.core.automations.messaging("main").unwrap().remove(0);
    rig.core.automations.delete(&watcher.id).unwrap();
    rig.look().await.unwrap();
    rig.core.shutdown().await;
}

#[tokio::test]
async fn an_automation_that_messages_it_refuses_while_it_is_on() {
    let rig = rig();
    let automation = serde_json::from_value(json!({
        "name": "Nightly",
        "projectId": "project",
        "triggers": [{ "kind": "schedule", "preset": "daily", "time": "09:00", "tz": "UTC" }],
        "action": { "kind": "message_chat", "chat": "main", "harness": "mock", "prompt": "Look" },
    }))
    .unwrap();
    let saved = rig.core.automations.save(automation, false).unwrap();
    let refusal = rig.refused().await;
    assert_eq!(refusal.code, RefusalCode::AutomationMessages);
    assert!(refusal.message.contains("“Nightly”"), "{refusal:?}");
    rig.core.automations.set_enabled(&saved.id, false).unwrap();
    rig.look().await.unwrap();
    rig.core.shutdown().await;
}

fn goal() -> halterio_proto::goals::SessionGoal {
    halterio_proto::goals::SessionGoal::new("main", "make it pass", None, None, Utc::now())
}

#[tokio::test]
async fn an_active_goal_refuses_and_a_paused_one_doesnt() {
    let rig = rig();
    rig.core.workspace.put_goal(&goal()).unwrap();
    assert_eq!(rig.refused().await.code, RefusalCode::ActiveGoal);
    rig.core
        .workspace
        .put_goal(&halterio_proto::goals::SessionGoal {
            status: halterio_proto::goals::GoalStatus::Paused,
            ..goal()
        })
        .unwrap();
    rig.look().await.unwrap();
    rig.core.shutdown().await;
}

#[tokio::test]
async fn a_wait_for_a_limit_and_a_retry_refuse() {
    let rig = rig();
    let limits = rig.core.sessions.limit_book().unwrap();
    let stop = |resets_at| crate::limit_resume::TurnEnd {
        message_id: Some("u1".into()),
        attachments: Vec::new(),
        stop: Some(crate::limit_resume::LimitStop {
            resets_at,
            from_text: true,
        }),
    };
    let soon = Utc::now() + chrono::Duration::hours(1);
    for resets_at in [Some(soon), None] {
        // Without a time, the account is asked for one first.
        limits.turn_ended(
            "main",
            HarnessId::Mock,
            stop(resets_at),
            || false,
            Utc::now(),
        );
        assert!(limits.pending("main"), "{resets_at:?}");
        let refusal = rig.ask(None, false).await.unwrap_err();
        assert_eq!(refusal.code, RefusalCode::AboutToRetry);
    }
    limits.forget("main");
    rig.look().await.unwrap();

    let retries = rig.core.sessions.retry_book().unwrap();
    retries.turn_ended(
        "main",
        HarnessId::Mock,
        crate::turn_retry::TurnEnd {
            message_id: Some("u1".into()),
            attachments: Vec::new(),
            cause: Some(halterio_proto::turn_retry::TransientCause::Overloaded),
        },
        true,
        || false,
        Utc::now(),
    );
    let refusal = rig.ask(None, false).await.unwrap_err();
    assert_eq!(refusal.code, RefusalCode::AboutToRetry);
    rig.core.shutdown().await;
}

#[tokio::test]
async fn fixing_the_checks_of_an_open_pull_request_refuses() {
    let rig = rig();
    let workspace = &rig.core.workspace;
    workspace
        .link_pull_request("main", PR, PullRequestLinkSource::Created)
        .unwrap();
    workspace
        .set_pull_request_summary("main", PR, &pull_request(ChangeRequestState::Open))
        .unwrap();
    rig.look().await.expect("off by default");
    workspace
        .set_pull_request_auto_fix("main", PR, true)
        .unwrap();
    let refusal = rig.refused().await;
    assert_eq!(refusal.code, RefusalCode::FixingChecks);
    assert!(refusal.message.contains("#42"), "{refusal:?}");
    workspace
        .set_pull_request_summary("main", PR, &pull_request(ChangeRequestState::Merged))
        .unwrap();
    rig.look().await.expect("a merged one has nothing to fix");
    rig.core.shutdown().await;
}

#[tokio::test]
async fn a_side_chat_at_work_refuses_here_and_elsewhere_and_below() {
    let rig = rig();
    rig.chat("side", Some("main"), SandboxLevel::WorkspaceWrite);
    rig.chat("below", Some("side"), SandboxLevel::WorkspaceWrite);
    rig.look().await.unwrap();
    rig.work("below").await;
    assert_eq!(rig.refused().await.code, RefusalCode::SideChatWorking);
    rig.core.shutdown().await;

    // On another computer: as its row says.
    let rig = self::rig();
    let row = rig.core.workspace.chat("main").unwrap().unwrap();
    rig.core
        .workspace
        .import_chat_row(&Chat {
            id: "far".into(),
            device_id: "studio".into(),
            parent_chat_id: Some("main".into()),
            ..row
        })
        .unwrap();
    let session = |status| {
        serde_json::from_value::<halterio_proto::Session>(json!({
            "chatId": "far", "deviceId": "studio", "status": status,
            "startedAt": null, "updatedAt": Utc::now(),
        }))
        .unwrap()
    };
    rig.core.workspace.record_session(&session("working"));
    assert_eq!(rig.refused().await.code, RefusalCode::SideChatWorking);
    rig.core.workspace.record_session(&session("idle"));
    rig.look().await.unwrap();
    rig.core.shutdown().await;
}

#[tokio::test]
async fn a_session_without_a_message_or_a_folder_refuses() {
    let rig = rig();
    let row = rig.core.workspace.chat("main").unwrap().unwrap();
    rig.core
        .workspace
        .import_chat_row(&Chat { cwd: None, ..row })
        .unwrap();
    assert_eq!(rig.refused().await.code, RefusalCode::FolderGone);

    rig.chat("empty", None, SandboxLevel::WorkspaceWrite);
    let request = PrepareChatContinuationRequest {
        chat_id: "empty".into(),
        expected_commit: None,
        history: false,
    };
    let refusal = rig.source().prepare(&request).await.unwrap().unwrap_err();
    assert_eq!(refusal.code, RefusalCode::NothingYet);
    rig.core.shutdown().await;
}

/// 19 and 19b, by the other sessions of the same checkout.
#[tokio::test]
async fn who_shares_the_folder_decides_who_can_push() {
    let rig = rig();
    let p = &rig.origin.project;
    std::fs::write(p.join("new"), "x").unwrap();
    assert_eq!(rig.refused().await.push, Some(PushBy::Agent));

    // In a worktree of its own inside the project: not the same checkout.
    git(p, &["worktree", "add", "-q", "build/other", "-b", "other"]);
    rig.chat("apart", None, SandboxLevel::WorkspaceWrite);
    let mut row = rig.core.workspace.chat("apart").unwrap().unwrap();
    row.cwd = Some(p.join("build/other").to_string_lossy().into_owned());
    rig.core.workspace.import_chat_row(&row).unwrap();
    assert_eq!(rig.refused().await.push, Some(PushBy::Agent));

    row.cwd = Some(p.join("app").to_string_lossy().into_owned());
    row.title = Some("Tidy up".into());
    rig.core.workspace.import_chat_row(&row).unwrap();
    assert_eq!(rig.refused().await.push, Some(PushBy::AgentInSharedFolder));
    rig.work("apart").await;
    let refusal = rig.refused().await;
    assert_eq!(refusal.code, RefusalCode::UncommittedWhileShared);
    assert!(refusal.message.contains("“Tidy up”"), "{refusal:?}");
    rig.core.shutdown().await;

    let rig = self::rig();
    let mut row = rig.core.workspace.chat("main").unwrap().unwrap();
    row.config = Some(config(SandboxLevel::ReadOnly));
    rig.core.workspace.import_chat_row(&row).unwrap();
    std::fs::write(rig.origin.project.join("new"), "x").unwrap();
    assert_eq!(rig.refused().await.push, Some(PushBy::Person));
    rig.core.shutdown().await;
}

/// What starts between the first look and the one with the history, and
/// while origin answers that one.
#[tokio::test]
async fn a_start_between_two_looks_refuses() {
    let rig = rig();
    let commit = rig.look().await.unwrap().plan.commit;
    rig.core.workspace.put_goal(&goal()).unwrap();
    let refusal = rig.ask(Some(commit), true).await.unwrap_err();
    assert_eq!(refusal.code, RefusalCode::ActiveGoal);
    rig.core.shutdown().await;
}

/// Holds origin's answer until told: `git-upload-pack` behind two pipes.
#[cfg(unix)]
struct SlowOrigin {
    asked: PathBuf,
    go: PathBuf,
}

#[cfg(unix)]
impl SlowOrigin {
    fn before(rig: &Rig) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = rig.origin.bare.parent().unwrap();
        let (asked, go) = (dir.join("asked"), dir.join("go"));
        for pipe in [&asked, &go] {
            let made = std::process::Command::new("mkfifo").arg(pipe).status();
            assert!(made.unwrap().success());
        }
        let script = dir.join("upload-pack");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho asked > '{}'\nread _ < '{}'\nexec git-upload-pack \"$@\"\n",
                asked.display(),
                go.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(
            &rig.origin.project,
            &[
                "config",
                "remote.origin.uploadpack",
                script.to_str().unwrap(),
            ],
        );
        Self { asked, go }
    }

    /// Once git has asked: `change`, then let origin answer.
    async fn meanwhile(self, change: impl FnOnce()) {
        let asked = self.asked;
        tokio::task::spawn_blocking(move || std::fs::read_to_string(asked).unwrap())
            .await
            .unwrap();
        change();
        let go = self.go;
        tokio::task::spawn_blocking(move || std::fs::write(go, "go\n").unwrap())
            .await
            .unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn what_changes_while_origin_answers_refuses() {
    type Change = fn(&Rig);
    let cases: [(Change, RefusalCode); 4] = [
        (
            |rig| {
                let doc = rig.core.doc_host.open("main").unwrap();
                let later = Utc::now().timestamp_millis() + 3_600_000;
                doc.doc().push_queued(&queued(Some(later))).unwrap();
            },
            RefusalCode::QueuedMessage,
        ),
        (
            |rig| drop(commit(&rig.origin.project, "two", "2")),
            RefusalCode::CheckoutChanged,
        ),
        (
            |rig| std::fs::write(rig.origin.project.join("new"), "x").unwrap(),
            RefusalCode::Uncommitted,
        ),
        // A whole turn, started and ended.
        (
            |rig| rig.say("main", &message("u2", MessageRole::User, "more")),
            RefusalCode::Working,
        ),
    ];
    for (change, code) in cases {
        let rig = rig();
        let origin = SlowOrigin::before(&rig);
        let (answer, ()) = tokio::join!(rig.ask(None, true), origin.meanwhile(|| change(&rig)));
        assert_eq!(answer.unwrap_err().code, code);
        rig.core.shutdown().await;
    }
}
