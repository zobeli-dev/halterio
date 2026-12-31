//! Fork from any message, and edit and resend (plan Q12,
//! docs/design/quality-of-life.md "Q12").
//!
//! Both cut a chat's transcript at one of its user messages:
//! - **Fork from here** ([`ChatForks::fork_at`]) copies the history through
//!   that message's turn into a new chat (a side chat of the source, on
//!   the same checkout or a new worktree).
//! - **Edit and resend** ([`ChatForks::edit`]) drops that message and
//!   everything after it from the chat. Nothing is lost: the whole chat as
//!   it was moves to a new chat first (a side chat of the edited one), and
//!   that copy keeps the chat's harness session, so it continues natively.
//!   The client then sends the edited message.
//!
//! The cut chat needs a harness session holding the history above the cut.
//! The harness forks its own session there when it can
//! ([`halterio_harness::Harness::fork_session`]: Claude Code, Codex,
//! opencode). Otherwise the chat starts a fresh session that gets a
//! handoff brief (plan Q10's, written by the first run after the seam) and
//! the replayed transcript, and the seam says so ([`ForkResume::Summary`]).

use std::time::Duration;

use halterio_doc::{
    ForkKind, ForkResume, ForkSeam, MessagePart, MessageRole, MessageStatus, SessionMessageEntry,
};
use halterio_harness::SessionFork;
use halterio_proto::chat_fork::{
    EditChatMessageRequest, EditChatMessageResponse, ForkChatAtRequest,
};
use halterio_proto::{Chat, HarnessId, RunRequest};

use crate::chat_continuation::carried;
use crate::{DocHost, EngineError, HarnessRegistry, Repos, SessionsEngine, WorkspaceHost};

/// Longest a harness may take to fork its session.
const NATIVE_FORK_TIMEOUT: Duration = Duration::from_secs(60);

/// Where a cut is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutAt<'a> {
    /// Keep the user message's turn ("Fork from here").
    Through(&'a str),
    /// Drop the user message and everything after it (edit and resend).
    Before(&'a str),
}

/// A transcript cut: what stays, and what the harness session must lose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    /// `entries[..keep]` stay.
    pub keep: usize,
    /// User messages after the cut: the turns the native session drops.
    pub drop_turns: usize,
    /// The first dropped user message's text (the harness checks it).
    pub expect: Option<String>,
    /// The kept entries hold a conversation (any user message).
    pub carries: bool,
    /// The chat's harness session holds every turn from the cut on, and at
    /// least one before it: a native fork can cut it there.
    pub native: bool,
}

