//! The sessions engine's side of resuming after a plan limit
//! (docs/design/quality-of-life.md, Q8; the wait itself is
//! [`crate::limit_resume`]): a wait on the session's row, what a turn's end
//! tells the book, and sending the stopped turn again. `sessions.rs` keeps
//! only the hooks.

use std::sync::Arc;

use chrono::Utc;
use halterio_doc::{MessagePart, MessageRole, SessionMessageEntry};
use halterio_proto::{DoneStatus, HarnessId, RunRequest, Session, SessionStatus};

use super::{
    Inner, ResendClaim, Revival, SessionsEngine, answered_in, lock, native_command, turn_tail,
};
use crate::EngineError;
use crate::limit_resume::EndedWait;

/// Why a resend won't go: see [`image_gone`].
pub(super) const IMAGE_GONE: &str = "An image this message went with is gone";

/// A resend of the request itself is days late perhaps, and a harness skips an
/// image it can't read with a line in a log. Better a strip saying the resend
/// failed than a turn that lost its picture.
pub(super) fn image_gone(attachments: &[String]) -> bool {
    attachments
        .iter()
        .any(|path| !std::path::Path::new(path).exists())
}

/// A new message's hold on a wait it took. However its dispatch ends, by
/// failing, by panicking, or by its future being dropped when the connection
/// that asked for it closes, the hold ends with it: nothing else would.
pub(super) struct TakenWait<'a> {
    inner: &'a Inner,
    chat_id: &'a str,
}

impl Drop for TakenWait<'_> {
    fn drop(&mut self) {
        if let Some(book) = self.inner.limit_book.get() {
            book.release_taken(self.chat_id);
            self.inner.refresh_limit_wait(self.chat_id);
        }
    }
}

/// How sending a limit-stopped turn again went.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Resend {
    Sent,
    /// The chat moved on, or nobody wants the turn any more.
    MovedOn,
    /// Not while the engine is going down or asleep; the wait still stands.
    NotNow,
}

impl SessionsEngine {
    /// Wire the limit book (called once at engine assembly).
    pub fn set_limit_book(&self, book: Arc<crate::limit_resume::Book>) {
        let _ = self.inner.limit_book.set(book);
    }

    pub(crate) fn limit_book(&self) -> Option<Arc<crate::limit_resume::Book>> {
        self.inner.limit_book.get().cloned()
    }

    /// A turn is waiting on a limit ahead of `chat_id`'s queue, or on a
    /// retry after a provider error (IM20).
    pub(crate) fn limit_holds_queue(&self, chat_id: &str) -> bool {
        self.inner
            .limit_book
            .get()
            .is_some_and(|book| book.holds_queue(chat_id))
            || self
                .inner
                .retry_book
                .get()
                .is_some_and(|book| book.holds_queue(chat_id))
    }

    /// Bring `chat_id`'s row up to date with its limit wait and its retry.
    pub(crate) fn refresh_limit_wait(&self, chat_id: &str) {
        self.inner.refresh_limit_wait(chat_id);
    }

    /// A Stop reaching a turn with no status to find it by (see
    /// `DocHost::interrupt_and_pause_queue`). Says what it found.
    /// A pending retry (IM20) ends the same way.
    pub(crate) fn end_limit_wait(&self, chat_id: &str) -> EndedWait {
        let limit = self
            .inner
            .limit_book
            .get()
            .map_or(EndedWait::Nothing, |book| book.forget(chat_id));
        let retry = self
            .inner
            .retry_book
            .get()
            .map_or(EndedWait::Nothing, |book| book.forget(chat_id));
        let ended = match (limit, retry) {
            (EndedWait::Started, _) | (_, EndedWait::Started) => EndedWait::Started,
            (EndedWait::Wait, _) | (_, EndedWait::Wait) => EndedWait::Wait,
            _ => EndedWait::Nothing,
        };
        if ended != EndedWait::Nothing {
            self.inner.refresh_limit_wait(chat_id);
        }
        ended
    }

    /// Whether `chat_id` still wants its stopped turn: it exists, this device
    /// hosts it, it isn't settled, and nobody turned this off. A snooze doesn't
    /// matter: it's about what the sidebar shows, and the work is still wanted.
    pub(crate) fn limit_turn_wanted(&self, chat_id: &str) -> bool {
        self.inner.limit_turn_wanted(chat_id)
    }

