//! Hand a session off to another computer (docs/design/session-handoff.md,
//! `crate::chat_handoff`).
//!
//! `HandOffChat` runs on the session's own computer (it is `forwardable`, so
//! a phone or a third computer can ask for it). Every step on the target
//! goes through [`EngineRpc::call_on`], so routing and its checks apply:
//!
//! 1. `PrepareChatHandoff`: the target has the agent and finds (or clones)
//!    the project. Nothing has stopped yet, so a target that can't take the
//!    session costs nothing.
//! 2. The turn here stops, its queue held.
//! 3. The checkout's state and the conversation go over in pieces.
//! 4. `ReceiveChatHandoff`: the target makes the worktree and takes in the
//!    conversation. It doesn't run anything yet.
//! 5. The session's row names the target from here on: the one moment it
//!    changes hands, so it never works in both places.
//! 6. `StartHandedOffChat`: the target goes on with it.
//!
//! Whatever fails before 5 leaves the session here, stopped, with all its
//! files; when 6 fails, 5 is taken back.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use base64::engine::general_purpose::STANDARD as BASE64;
use halterio_doc::{
    ForkKind, ForkResume, ForkSeam, MessagePart, MessageRole, MessageStatus, SessionMessageEntry,
};
use halterio_proto::chat_handoff::{
    HANDOFF_CHUNK_BYTES, HandOffChatRequest, HandOffChatResult, HandoffFile,
    PrepareChatHandoffRequest, PrepareChatHandoffResult, PutChatHandoffChunkRequest,
    ReceiveChatHandoffRequest, StartHandedOffChatRequest,
};
use halterio_proto::goals::{GoalAction, SessionGoal};
use halterio_proto::{Chat, Repo, SandboxLevel};

use super::*;
use crate::chat_handoff::{Package, Staging, Started, known_commits, note, origin, pack, unpack};

/// What the session is told when it goes on at once. What changed around it
/// is in the seam's note.
const KEEP_WORKING: &str = "Continue where you left off.";
/// How long queued messages wait for the first turn to start ahead of them.
const TURN_STARTS: Duration = Duration::from_secs(10);
/// Waits between tries to start the session on the target. Its answer can get
/// lost; asked again, it starts once.
const START_RETRIES: [u64; 4] = [1, 3, 6, 10];
/// How long the target's own row may take to show up here.
const ROW_ARRIVES: Duration = Duration::from_secs(10);

/// Handoffs under way, by the session they send or make.
static UNDER_WAY: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct UnderWay(String);

impl UnderWay {
    fn begin(key: String) -> Result<Self, RpcError> {
        let mut all = UNDER_WAY.lock().unwrap_or_else(PoisonError::into_inner);
        if all.contains(&key) {
            return Err(RpcError::Failed(
                "This session is already being handed off".into(),
            ));
        }
        all.push(key.clone());
        Ok(Self(key))
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        UNDER_WAY
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|key| *key != self.0);
    }
}

fn failed(error: impl std::fmt::Display) -> RpcError {
    RpcError::Failed(error.to_string())
}

/// An engine from before handoffs answers with "unknown method", or its
/// policy refuses a method it doesn't know.
fn older_engine(error: RpcError) -> RpcError {
    let text = error.to_string();
    if text.contains("ChatHandoff")
        && (matches!(error, RpcError::UnknownMethod(_))
            || text.contains("unknown method")
            || text.contains("is not available to paired devices"))
    {
        return failed(
            "That computer’s Halterio is too old to take a session. Update it, then try again.",
        );
    }
    error
}

/// The two computers need a link of their own. A paired device that asks
/// doesn't lend its pairing, nor may it use this computer's
/// (`PeerView::relayed`).
fn out_of_reach(error: RpcError) -> RpcError {
    if error.to_string().contains("remote routing unavailable") {
        return cant_reach();
    }
    error
}

fn cant_reach() -> RpcError {
    failed(
        "The computer this session runs on can’t reach the one you picked. Sign in to the \
         same account on both, or, if they’re paired, hand it off on the computer it runs on.",
    )
}

/// The paired computer whose call this is; `None` over the account relay.
fn linked_computer() -> Option<String> {
    match halterio_rpc::caller() {
        halterio_rpc::Caller::DirectLink { device_id } => Some(device_id),
        _ => None,
    }
}

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::HAND_OFF_CHAT
            | methods::PREPARE_CHAT_HANDOFF
            | methods::PUT_CHAT_HANDOFF_CHUNK
            | methods::RECEIVE_CHAT_HANDOFF
            | methods::START_HANDED_OFF_CHAT
    )
}

