//! Continue on another computer (DAN-130, `crate::chat_continuation`,
//! docs/design/continue-on-another-computer.md).
//!
//! `ContinueChat` is run by the person's own app on this engine, which may
//! be the session's computer, the one that goes on, or neither. Every step
//! goes through [`handle`] with `targetDeviceId`, so routing and its checks
//! apply, and what a computer refuses comes back as an answer with its own
//! sentence. The other three calls are the steps, each on the computer it
//! names.
//!
//! [`handle`]: halterio_rpc::RpcService::handle

use chrono::Utc;
use halterio_proto::chat_continuation::{
    CallFailure, ContinuationAnswer, ContinuationRefusal, ContinuationSourceSession,
    ContinuationTargetReady, ContinueChatRequest, ContinuedChat, PrepareChatContinuationRequest,
    PreparedChatContinuation, StartChatContinuationRequest, StartChatContinuationResponse,
};
use halterio_proto::{Chat, ChatLink, CloudComputer};

use super::cloud_computer_chat::{computer_refused, named_computer, rpc_message};
use super::*;
use crate::chat_continuation::attempts::{Attempt, Attempts};
use crate::chat_continuation::source::ContinuationSource;
use crate::chat_continuation::target::ContinuationTarget;
use crate::remote_peers::PeerView;

/// Bringing a Cloud computer up, one that is still set up included.
const CLOUD_DEADLINE: Duration = Duration::from_secs(13 * 60);
/// Longest a name or a title is kept in a link, as on the new session.
const LINK_TEXT_CHARS: usize = 200;
/// Longest an id in a link is: one op of the registry carries 16 KB.
const LINK_ID_CHARS: usize = 200;

type Answer<T> = Result<T, ContinuationRefusal>;

/// Why a step stopped: with an answer for the person, or for want of the
/// session itself.
enum Stop {
    Refused(ContinuationRefusal),
    Failed(RpcError),
}

impl From<ContinuationRefusal> for Stop {
    fn from(refusal: ContinuationRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<RpcError> for Stop {
    fn from(error: RpcError) -> Self {
        Self::Failed(error)
    }
}

/// One of the two computers, as the sentences name it.
struct Computer {
    device: String,
    name: String,
    cloud: bool,
}

/// The Cloud computer that was picked, not started yet, or why it can't be.
type CloudPick = Answer<(PeerView, CloudComputer)>;

pub(super) fn handles(method: &str) -> bool {
    method == methods::CONTINUE_CHAT || forwardable(method)
}

/// The steps go to the computer they name; `ContinueChat` runs here.
pub(super) fn forwardable(method: &str) -> bool {
    deadline(method).is_some()
}

/// The commit is checked against origin (four git calls to a remote); the
/// project may have to be cloned, as `CloneRepo`; a worktree is made and its
/// hook copies files.
pub(super) fn deadline(method: &str) -> Option<Duration> {
    match method {
        methods::PREPARE_CHAT_CONTINUATION => Some(Duration::from_secs(4 * 60)),
        methods::PREPARE_CONTINUATION_TARGET => Some(Duration::from_secs(15 * 60)),
        methods::START_CHAT_CONTINUATION => Some(Duration::from_secs(3 * 60)),
        _ => None,
    }
}

/// `setChatContinuedTo`'s link, as text to show: it may come from another
/// computer, and the row it goes on is synced.
pub(super) fn checked_link(to: ChatLink) -> Result<ChatLink, RpcError> {
    let id = |id: &str| !id.is_empty() && id.chars().count() <= LINK_ID_CHARS;
    if !id(&to.chat_id) || !id(&to.device_id) {
        return Err(RpcError::BadParams("to: not a session’s link".into()));
    }
    let clipped = |text: &str| text.chars().take(LINK_TEXT_CHARS).collect::<String>();
    Ok(ChatLink {
        device_name: clipped(&to.device_name),
        title: clipped(&to.title),
        ..to
    })
}

/// Why a step has no answer.
enum Unanswered {
    Failed(RpcError),
    /// It answered something this build can't read, or about something else
    /// than it was asked. Whatever it did stands.
    Unreadable,
}

impl std::fmt::Display for Unanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed(error) => error.fmt(f),
            Self::Unreadable => f.write_str("its answer can’t be read"),
        }
    }
}