fn text_of(entry: &SessionMessageEntry) -> String {
    entry
        .parts
        .iter()
        .filter_map(|p| match p {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A seam entry whose harness session started without native history: a
/// provider switch, a side chat cut at its latest reply (history replayed),
/// or a Q12 fork that fell back to a summary.
fn history_seam(entry: &SessionMessageEntry) -> bool {
    entry.parts.iter().any(|part| match part {
        MessagePart::Switch { .. } => true,
        MessagePart::Fork { seam, .. } => !seam.as_ref().is_some_and(ForkSeam::native),
        _ => false,
    })
}

/// A system seam entry (switch, fork, its handoff card).
fn seam_entry(entry: &SessionMessageEntry) -> bool {
    entry.role == MessageRole::System
        && entry.parts.iter().any(|p| {
            matches!(
                p,
                MessagePart::Switch { .. } | MessagePart::Fork { .. } | MessagePart::Handoff { .. }
            )
        })
}

/// A turn whose open segment is waiting on an unanswered question.
fn parked_on_question(turn: &[SessionMessageEntry]) -> bool {
    turn.iter().any(|e| {
        e.status == Some(MessageStatus::Streaming)
            && e.parts
                .iter()
                .any(|p| matches!(p, MessagePart::Input { resolved: false, .. }))
    })
}

/// Where to cut `entries` for `at`.
pub fn cut(entries: &[SessionMessageEntry], at: CutAt<'_>) -> Result<Cut, String> {
    let id = match at {
        CutAt::Through(id) | CutAt::Before(id) => id,
    };
    let ix = entries
        .iter()
        .position(|e| e.id == id)
        .ok_or("That message is no longer in this chat")?;
    if entries[ix].role != MessageRole::User {
        return Err("Only your own messages can be forked from or edited".into());
    }
    let keep = match at {
        CutAt::Before(_) => ix,
        CutAt::Through(_) => {
            let mut end = entries[ix + 1..]
                .iter()
                .position(|e| e.role == MessageRole::User)
                .map_or(entries.len(), |n| ix + 1 + n);
            // A turn parked on a question (IM40) holds still until it is
            // answered: its open segment can be copied as it stands.
            if entries[ix..end]
                .iter()
                .any(|e| e.status == Some(MessageStatus::Streaming))
                && !parked_on_question(&entries[ix..end])
            {
                return Err("Wait for this reply to finish before forking from it".into());
            }
            // A seam ahead of the next message belongs to that message.
            while end > ix + 1 && seam_entry(&entries[end - 1]) {
                end -= 1;
            }
            end
        }
    };
    let dropped = &entries[keep..];
    let drop_turns = dropped
        .iter()
        .filter(|e| e.role == MessageRole::User)
        .count();
    let expect = dropped
        .iter()
        .find(|e| e.role == MessageRole::User)
        .map(text_of);
    let carries = entries[..keep].iter().any(|e| e.role == MessageRole::User);
    // The harness session holds the turns after the latest seam it
    // started at without native history.
    let native_from = entries
        .iter()
        .rposition(history_seam)
        .map_or(0, |seam| seam + 1);
    let native = keep >= native_from
        && entries[native_from..keep]
            .iter()
            .any(|e| e.role == MessageRole::User);
    Ok(Cut {
        keep,
        drop_turns,
        expect,
        carries,
        native,
    })
}

/// Copy `entries` into `target` (skipping ids it already holds), their
/// questions resolved: they belong to the source's runtime.
pub(crate) fn copy_entries(
    target: &halterio_doc::SessionDoc,
    entries: &[SessionMessageEntry],
) -> Result<(), EngineError> {
    let existing = target.read_entries()?;
    for entry in entries
        .iter()
        .filter(|entry| !existing.iter().any(|e| e.id == entry.id))
    {
        target.push_message(&settled(entry.clone()))?;
    }
    Ok(())
}

/// `entry` as a copy holds it: a segment copied while parked on a question
/// (IM40) has no writer there, so it ends where it stands, its questions
/// resolved.
pub(crate) fn settled(mut entry: SessionMessageEntry) -> SessionMessageEntry {
    if entry.status == Some(MessageStatus::Streaming) {
        entry.status = Some(MessageStatus::Complete);
    }
    for part in &mut entry.parts {
        if let MessagePart::Input { resolved, .. } = part {
            *resolved = true;
        }
    }
    entry
}

pub(crate) fn seam_message(
    id: String,
    source_chat_id: &str,
    source_title: String,
    seam: ForkSeam,
    device_id: &str,
) -> SessionMessageEntry {
    SessionMessageEntry {
        duration_ms: None,
        id: id.clone(),
        role: MessageRole::System,
        parts: vec![MessagePart::Fork {
            id,
            source_chat_id: source_chat_id.to_owned(),
            source_title,
            seam: Some(seam),
        }],
        created_at: chrono::Utc::now().timestamp_millis(),
        device_id: device_id.to_owned(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
    }
}

pub(crate) fn title_of(chat: &Chat) -> String {
    chat.title
        .clone()
        .or_else(|| chat.last_message_preview.clone())
        .unwrap_or_else(|| "New session".into())
}

/// What the engine needs to cut chats.
pub struct ChatForks<'a> {
    pub workspace: &'a WorkspaceHost,
    pub doc_host: &'a DocHost,
    pub sessions: &'a SessionsEngine,
    pub registry: &'a HarnessRegistry,
    pub repos: &'a Repos,
}

impl ChatForks<'_> {
    fn local_chat(&self, chat_id: &str) -> Result<Chat, EngineError> {
        let chat = self
            .workspace
            .chat(chat_id)?
            .ok_or_else(|| EngineError::Other("That chat no longer exists".into()))?;
        if chat.device_id != self.doc_host.device_id() {
            return Err(EngineError::Other(
                "Forks are made on the chat's own device".into(),
            ));
        }
        Ok(chat)
    }

    fn harness_of(chat: &Chat) -> HarnessId {
        chat.config
            .as_ref()
            .map_or(HarnessId::ClaudeCode, |config| config.harness)
    }

    /// Ask `chat`'s harness for a copy of its session cut per `cut`, to run
    /// from `cwd`. `None` when it can't (the caller falls back to a
    /// summary).
    async fn native_fork(&self, chat: &Chat, cut: &Cut, cwd: &str) -> Option<String> {
        if !cut.native || self.sessions.turn_in_flight(&chat.id) {
            return None;
        }
        let harness = Self::harness_of(chat);
        let stored = self.workspace.chat_harness_session(&chat.id)?;
        if stored.session_id.is_empty() || stored.harness.is_some_and(|owner| owner != harness) {
            return None;
        }
        let driver = self.registry.resolve(harness).ok()?;
        let mut request = RunRequest {
            mcp: None,
            prompt: String::new(),
            harness: Some(harness),
            model: chat.config.as_ref().and_then(|c| c.model.clone()),
            reasoning: None,
            model_options: Default::default(),
            cwd: stored
                .cwd
                .clone()
                .or_else(|| chat.cwd.clone())
                .unwrap_or_default(),
            sandbox: chat
                .config
                .as_ref()
                .map_or(halterio_proto::SandboxLevel::WorkspaceWrite, |c| c.sandbox),
            auto_approve: false,
            attachments: Vec::new(),
            resume: Some(stored.session_id.clone()),
            worktree: None,
            env: Default::default(),
            account: None,
        };
        // The chat's own account (Q11): its config home holds the session.
        self.sessions.stamp_account(&chat.id, harness, &mut request);
        if let Err(err) = self.registry.prepare_run(harness, &mut request).await {
            tracing::warn!(chat = %chat.id, error = %err, "session fork: no run environment");
            return None;
        }
        // Copying the session opens it in the project, like a run.
        let trust = self.registry.project_trust();
        for folder in [request.cwd.clone(), cwd.to_owned()] {
            if crate::project_trust::is_unknown(trust.as_ref(), harness, std::path::Path::new(&folder)).await
                && !crate::project_trust::leave_out(harness, &mut request)
            {
                return None;
            }
        }
        let spec = SessionFork {
            drop_turns: cut.drop_turns,
            expect: cut.expect.clone(),
            cwd: cwd.to_owned(),
        };
        match tokio::time::timeout(NATIVE_FORK_TIMEOUT, driver.fork_session(&request, &spec)).await
        {
            Ok(Ok(Some(forked))) => {
                tracing::info!(chat = %chat.id, harness = harness.as_str(), session = %forked.session_id, drop = cut.drop_turns, "native session fork");
                Some(forked.session_id)
            }
            Ok(Ok(None)) => {
                tracing::info!(chat = %chat.id, harness = harness.as_str(), "harness can't fork at this message; summary fork");
                None
            }
            Ok(Err(err)) => {
                tracing::warn!(chat = %chat.id, harness = harness.as_str(), error = %err, "native session fork failed; summary fork");
                None
            }
            Err(_) => {
                tracing::warn!(chat = %chat.id, harness = harness.as_str(), "native session fork timed out; summary fork");
                None
            }
        }
    }

    /// A worktree made from `chat`'s checkout HEAD.
    async fn worktree_for(&self, chat: &Chat) -> Result<halterio_proto::Worktree, EngineError> {
        let cwd = chat
            .cwd
            .clone()
            .ok_or_else(|| EngineError::Other("This chat has no folder to branch".into()))?;
        let path = std::path::PathBuf::from(&cwd);
        let (repo, head) = tokio::task::spawn_blocking(move || {
            let repo = crate::workspace_host::linked_worktree_root(&path)
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| path.clone());
            let head = std::process::Command::new("git")
                .arg("-C")
                .arg(&path)
                .args(["rev-parse", "--verify", "HEAD"])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .filter(|out| out.status.success())
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned());
            (repo, head)
        })
        .await
        .map_err(|e| EngineError::Other(e.to_string()))?;
        let head = head.ok_or_else(|| {
            EngineError::Other("This chat's folder isn't a git checkout with a commit".into())
        })?;
        self.repos.create_worktree(&repo, &head).await
    }

    /// "Fork from here": a new chat with `source`'s history through the
    /// turn of `message_id`.
    pub async fn fork_at(&self, req: &ForkChatAtRequest) -> Result<Chat, EngineError> {
        let source = self.local_chat(&req.source_chat_id)?;
        // IM1's new session from a summary lists on its own, not as a side
        // chat of the session it continues.
        let parent = (!req.from_summary).then(|| {
            req.parent_chat_id
                .clone()
                .filter(|id| !id.trim().is_empty())
                .unwrap_or_else(|| source.id.clone())
        });
        if let Some(existing) = self.workspace.chat(&req.chat_id)? {
            if existing.parent_chat_id == parent {
                return Ok(existing);
            }
            return Err(EngineError::Other("Chat id already exists".into()));
        }
        let source_doc = self.doc_host.open(&source.id)?;
        let entries = source_doc.doc().read_entries()?;
        let cut = cut(&entries, CutAt::Through(&req.message_id)).map_err(EngineError::Other)?;
        let harness = Self::harness_of(&source);
        let mut chat = source.clone();
        chat.id = req.chat_id.clone();
        chat.parent_chat_id = parent;
        chat.title = req
            .from_summary
            .then(|| format!("{} (continued)", title_of(&source)));
        chat.archived = false;
        chat.created_at = chrono::Utc::now();
        chat.last_message_at = None;
        chat.last_message_preview = None;
        chat.last_seen_at = None;
        chat.harness_session_id = None;
        chat.harness_session_cwd = None;
        chat.harness_session_harness = None;
        chat.room_gen = Some(2);
        chat.clear_continuation();
        if req.worktree {
            let worktree = self.worktree_for(&source).await?;
            chat.cwd = Some(worktree.path.clone());
            chat.branch = Some(worktree.branch.clone());
            chat.checkout_id = worktree.checkout_id.clone();
            chat.source_context = None;
        }
        let cwd = chat.cwd.clone().unwrap_or_default();
        // A summary fork never copies the harness session: resuming that
        // copy would read the whole context again, which is what IM1's
        // "new session from a summary" avoids.
        let native = if cut.carries && !req.from_summary {
            self.native_fork(&source, &cut, &cwd).await
        } else {
            None
        };
        let resume = match (&native, cut.carries) {
            (Some(_), _) => ForkResume::Native,
            (None, true) => ForkResume::Summary,
            (None, false) => ForkResume::Empty,
        };
        let target = self.doc_host.open(&chat.id)?;
        copy_entries(target.doc(), &carried::kept(&entries, cut.keep))?;
        let marker = format!("fork:{}", chat.id);
        if !target.doc().read_entries()?.iter().any(|e| e.id == marker) {
            target.doc().push_message(&seam_message(
                marker,
                &source.id,
                title_of(&source),
                ForkSeam {
                    kind: ForkKind::At,
                    message_id: Some(req.message_id.clone()),
                    resume,
                    harness: Some(harness.as_str().to_owned()),
                    note: None,
                    origin: None,
                },
                self.doc_host.device_id(),
            ))?;
        }
        match &native {
            Some(session) => {
                chat.harness_session_id = Some(session.clone());
                chat.harness_session_cwd = Some(cwd.clone());
                chat.harness_session_harness = Some(harness.as_str().to_owned());
                target.doc().set_fork_history_session(session)?;
            }
            None if cut.carries => target.doc().mark_history_owed()?,
            None => {}
        }
        // Durable before its row makes it discoverable.
        self.doc_host.persist_fork(&target)?;
        self.workspace.import_chat_row(&chat)?;
        Ok(chat)
    }

    /// Edit and resend: cut `chat_id` before `message_id`; the chat as it
    /// was moves to `kept_chat_id` with its harness session.
    pub async fn edit(
        &self,
        req: &EditChatMessageRequest,
    ) -> Result<EditChatMessageResponse, EngineError> {
        let chat = self.local_chat(&req.chat_id)?;
        if self.sessions.turn_in_flight(&chat.id) || self.sessions.holds_background_work(&chat.id) {
            return Err(EngineError::Other(
                "Stop the current reply before editing an earlier message".into(),
            ));
        }
        let doc = self.doc_host.open(&chat.id)?;
        let entries = doc.doc().read_entries()?;
        let cut = cut(&entries, CutAt::Before(&req.message_id)).map_err(EngineError::Other)?;
        let harness = Self::harness_of(&chat);
        let stored = self
            .workspace
            .chat_harness_session(&chat.id)
            .filter(|s| !s.session_id.is_empty());

        // 1. The copy: every entry, then a seam pointing back. It takes over
        //    the chat's harness session, which holds exactly this history.
        let mut kept = match self.workspace.chat(&req.kept_chat_id)? {
            Some(_) => return Err(EngineError::Other("Chat id already exists".into())),
            None => chat.clone(),
        };
        kept.id = req.kept_chat_id.clone();
        kept.parent_chat_id = Some(chat.id.clone());
        kept.title = Some(format!("{} (before edit)", title_of(&chat)));
        kept.archived = false;
        kept.created_at = chrono::Utc::now();
        kept.last_seen_at = kept.last_message_at;
        kept.room_gen = Some(2);
        // The edited chat keeps its id, and its links with it.
        kept.clear_continuation();
        kept.harness_session_id = stored.as_ref().map(|s| s.session_id.clone());
        kept.harness_session_cwd = stored.as_ref().and_then(|s| s.cwd.clone());
        kept.harness_session_harness = stored
            .as_ref()
            .and_then(|s| s.harness)
            .map(|h| h.as_str().to_owned());
        let kept_doc = self.doc_host.open(&kept.id)?;
        copy_entries(kept_doc.doc(), &entries)?;
        kept_doc.doc().push_message(&seam_message(
            format!("fork:{}", kept.id),
            &chat.id,
            title_of(&chat),
            ForkSeam {
                kind: ForkKind::Kept,
                message_id: Some(req.message_id.clone()),
                resume: ForkResume::Native,
                harness: Some(harness.as_str().to_owned()),
                note: None,
                origin: None,
            },
            self.doc_host.device_id(),
        ))?;
        // Its session already holds everything above: nothing to replay.
        if let Some(session) = &stored {
            kept_doc
                .doc()
                .set_fork_history_session(&session.session_id)?;
        }
        if doc.doc().provider_switched() {
            kept_doc.doc().mark_provider_switched()?;
            for (slug, mark) in doc.doc().provider_sessions() {
                kept_doc.doc().set_provider_session(&slug, &mark)?;
            }
        }
        if doc.doc().history_owed() {
            kept_doc.doc().mark_history_owed()?;
        }
        self.doc_host.persist_fork(&kept_doc)?;
        self.workspace.import_chat_row(&kept)?;

        // 2. The edited chat: a session cut before the message, natively
        //    when the harness can.
        let cwd = stored
            .as_ref()
            .and_then(|s| s.cwd.clone())
            .or_else(|| chat.cwd.clone())
            .unwrap_or_default();
        let native = if cut.carries {
            self.native_fork(&chat, &cut, &cwd).await
        } else {
            None
        };
        self.sessions
            .reseat_session(
                &chat.id,
                native.as_deref().map(|id| (id, cwd.as_str(), harness)),
                harness,
            )
            .await?;
        let resume = match (&native, cut.carries) {
            (Some(_), _) => ForkResume::Native,
            (None, true) => ForkResume::Summary,
            (None, false) => ForkResume::Empty,
        };
        doc.doc().truncate_from(&req.message_id)?;
        if let Some(seam) = carried::cut_seam(&entries, cut.keep) {
            doc.doc().push_message(&seam)?;
        }
        doc.doc().push_message(&seam_message(
            format!("edit:{}", kept.id),
            &kept.id,
            kept.title.clone().unwrap_or_default(),
            ForkSeam {
                kind: ForkKind::Edited,
                message_id: Some(req.message_id.clone()),
                resume,
                harness: Some(harness.as_str().to_owned()),
                note: None,
                origin: None,
            },
            self.doc_host.device_id(),
        ))?;
        match &native {
            Some(session) => doc.doc().set_fork_history_session(session)?,
            None if cut.carries => doc.doc().mark_history_owed()?,
            None => {}
        }
        self.doc_host.persist_fork(&doc)?;
        let chat = self.workspace.chat(&chat.id)?.unwrap_or(chat);
        Ok(EditChatMessageResponse { chat, kept })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, role: MessageRole, parts: Vec<MessagePart>) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role,
            parts,
            created_at: 0,
            device_id: "dev".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn text(id: &str, role: MessageRole, body: &str) -> SessionMessageEntry {
        entry(
            id,
            role,
            vec![MessagePart::Text {
                id: format!("{id}:t"),
                text: body.into(),
            }],
        )
    }

    fn switch(id: &str) -> SessionMessageEntry {
        entry(
            id,
            MessageRole::System,
            vec![MessagePart::Switch {
                id: id.into(),
                from: "Claude Code".into(),
                to: "Codex".into(),
                from_harness: Some("claude-code".into()),
                to_harness: Some("codex".into()),
            }],
        )
    }

    fn fork_seam(id: &str, seam: Option<ForkSeam>) -> SessionMessageEntry {
        entry(
            id,
            MessageRole::System,
            vec![MessagePart::Fork {
                id: id.into(),
                source_chat_id: "src".into(),
                source_title: "Source".into(),
                seam,
            }],
        )
    }

    fn chat() -> Vec<SessionMessageEntry> {
        vec![
            text("u1", MessageRole::User, "one"),
            text("a1", MessageRole::Assistant, "first"),
            text("u2", MessageRole::User, "two"),
            text("a2", MessageRole::Assistant, "second"),
            text("u3", MessageRole::User, "three"),
            text("a3", MessageRole::Assistant, "third"),
        ]
    }

    #[test]
    fn a_fork_keeps_the_turn_and_an_edit_drops_it() {
        let entries = chat();
        let through = cut(&entries, CutAt::Through("u2")).unwrap();
        assert_eq!(through.keep, 4);
        assert_eq!(through.drop_turns, 1);
        assert_eq!(through.expect.as_deref(), Some("three"));
        assert!(through.carries && through.native);
        let before = cut(&entries, CutAt::Before("u2")).unwrap();
        assert_eq!(before.keep, 2);
        assert_eq!(before.drop_turns, 2);
        assert_eq!(before.expect.as_deref(), Some("two"));
        // The latest turn: everything stays, nothing to drop.
        let last = cut(&entries, CutAt::Through("u3")).unwrap();
        assert_eq!((last.keep, last.drop_turns, last.expect), (6, 0, None));
        // The first message edited: nothing carried.
        let first = cut(&entries, CutAt::Before("u1")).unwrap();
        assert!(!first.carries && !first.native);
    }

    #[test]
    fn only_settled_user_messages_are_cut_at() {
        let mut entries = chat();
        assert!(cut(&entries, CutAt::Through("a1")).is_err());
        assert!(cut(&entries, CutAt::Before("gone")).is_err());
        entries[5].status = Some(MessageStatus::Streaming);
        assert!(cut(&entries, CutAt::Through("u3")).is_err());
        // An edit of an earlier message is the caller's to refuse.
        assert!(cut(&entries, CutAt::Through("u2")).is_ok());
    }

    #[test]
    fn a_turn_parked_on_a_question_can_be_forked_through() {
        let mut entries = chat();
        let question = |resolved| MessagePart::Input {
            id: "in-r1".into(),
            request_id: "r1".into(),
            questions: Vec::new(),
            resolved,
        };
        entries[5].status = Some(MessageStatus::Streaming);
        entries[5].parts.push(question(false));
        let parked = cut(&entries, CutAt::Through("u3")).unwrap();
        assert_eq!((parked.keep, parked.drop_turns), (6, 0));
        // Answered, the turn streams again and waits like any other.
        entries[5].parts.pop();
        entries[5].parts.push(question(true));
        assert!(cut(&entries, CutAt::Through("u3")).is_err());
    }

    #[test]
    fn a_seam_ahead_of_the_next_message_stays_with_it() {
        let mut entries = chat();
        entries.insert(4, switch("switch:1"));
        let through = cut(&entries, CutAt::Through("u2")).unwrap();
        assert_eq!(through.keep, 4);
        assert_eq!(through.drop_turns, 1);
    }

    #[test]
    fn native_forks_need_the_session_to_hold_the_turns_around_the_cut() {
        // The provider switched before u3: the session holds only u3's turn.
        let mut entries = chat();
        entries.insert(4, switch("switch:1"));
        assert!(!cut(&entries, CutAt::Through("u2")).unwrap().native);
        assert!(!cut(&entries, CutAt::Before("u3")).unwrap().native);
        assert!(cut(&entries, CutAt::Through("u3")).unwrap().native);
        // A side chat replays its copied history into its first turn.
        let mut side = chat();
        side.insert(2, fork_seam("fork:old", None));
        assert!(!cut(&side, CutAt::Before("u2")).unwrap().native);
        assert!(cut(&side, CutAt::Before("u3")).unwrap().native);
        // A native Q12 seam is no barrier; a summary one is.
        for (resume, native) in [(ForkResume::Native, true), (ForkResume::Summary, false)] {
            let mut forked = chat();
            forked.insert(
                2,
                fork_seam(
                    "fork:q12",
                    Some(ForkSeam {
                        kind: ForkKind::At,
                        message_id: Some("u1".into()),
                        resume,
                        harness: Some("codex".into()),
                        note: None,
                        origin: None,
                    }),
                ),
            );
            assert_eq!(cut(&forked, CutAt::Before("u2")).unwrap().native, native);
        }
    }
}