impl EngineRpc {
    pub(super) async fn chat_handoff(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        match method {
            methods::HAND_OFF_CHAT => {
                RpcReply::value(&self.hand_off_chat(parse_params(params)?).await?)
            }
            methods::PREPARE_CHAT_HANDOFF => {
                RpcReply::value(&self.prepare_chat_handoff(parse_params(params)?).await?)
            }
            methods::PUT_CHAT_HANDOFF_CHUNK => {
                let p: PutChatHandoffChunkRequest = parse_params(params)?;
                self.handoff_started(&p.handoff_id)?;
                let bytes = BASE64
                    .decode(p.data_base64.as_bytes())
                    .map_err(|err| RpcError::BadParams(format!("dataBase64: {err}")))?;
                Staging::of(self.repos.data_dir(), &p.handoff_id)
                    .and_then(|staging| staging.put(p.file, p.offset, &bytes))
                    .map_err(failed)?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::RECEIVE_CHAT_HANDOFF => {
                RpcReply::value(&self.receive_chat_handoff(parse_params(params)?).await?)
            }
            methods::START_HANDED_OFF_CHAT => {
                RpcReply::value(&self.start_handed_off_chat(parse_params(params)?).await?)
            }
            _ => Err(RpcError::UnknownMethod(method.to_owned())),
        }
    }

    // ── The session's computer ──────────────────────────────────────────────

    /// The session as it can be handed off, or why it can't.
    fn chat_to_hand_off(&self, chat_id: &str, to: &str) -> Result<Chat, RpcError> {
        let here = self.doc_host.device_id();
        let mut chat = self
            .workspace
            .chat(chat_id)
            .map_err(failed)?
            .ok_or_else(|| failed("That session no longer exists"))?;
        if chat.device_id != here {
            return Err(failed("A session is handed off by the computer it runs on"));
        }
        if to == here {
            return Err(RpcError::BadParams(
                "Pick another computer to hand the session off to".into(),
            ));
        }
        if !chat.is_top_level() {
            return Err(failed(
                "A side chat belongs to its session. Hand that one off instead.",
            ));
        }
        if halterio_proto::hive::bug(&self.workspace.hive_bugs(), chat_id).is_some() {
            return Err(failed(
                "A bug in the Hive keeps its memory on its computer, so it can’t be handed off",
            ));
        }
        if self.is_cloud_computer(to) || self.is_cloud_computer(here) {
            return Err(failed(
                "Sessions can’t be handed off to or from a Cloud computer yet",
            ));
        }
        // The row is synced: the target takes its folder and level as given
        // by this computer, so only what this one would run itself goes.
        if let Some(cwd) = &chat.cwd {
            self.doc_host
                .guard_row_folder(chat_id, chat.space_id.as_deref(), cwd)
                .map_err(|refusal| {
                    failed(format!("This session can’t be handed off: {refusal}"))
                })?;
        }
        if let Some(config) = &mut chat.config {
            config.sandbox = self.doc_host.guard_row_level(chat_id, config.sandbox);
        }
        // The hold on a session an automation or another agent started is
        // kept in this engine only. Read only is held everywhere, so it goes
        // along as the session's own level; "Can edit" wouldn't be held.
        let enforcement = self.sessions.enforcement();
        if enforcement.is_marked(chat_id)
            && let Some(level) = enforcement.level_of(chat_id)
            && let Some(config) = &mut chat.config
        {
            config.sandbox = crate::agent_gate::at_most(config.sandbox, level);
            if config.sandbox == SandboxLevel::WorkspaceWrite {
                return Err(failed(
                    "An automation or another agent started this session, and this computer \
                     holds it to its access level. It can’t be handed off.",
                ));
            }
        }
        if self
            .workspace
            .device_lacks(to, halterio_proto::capabilities::CHAT_HANDOFF_V1)
        {
            return Err(older_engine(RpcError::UnknownMethod(
                methods::PREPARE_CHAT_HANDOFF.into(),
            )));
        }
        Ok(chat)
    }

    /// Whether paired device `caller` is the computer `id`.
    fn is_computer(&self, caller: &str, id: &str) -> bool {
        caller == id
            || self
                .pairings
                .upgrade()
                .and_then(|remote| remote.paired_device(caller))
                .filter(|device| !device.revoked)
                .is_some_and(|device| {
                    self.peers
                        .as_ref()
                        .is_some_and(|peers| peers.is_key_of(id, &device.public_key))
                })
    }

    async fn hand_off_chat(&self, p: HandOffChatRequest) -> Result<HandOffChatResult, RpcError> {
        // This computer sends the session as itself. A paired device may
        // only have it sent to itself, or to one it reaches through here:
        // it mustn't move files, or drive a computer, it couldn't alone.
        if let Some(caller) = linked_computer()
            && p.to_device_id != self.doc_host.device_id()
            && !self.is_computer(&caller, &p.to_device_id)
            && !self
                .peers
                .as_ref()
                .is_some_and(|peers| peers.is_host(&p.to_device_id))
        {
            return Err(cant_reach());
        }
        let chat = self.chat_to_hand_off(&p.chat_id, &p.to_device_id)?;
        let _under_way = UnderWay::begin(format!("from:{}", p.chat_id))?;
        let handle = self.doc_host.open(&chat.id).map_err(failed)?;
        if !handle
            .doc()
            .read_entries()
            .map_err(failed)?
            .iter()
            .any(|entry| entry.role == MessageRole::User)
        {
            return Err(failed("There’s nothing in this session to hand off yet"));
        }
        // A queued message's files are on this computer's disk.
        if handle
            .doc()
            .read_queue()
            .map_err(failed)?
            .iter()
            .any(|item| !item.attachments.is_empty())
        {
            return Err(failed(
                "A queued message has files attached, and they can’t go along. Send it or \
                 remove it, then try again.",
            ));
        }
        let old_folder = chat
            .cwd
            .clone()
            .ok_or_else(|| failed("This session has no folder"))?;
        let cwd =
            crate::repos::chat_cwd_path(&old_folder, &self.repos.scratch_root()).map_err(failed)?;
        let origin_url = origin(&cwd).await.map_err(failed)?;
        let config = chat.config.as_ref();
        let prepared: PrepareChatHandoffResult = self
            .handoff_call(
                &p.to_device_id,
                methods::PREPARE_CHAT_HANDOFF,
                &PrepareChatHandoffRequest {
                    handoff_id: p.handoff_id.clone(),
                    session_id: chat.id.clone(),
                    origin_url,
                    harness: config.map_or(HarnessId::ClaudeCode, |c| c.harness),
                    sandbox: config.map_or(SandboxLevel::WorkspaceWrite, |c| c.sandbox),
                },
            )
            .await
            .map_err(out_of_reach)?;

        // From here the session stands still. Its goal first: the loop must
        // not send the next turn once this one ends.
        // A goal row this computer wouldn't work on (RC-3) stays behind: the
        // target would write it as its own.
        let goal = self
            .workspace
            .goal(&chat.id)
            .filter(|goal| goal.is_active() && self.doc_host.trusts_goal(goal));
        if goal.is_some() {
            self.act_on_goal(&chat.id, GoalAction::Pause);
        }
        let was_working = self
            .doc_host
            .stop_for_handoff(&chat.id)
            .await
            .map_err(failed)?;
        let keep_working = p.keep_working.unwrap_or(was_working || goal.is_some());
        let sent = self
            .send_chat(
                &p,
                &chat,
                &cwd,
                &prepared.commits,
                goal.clone(),
                keep_working,
            )
            .await;
        let there = match sent {
            Ok(there) => there,
            Err(error) => {
                if goal.is_some() {
                    self.act_on_goal(&chat.id, GoalAction::Resume);
                }
                let stopped = if was_working {
                    " The session was stopped and is still on this computer: send it a message \
                     to go on here."
                } else {
                    ""
                };
                return Err(failed(format!("{error}{stopped}")));
            }
        };
        self.let_go_of(&chat.id, &p.to_device_id, goal.is_some())
            .await;
        self.workspace.flush();
        tracing::info!(chat = %chat.id, to = %p.to_device_id, "session handed off");
        Ok(HandOffChatResult {
            chat: there,
            working: keep_working,
            cloned: prepared.cloned,
        })
    }

    /// The session's row names the target now. Devices of one account share
    /// that row. A computer that is only paired has a row of its own, which
    /// this one shows too: the one here goes once the other has arrived.
    async fn let_go_of(&self, chat_id: &str, to: &str, had_goal: bool) {
        let shared = self
            .workspace
            .read_devices()
            .is_ok_and(|devices| devices.iter().any(|device| device.id == to));
        let Some(peers) = self.peers.as_ref().filter(|_| !shared) else {
            return;
        };
        let deadline = tokio::time::Instant::now() + ROW_ARRIVES;
        while peers.chat_host(chat_id).as_deref() != Some(to) {
            if tokio::time::Instant::now() > deadline {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if had_goal {
            self.workspace.clear_goal(chat_id);
        }
        if let Err(error) = self.workspace.delete_chat(chat_id) {
            tracing::warn!(chat = %chat_id, %error, "session handoff: the old row stayed");
        }
    }

    fn act_on_goal(&self, chat_id: &str, action: GoalAction) {
        if let Err(error) = crate::goals::act(&self.workspace, chat_id, action, chrono::Utc::now())
        {
            tracing::warn!(chat = %chat_id, %error, "session handoff: changing the goal failed");
        }
    }

    /// Steps 3 to 6: the session as it is on the target.
    async fn send_chat(
        &self,
        p: &HandOffChatRequest,
        chat: &Chat,
        cwd: &Path,
        known: &[String],
        goal: Option<SessionGoal>,
        keep_working: bool,
    ) -> Result<Chat, RpcError> {
        let to = p.to_device_id.as_str();
        let scratch = tempfile::tempdir_in(self.repos.data_dir()).map_err(failed)?;
        let bundle = scratch.path().join("files.bundle");
        let files = pack(cwd, &p.handoff_id, known, &bundle)
            .await
            .map_err(failed)?;
        let doc = self.doc_host.open(&chat.id).map_err(failed)?;
        let queue = self.doc_host.queue_to_hand_off(&doc).map_err(failed)?;
        if queue.iter().any(|item| !item.attachments.is_empty()) {
            return Err(failed(
                "A message with files attached was queued meanwhile.",
            ));
        }
        let conversation = scratch.path().join("conversation.loro");
        std::fs::write(&conversation, doc.doc().export_snapshot().map_err(failed)?)
            .map_err(failed)?;
        let package = Package {
            chat: chat.clone(),
            goal,
            queue,
            files,
            from: self.own_name(),
            keep_working,
        };
        let session = scratch.path().join("session.json");
        std::fs::write(&session, serde_json::to_vec(&package).map_err(failed)?).map_err(failed)?;
        for (file, path) in [
            (HandoffFile::Files, &bundle),
            (HandoffFile::Conversation, &conversation),
            (HandoffFile::Session, &session),
        ] {
            self.send_handoff_file(to, &p.handoff_id, file, path)
                .await?;
        }
        let there: Chat = self
            .handoff_call(
                to,
                methods::RECEIVE_CHAT_HANDOFF,
                &ReceiveChatHandoffRequest {
                    handoff_id: p.handoff_id.clone(),
                },
            )
            .await?;
        if there.id != chat.id || there.device_id != to {
            return Err(failed("That computer answered with another session"));
        }

        let row_here = self
            .workspace
            .chat(&chat.id)
            .map_err(failed)?
            .ok_or_else(|| failed("That session no longer exists"))?;
        // Someone wrote to it meanwhile: that message went to this computer.
        if self.sessions.turn_in_flight(&chat.id) {
            return Err(failed(
                "The session started working again on this computer, so it stayed here",
            ));
        }
        // This computer's status row goes first: the row is the target's next.
        self.voice.retire_chat(&chat.id);
        self.sessions.forget_status(&chat.id);
        self.workspace.import_chat_row(&there).map_err(failed)?;
        self.workspace.flush();
        match self.start_handed_off_on(to, p, &chat.id).await {
            Ok(there) => Ok(there),
            Err(error) => {
                if let Err(undo) = self.workspace.import_chat_row(&row_here) {
                    tracing::error!(chat = %chat.id, error = %undo, "session handoff: taking the session back failed");
                }
                self.workspace.flush();
                Err(error)
            }
        }
    }

    async fn start_handed_off_on(
        &self,
        to: &str,
        p: &HandOffChatRequest,
        chat_id: &str,
    ) -> Result<Chat, RpcError> {
        let request = StartHandedOffChatRequest {
            handoff_id: p.handoff_id.clone(),
            session_id: chat_id.to_owned(),
        };
        let mut waits = START_RETRIES.iter();
        loop {
            let started = self
                .handoff_call(to, methods::START_HANDED_OFF_CHAT, &request)
                .await;
            match (started, waits.next()) {
                (Ok(chat), _) => return Ok(chat),
                (Err(error), None) => return Err(error),
                (Err(error), Some(wait)) => {
                    tracing::info!(chat = %chat_id, %error, "session handoff: starting it again");
                    tokio::time::sleep(Duration::from_secs(*wait)).await;
                }
            }
        }
    }

    fn own_name(&self) -> String {
        let here = self.doc_host.device_id();
        self.workspace
            .read_devices()
            .ok()
            .and_then(|devices| devices.into_iter().find(|device| device.id == here))
            .map_or_else(|| "another computer".into(), |device| device.name)
    }

    async fn send_handoff_file(
        &self,
        to: &str,
        handoff_id: &str,
        file: HandoffFile,
        path: &Path,
    ) -> Result<(), RpcError> {
        use tokio::io::AsyncReadExt;
        let mut input = tokio::fs::File::open(path).await.map_err(failed)?;
        let mut offset = 0u64;
        loop {
            let mut piece = Vec::with_capacity(HANDOFF_CHUNK_BYTES);
            (&mut input)
                .take(HANDOFF_CHUNK_BYTES as u64)
                .read_to_end(&mut piece)
                .await
                .map_err(failed)?;
            if piece.is_empty() {
                return Ok(());
            }
            let request = PutChatHandoffChunkRequest {
                handoff_id: handoff_id.to_owned(),
                file,
                offset,
                data_base64: BASE64.encode(&piece),
            };
            // A piece may be sent twice, so a dropped link gets another try.
            let mut tries = 0;
            loop {
                let sent: Result<serde_json::Value, _> = self
                    .handoff_call(to, methods::PUT_CHAT_HANDOFF_CHUNK, &request)
                    .await;
                match sent {
                    Ok(_) => break,
                    Err(error) if tries < 3 => {
                        tries += 1;
                        tracing::info!(%error, offset, tries, "session handoff: sending a piece again");
                        tokio::time::sleep(Duration::from_secs(tries)).await;
                    }
                    Err(error) => return Err(error),
                }
            }
            offset += piece.len() as u64;
        }
    }

    async fn handoff_call<T: serde::de::DeserializeOwned>(
        &self,
        device: &str,
        method: &str,
        params: &impl serde::Serialize,
    ) -> Result<T, RpcError> {
        let params = serde_json::to_value(params).map_err(failed)?;
        self.call_on(device, method, params)
            .await
            .map_err(older_engine)
    }

    // ── The other computer ──────────────────────────────────────────────────

    async fn prepare_chat_handoff(
        &self,
        p: PrepareChatHandoffRequest,
    ) -> Result<PrepareChatHandoffResult, RpcError> {
        self.can_run(p.harness, p.sandbox)?;
        let started = Started {
            session_id: p.session_id.clone(),
            by: linked_computer(),
        };
        self.may_send(&started.session_id)?;
        let (repo, cloned) = match self.project_from(&p.origin_url).await {
            Some(repo) => (repo, false),
            None => {
                let repo: Repo = self
                    .repos
                    .clone_repo_from_elsewhere(&p.origin_url)
                    .await
                    .map_err(|error| {
                        failed(format!(
                            "The project isn’t on that computer, and cloning it there failed: \
                             {error}"
                        ))
                    })?;
                (repo.path, true)
            }
        };
        Staging::begin(self.repos.data_dir(), &p.handoff_id, &repo, &started).map_err(failed)?;
        Ok(PrepareChatHandoffResult {
            cloned,
            commits: known_commits(Path::new(&repo)).await,
        })
    }

    /// `Err` when a run of `harness` at `sandbox` would be refused here:
    /// said now, while the session still works where it is.
    fn can_run(&self, harness: HarnessId, sandbox: SandboxLevel) -> Result<(), RpcError> {
        let descriptor = self
            .registry
            .descriptors()
            .into_iter()
            .find(|descriptor| descriptor.id == harness);
        let driver = self.registry.resolve(harness);
        let name = descriptor.as_ref().map_or_else(
            || harness.as_str().to_owned(),
            |descriptor| descriptor.name.clone(),
        );
        let Ok(driver) = driver else {
            return Err(failed(format!("{name} isn’t installed on that computer")));
        };
        if descriptor.as_ref().is_some_and(|d| !d.installed) {
            return Err(failed(format!("{name} isn’t installed on that computer")));
        }
        // The mock agent of the tests is never on.
        if harness != HarnessId::Mock && descriptor.is_some_and(|d| d.enabled == Some(false)) {
            return Err(failed(format!("{name} is turned off on that computer")));
        }
        // Only Read only is always held (`RunRequest::enforced_sandbox`).
        if sandbox == SandboxLevel::ReadOnly
            && !driver.enforces_sandbox()
            && !crate::sessions::unheld_falls_back(Some(self.repos.data_dir()))
        {
            return Err(failed(format!(
                "On that computer, {}. Change the session’s access first.",
                crate::sessions::unheld_cause(driver.as_ref())
            )));
        }
        Ok(())
    }

    /// The checkout of `origin_url` on this computer: a project's first,
    /// then any repository it knows.
    async fn project_from(&self, origin_url: &str) -> Option<String> {
        let here = self.doc_host.device_id();
        let mut paths: Vec<String> = self
            .workspace
            .read_spaces()
            .unwrap_or_default()
            .into_iter()
            .filter(|space| space.device_id == here)
            .map(|space| space.path)
            .collect();
        paths.extend(self.repos.list().await.into_iter().map(|repo| repo.path));
        for path in paths {
            let path =
                crate::workspace_host::linked_worktree_root(Path::new(&path)).unwrap_or(path);
            if self.repos.holds_remote(Path::new(&path), origin_url).await {
                return Some(path);
            }
        }
        None
    }

    async fn receive_chat_handoff(&self, p: ReceiveChatHandoffRequest) -> Result<Chat, RpcError> {
        let _under_way = UnderWay::begin(format!("to:{}", p.handoff_id))?;
        let staging = Staging::of(self.repos.data_dir(), &p.handoff_id).map_err(failed)?;
        let started = self.handoff_started(&p.handoff_id)?;
        // Asked again: it is ready.
        if let Some(chat) = staging.ready() {
            return Ok(chat);
        }
        let repo = staging.project().map_err(failed)?;
        let package = staging.package().map_err(failed)?;
        let conversation = staging.conversation().map_err(failed)?;
        if package.chat.id != started.session_id {
            return Err(failed("That isn’t the session of this handoff"));
        }
        self.may_send(&package.chat.id)?;
        // What was agreed on before may have changed since.
        if let Some(config) = &package.chat.config {
            self.can_run(config.harness, config.sandbox)?;
        }
        let (worktree, cwd) = unpack(
            &self.repos,
            &repo,
            &p.handoff_id,
            &package.files,
            &staging.file(HandoffFile::Files),
        )
        .await
        .map_err(failed)?;
        let ready = self
            .doc_host
            .adopt_conversation(&package.chat.id, &conversation)
            .and_then(|()| self.row_here(&package, &worktree, &cwd))
            .map_err(|error| error.to_string())
            .and_then(|chat| staging.set_ready(&chat).map(|()| chat));
        match ready {
            Ok(chat) => Ok(chat),
            Err(error) => {
                let path = Path::new(&worktree.path);
                if let Err(cleanup) = self.repos.delete_worktree(&repo, path).await {
                    tracing::warn!(%cleanup, "session handoff: removing the worktree failed");
                }
                Err(failed(error))
            }
        }
    }

    /// Whether the calling computer may hand `chat_id` off to this one: a
    /// session of this computer's own is never written over, and a paired
    /// computer sends only its own, never one it knows from a third. Over
    /// the account relay the caller is a full peer of the account.
    fn may_send(&self, chat_id: &str) -> Result<(), RpcError> {
        let owner = match self.workspace.chat(chat_id).map_err(failed)? {
            Some(chat) => Some(chat.device_id),
            None => self
                .peers
                .as_ref()
                .and_then(|peers| peers.chat_host(chat_id)),
        };
        let Some(owner) = owner else {
            return Ok(());
        };
        if owner == self.doc_host.device_id() {
            return Err(failed("That session is already on that computer"));
        }
        if linked_computer().is_some_and(|caller| !self.is_computer(&caller, &owner)) {
            return Err(failed("That session runs on another computer"));
        }
        Ok(())
    }

    /// The handoff as it was started here. The paired computer that started
    /// it is the only one that goes on with it; the account relay may take
    /// over when their link drops.
    fn handoff_started(&self, handoff_id: &str) -> Result<Started, RpcError> {
        let started = Staging::of(self.repos.data_dir(), handoff_id)
            .and_then(|staging| staging.started())
            .map_err(failed)?;
        if let Some(caller) = linked_computer()
            && started.by.as_ref().is_some_and(|by| *by != caller)
        {
            return Err(failed("This handoff was never started here"));
        }
        Ok(started)
    }

    /// The session's row once it runs here. Everything a person set on it
    /// stays; what belongs to the other computer goes.
    fn row_here(
        &self,
        package: &Package,
        worktree: &halterio_proto::Worktree,
        cwd: &Path,
    ) -> Result<Chat, crate::EngineError> {
        let cwd = cwd.to_string_lossy().into_owned();
        let mut chat = package.chat.clone();
        chat.device_id = self.doc_host.device_id().to_owned();
        chat.space_id = Some(self.workspace.project_for_folder(&cwd)?);
        chat.cwd = Some(cwd);
        chat.branch = Some(worktree.branch.clone());
        chat.checkout_id = worktree.checkout_id.clone();
        chat.source_context = None;
        chat.harness_session_id = None;
        chat.harness_session_cwd = None;
        chat.harness_session_harness = None;
        chat.room_gen = Some(2);
        // An account is a sign-in on the other computer.
        if let Some(config) = &mut chat.config {
            config.account = None;
        }
        Ok(chat)
    }

    async fn start_handed_off_chat(&self, p: StartHandedOffChatRequest) -> Result<Chat, RpcError> {
        let _under_way = UnderWay::begin(format!("to:{}", p.handoff_id))?;
        let staging = Staging::of(self.repos.data_dir(), &p.handoff_id).map_err(failed)?;
        let Some(chat) = staging.ready() else {
            // Asked again after it started, or never sent.
            return self
                .workspace
                .chat(&p.session_id)
                .map_err(failed)?
                .filter(|chat| chat.device_id == self.doc_host.device_id())
                .ok_or_else(|| failed("This handoff was never started here"));
        };
        let started = self.handoff_started(&p.handoff_id)?;
        if chat.id != p.session_id || chat.id != started.session_id {
            return Err(failed("That isn’t the session of this handoff"));
        }
        // By now the row may name this computer: the other one wrote it.
        let owner = self.workspace.chat(&chat.id).map_err(failed)?;
        if owner.is_none_or(|row| row.device_id != self.doc_host.device_id()) {
            self.may_send(&chat.id)?;
        }
        let package = staging.package().map_err(failed)?;
        self.take_over(&p.handoff_id, &chat, &package)
            .map_err(failed)?;
        staging.remove();
        // The session is here and saved: whatever fails now is logged, not
        // answered with an error, or it would go back while it runs here.
        self.go_on(&chat, &package).await;
        Ok(chat)
    }

    /// The seam in the conversation, and the row that makes it this
    /// computer's.
    fn take_over(
        &self,
        handoff_id: &str,
        chat: &Chat,
        package: &Package,
    ) -> Result<(), crate::EngineError> {
        let cwd = chat.cwd.as_deref().unwrap_or_default();
        let harness = chat
            .config
            .as_ref()
            .map_or(HarnessId::ClaudeCode, |config| config.harness);
        let doc = self.doc_host.open(&chat.id)?;
        let seam = format!("handoff:{handoff_id}");
        if !doc.doc().read_entries()?.iter().any(|e| e.id == seam) {
            doc.doc().push_message(&SessionMessageEntry {
                duration_ms: None,
                id: seam.clone(),
                role: MessageRole::System,
                parts: vec![MessagePart::Fork {
                    id: seam,
                    // It is the same session: there is no other to open.
                    source_chat_id: String::new(),
                    source_title: format!("{} → {}", package.from, self.own_name()),
                    seam: Some(ForkSeam {
                        kind: ForkKind::Moved,
                        message_id: None,
                        resume: ForkResume::Summary,
                        harness: Some(harness.as_str().to_owned()),
                        note: Some(note(
                            &package.from,
                            package.chat.cwd.as_deref().unwrap_or_default(),
                            cwd,
                            chat.branch.as_deref().unwrap_or_default(),
                        )),
                        origin: None,
                    }),
                }],
                created_at: chrono::Utc::now().timestamp_millis(),
                device_id: self.doc_host.device_id().to_owned(),
                status: Some(MessageStatus::Complete),
                continuation_of: None,
            })?;
        }
        doc.doc().mark_history_owed()?;
        self.doc_host.persist_fork(&doc)?;
        self.workspace.note_chat_folder(&chat.id, cwd);
        if let Some(config) = &chat.config {
            self.workspace.note_chat_level(&chat.id, config.sandbox);
        }
        self.workspace.import_chat_row(chat)?;
        self.workspace.flush();
        Ok(())
    }

    /// Start the first turn, then the queue behind it and the goal.
    async fn go_on(&self, chat: &Chat, package: &Package) {
        let queue = &package.queue;
        let arrived = self
            .doc_host
            .open(&chat.id)
            .ok()
            .and_then(|doc| doc.doc().read_queue().ok())
            .unwrap_or_default();
        if package.keep_working {
            match self.doc_host.request_from_chat_row(&chat.id, KEEP_WORKING) {
                Some(request) => {
                    let queued = self.doc_host.queue_command(
                        &chat.id,
                        SessionCommandPayload::Run {
                            request,
                            message_id: uuid::Uuid::new_v4().to_string(),
                        },
                    );
                    if let Err(error) = queued {
                        tracing::warn!(chat = %chat.id, %error, "session handoff: the first turn didn’t start");
                    }
                }
                None => {
                    tracing::warn!(chat = %chat.id, "session handoff: the first turn didn’t start")
                }
            }
            // An idle session sends its queue at once, and a message of the
            // person's pauses a goal: let the turn start.
            if !queue.is_empty() || package.goal.is_some() {
                let deadline = tokio::time::Instant::now() + TURN_STARTS;
                while !self.sessions.turn_in_flight(&chat.id)
                    && tokio::time::Instant::now() < deadline
                {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
        // The rows are the other computer's: written again, they are this
        // one's to send, and a scheduled one is in its book. Written from the
        // package, not from the conversation, whose rows nobody checked.
        for item in queue {
            let again = self.doc_host.queue_message_at(
                &chat.id,
                &item.text,
                Vec::new(),
                item.hold_for_turn_end,
                item.send_at,
            );
            if let Err(error) = again {
                tracing::warn!(chat = %chat.id, %error, "session handoff: a queued message didn’t come along");
            }
        }
        for item in &arrived {
            if let Err(error) = self
                .doc_host
                .remove_queued_message(&chat.id, &item.id)
                .await
            {
                tracing::warn!(chat = %chat.id, %error, "session handoff: a queued message stayed as it was");
            }
        }
        // Idle, its queue was held there and stays held.
        let hold = !package.keep_working && queue.iter().any(|item| item.send_at.is_none());
        if let Err(error) = self.doc_host.hold_queue(&chat.id, hold) {
            tracing::warn!(chat = %chat.id, %error, "session handoff: the queue stays held");
        }
        // After the first turn's message, which would pause it: with what
        // was left of its budget.
        if let Some(goal) = &package.goal {
            let now = chrono::Utc::now();
            self.act_on_goal(
                &chat.id,
                GoalAction::Set {
                    text: goal.text.clone(),
                    max_turns: Some(goal.turns_left()),
                    max_minutes: u32::try_from(goal.time_left(now).num_minutes()).ok(),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_engine_is_named_instead_of_its_raw_error() {
        for error in [
            RpcError::UnknownMethod("PrepareChatHandoff".into()),
            RpcError::Failed("unknown method: PrepareChatHandoff".into()),
            RpcError::Failed("PrepareChatHandoff is not available to paired devices".into()),
        ] {
            assert!(older_engine(error).to_string().contains("too old"));
        }
        let other = older_engine(RpcError::Failed("Codex isn’t installed".into()));
        assert_eq!(other.to_string(), "Codex isn’t installed");
    }

    #[test]
    fn one_handoff_at_a_time() {
        let first = UnderWay::begin("from:one".into()).unwrap();
        assert!(UnderWay::begin("from:one".into()).is_err());
        assert!(UnderWay::begin("from:two".into()).is_ok());
        drop(first);
        assert!(UnderWay::begin("from:one".into()).is_ok());
    }
}
