//! The engine side of automations: projects and chats from the workspace,
//! runs through the chat's durable command ledger (the same path a send
//! from the composer takes), session status, worktrees and banners.

use std::path::Path;
use std::sync::Arc;

use halterio_doc::SessionCommandPayload;
use halterio_proto::{HarnessId, RunRequest, SandboxLevel, Session, SessionStatus, WorktreeSpec};
use tokio::sync::watch;

use halterio_proto::automations::LevelSupport;

use super::{ChatHome, ChatInfo, Host, Project, StartChat};
use crate::sessions::Decision;
use crate::{DocHost, Repos, SessionsEngine, WorkspaceHost, desktop_notify::ViewportFocus};

pub(crate) struct EngineHost {
    pub workspace: WorkspaceHost,
    pub doc_host: DocHost,
    pub sessions: SessionsEngine,
    pub repos: Repos,
    pub registry: Arc<crate::HarnessRegistry>,
    pub device_id: String,
    pub data_dir: std::path::PathBuf,
    pub focus: ViewportFocus,
}

impl EngineHost {
    pub(crate) fn new(
        workspace: WorkspaceHost,
        doc_host: DocHost,
        sessions: SessionsEngine,
        repos: Repos,
        registry: Arc<crate::HarnessRegistry>,
        device_id: String,
        data_dir: std::path::PathBuf,
        focus: ViewportFocus,
    ) -> Arc<Self> {
        Arc::new(Self {
            workspace,
            doc_host,
            sessions,
            repos,
            registry,
            device_id,
            data_dir,
            focus,
        })
    }

    fn session(&self, chat_id: &str) -> Option<Session> {
        self.sessions
            .watch_sessions()
            .borrow()
            .iter()
            .find(|s| s.chat_id == chat_id)
            .cloned()
    }

