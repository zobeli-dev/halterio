//! After a task's agent is done (docs/design/halterio-bot.md §12): the
//! engine publishes its branch as a pull request, the other agent reviews
//! it, and what the review finds goes back to the author.
//!
//! ```text
//! Running ─ turn done ─▶ Publishing ─ pull request ─▶ Reviewing
//!    ▲                        │ nothing changed          │
//!    └── findings, at most ───┼── MAX_FIX_ROUNDS ────────┤
//!                             ▼                          ▼ approved
//!                                      Ended
//! ```
//!
//! - The author never gets a push credential: [`crate::commit_checkout::publish`]
//!   pushes for it.
//! - The reviewer is a new "Read only" session in the author's worktree,
//!   shown under the author's session. Its review is posted on the pull
//!   request; it never approves there, and nothing here merges.
//! - Every pushed version is reviewed, so the last review is about what the
//!   person merges.
//! - A review that can't happen (the other agent isn't installed, isn't
//!   signed in, hit its limit, takes too long) never fails the task: the
//!   pull request is there, and the final event says it wasn't reviewed.

use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use halterio_doc::SessionCommandPayload;
use halterio_proto::bot_tasks::{BotEventKind, MAX_SUMMARY_CHARS};
use halterio_proto::{
    ChatConfig, DoneStatus, HarnessId, RunRequest, SandboxLevel, Session, SessionStatus,
};

use super::store::{Phase, TaskRecord};
use super::{Inner, agent_name, cut, lock, prompt};
use crate::commit_checkout::OwnedCommitContext;
use crate::commit_checkout::publish::{PublishRequest, Published, post_review};

/// Times a review's findings go back to the author.
pub(super) const MAX_FIX_ROUNDS: u32 = 2;
/// A review that takes longer is stopped.
const REVIEW_TIMEOUT: chrono::Duration = chrono::Duration::minutes(45);
/// A review session that shows no sign of life by then never started.
const REVIEW_START: chrono::Duration = chrono::Duration::minutes(5);
/// The part of a final event's text kept for how the review went.
const NOTE_CHARS: usize = 700;

/// Who reviews `author`'s work.
fn reviewer_for(author: HarnessId) -> Option<HarnessId> {
    match author {
        HarnessId::ClaudeCode => Some(HarnessId::Codex),
        HarnessId::Codex => Some(HarnessId::ClaudeCode),
        HarnessId::Mock => Some(HarnessId::Mock),
        _ => None,
    }
}

/// How a review session stands.
enum Review {
    Going,
    Done,
    /// It won't come, and why ("it hit its usage limit").
    Lost(String),
}

fn review_state(session: Option<&Session>, record: &TaskRecord) -> Review {
    let waited = record
        .review_since
        .map_or(chrono::Duration::zero(), |since| Utc::now() - since);
    let Some(session) = session else {
        return if waited > REVIEW_START {
            Review::Lost("its session didn’t start".into())
        } else {
            Review::Going
        };
    };
    if session.last_completed_turn.is_some() {
        return Review::Done;
    }
    if let Some(outcome) = &session.last_turn_outcome {
        if outcome.status == DoneStatus::Completed {
            return Review::Done;
        }
        if outcome.limit.is_some() {
            return Review::Lost("it hit its usage limit".into());
        }
        if !session.retry_pending() {
            return Review::Lost(match outcome.status {
                DoneStatus::Interrupted => "it was stopped in Halterio".into(),
                _ => "it stopped with an error".into(),
            });
        }
    }
    if session.status == SessionStatus::AwaitingInput {
        return Review::Lost("it asked a question instead".into());
    }
    if waited > REVIEW_TIMEOUT {
        return Review::Lost("it took too long".into());
    }
    Review::Going
}

impl Inner {
    /// The author's turn is over: publish what it did, on the next tick.
    pub(super) fn author_done(&self, task_id: &str, chat_id: &str) {
        let summary = self.last_words(chat_id);
        let mut state = lock(&self.state);
        if let Some(record) = state.tasks.get_mut(task_id) {
            record.phase = Phase::Publishing;
            // The first turn's words are about the task; a fix round's are
            // about the review.
            if record.fix_rounds == 0 {
                record.summary = summary;
            }
        }
        self.save(&state);
    }

