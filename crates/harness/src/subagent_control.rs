//! Host → runtime controls for one of the agent's OWN subagents (Claude
//! Code's `Agent` tasks, Codex's child threads): stop one subagent without
//! touching the parent turn or the other subagents.
//!
//! A subagent is addressed by its spawn id — the spawning tool call's id,
//! which is what tags its traffic (`AgentEvent::Subagent::parent_tool_use_id`)
//! and names its transcript doc. The driver maps that id onto its own wire:
//! Claude Code's `stop_task` control request with the task's id, Codex's
//! `turn/interrupt` on the child thread's active turn. What the CLIs offer was
//! probed against Claude Code 2.1.329 and Codex 0.171.0
//! (`docs/research/subagent-controls.md`). Neither CLI has a message call this
//! host can use for every subagent, so there is none here.
//!
//! The subagent's end arrives the usual way: the CLI settles it, and its
//! tagged `Done { Interrupted }` freezes the chip and the transcript.

use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::mpsc;

/// One command for one subagent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubagentCommand {
    /// End this subagent's work. The parent turn and the other subagents
    /// keep running.
    Stop { spawn_id: String },
}

/// The mailbox. Cheap to clone: the host keeps one end on the run's handle,
/// the driver takes the receiving end once with [`Self::take_receiver`].
#[derive(Clone)]
pub struct SubagentControl {
    tx: mpsc::UnboundedSender<SubagentCommand>,
    rx: Arc<Mutex<Option<mpsc::UnboundedReceiver<SubagentCommand>>>>,
}

impl Default for SubagentControl {
    fn default() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            tx,
            rx: Arc::new(Mutex::new(Some(rx))),
        }
    }
}

impl SubagentControl {
    /// Host: stop the subagent spawned by `spawn_id`.
    pub fn stop(&self, spawn_id: impl Into<String>) {
        let _ = self.tx.send(SubagentCommand::Stop {
            spawn_id: spawn_id.into(),
        });
    }

    /// Driver: the receiving end, once per run. `None` after the first take.
    pub fn take_receiver(&self) -> Option<SubagentCommands> {
        self.rx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .map(|rx| SubagentCommands { rx: Some(rx) })
    }
}

/// The driver's end of a [`SubagentControl`].
pub struct SubagentCommands {
    rx: Option<mpsc::UnboundedReceiver<SubagentCommand>>,
}

impl SubagentCommands {
    /// A receiver that never yields: for a driver whose control was already
    /// taken (a relaunched runtime keeps the first one).
    pub fn none() -> Self {
        Self { rx: None }
    }

    /// The next command. Cancel-safe (a `select!` arm). Pends forever once
    /// the host side is gone, so the arm simply goes quiet.
    pub async fn next(&mut self) -> SubagentCommand {
        if let Some(rx) = self.rx.as_mut()
            && let Some(command) = rx.recv().await
        {
            return command;
        }
        self.rx = None;
        std::future::pending().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_stop_reaches_the_driver_once_and_in_order() {
        let control = SubagentControl::default();
        let mut commands = control.take_receiver().expect("first take");
        assert!(control.take_receiver().is_none(), "one driver per run");
        control.clone().stop("toolu_a");
        control.stop("toolu_b");
        assert_eq!(
            commands.next().await,
            SubagentCommand::Stop {
                spawn_id: "toolu_a".into()
            }
        );
        assert_eq!(
            commands.next().await,
            SubagentCommand::Stop {
                spawn_id: "toolu_b".into()
            }
        );
    }

    #[tokio::test]
    async fn an_empty_receiver_never_yields() {
        let mut commands = SubagentCommands::none();
        let waited =
            tokio::time::timeout(std::time::Duration::from_millis(20), commands.next()).await;
        assert!(waited.is_err());
    }
}
