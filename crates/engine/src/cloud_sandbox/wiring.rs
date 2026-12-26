//! The manager's view of a running engine: its sessions (the workspace's
//! chats and rows) and its edge (the person's session, or a Cloud
//! computer's vault identity).

use std::path::PathBuf;
use std::sync::Arc;

use halterio_proto::WorkspaceScope;
use halterio_proto::cloud_sandbox::SessionSandbox;

use super::edge::{Credential, HttpSandboxEdge, SandboxEdge};
use super::{EdgeSource, SessionFolder, Sessions};
use crate::auth::Auth;
use crate::workspace_host::WorkspaceHost;

/// The workspace's chats hosted on this engine.
pub struct WorkspaceSessions {
    pub workspace: WorkspaceHost,
    pub device_id: String,
    /// Where projectless sessions' folders are (`Repos::scratch_root`).
    pub scratch_root: PathBuf,
    /// The levels held runs are kept to (`agent_gate`).
    pub enforcement: crate::agent_gate::Enforcement,
}

impl Sessions for WorkspaceSessions {
    fn folder(&self, chat_id: &str) -> Result<SessionFolder, String> {
        let chat = self
            .workspace
            .chat(chat_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("Session {chat_id} isn’t known here."))?;
        if chat.device_id != self.device_id {
            return Err("A session’s sandbox is run by the computer the session is on.".into());
        }
        if chat.archived {
            return Err("This session is archived.".into());
        }
        let cwd = chat
            .cwd
            .clone()
            .filter(|c| !c.is_empty())
            .ok_or("This session has no folder yet.")?;
        let cwd = crate::repos::chat_cwd_path(&cwd, &self.scratch_root)?;
        Ok(SessionFolder {
            cwd,
            title: chat.title.filter(|t| !t.trim().is_empty()),
        })
    }

    fn write(&self, record: &SessionSandbox) {
        if let Err(error) = self.workspace.put_cloud_sandbox(record) {
            tracing::debug!(chat = %record.session_id, %error, "cloud sandbox: row not written");
        }
    }

    fn clear(&self, chat_id: &str) {
        self.workspace.clear_cloud_sandbox(chat_id);
    }

    fn level(&self, chat_id: &str) -> Option<halterio_proto::SandboxLevel> {
        let own = self
            .workspace
            .chat(chat_id)
            .ok()
            .flatten()
            .and_then(|chat| chat.config)
            .map(|config| config.sandbox);
        let held = self.enforcement.level_of(chat_id);
        match (own, held) {
            (Some(own), Some(held)) => Some(crate::agent_gate::at_most(own, held)),
            (own, held) => own.or(held),
        }
    }
}

/// The edge as this engine reaches it.
pub struct EngineEdge {
    pub scope: WorkspaceScope,
    pub workspace: WorkspaceHost,
    pub auth: Option<Auth>,
    pub data_dir: PathBuf,
}

impl EdgeSource for EngineEdge {
    fn edge(&self) -> Result<Arc<dyn SandboxEdge>, String> {
        if let Some(identity) = crate::computer_vault::load(&self.data_dir) {
            return Ok(Arc::new(HttpSandboxEdge::new(
                identity.edge_url().to_string(),
                identity.org_id().to_string(),
                Credential::CloudComputer(identity),
            )));
        }
        let (url, org, token) =
            crate::rpc::person_edge(self.scope, &self.workspace, self.auth.as_ref())
                .ok_or_else(|| crate::cloud_client::UNAVAILABLE.to_string())?;
        Ok(Arc::new(HttpSandboxEdge::new(
            url,
            org,
            Credential::Person(token),
        )))
    }

    fn is_cloud_computer(&self) -> bool {
        crate::computer_vault::load(&self.data_dir).is_some()
    }

    fn host_name(&self) -> Option<String> {
        let own = self.workspace.device_id();
        self.workspace
            .read_devices()
            .ok()?
            .into_iter()
            .find(|d| d.id == own)
            .map(|d| d.name)
    }
}

/// How often the sweeper looks again without a chat change.
const SWEEP_AGAIN: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Delete the sandboxes of sessions archived or deleted here, as the
/// workspace's chats change.
pub fn spawn_sweeper(
    sandboxes: super::CloudSandboxes,
    workspace: WorkspaceHost,
    shutdown: tokio_util::sync::CancellationToken,
) {
    let mut chats = workspace.watch_chats();
    tokio::spawn(async move {
        loop {
            if sandboxes.sessions().is_empty() {
                // Nothing to delete; wait for a change.
            } else {
                let open: std::collections::HashSet<String> = chats
                    .borrow()
                    .iter()
                    .filter(|chat| !chat.archived)
                    .map(|chat| chat.id.clone())
                    .collect();
                // An empty list is a replica not loaded yet, not every
                // session deleted.
                if !open.is_empty() || !chats.borrow().is_empty() {
                    sandboxes.sweep(|chat| open.contains(chat)).await;
                }
            }
            tokio::select! {
                () = shutdown.cancelled() => break,
                changed = chats.changed() => if changed.is_err() { break },
                // A delete that failed (the edge unreachable, or busy past
                // the wait) is tried again without waiting for a chat change.
                () = tokio::time::sleep(SWEEP_AGAIN) => {}
            }
        }
    });
}

/// How often an awake, idle sandbox's record is read again from the edge.
const REFRESH_IDLE: std::time::Duration = std::time::Duration::from_secs(60);

/// Keep the records of idle sandboxes true while nobody asks: the edge
/// stops them after its idle window (`CloudSandboxes::refresh_idle`). One
/// read a minute while any sandbox is awake with nothing running, none
/// otherwise.
pub fn spawn_idle_refresher(
    sandboxes: super::CloudSandboxes,
    shutdown: tokio_util::sync::CancellationToken,
) {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                () = tokio::time::sleep(REFRESH_IDLE) => {}
            }
            sandboxes.refresh_idle().await;
        }
    });
}