    /// Move the tasks that are past their author's turn. Each step runs once
    /// at a time per task, and is taken up again after a restart.
    pub(super) fn after_authors(this: &Arc<Inner>, rows: &[Session]) {
        let records: Vec<TaskRecord> = lock(&this.state)
            .tasks
            .values()
            .filter(|t| matches!(t.phase, Phase::Publishing | Phase::Reviewing))
            .cloned()
            .collect();
        for record in records {
            let Some(chat_id) = record.chat_id.clone() else {
                continue;
            };
            let review = match record.phase {
                // The person may have gone on in the session meanwhile.
                Phase::Publishing if this.sessions.turn_in_flight(&chat_id) => continue,
                Phase::Publishing => None,
                _ => {
                    let session = record
                        .review_chat
                        .as_ref()
                        .and_then(|chat| rows.iter().find(|s| &s.chat_id == chat));
                    match review_state(session, &record) {
                        Review::Going => continue,
                        done => Some(done),
                    }
                }
            };
            if !lock(&this.moving).insert(record.task_id.clone()) {
                continue;
            }
            let this = this.clone();
            tokio::spawn(async move {
                {
                    let _one = this.work.lock().await;
                    let current = lock(&this.state).tasks.get(&record.task_id).cloned();
                    // A newer message may have taken the conversation over.
                    if let Some(current) = current.filter(|c| c.phase == record.phase) {
                        match review {
                            None => this.publish(&current, &chat_id).await,
                            Some(review) => this.reviewed(&current, &chat_id, review).await,
                        }
                    }
                }
                lock(&this.moving).remove(&record.task_id);
            });
        }
    }

    async fn publish(&self, record: &TaskRecord, chat_id: &str) {
        let task_id = &record.task_id;
        let (base, footer) = lock(&self.state)
            .conversations
            .get(&record.conversation)
            .map(|c| (c.base.clone(), c.footer.clone()))
            .unwrap_or_default();
        let Some(base) = base else {
            self.end(record, chat_id, None);
            return;
        };
        let context = OwnedCommitContext {
            workspace: self.workspace.clone(),
            repos: self.repos.clone(),
            sessions: self.sessions.clone(),
            diff_sync: self.diff_sync.clone(),
            registry: self.registry.clone(),
            device_id: self.device_id.clone(),
        };
        let titles = self.sessions.titles().cloned();
        let asked = Some(crate::titles::session_requests(&self.entries(chat_id)))
            .filter(|asked| !asked.trim().is_empty());
        let fallback = self.pending_title(chat_id);
        let author = self.doc_host.harness_for(chat_id);
        let published = context
            .context()
            .publish(
                titles.as_ref(),
                author,
                &PublishRequest {
                    chat_id,
                    base: &base,
                    fallback_message: if fallback.trim().is_empty() {
                        "Changes for a Halterio task"
                    } else {
                        &fallback
                    },
                    footer: footer.as_deref(),
                },
                asked,
            )
            .await;
        let url = match published {
            Ok(Published::PullRequest(url)) => url,
            // Taken up again on a later tick.
            Ok(Published::Busy) => return,
            Ok(Published::Nothing) => return self.end(record, chat_id, None),
            Ok(Published::ChangesCi(files)) => {
                let note = format!(
                    "The changes aren’t pushed, because they touch what CI runs ({}). Look at them \
                     in the session in Halterio and push from there.",
                    cut(&files.join(", "), 200)
                );
                return self.end(record, chat_id, Some(note));
            }
            Err(error) => {
                tracing::warn!(task = %task_id, %error, "bot task: couldn’t publish");
                let text = format!(
                    "The work is done and saved in the session, but its pull request isn’t up to \
                     date: {}",
                    cut(&error.to_string(), 500)
                );
                let known = record.pull_request.clone();
                self.emit(task_id, BotEventKind::Failed, text, Some(chat_id), known);
                return;
            }
        };
        let mut record = record.clone();
        let first = record.pull_request.is_none();
        record.pull_request = Some(url.clone());
        self.update(task_id, |r| r.pull_request = Some(url.clone()));
        match self.start_review(&record, chat_id, author, &base).await {
            Ok(Some(reviewer)) => {
                let text = if first {
                    format!("Opened the pull request. {reviewer} is reviewing it.")
                } else {
                    format!("Pushed the changes. {reviewer} is reviewing them.")
                };
                self.emit(
                    task_id,
                    BotEventKind::Progress,
                    text,
                    Some(chat_id),
                    Some(url),
                );
            }
            Ok(None) => self.end(&record, chat_id, None),
            Err(why) => self.end(&record, chat_id, Some(format!("Not reviewed: {why}."))),
        }
    }