    /// Send the turn a limit stopped again, under its own message id, so the
    /// transcript gains no second copy. Like a revival, the session that holds
    /// the turn gets a nudge and any other the original request, with the
    /// images that message went with, on the chat's settings as they are now.
    /// The wait can still be called off until its run exists: see the check
    /// in `dispatch_inner`.
    pub(crate) async fn resume_stopped_turn(
        &self,
        chat_id: &str,
        claimed: &crate::limit_resume::ClaimedResend,
    ) -> Result<Resend, EngineError> {
        self.resend_turn(
            chat_id,
            &claimed.message_id,
            &claimed.attachments,
            ResendClaim::Limit(claimed.claim),
            crate::limit_resume::continuation_prompt,
        )
        .await
    }

    /// Send `message_id`'s turn again for the book `claim` belongs to: a
    /// limit's resume, or a retry after a provider error (IM20). A provider
    /// session that holds part of the turn gets `continuation` of the request.
    pub(super) async fn resend_turn(
        &self,
        chat_id: &str,
        message_id: &str,
        attachments: &[String],
        claim: ResendClaim,
        continuation: impl FnOnce(&str) -> String,
    ) -> Result<Resend, EngineError> {
        let shutting_down = || {
            self.inner
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
        };
        let host = self
            .inner
            .doc_host()
            .ok_or_else(|| EngineError::Other("doc host not wired into sessions engine".into()))?;
        // Held to the end of the send, for a Cloud sleep's quiesce to wait for.
        let Some(_dispatch) = host.dispatch_guard().filter(|_| !shutting_down()) else {
            return Ok(Resend::NotNow);
        };
        let handle = self.doc_handle(chat_id)?;
        let entries = handle.doc().read_entries().unwrap_or_default();
        let Some((_, text)) =
            latest_user_message(&entries).filter(|(latest, _)| latest == message_id)
        else {
            return Ok(Resend::MovedOn);
        };
        let (mut request, _) = self
            .revival_request(chat_id, &text)
            .ok_or_else(|| EngineError::Other("This chat has no run to resume".into()))?;
        // Nobody is watching this turn, so what the person set during the
        // wait applies, the sandbox above all.
        if let Some(config) = self
            .inner
            .workspace()
            .and_then(|workspace| workspace.chat_config(chat_id))
        {
            request.harness = Some(config.harness);
            request.model = config.model;
            request.reasoning = config.reasoning;
            request.model_options = config.model_options;
            request.sandbox = config.sandbox;
        }
        let harness_id = host.harness_for_request(chat_id, &request);
        let reached_provider = self
            .inner
            .journal
            .events_rev(chat_id)
            .map(|events| turn_tail(events.map_while(Result::ok).map(|(_, e)| e), true))
            .unwrap_or_default()
            .reached_provider;
        let continuation =
            (reached_provider && answered_in(&entries, message_id)).then(|| continuation(&text));
        if continuation.is_none() && image_gone(attachments) {
            return Err(EngineError::Other(IMAGE_GONE.into()));
        }
        // A revival is a cold start. A turn that ended `Completed` on a limit
        // left its runtime parked, and an Errored one is already gone. One in
        // flight isn't parked: nothing here is a Stop, so dispatch finds the
        // chat has moved on.
        if self.has_run(chat_id) && !self.turn_in_flight(chat_id) {
            self.terminate(chat_id).await?;
            if self.has_run(chat_id) {
                return Err(EngineError::Other(
                    "The runtime parked on this chat won't stop".into(),
                ));
            }
        }
        request.resume = None; // dispatch re-injects the remembered session
        request.attachments = attachments.to_vec();
        host.stamp_source_context(chat_id, &request.cwd).await;
        lock(&self.inner.revivals).insert(
            chat_id.to_owned(),
            Revival {
                message_id: message_id.to_owned(),
                continuation,
                resend: Some(claim),
            },
        );
        let run = self
            .dispatch_tracked(
                chat_id,
                harness_id,
                request,
                Some(message_id.to_owned()),
                false,
                0,
                None,
                Some(claim),
            )
            .await;
        if !matches!(&run, Ok(id) if !id.is_empty()) {
            let mut revivals = lock(&self.inner.revivals);
            if revivals
                .get(chat_id)
                .is_some_and(|revival| revival.resend == Some(claim))
            {
                revivals.remove(chat_id);
            }
        }
        Ok(match run? {
            run_id if !run_id.is_empty() => Resend::Sent,
            _ if shutting_down() => Resend::NotNow,
            _ => Resend::MovedOn,
        })
    }
}