impl Unanswered {
    /// An answer that can't be read is no [`CallFailure`] of the call.
    fn failure(&self) -> CallFailure {
        match self {
            Self::Failed(error) => CallFailure::of(&error.to_string()),
            Self::Unreadable => CallFailure::Other,
        }
    }
}

impl Computer {
    /// `error` from the session's own computer.
    fn source_stop(&self, error: Unanswered) -> Stop {
        let error = match error {
            Unanswered::Failed(error) => error,
            Unanswered::Unreadable => return ContinuationRefusal::newer_there(&self.name).into(),
        };
        match ContinuationRefusal::from_source_error(&self.name, &error.to_string()) {
            Some(refusal) => refusal.into(),
            None => Stop::Failed(error),
        }
    }

    /// `error` from the computer that goes on, before it was asked for the
    /// session.
    fn target_refusal(&self, error: &Unanswered) -> ContinuationRefusal {
        let error = match error {
            Unanswered::Failed(error) => error,
            Unanswered::Unreadable => return ContinuationRefusal::newer_there(&self.name),
        };
        match CallFailure::of(&error.to_string()) {
            CallFailure::TooOld => ContinuationRefusal::target_too_old(&self.name),
            CallFailure::NotAllowed => ContinuationRefusal::not_allowed_there(&self.name),
            CallFailure::Late | CallFailure::Lost => {
                ContinuationRefusal::target_offline(&self.name)
            }
            // What the edge or the provider said to its start.
            _ if self.cloud => ContinuationRefusal::cloud_computer(rpc_message(error)),
            _ => ContinuationRefusal::start_failed(&self.name, &rpc_message(error)),
        }
    }
}

impl EngineRpc {
    pub fn with_continuations(
        mut self,
        target: ContinuationTarget,
        attempts: std::sync::Arc<Attempts>,
    ) -> Self {
        self.continuations = Some((target, attempts));
        self
    }