    /// The app's banner preferences (`ui-settings.json`), as desktop_notify reads them.
    fn banners_allowed(&self) -> bool {
        if !crate::desktop_notify::enabled() {
            return false;
        }
        let value = std::fs::read(self.data_dir.join("ui-settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
        let flag = |key: &str| {
            value
                .as_ref()
                .and_then(|v| v.get(key))
                .and_then(|v| v.as_bool())
                .unwrap_or(true)
        };
        flag("notificationsEnabled") && !(flag("notificationsBackgroundOnly") && self.focus.any())
    }
}

#[async_trait::async_trait]
impl Host for EngineHost {
    fn hold_chat(&self, chat_id: &str, level: halterio_proto::SandboxLevel) {
        self.sessions.enforcement().hold(chat_id, level);
    }

    fn level_support(&self) -> LevelSupport {
        LevelSupport {
            agents: self
                .registry
                .holding_levels()
                .into_iter()
                .map(|(id, _)| id)
                .collect(),
            prefers_full_access: crate::sessions::unheld_falls_back(Some(&self.data_dir)),
            windows: cfg!(windows),
        }
    }

    fn project(&self, id: &str) -> Option<Project> {
        let space = self.workspace.space(id).ok().flatten()?;
        // Automations run on the device that owns the project's folder.
        if space.device_id != self.device_id {
            return None;
        }
        Some(Project {
            id: space.id.clone(),
            name: space.display_name().to_string(),
            path: space.path.clone().into(),
            github_repo: space.github_repo.clone(),
        })
    }

    fn chat(&self, id: &str) -> Option<ChatInfo> {
        let chat = self.workspace.chat(id).ok().flatten()?;
        Some(ChatInfo {
            archived: chat.archived,
            paused: crate::hive_threads::is_paused_lead(&self.workspace, id),
            bug: self
                .workspace
                .hive_bugs()
                .iter()
                .any(|bug| bug.session_id == id),
            harness: chat.config.as_ref().map(|c| c.harness),
            sandbox: chat.config.as_ref().map(|c| c.sandbox),
            held: self.sessions.enforcement().is_marked(id),
            cwd: chat.cwd,
            branch: chat.branch,
        })
    }

    async fn start_chat(&self, spec: StartChat) -> Result<(), String> {
        let failed = |e: crate::EngineError| e.to_string();
        self.workspace
            .create_chat_with_parent(
                &spec.chat_id,
                Some(&spec.project.id),
                None,
                Some(spec.config.clone()),
                None,
                None,
            )
            .map_err(failed)?;
        self.workspace
            .rename_chat(&spec.chat_id, &spec.title)
            .map_err(failed)?;
        let repo = spec.project.path.to_string_lossy().to_string();
        let request = RunRequest {
            account: None,
            prompt: spec.prompt,
            harness: Some(spec.config.harness),
            model: spec.config.model.clone(),
            reasoning: spec.config.reasoning,
            model_options: Default::default(),
            cwd: repo.clone(),
            sandbox: spec.config.sandbox,
            auto_approve: spec.auto_approve,
            resume: None,
            attachments: Vec::new(),
            worktree: spec.worktree_base.map(|base| WorktreeSpec {
                repo_path: repo,
                base,
                space_id: Some(spec.project.id.clone()),
            }),
            mcp: None,
            env: Default::default(),
        };
        let message_id = uuid::Uuid::new_v4().to_string();
        if let Some(unheld) = spec.unheld {
            self.sessions
                .unheld_decisions()
                .record(&spec.chat_id, Some(&message_id), unheld);
        }
        self.doc_host
            .queue_command(
                &spec.chat_id,
                SessionCommandPayload::Run {
                    request,
                    message_id,
                },
            )
            .map_err(failed)?;
        Ok(())
    }

    async fn send_to_chat(
        &self,
        chat_id: &str,
        text: &str,
        auto_approve: bool,
        may_steer: bool,
        unheld: Option<Decision>,
    ) -> Result<Option<String>, String> {
        let chat = self
            .workspace
            .chat(chat_id)
            .ok()
            .flatten()
            .ok_or("The chat is gone")?;
        let session = self.session(chat_id);
        let baseline = session.as_ref().and_then(|s| s.last_completed_turn.clone());
        let working = session.as_ref().is_some_and(|s| {
            matches!(
                s.status,
                SessionStatus::Working | SessionStatus::AwaitingInput
            )
        });
        if working && !may_steer {
            return Err("The session started a turn before this automation’s message went out; \
                        it isn’t added to a turn already running"
                .into());
        }
        let message_id = uuid::Uuid::new_v4().to_string();
        // For this message's run only: not a live turn it steers, nor a
        // later one.
        if !working && let Some(unheld) = unheld {
            self.sessions
                .unheld_decisions()
                .record(chat_id, Some(&message_id), unheld);
        }
        let payload = if working {
            SessionCommandPayload::Steer {
                prompt: text.to_string(),
                message_id: Some(message_id),
            }
        } else {
            let config = chat.config.clone();
            let cwd = chat
                .cwd
                .clone()
                .or_else(|| {
                    chat.space_id
                        .as_deref()
                        .and_then(|s| self.workspace.space(s).ok().flatten())
                        .map(|s| s.path)
                })
                .ok_or("The chat has no folder")?;
            SessionCommandPayload::Run {
                request: RunRequest {
                    account: None,
                    prompt: text.to_string(),
                    harness: config.as_ref().map(|c| c.harness),
                    model: config.as_ref().and_then(|c| c.model.clone()),
                    reasoning: config.as_ref().and_then(|c| c.reasoning),
                    model_options: config
                        .as_ref()
                        .map(|c| c.model_options.clone())
                        .unwrap_or_default(),
                    cwd,
                    sandbox: config
                        .as_ref()
                        .map(|c| c.sandbox)
                        .unwrap_or(SandboxLevel::ReadOnly),
                    auto_approve,
                    resume: None,
                    attachments: Vec::new(),
                    worktree: None,
                    mcp: None,
                    env: Default::default(),
                },
                message_id,
            }
        };
        self.doc_host
            .queue_command(chat_id, payload)
            .map_err(|e| e.to_string())?;
        Ok(baseline)
    }

    async fn interrupt(&self, chat_id: &str) {
        if let Err(err) = self
            .doc_host
            .queue_command(chat_id, SessionCommandPayload::Interrupt {})
        {
            tracing::warn!(chat = %chat_id, error = %err, "automation interrupt failed");
        }
    }

    fn archive_chat(&self, chat_id: &str) {
        if let Err(err) = self.workspace.set_chat_archived(chat_id, true) {
            tracing::warn!(chat = %chat_id, error = %err, "archiving an automation chat failed");
        }
    }

    async fn remove_worktree(&self, repo: &Path, worktree: &Path) -> Result<(), String> {
        self.repos
            .delete_worktree(repo, worktree)
            .await
            .map_err(|e| e.to_string())
    }

    fn notify(&self, title: &str, body: &str, chat_id: Option<&str>) {
        tracing::info!(title, body, "automation notice");
        if self.banners_allowed() {
            // IM38: a run's question is a request; the rest are notices.
            let kind = if body == "Waiting on your input" {
                crate::notify_hook::Kind::Request
            } else {
                crate::notify_hook::Kind::Notice
            };
            crate::notify_hook::post(&self.data_dir, kind, title, body, chat_id);
        }
    }

    fn last_reply(&self, chat_id: &str) -> Option<String> {
        let entries = self
            .doc_host
            .open(chat_id)
            .ok()?
            .doc()
            .read_entries()
            .ok()?;
        crate::session_import::last_reply(&entries)
    }

    async fn stop_check(&self, harness: HarnessId, prompt: &str) -> Option<String> {
        let titles = self.sessions.titles()?;
        titles
            .run_text_model(
                &titles.text_settings(),
                harness,
                super::stop_condition::INSTRUCTIONS,
                prompt,
                super::stop_condition::ATTEMPT_TIMEOUT,
                super::stop_condition::clean,
            )
            .await
    }

    fn chat_home(&self, chat_id: &str) -> Option<ChatHome> {
        let chat = self.workspace.chat(chat_id).ok().flatten()?;
        if chat.device_id != self.device_id || chat.archived {
            return None;
        }
        let project_id = chat.space_id.clone()?;
        let harness = chat.config.as_ref().map(|c| c.harness)?;
        Some(ChatHome {
            project_id,
            harness,
            // As a queued message runs: the last run's approval setting.
            auto_approve: self
                .sessions
                .last_request(chat_id)
                .is_some_and(|r| r.auto_approve),
        })
    }

    fn show_watcher_line(&self, chat_id: &str, on: &str, link: Option<&str>) {
        let params = crate::chat_waiting::Params {
            chat_id: chat_id.to_string(),
            on: Some(on.to_string()),
            needs_you: false,
            link: link.map(str::to_string),
            ended: false,
        };
        if let Err(error) = crate::chat_waiting::set(&self.workspace, &self.doc_host, params) {
            tracing::warn!(chat = %chat_id, %error, "couldn't show a watcher's line");
        }
    }

    fn end_watcher_line(&self, chat_id: &str, on: &str) {
        if let Err(error) =
            crate::chat_waiting::end_if_on(&self.workspace, &self.doc_host, chat_id, on)
        {
            tracing::warn!(chat = %chat_id, %error, "couldn't end a watcher's line");
        }
    }

    /// The merged rows: this engine's live status, plus the stored rows
    /// that still say how a run ended across a restart.
    fn sessions(&self) -> Option<watch::Receiver<Vec<Session>>> {
        Some(
            self.workspace
                .merged_sessions_watch(self.sessions.watch_sessions()),
        )
    }
}
