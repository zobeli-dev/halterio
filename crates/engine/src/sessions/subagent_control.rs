//! Stop ONE of the agent's own subagents (Claude Code's tasks, Codex's child
//! threads) at the chat's host, leaving the parent turn and the other
//! subagents running. The driver does the stopping
//! ([`halterio_harness::SubagentControl`]); this finds the live run and the
//! spawn behind the subagent's transcript doc. The subagent's end reaches
//! its chip and transcript the usual way, as its tagged `Done`.
//! `sessions.rs` keeps only the `mod` line.

use halterio_doc::MessagePart;

use super::{SessionsEngine, lock, subagent_doc_id};
use crate::EngineError;

/// `StopSubagent`'s params: the session and the subagent's transcript doc.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopSubagentParams {
    pub chat_id: String,
    pub doc_id: String,
}

/// What a stop asked of the host found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentStop {
    /// The stop was passed to the live runtime. Not a promise that it
    /// lands: the driver drops a spawn it doesn't know and only logs a stop
    /// the CLI refuses, so the caller watches the subagent's transcript end
    /// (the row says so when it doesn't).
    Sent,
    /// Nothing to stop: the session has no live runtime, or the doc is no
    /// subagent doc of this session (no chip links to it and its id names
    /// no spawn of this chat).
    NotRunning,
}

impl SessionsEngine {
    /// Stop the subagent whose transcript is `doc_id` in `chat_id`'s live
    /// runtime. An agent whose CLI can't stop one subagent is an error.
    pub fn stop_subagent(&self, chat_id: &str, doc_id: &str) -> Result<SubagentStop, EngineError> {
        let control = {
            let runs = lock(&self.inner.runs);
            let Some(run) = runs.get(chat_id) else {
                return Ok(SubagentStop::NotRunning);
            };
            if !run.runtime_config.harness.stops_subagents() {
                return Err(EngineError::Other(format!(
                    "{} can’t stop one subagent",
                    run.runtime_config.harness.display_name()
                )));
            }
            run.turn.subagents.clone()
        };
        let Some(spawn) = self.subagent_spawn(chat_id, doc_id) else {
            return Ok(SubagentStop::NotRunning);
        };
        tracing::info!(chat = %chat_id, %spawn, "stopping one subagent");
        control.stop(spawn);
        Ok(SubagentStop::Sent)
    }

    /// The spawn call behind a subagent doc: the chip in the chat that links
    /// to it, or (a nested subagent, whose chip lives in another subagent's
    /// doc) the spawn id the doc id carries verbatim.
    fn subagent_spawn(&self, chat_id: &str, doc_id: &str) -> Option<String> {
        let linked = self
            .inner
            .doc_host()
            .and_then(|host| host.open(chat_id).ok())
            .and_then(|handle| handle.doc().read_entries().ok())
            .and_then(|entries| {
                entries.iter().rev().find_map(|entry| {
                    entry.parts.iter().find_map(|part| match part {
                        MessagePart::Tool {
                            id,
                            subagent_ref: Some(linked),
                            ..
                        } if linked == doc_id => Some(id.clone()),
                        _ => None,
                    })
                })
            });
        linked.or_else(|| verbatim_spawn(chat_id, doc_id))
    }
}

/// The spawn id `doc_id` carries, when it names it as is (a short, clean id).
fn verbatim_spawn(chat_id: &str, doc_id: &str) -> Option<String> {
    let spawn = doc_id.strip_prefix(chat_id)?.strip_prefix("--sub--")?;
    (subagent_doc_id(chat_id, spawn) == doc_id).then(|| spawn.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_spawn_id_rides_the_doc_id_and_other_chats_do_not_match() {
        let doc = subagent_doc_id("chat-1", "toolu_01Abc");
        assert_eq!(
            verbatim_spawn("chat-1", &doc).as_deref(),
            Some("toolu_01Abc")
        );
        assert_eq!(verbatim_spawn("chat-2", &doc), None);
        assert_eq!(verbatim_spawn("chat-1", "chat-1"), None);
    }
}