    pub(super) async fn chat_continuation(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let Some((target, attempts)) = &self.continuations else {
            return Err(RpcError::Failed(
                "Sessions can’t be continued on this computer".into(),
            ));
        };
        match method {
            methods::CONTINUE_CHAT => {
                let request: ContinueChatRequest = parse_params(params)?;
                let answer = self.continue_chat(attempts, request).await?;
                RpcReply::value(&ContinuationAnswer::from(answer))
            }
            methods::PREPARE_CHAT_CONTINUATION => {
                let request: PrepareChatContinuationRequest = parse_params(params)?;
                let unavailable = || RpcError::Failed("this engine can’t check a session".into());
                let source = ContinuationSource {
                    workspace: &self.workspace,
                    doc_host: &self.doc_host,
                    sessions: &self.sessions,
                    registry: &self.registry,
                    repos: &self.repos,
                    automations: self.automations.as_ref().ok_or_else(unavailable)?,
                    agent_dialogs: self.agent_dialogs.as_ref().ok_or_else(unavailable)?,
                    parent_wake: self.parent_wake.as_ref().ok_or_else(unavailable)?,
                    bot_tasks: self.bot_tasks.as_ref().ok_or_else(unavailable)?,
                };
                let answer = source.prepare(&request).await;
                let answer = answer.map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&ContinuationAnswer::from(answer))
            }
            methods::PREPARE_CONTINUATION_TARGET => {
                let answer = target.prepare(parse_params(params)?).await;
                RpcReply::value(&ContinuationAnswer::from(answer))
            }
            methods::START_CHAT_CONTINUATION => {
                let answer = target.start(parse_params(params)?).await;
                RpcReply::value(&ContinuationAnswer::from(answer))
            }
            _ => Err(RpcError::UnknownMethod(method.to_owned())),
        }
    }

    /// The whole of it, as a task of this engine: closing the dialog or the
    /// window doesn't stop it halfway.
    async fn continue_chat(
        &self,
        attempts: &std::sync::Arc<Attempts>,
        request: ContinueChatRequest,
    ) -> Result<Answer<ContinuedChat>, RpcError> {
        // It copies the person's whole conversation to another computer.
        if !halterio_rpc::caller().is_local() {
            return Err(RpcError::Failed(
                "Only the app on this computer can continue a session elsewhere".into(),
            ));
        }
        let Some(claim) = attempts.claim(&request.chat_id) else {
            return Ok(Err(ContinuationRefusal::already_continuing()));
        };
        let (rpc, attempts) = (self.clone(), attempts.clone());
        let done = tokio::spawn(async move {
            let _claim = claim;
            rpc.run_continuation(&attempts, &request).await
        });
        match done.await {
            Ok(Ok(continued)) => Ok(Ok(continued)),
            Ok(Err(Stop::Refused(refusal))) => {
                tracing::info!(code = ?refusal.code, message = %refusal.message, "session not continued");
                Ok(Err(refusal))
            }
            Ok(Err(Stop::Failed(error))) => Err(error),
            Err(error) => Err(RpcError::Failed(error.to_string())),
        }
    }

    async fn run_continuation(
        &self,
        attempts: &Attempts,
        request: &ContinueChatRequest,
    ) -> Result<ContinuedChat, Stop> {
        let chat_id = &request.chat_id;
        // Step 0, before any check: a source that has changed since can't
        // hide a session that exists already.
        if request.start_over {
            attempts.forget(chat_id);
        } else if let Some(attempt) = attempts.of(chat_id) {
            if let Some(chat) = self.settled(chat_id, &attempt).await? {
                return Ok(self.link(attempts, chat_id, &attempt, chat).await);
            }
            attempts.forget(chat_id);
        }

        // Step 1: the session's own computer.
        let source = self.computer_of(chat_id)?;
        let cloud = self.picked_cloud_computer(request).await;
        let picked = match &cloud {
            Some(Ok((_, computer))) => computer.device_id.as_deref(),
            Some(Err(_)) => None,
            None => request.to_device_id.as_deref(),
        };
        let nothing_picked = cloud.is_none() && picked.is_none_or(str::is_empty);
        if nothing_picked || picked == Some(source.device.as_str()) {
            return Err(ContinuationRefusal::same_computer().into());
        }
        let look = PrepareChatContinuationRequest {
            chat_id: chat_id.clone(),
            expected_commit: None,
            history: false,
        };
        let first = self.prepare_source(&source, &look).await?.plan;
        // What the person was told, or what this look found.
        let shown = request.shown.unwrap_or(first.runs_as());
        if !shown.covers(first.runs_as()) {
            return Err(ContinuationRefusal::run_changed().into());
        }

        // Step 2: the other computer, and whether it can run the session.
        let target = match cloud {
            None => {
                let device = request.to_device_id.clone().unwrap_or_default();
                Computer {
                    name: self.name_of(&device),
                    device,
                    cloud: false,
                }
            }
            Some(pick) => {
                let (peers, computer) = pick?;
                // Before it is started, which its provider bills for.
                if first.for_target(true).is_none() {
                    return Err(ContinuationRefusal::not_on_github(&computer.name).into());
                }
                self.cloud_computer_up(&peers, computer).await?
            }
        };
        self.may_start_on(&target, chat_id).await?;
        let agents = self.agents_on(&target.device, target.cloud, target.cloud);
        let agents = agents
            .await
            .map_err(|err| target.target_refusal(&Unanswered::Failed(err)))?;
        let can_run = |plan: &halterio_proto::chat_continuation::ContinuationPlan| {
            agents
                .refusal(plan.config.as_ref(), plan.held_at, &target.name)
                .map_or(Ok(()), Err)
        };
        can_run(&first)?;

        // Step 3: the project there, with the commit.
        let wanted = first
            .for_target(target.cloud)
            .ok_or_else(|| ContinuationRefusal::not_on_github(&target.name))?;
        if let Some(repo) = &wanted.github_repo {
            self.allow_cloud_repo(&target.device, repo).await;
        }
        let ready: ContinuationTargetReady = self
            .ask(
                &target.device,
                methods::PREPARE_CONTINUATION_TARGET,
                &wanted,
            )
            .await
            .map_err(|err| match err.failure() {
                // It answers, and the clone goes on: the next try finds it.
                CallFailure::Late => ContinuationRefusal::still_getting_project(&target.name),
                _ => target.target_refusal(&err),
            })??;

        // Step 4: the same checks again, and the conversation.
        let look = PrepareChatContinuationRequest {
            expected_commit: Some(first.commit.clone()),
            history: true,
            ..look
        };
        let last = self.prepare_source(&source, &look).await?;
        let plan = last.plan;
        if !shown.covers(plan.runs_as()) {
            return Err(ContinuationRefusal::run_changed().into());
        }
        can_run(&plan)?;

        // Step 5. A target that went away meanwhile is only offline as long
        // as it wasn't asked for the session.
        self.may_start_on(&target, chat_id).await?;
        let attempt = Attempt {
            source_device_id: source.device.clone(),
            target_device_id: target.device.clone(),
            target_name: target.name.clone(),
            chat_id: crate::new_id(),
            commit: plan.commit.clone(),
            at: Utc::now(),
        };
        attempts
            .note(chat_id, attempt.clone())
            .map_err(|err| RpcError::Failed(format!("Couldn’t save the continuation: {err}")))?;
        let start = StartChatContinuationRequest {
            chat_id: attempt.chat_id.clone(),
            space_id: ready.space_id,
            subfolder: plan.subfolder.clone(),
            commit: plan.commit.clone(),
            config: plan.config.clone(),
            held_at: plan.held_at,
            title: plan.title.clone(),
            from: plan.as_source(last.omitted),
            entries: last.entries.unwrap_or_default(),
            existing_only: false,
        };
        let chat = match self.start_on(&target.device, &start).await {
            Ok(Ok(Some(chat))) => chat,
            // It said no, so there is no session with this id.
            Ok(Ok(None)) => {
                attempts.forget(chat_id);
                let why = "it didn’t make one";
                return Err(ContinuationRefusal::start_failed(&target.name, why).into());
            }
            Ok(Err(refusal)) => {
                attempts.forget(chat_id);
                return Err(refusal.into());
            }
            Err(error) if error.failure().before_the_work() => {
                attempts.forget(chat_id);
                return Err(target.target_refusal(&error).into());
            }
            // Whatever else went wrong, the session may exist.
            Err(error) => {
                tracing::warn!(%error, chat = %chat_id, "a continuation’s answer was lost");
                return Err(ContinuationRefusal::unfinished(&target.name).into());
            }
        };
        // Its first calls find their computer before its rows are here.
        self.note_placed(&chat.id, &target.device);
        // Step 6.
        Ok(self.link(attempts, chat_id, &attempt, chat).await)
    }

    /// Whether the session of an earlier attempt exists: only its own target
    /// can tell.
    async fn settled(&self, chat_id: &str, attempt: &Attempt) -> Answer<Option<Chat>> {
        let question = existing_only(&attempt.chat_id, chat_id);
        match self.start_on(&attempt.target_device_id, &question).await {
            Ok(Ok(chat)) => Ok(chat),
            answer => {
                let why = match &answer {
                    Ok(Err(refusal)) => refusal.message.clone(),
                    Err(error) => error.to_string(),
                    Ok(Ok(_)) => String::new(),
                };
                tracing::info!(chat = %chat_id, target = %attempt.target_device_id, %why, "an earlier continuation is still open");
                Err(ContinuationRefusal::unfinished(&attempt.target_name))
            }
        }
    }

    /// Step 6: the original says where its work went on. The new session
    /// stands without it. The attempt stays while the link may still be
    /// made, and no longer: it would be the answer to every later try.
    async fn link(
        &self,
        attempts: &Attempts,
        chat_id: &str,
        attempt: &Attempt,
        chat: Chat,
    ) -> ContinuedChat {
        let to = ChatLink {
            chat_id: chat.id.clone(),
            device_id: attempt.target_device_id.clone(),
            device_name: self.name_or(&attempt.target_device_id, &attempt.target_name),
            title: chat.title.clone().unwrap_or_default(),
            at: Utc::now(),
            dismissed_at: None,
        };
        let params = serde_json::json!({
            "op": "setChatContinuedTo",
            "chatId": chat_id,
            // A paired source, before its rows are here again.
            "targetDeviceId": attempt.source_device_id,
            "to": to,
        });
        // One that can't be started now has refused nothing.
        let (marked, asked) = match self.source_up(&attempt.source_device_id).await {
            Ok(()) => {
                let marked = <Self as RpcService>::handle(self, methods::MUTATE, params);
                (marked.await.map(drop), true)
            }
            Err(error) => (Err(error), false),
        };
        let link_again = marked.as_ref().is_err_and(|error| {
            tracing::warn!(%error, chat = %chat_id, "the original has no link to its continuation");
            !asked || CallFailure::of(&error.to_string()).may_pass()
        });
        if !link_again {
            attempts.forget(chat_id);
        }
        ContinuedChat {
            chat,
            linked: marked.is_ok(),
            link_again,
        }
    }

    /// Start `device` when it is a Cloud computer that sleeps. `Err`: it
    /// didn't come up. Any other computer is left to the call itself.
    async fn source_up(&self, device: &str) -> Result<(), RpcError> {
        match &self.peers {
            Some(peers) if peers.is_host(device) && peers.client(device).is_none() => {
                self.wake_cloud_host(peers, device).await.map(drop)
            }
            _ => Ok(()),
        }
    }

    async fn prepare_source(
        &self,
        source: &Computer,
        look: &PrepareChatContinuationRequest,
    ) -> Result<PreparedChatContinuation, Stop> {
        let answer: Answer<PreparedChatContinuation> = self
            .ask(&source.device, methods::PREPARE_CHAT_CONTINUATION, look)
            .await
            .map_err(|err| source.source_stop(err))?;
        let prepared = answer?;
        // Everything after this goes by the plan, so it is about what was
        // asked or it is nothing.
        let plan = &prepared.plan;
        if plan.chat_id != look.chat_id || plan.device_id != source.device {
            return Err(RpcError::Failed(
                "that session’s computer answered about another session".into(),
            )
            .into());
        }
        if (look.expected_commit.as_ref()).is_some_and(|commit| *commit != plan.commit) {
            return Err(ContinuationRefusal::checkout_changed().into());
        }
        Ok(prepared)
    }

    /// Whether `target` answers, is new enough and lets this computer start
    /// sessions there: the start itself, asked about a session nobody made.
    async fn may_start_on(&self, target: &Computer, chat_id: &str) -> Answer<()> {
        let question = existing_only(&crate::new_id(), chat_id);
        let mut asked = self.start_on(&target.device, &question).await;
        // A Cloud computer that only just stopped still looks connected: the
        // second call finds the link gone and starts it.
        if target.cloud && asked.as_ref().is_err_and(|err| err.failure().may_pass()) {
            asked = self.start_on(&target.device, &question).await;
        }
        asked.map_err(|err| target.target_refusal(&err))?.map(drop)
    }

    async fn start_on(
        &self,
        device: &str,
        request: &StartChatContinuationRequest,
    ) -> Result<Answer<Option<Chat>>, Unanswered> {
        let answer: Answer<StartChatContinuationResponse> = self
            .ask(device, methods::START_CHAT_CONTINUATION, request)
            .await?;
        // The app opens this session and the original links to it: only the
        // one that was asked for, on the computer that was asked.
        let other = |chat: &Chat| {
            let from = chat.continued_from.as_ref();
            chat.id != request.chat_id
                || chat.device_id != device
                || from.is_none_or(|from| from.chat_id != request.from.chat_id)
        };
        match answer {
            Ok(started) if started.chat.as_ref().is_some_and(other) => {
                tracing::warn!(device, chat = %request.chat_id, "answered with another session");
                Err(Unanswered::Unreadable)
            }
            answer => Ok(answer.map(|started| started.chat)),
        }
    }

    /// One step on `device`, through the normal routing.
    async fn ask<T: serde::de::DeserializeOwned>(
        &self,
        device: &str,
        method: &str,
        request: &impl serde::Serialize,
    ) -> Result<Answer<T>, Unanswered> {
        let params = serde_json::to_value(request)
            .map_err(|err| Unanswered::Failed(RpcError::Failed(format!("{method}: {err}"))))?;
        let answer = self.call_on(device, method, params).await;
        let answer: serde_json::Value = answer.map_err(Unanswered::Failed)?;
        serde_json::from_value::<ContinuationAnswer<T>>(answer)
            .map(ContinuationAnswer::into_result)
            .map_err(|error| {
                tracing::warn!(%error, method, device, "a continuation’s answer can’t be read");
                Unanswered::Unreadable
            })
    }

    /// The computer that hosts `chat_id`, by this engine's rows.
    fn computer_of(&self, chat_id: &str) -> Result<Computer, RpcError> {
        let own = self.workspace.chat(chat_id).ok().flatten();
        let device = own.map(|chat| chat.device_id).or_else(|| {
            let peers = self.peers.as_ref()?;
            peers.chat_host(chat_id)
        });
        let device =
            device.ok_or_else(|| RpcError::Failed("That session no longer exists".into()))?;
        Ok(Computer {
            name: self.name_of(&device),
            cloud: self.is_cloud(&device),
            device,
        })
    }

    fn name_of(&self, device: &str) -> String {
        self.name_or(device, "")
    }

    /// The name `device` has in the app, or `otherwise`.
    fn name_or(&self, device: &str, otherwise: &str) -> String {
        let paired = self.peers.as_ref().map(PeerView::overlay);
        let paired = paired.iter().flat_map(|rows| rows.devices.iter());
        let own = self.workspace.read_devices().unwrap_or_default();
        paired
            .chain(own.iter())
            .find(|row| row.id == device && !row.name.trim().is_empty())
            .map_or_else(|| otherwise.to_owned(), |row| row.name.clone())
    }

    fn is_cloud(&self, device: &str) -> bool {
        self.peers.as_ref().is_some_and(|peers| {
            peers.reaches_cloud_computer(device) || peers.lists_cloud_computer(device)
        })
    }

    /// The Cloud computer `request` picked, as the edge lists it now. `None`
    /// when it picked another kind. Nothing is started yet.
    async fn picked_cloud_computer(&self, request: &ContinueChatRequest) -> Option<CloudPick> {
        let by_id = request.to_computer_id.as_deref();
        let by_device = request.to_device_id.as_deref();
        let named = by_id.or_else(|| by_device.filter(|device| self.is_cloud(device)))?;
        let refuse = |message: &str| Some(Err(ContinuationRefusal::cloud_computer(message)));
        let Some(peers) = self.peers.clone() else {
            return refuse(halterio_proto::cloud_chats::CLOUD_COMPUTER_NOT_CONNECTED);
        };
        let list = match self.cloud_computers_read().await {
            Ok(list) if list.available => list,
            Ok(_) => return refuse(halterio_proto::cloud_chats::CLOUD_UNAVAILABLE),
            Err(error) => return refuse(&rpc_message(&error)),
        };
        peers.set_cloud_computers(&list);
        let Some(computer) = named_computer(&list, Some(named)).cloned() else {
            return refuse(
                "Couldn’t continue this session: that Cloud computer is no longer on your account.",
            );
        };
        if computer_refused(&computer, &peers) {
            return refuse(&halterio_proto::cloud_chats::computer_refusal(
                &computer.name,
                &computer.state,
                computer.error.as_deref(),
            ));
        }
        Some(Ok((peers, computer)))
    }

    /// Start `computer` if it sleeps, wait for one still being set up, and
    /// pair with it when this computer hasn't yet.
    async fn cloud_computer_up(
        &self,
        peers: &PeerView,
        computer: CloudComputer,
    ) -> Answer<Computer> {
        let deadline = tokio::time::Instant::now() + CLOUD_DEADLINE;
        let device = self.bring_up_computer(peers, &computer, deadline).await;
        Ok(Computer {
            device: device.map_err(|err| ContinuationRefusal::cloud_computer(rpc_message(&err)))?,
            name: computer.name,
            cloud: true,
        })
    }
}

/// `StartChatContinuation` as a question: does `id`, which continues
/// `chat_id`, exist? After a "no" it never will.
fn existing_only(id: &str, chat_id: &str) -> StartChatContinuationRequest {
    StartChatContinuationRequest {
        chat_id: id.to_owned(),
        from: ContinuationSourceSession {
            chat_id: chat_id.to_owned(),
            ..Default::default()
        },
        existing_only: true,
        ..Default::default()
    }
}