    /// Start the other agent's review of `chat_id`'s branch. Its name, or
    /// `None` when the person has reviews off.
    async fn start_review(
        &self,
        record: &TaskRecord,
        chat_id: &str,
        author: HarnessId,
        base: &str,
    ) -> Result<Option<String>, String> {
        if !lock(&self.settings).cross_review {
            return Ok(None);
        }
        let reviewer = reviewer_for(author)
            .ok_or_else(|| format!("no agent is set to review {}", agent_name(author)))?;
        let name = agent_name(reviewer);
        // The mock agent is never on in Settings.
        let ready = reviewer == HarnessId::Mock || self.registry.enabled_set().contains(&reviewer);
        if !ready {
            return Err(format!(
                "{name} isn’t installed or is off on {}",
                self.device_name
            ));
        }
        let chat = self
            .workspace
            .chat(chat_id)
            .ok()
            .flatten()
            .ok_or("the session is gone")?;
        let cwd = chat.cwd.clone().ok_or("the session has no checkout")?;
        let asked = self
            .entries(chat_id)
            .iter()
            .find(|e| e.role == halterio_doc::MessageRole::User)
            .map(|e| {
                e.parts
                    .iter()
                    .filter_map(|p| match p {
                        halterio_doc::MessagePart::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();

        let review_chat = uuid::Uuid::new_v4().to_string();
        let config = ChatConfig {
            account: None,
            harness: reviewer,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::ReadOnly,
        };
        let failed = |e: crate::EngineError| format!("the review couldn’t start ({e})");
        self.workspace
            .create_chat_with_parent(
                &review_chat,
                chat.space_id.as_deref(),
                None,
                Some(config),
                Some(cwd.clone()),
                Some(chat_id.to_string()),
            )
            .map_err(failed)?;
        let title = format!("Review: {}", self.pending_title(chat_id));
        if let Err(error) = self.workspace.rename_chat(&review_chat, &cut(&title, 90)) {
            tracing::warn!(chat = %review_chat, %error, "bot task: couldn’t title the review");
        }
        self.sessions
            .enforcement()
            .hold(&review_chat, SandboxLevel::ReadOnly);
        self.doc_host
            .queue_command(
                &review_chat,
                SessionCommandPayload::Run {
                    request: RunRequest {
                        account: None,
                        prompt: prompt::review(&agent_name(author), base, &asked),
                        harness: Some(reviewer),
                        model: None,
                        reasoning: None,
                        model_options: Default::default(),
                        cwd,
                        sandbox: SandboxLevel::ReadOnly,
                        auto_approve: true,
                        resume: None,
                        attachments: Vec::new(),
                        worktree: None,
                        mcp: None,
                        env: Default::default(),
                    },
                    message_id: uuid::Uuid::new_v4().to_string(),
                },
            )
            .map_err(failed)?;
        self.update(&record.task_id, |r| {
            r.phase = Phase::Reviewing;
            r.review_chat = Some(review_chat.clone());
            r.review_since = Some(Utc::now());
        });
        Ok(Some(name))
    }

    /// The review is in (or isn't coming).
    async fn reviewed(&self, record: &TaskRecord, chat_id: &str, review: Review) {
        let Some(review_chat) = record.review_chat.clone() else {
            return self.end(record, chat_id, None);
        };
        let reviewer = agent_name(self.doc_host.harness_for(&review_chat));
        if let Review::Lost(why) = review {
            if self.sessions.turn_in_flight(&review_chat)
                && let Err(error) = self.sessions.interrupt(&review_chat).await
            {
                tracing::warn!(chat = %review_chat, %error, "bot task: couldn’t stop the review");
            }
            let note = format!("Not reviewed by {reviewer}: {why}.");
            return self.end(record, chat_id, Some(note));
        }
        let text = self.last_words(&review_chat).unwrap_or_default();
        let (verdict, findings) = prompt::verdict(&text);
        if findings.is_empty() && verdict != prompt::Verdict::Approve {
            let note = format!("Not reviewed by {reviewer}: its review was empty.");
            return self.end(record, chat_id, Some(note));
        }
        let url = record.pull_request.clone().unwrap_or_default();
        let posted = match self
            .workspace
            .chat(chat_id)
            .ok()
            .flatten()
            .and_then(|c| c.cwd)
        {
            Some(cwd) if !findings.is_empty() => {
                let body = prompt::comment(&reviewer, &findings);
                post_review(Path::new(&cwd), &url, &body).await
            }
            _ => Ok(()),
        };
        let place = match posted {
            Ok(()) => "on the pull request",
            Err(error) => {
                tracing::warn!(task = %record.task_id, %error, "bot task: couldn’t post the review");
                "in the session in Halterio"
            }
        };
        let note = match verdict {
            prompt::Verdict::Approve if record.fix_rounds == 0 => {
                format!("{reviewer} reviewed it and found nothing to fix.")
            }
            prompt::Verdict::Approve => {
                format!("{reviewer} reviewed it. Its findings are fixed or answered.")
            }
            prompt::Verdict::Missing => {
                format!("{reviewer} reviewed it without a clear verdict. Read its review {place}.")
            }
            prompt::Verdict::Changes if record.fix_rounds >= MAX_FIX_ROUNDS => format!(
                "{reviewer} still asks for changes after {MAX_FIX_ROUNDS} rounds. Read its last \
                 review {place} before you merge."
            ),
            prompt::Verdict::Changes => {
                match self.send_findings(record, chat_id, &reviewer, &url, &findings) {
                    Ok(()) => return,
                    Err(why) => format!(
                        "{reviewer} asks for changes, and they couldn’t go back to the author \
                         ({why}). Read its review {place}."
                    ),
                }
            }
        };
        self.end(record, chat_id, Some(note));
    }

    /// The findings, as the next message in the author's session.
    fn send_findings(
        &self,
        record: &TaskRecord,
        chat_id: &str,
        reviewer: &str,
        url: &str,
        findings: &str,
    ) -> Result<(), String> {
        let baseline = self
            .session(chat_id)
            .and_then(|s| s.last_completed_turn.clone());
        let in_flight = self.sessions.turn_in_flight(chat_id);
        self.doc_host
            .queue_message_with_behavior(
                chat_id,
                &prompt::fix(reviewer, url, findings),
                Vec::new(),
                true,
            )
            .map_err(|e| e.to_string())?;
        self.update(&record.task_id, |r| r.fix_rounds += 1);
        self.running(
            &record.task_id,
            &record.conversation,
            chat_id,
            u32::from(in_flight),
            baseline,
        );
        self.emit(
            &record.task_id,
            BotEventKind::Progress,
            format!("{reviewer} asked for changes. Working on them."),
            Some(chat_id),
            Some(url.to_string()),
        );
        Ok(())
    }

    /// A newer message takes the conversation over before `record`'s pull
    /// request was pushed or reviewed: the newer task does both.
    pub(super) async fn hand_over(&self, record: &TaskRecord) {
        if let Some(review_chat) = &record.review_chat
            && self.sessions.turn_in_flight(review_chat)
            && let Err(error) = self.sessions.interrupt(review_chat).await
        {
            tracing::warn!(chat = %review_chat, %error, "bot task: couldn’t stop the review");
        }
        let chat_id = record.chat_id.as_deref().unwrap_or_default();
        let note = "Going on with your next message.".to_string();
        self.end(record, chat_id, Some(note));
    }

    /// The task's final event: what the agent said, then `note`.
    fn end(&self, record: &TaskRecord, chat_id: &str, note: Option<String>) {
        let summary = record.summary.clone().unwrap_or_else(|| "Done.".into());
        let text = match note {
            Some(note) => {
                let note = cut(&note, NOTE_CHARS);
                let room = MAX_SUMMARY_CHARS - note.chars().count() - 2;
                format!("{}\n\n{note}", cut(&summary, room))
            }
            None => cut(&summary, MAX_SUMMARY_CHARS),
        };
        let url = record
            .pull_request
            .clone()
            .or_else(|| self.pull_request(chat_id));
        self.emit(
            &record.task_id,
            BotEventKind::Finished,
            text,
            Some(chat_id),
            url,
        );
    }

    fn last_words(&self, chat_id: &str) -> Option<String> {
        crate::session_import::last_reply(&self.entries(chat_id))
    }

    fn update(&self, task_id: &str, change: impl FnOnce(&mut TaskRecord)) {
        let mut state = lock(&self.state);
        if let Some(record) = state.tasks.get_mut(task_id) {
            change(record);
        }
        self.save(&state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_other_agent_reviews() {
        assert_eq!(reviewer_for(HarnessId::ClaudeCode), Some(HarnessId::Codex));
        assert_eq!(reviewer_for(HarnessId::Codex), Some(HarnessId::ClaudeCode));
        assert_eq!(reviewer_for(HarnessId::Pi), None);
    }
}
