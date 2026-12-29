//! Dialogs agents ask the person with (docs/design/agent-dialogs.md), on the
//! chat's host.
//!
//! The agent's MCP `ask_with_dialog` calls `OpenDialog` here: the dialog goes
//! into the chat's doc (`halterio_doc::dialog`) and on this device's list of
//! open ones, which rides on the chat's session row (`Session::open_dialogs`)
//! so every device knows the chat needs the person. The agent ends its turn.
//! The answer (`ResolveDialog`, from any of the person's devices) is written
//! into the doc and queued as the person's next message. The list is kept in
//! a file, so a dialog outlives a restart.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use halterio_doc::dialog::{dialog_entry, done_entry, find_dialog};
use halterio_proto::dialogs::{Dialog, DialogOutcome, MAX_OPEN, OpenDialog, Response};
use tokio::sync::watch;

use crate::DocHost;
use crate::workspace_host::WorkspaceHost;

const STORE_FILE: &str = "agent-dialogs.json";

pub const NOT_HERE: &str = "This session isn’t on this computer.";
pub const NOT_OPEN: &str = "This question isn’t open any more: it was answered or taken back.";
const NOT_SAVED: &str = "Halterio couldn’t save it on that computer. Try again.";

/// One chat's open dialogs, oldest first, and when the list last changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatDialogs {
    pub open: Vec<OpenDialog>,
    pub changed_at: DateTime<Utc>,
}

/// Every chat whose list isn't empty, or changed since this engine started.
pub type OpenDialogs = BTreeMap<String, ChatDialogs>;

#[derive(Clone)]
pub struct AgentDialogs {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    workspace: WorkspaceHost,
    doc_host: DocHost,
    /// Held while a dialog opens or ends, so the first answer wins.
    state: Mutex<OpenDialogs>,
    tx: watch::Sender<OpenDialogs>,
}

/// How the person ends a dialog.
#[derive(Debug, Clone)]
pub enum Resolution {
    Answer(Response),
    Skip,
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

impl AgentDialogs {
    pub fn open(dir: &std::path::Path, workspace: WorkspaceHost, doc_host: DocHost) -> Self {
        let path = dir.join(STORE_FILE);
        let state = read(&path);
        let (tx, _) = watch::channel(state.clone());
        Self {
            inner: Arc::new(Inner {
                path,
                workspace,
                doc_host,
                state: Mutex::new(state),
                tx,
            }),
        }
    }

    pub fn watch(&self) -> watch::Receiver<OpenDialogs> {
        self.inner.tx.subscribe()
    }

    /// Refuse a dialog before anything of it is stored.
    pub fn may_ask(&self, chat_id: &str) -> Result<(), String> {
        self.here(chat_id)?;
        let state = self.lock();
        Self::room(&state, chat_id)
    }

    fn room(state: &OpenDialogs, chat_id: &str) -> Result<(), String> {
        let open = state.get(chat_id).map_or(0, |chat| chat.open.len());
        if open < MAX_OPEN {
            return Ok(());
        }
        Err(format!(
            "The person has {MAX_OPEN} dialogs from you to answer. End your turn and wait, or take one back with close_dialog."
        ))
    }

    /// Put `dialog`, already checked and its pictures stored, in the chat.
    /// Returns its id.
    pub fn ask(&self, chat_id: &str, dialog: Dialog) -> Result<String, String> {
        self.here(chat_id)?;
        let mut state = self.lock();
        Self::room(&state, chat_id)?;
        let id = format!("dialog:{}", crate::new_id());
        let now = Utc::now();
        let title = dialog.title.clone();
        let handle = self.inner.doc_host.open(chat_id).map_err(text)?;
        let mut next = state.clone();
        // What a deleted chat left behind goes when there is something to save.
        next.retain(|chat, _| {
            chat == chat_id || !matches!(self.inner.workspace.chat(chat), Ok(None))
        });
        let chat = next.entry(chat_id.to_owned()).or_insert(ChatDialogs {
            open: Vec::new(),
            changed_at: now,
        });
        chat.changed_at = now;
        chat.open.push(OpenDialog {
            id: id.clone(),
            title,
            at: now,
        });
        self.save(&next)?;
        let entry = dialog_entry(
            &id,
            dialog,
            now.timestamp_millis(),
            self.inner.doc_host.device_id(),
        );
        let written = handle
            .doc()
            .push_message(&entry)
            .map_err(text)
            .and_then(|_| self.inner.doc_host.persist_fork(&handle).map_err(text));
        if let Err(error) = written {
            let _ = self.save(&state);
            return Err(error);
        }
        self.publish(&mut state, next);
        tracing::info!(chat = %chat_id, dialog = %id, "agent asks in a dialog");
        Ok(id)
    }