impl Inner {
    /// Hold `chat_id`'s wait for a message that isn't the one it waits to
    /// resend, if that's what this is.
    pub(super) fn take_limit_wait<'a>(
        &'a self,
        chat_id: &'a str,
        message_id: Option<&str>,
    ) -> Option<TakenWait<'a>> {
        let took = self.limit_book.get()?.take(chat_id, message_id);
        took.then(|| {
            self.refresh_limit_wait(chat_id);
            TakenWait {
                inner: self,
                chat_id,
            }
        })
    }

    /// A resend's run ended before doing anything, and must not be retried.
    pub(super) fn resend_failed(&self, chat_id: &str, claim: ResendClaim) {
        match claim {
            ResendClaim::Limit(claim) => {
                if let Some(book) = self.limit_book.get() {
                    book.fail(chat_id, Some(claim));
                }
            }
            ResendClaim::Retry(claim) => {
                if let Some(book) = self.retry_book.get() {
                    book.fail(chat_id, Some(claim));
                }
            }
        }
    }

    /// Whether `chat_id` still wants the turn `claim` resends.
    pub(super) fn resend_wanted(&self, chat_id: &str, claim: ResendClaim) -> bool {
        match claim {
            ResendClaim::Limit(_) => self.limit_turn_wanted(chat_id),
            ResendClaim::Retry(_) => self.retry_turn_wanted(chat_id),
        }
    }

    /// The last check before a resend's run exists (see `Book::may_start`).
    pub(super) fn resend_may_start(&self, chat_id: &str, claim: ResendClaim) -> bool {
        match claim {
            ResendClaim::Limit(claim) => self
                .limit_book
                .get()
                .is_some_and(|book| book.may_start(chat_id, claim)),
            ResendClaim::Retry(claim) => self
                .retry_book
                .get()
                .is_some_and(|book| book.may_start(chat_id, claim)),
        }
    }

    pub(super) fn limit_wait(
        &self,
        chat_id: &str,
    ) -> Option<halterio_proto::limit_resume::LimitWait> {
        self.limit_book.get()?.wait(chat_id)
    }

    pub(super) fn limit_turn_wanted(&self, chat_id: &str) -> bool {
        let Some(workspace) = self.workspace() else {
            return false;
        };
        let open = workspace
            .chat(chat_id)
            .ok()
            .flatten()
            .is_some_and(|chat| chat.device_id == self.device_id && !chat.archived);
        open && workspace
            .sidebar_preferences_snapshot()
            .limit_resume
            .resumes(chat_id)
    }

    /// Note what `message_id` was sent with. One message per chat: only the
    /// latest can be the stopped one.
    pub(super) fn note_sent_images(&self, chat_id: &str, message_id: &str, request: &RunRequest) {
        let mut sent = lock(&self.sent_images);
        if request.attachments.is_empty() {
            sent.remove(chat_id);
        } else {
            sent.insert(
                chat_id.to_owned(),
                (message_id.to_owned(), request.attachments.clone()),
            );
        }
    }

    pub(super) fn sent_images(&self, chat_id: &str, message_id: &str) -> Vec<String> {
        lock(&self.sent_images)
            .get(chat_id)
            .filter(|(id, _)| id == message_id)
            .map(|(_, images)| images.clone())
            .unwrap_or_default()
    }

    /// A Stop since this chat's latest turn was sent, however that turn ended.
    pub(super) fn stopped_since_send(&self, chat_id: &str) -> bool {
        lock(&self.stops_at_send)
            .get(chat_id)
            .is_some_and(|at_send| *at_send != self.user_stop_count(chat_id))
    }

    /// Put `chat_id`'s limit wait on its row, where every view reads it: a
    /// wait lives on the last turn's outcome, so the next turn clears it. A
    /// restored wait has no row yet (the engine just booted).
    pub(super) fn refresh_limit_wait(&self, chat_id: &str) {
        let wait = self.limit_wait(chat_id);
        let retry = self.retry_row(chat_id);
        let now = Utc::now();
        let session = {
            let mut statuses = lock(&self.statuses);
            if wait.is_none() && retry.is_none() && !statuses.contains_key(chat_id) {
                return;
            }
            let entry = statuses
                .entry(chat_id.to_string())
                .or_insert_with(|| Session {
                    last_completed_turn: None,
                    chat_id: chat_id.to_string(),
                    device_id: self.device_id.clone(),
                    status: SessionStatus::Idle,
                    started_at: None,
                    updated_at: now,
                    last_turn_outcome: None,
                    terminal_activity: None,
                    running_subagents: 0,
                    open_dialogs: Vec::new(),
                });
            match &mut entry.last_turn_outcome {
                Some(outcome) => {
                    outcome.limit = wait;
                    outcome.retry = retry;
                }
                outcome @ None if wait.is_some() || retry.is_some() => {
                    *outcome = Some(halterio_proto::NativeTurnOutcome {
                        status: DoneStatus::Errored,
                        finished_at: now,
                        limit: wait,
                        retry,
                    });
                }
                None => {}
            }
            entry.updated_at = now;
            let session = entry.clone();
            let mut list: Vec<Session> = statuses.values().cloned().collect();
            list.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
            // Also what lets a released queue go (`spawn_queue_flush_watcher`).
            self.sessions_tx.send_replace(list);
            session
        };
        if self.activity_tx.get().is_none()
            && let Some(ws) = self.workspace()
        {
            ws.record_session(&session);
        }
    }

    /// Tell the limit book how a turn ended, ahead of the status that says so:
    /// the queue goes the moment that lands, and has to find the wait first.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn note_turn_end_for_limits(
        &self,
        chat_id: &str,
        run_id: &str,
        harness_id: HarnessId,
        status: DoneStatus,
        signal: Option<crate::limit_resume::LimitStop>,
        parts: &[MessagePart],
        stopped_by_person: bool,
    ) {
        let Some(book) = self.limit_book.get() else {
            return;
        };
        let last_error = parts.iter().rev().find_map(|part| match part {
            MessagePart::Error { message, .. } => Some(message.as_str()),
            _ => None,
        });
        // A steer or a message on its way owns what comes next.
        let stop = crate::limit_resume::limit_stop(status, signal, last_error, stopped_by_person)
            .filter(|_| {
                !self.has_pending_steers(chat_id, run_id)
                    && !self.continues_with_sent_message(chat_id)
            });
        // What can be sent again: native commands are maintenance, as for a
        // revival, and their transcript shows the stop.
        let message_id = stop
            .and_then(|_| self.doc_host()?.open(chat_id).ok())
            .and_then(|handle| latest_user_message(&handle.doc().read_entries().ok()?))
            .filter(|(_, text)| !native_command(text, harness_id))
            .map(|(id, _)| id);
        let attachments = message_id
            .as_deref()
            .map_or_else(Vec::new, |id| self.sent_images(chat_id, id));
        book.turn_ended(
            chat_id,
            harness_id,
            crate::limit_resume::TurnEnd {
                message_id,
                attachments,
                stop,
            },
            || self.stopped_since_send(chat_id),
            Utc::now(),
        );
    }
}