    /// The person's answer, or their skip: one line in the doc and their next
    /// message to the agent. The first one wins.
    pub fn resolve(
        &self,
        chat_id: &str,
        dialog_id: &str,
        resolution: Resolution,
    ) -> Result<(), String> {
        self.here(chat_id)?;
        let mut state = self.lock();
        if !is_open(&state, chat_id, dialog_id) {
            return Err(NOT_OPEN.into());
        }
        let handle = self.inner.doc_host.open(chat_id).map_err(text)?;
        let entries = handle.doc().read_entries().map_err(text)?;
        let dialog = find_dialog(&entries, dialog_id).ok_or(NOT_OPEN)?;
        let (outcome, response, message) = match resolution {
            Resolution::Answer(response) => {
                if let Some(problem) = dialog.problem(&response) {
                    return Err(problem);
                }
                let message = dialog.answer_message(&response);
                (DialogOutcome::Answered, Some(response), message)
            }
            Resolution::Skip => (DialogOutcome::Skipped, None, dialog.skip_message()),
        };
        // Off the list first: an answer sent twice is worse than one the
        // person is told to send again.
        let next = without(&state, chat_id, &[dialog_id]);
        self.save(&next)?;
        // After the turn, if the agent is still in the one it asked from.
        if let Err(error) =
            self.inner
                .doc_host
                .queue_message_at(chat_id, &message, Vec::new(), true, None)
        {
            let _ = self.save(&state);
            return Err(text(error));
        }
        self.record(&handle, dialog_id, outcome, response);
        self.publish(&mut state, next);
        tracing::info!(chat = %chat_id, dialog = %dialog_id, outcome = outcome.as_str(), "dialog ended");
        Ok(())
    }

    /// The agent takes back `dialog_id`, or every dialog it has open. Returns
    /// how many ended; no message, since it is the one that knows.
    pub fn withdraw(&self, chat_id: &str, dialog_id: Option<&str>) -> Result<usize, String> {
        self.here(chat_id)?;
        let mut state = self.lock();
        let ids: Vec<String> = state
            .get(chat_id)
            .into_iter()
            .flat_map(|chat| &chat.open)
            .filter(|open| dialog_id.is_none_or(|id| id == open.id))
            .map(|open| open.id.clone())
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        let handle = self.inner.doc_host.open(chat_id).map_err(text)?;
        let gone: Vec<&str> = ids.iter().map(String::as_str).collect();
        let next = without(&state, chat_id, &gone);
        self.save(&next)?;
        for id in &ids {
            self.record(&handle, id, DialogOutcome::Withdrawn, None);
        }
        self.publish(&mut state, next);
        Ok(ids.len())
    }

    /// How `dialog_id` ended, for the transcript. The list already says it
    /// isn't open, so a failure here costs only the record.
    fn record(
        &self,
        handle: &crate::doc_host::ChatDocHandle,
        dialog_id: &str,
        outcome: DialogOutcome,
        response: Option<Response>,
    ) {
        let entry = done_entry(
            dialog_id,
            outcome,
            response,
            Utc::now().timestamp_millis(),
            self.inner.doc_host.device_id(),
        );
        let written = handle
            .doc()
            .push_message(&entry)
            .map_err(text)
            .and_then(|_| self.inner.doc_host.persist_fork(handle).map_err(text));
        if let Err(error) = written {
            tracing::warn!(dialog = %dialog_id, %error, "recording how a dialog ended failed");
        }
    }

    /// Only the chat's host writes its messages.
    fn here(&self, chat_id: &str) -> Result<(), String> {
        let chat = self
            .inner
            .workspace
            .chat(chat_id)
            .map_err(text)?
            .ok_or_else(|| format!("chat {chat_id} not found"))?;
        if chat.device_id == self.inner.doc_host.device_id() {
            Ok(())
        } else {
            Err(NOT_HERE.into())
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, OpenDialogs> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn publish(&self, state: &mut OpenDialogs, next: OpenDialogs) {
        *state = next;
        self.inner.tx.send_replace(state.clone());
    }

    fn save(&self, state: &OpenDialogs) -> Result<(), String> {
        let open: BTreeMap<&str, &[OpenDialog]> = state
            .iter()
            .filter(|(_, chat)| !chat.open.is_empty())
            .map(|(id, chat)| (id.as_str(), chat.open.as_slice()))
            .collect();
        serde_json::to_vec_pretty(&open)
            .map_err(std::io::Error::other)
            .and_then(|bytes| {
                halterio_rpc::private_fs::write_private_atomic(&self.inner.path, &bytes)
            })
            .map_err(|error| {
                tracing::warn!(%error, "saving the open dialogs failed");
                NOT_SAVED.to_owned()
            })
    }
}

fn is_open(state: &OpenDialogs, chat_id: &str, dialog_id: &str) -> bool {
    state
        .get(chat_id)
        .is_some_and(|chat| chat.open.iter().any(|open| open.id == dialog_id))
}

fn without(state: &OpenDialogs, chat_id: &str, gone: &[&str]) -> OpenDialogs {
    let mut next = state.clone();
    if let Some(chat) = next.get_mut(chat_id) {
        chat.open.retain(|open| !gone.contains(&open.id.as_str()));
        chat.changed_at = Utc::now();
    }
    next
}

fn read(path: &std::path::Path) -> OpenDialogs {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(%error, "reading the open dialogs failed");
            }
            return OpenDialogs::new();
        }
    };
    let kept: BTreeMap<String, Vec<OpenDialog>> =
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            tracing::warn!(%error, "the open dialogs' file isn't readable");
            BTreeMap::new()
        });
    kept.into_iter()
        .filter_map(|(chat, open)| {
            let changed_at = open.iter().map(|dialog| dialog.at).max()?;
            Some((chat, ChatDialogs { open, changed_at }))
        })
        .collect()
}