/// The newest user message's id and text.
pub(super) fn latest_user_message(entries: &[SessionMessageEntry]) -> Option<(String, String)> {
    entries
        .iter()
        .rev()
        .find(|entry| entry.role == MessageRole::User)
        .and_then(|entry| {
            entry.parts.iter().find_map(|part| match part {
                MessagePart::Text { text, .. } => Some((entry.id.clone(), text.clone())),
                _ => None,
            })
        })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use async_trait::async_trait;
    use futures::StreamExt;
    use futures::stream::BoxStream;
    use halterio_doc::SessionCommandPayload;
    use halterio_harness::{Harness, HarnessError, RunControls};
    use halterio_proto::limit_resume::LimitResumeAction;
    use halterio_proto::{AgentEvent, Model, ReasoningLevel, SandboxLevel, SteeringMode};

    use super::*;
    use crate::registry::RunEnvironment;
    use crate::{EngineCore, EngineProfile, HarnessRegistry};

    const CHAT: &str = "chat";

    /// A limit, then a turn that holds until it's interrupted.
    #[derive(Default)]
    struct Harnessed {
        runs: Mutex<usize>,
    }

    #[async_trait]
    impl Harness for Harnessed {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Harnessed"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[ReasoningLevel] {
            &[ReasoningLevel::Medium]
        }
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            _: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let mut runs = lock(&self.runs);
            *runs += 1;
            let session = AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "m".into(),
                tools: vec![],
                cwd: "/tmp".into(),
                session_id: "s".into(),
                assistant_message_id: "a".into(),
            };
            let done = |status| AgentEvent::Done {
                status,
                result: None,
                error: None,
                session_id: None,
            };
            if *runs == 1 {
                let events = [
                    session,
                    AgentEvent::LimitReached { resets_at: None },
                    done(DoneStatus::Errored),
                ];
                return Ok(futures::stream::iter(events.map(Ok)).boxed());
            }
            let held = futures::stream::once(async move {
                controls.interrupt.cancelled().await;
                let _keep = controls.steering;
                Ok(done(DoneStatus::Interrupted))
            });
            Ok(futures::stream::iter([Ok(session)]).chain(held).boxed())
        }
    }

    async fn wait_for(mut done: impl FnMut() -> bool, what: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn request() -> RunRequest {
        RunRequest {
            account: None,
            mcp: None,
            prompt: "go".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: "/tmp".into(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
        }
    }

    /// Holds the first dispatch to ask for a credential until it's let go.
    #[derive(Default)]
    struct HoldFirst {
        calls: AtomicUsize,
        reached: AtomicBool,
        open: AtomicBool,
    }

    #[async_trait]
    impl RunEnvironment for HoldFirst {
        async fn prepare(&self, _: HarnessId, _: &mut RunRequest) -> Result<(), String> {
            Ok(())
        }

        async fn credential(&self, _: HarnessId, _: Option<&std::path::Path>) -> Option<String> {
            if self.calls.fetch_add(1, Ordering::SeqCst) == ARMED_CALL {
                self.reached.store(true, Ordering::SeqCst);
                while !self.open.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
            None
        }
    }

    /// Dispatches before the one a test holds: the first run's.
    const ARMED_CALL: usize = 1;

    /// An engine with `CHAT` stopped on a limit, nothing running.
    async fn stopped(temp: &std::path::Path, hold: Arc<HoldFirst>) -> EngineCore {
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(Harnessed::default()));
        registry.set_run_environment(hold);
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(temp).unwrap(),
            Arc::new(registry),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        core.limit_resume
            .set_reset_lookup(Arc::new(|_| Box::pin(async { None })));
        core.workspace
            .create_space("space", &core.device_id, "/tmp", None, false)
            .unwrap();
        core.workspace
            .create_chat(CHAT, Some("space"), None, None, None)
            .unwrap();
        core.workspace.rename_chat(CHAT, "Titled").unwrap();
        core.doc_host
            .queue_command(
                CHAT,
                SessionCommandPayload::Run {
                    request: request(),
                    message_id: "m".into(),
                },
            )
            .unwrap();
        let sessions = &core.sessions;
        wait_for(|| sessions.inner.limit_wait(CHAT).is_some(), "the limit").await;
        wait_for(|| !sessions.has_run(CHAT), "the run to end").await;
        core
    }

    /// The moment between a resend's run existing and its status saying
    /// Working has nothing in it to wait on, so a test has to make it: the
    /// run is up, and the row doesn't show it. A Stop has to find that run.
    #[tokio::test]
    async fn a_stop_in_the_gap_before_working_stops_the_run() {
        let temp = tempfile::tempdir().unwrap();
        let hold = Arc::new(HoldFirst {
            open: AtomicBool::new(true),
            ..Default::default()
        });
        let core = stopped(temp.path(), hold).await;
        let sessions = &core.sessions;
        let applied = core
            .limit_resume
            .act(CHAT, LimitResumeAction::ResumeNow)
            .await;
        assert!(applied.unwrap());
        wait_for(|| sessions.turn_in_flight(CHAT), "the resend").await;
        lock(&sessions.inner.statuses).get_mut(CHAT).unwrap().status = SessionStatus::Idle;

        core.doc_host
            .queue_command(CHAT, SessionCommandPayload::Interrupt {})
            .unwrap();
        wait_for(|| !sessions.has_run(CHAT), "the Stop to reach the run").await;
        core.shutdown().await;
    }

    /// Two sends, and the newer one's revival in the map when the older one
    /// comes looking: it must leave that alone.
    #[tokio::test]
    async fn a_stale_send_leaves_the_live_claims_revival() {
        let temp = tempfile::tempdir().unwrap();
        let hold = Arc::new(HoldFirst {
            open: AtomicBool::new(true),
            ..Default::default()
        });
        let core = stopped(temp.path(), hold).await;
        let sessions = &core.sessions;
        let book = sessions.limit_book().unwrap();
        let live = book.begin_resume(CHAT, true, Utc::now()).unwrap();
        lock(&sessions.inner.revivals).insert(
            CHAT.to_owned(),
            Revival {
                message_id: "m".into(),
                continuation: Some("nudge".into()),
                resend: Some(ResendClaim::Limit(live.claim)),
            },
        );
        let stale = live.claim + 1;
        let run = sessions
            .dispatch_tracked(
                CHAT,
                HarnessId::Mock,
                request(),
                Some("m".into()),
                false,
                0,
                None,
                Some(ResendClaim::Limit(stale)),
            )
            .await;
        assert_eq!(run.unwrap(), "");
        let revival = lock(&sessions.inner.revivals).get(CHAT).cloned();
        assert_eq!(
            revival.and_then(|revival| revival.resend),
            Some(ResendClaim::Limit(live.claim))
        );
        core.shutdown().await;
    }

    /// With no revival to say what it is, a resend still mustn't take the path
    /// that replaces a live run.
    #[tokio::test]
    async fn a_resend_with_no_revival_leaves_a_live_run_alone() {
        let temp = tempfile::tempdir().unwrap();
        let hold = Arc::new(HoldFirst {
            open: AtomicBool::new(true),
            ..Default::default()
        });
        let core = stopped(temp.path(), hold).await;
        let sessions = &core.sessions;
        sessions
            .dispatch(CHAT, HarnessId::Mock, request(), Some("m".into()))
            .await
            .unwrap();
        wait_for(|| sessions.has_run(CHAT), "the live run").await;
        let claim = sessions
            .limit_book()
            .unwrap()
            .begin_resume(CHAT, false, Utc::now())
            .unwrap()
            .claim;
        let run = sessions
            .dispatch_tracked(
                CHAT,
                HarnessId::Mock,
                request(),
                Some("m".into()),
                false,
                0,
                None,
                Some(ResendClaim::Limit(claim)),
            )
            .await;
        assert_eq!(run.unwrap(), "");
        assert!(sessions.has_run(CHAT), "the run must survive this");
        sessions.interrupt(CHAT).await.unwrap();
        core.shutdown().await;
    }

    /// The same, for a run that turns up during the send's own wait.
    #[tokio::test]
    async fn a_run_arriving_during_a_resend_stays_the_only_run() {
        let temp = tempfile::tempdir().unwrap();
        let hold = Arc::new(HoldFirst::default());
        let core = stopped(temp.path(), hold.clone()).await;
        let sessions = core.sessions.clone();
        let claim = sessions
            .limit_book()
            .unwrap()
            .begin_resume(CHAT, false, Utc::now())
            .unwrap()
            .claim;
        let resend = {
            let sessions = sessions.clone();
            tokio::spawn(async move {
                sessions
                    .dispatch_tracked(
                        CHAT,
                        HarnessId::Mock,
                        request(),
                        Some("m".into()),
                        false,
                        0,
                        None,
                        Some(ResendClaim::Limit(claim)),
                    )
                    .await
            })
        };
        wait_for(|| hold.reached.load(Ordering::SeqCst), "the resend to wait").await;
        sessions
            .dispatch(CHAT, HarnessId::Mock, request(), Some("m".into()))
            .await
            .unwrap();
        wait_for(|| sessions.has_run(CHAT), "the other run").await;
        let live = lock(&sessions.inner.runs)
            .get(CHAT)
            .map(|run| run.run_id.clone());

        hold.open.store(true, Ordering::SeqCst);
        assert_eq!(resend.await.unwrap().unwrap(), "");
        let after = lock(&sessions.inner.runs)
            .get(CHAT)
            .map(|run| run.run_id.clone());
        assert_eq!(after, live, "one run, never two on one chat");
        sessions.interrupt(CHAT).await.unwrap();
        core.shutdown().await;
    }
}
