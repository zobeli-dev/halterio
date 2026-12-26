//! The mock harness's subagents that wait to be stopped: a `/hold-subagents`
//! prompt spawns two subagents that keep working until the host stops each
//! one through [`crate::SubagentControl`] — the data-side way to test and
//! look at per-subagent Stop without a real agent CLI. The parent turn stays
//! open while either runs and ends once both are stopped; a turn stop or the
//! interrupt token ends it at once.

use futures::StreamExt;
use futures::stream::BoxStream;
use halterio_proto::{AgentEvent, DoneStatus, ToolCall};

use crate::subagent_control::SubagentCommands;
use crate::{HarnessError, RunControls, SubagentCommand};

pub const PROMPT: &str = "/hold-subagents";

/// The two held subagents' spawn ids.
pub const SPAWNS: [&str; 2] = ["mock-hold-1", "mock-hold-2"];

pub(crate) fn wants(prompt: &str) -> bool {
    prompt.trim() == PROMPT
}

fn tag(spawn: &str, event: AgentEvent) -> AgentEvent {
    AgentEvent::Subagent {
        parent_tool_use_id: spawn.into(),
        event: Box::new(event),
    }
}

fn opening() -> Vec<AgentEvent> {
    let mut events = vec![AgentEvent::TextDelta {
        text: "Two scouts are on it; stop either one when you have seen enough.\n\n".into(),
    }];
    let tasks = [
        (
            "Watch the build",
            "Keep rebuilding the fold path and report each run.",
        ),
        (
            "Watch the tests",
            "Keep running the doc tests and report each failure.",
        ),
    ];
    for (spawn, (description, prompt)) in SPAWNS.iter().zip(tasks) {
        events.push(AgentEvent::ToolCall {
            id: (*spawn).into(),
            call: ToolCall::Unknown {
                name: format!("Agent: {description}"),
                input: Some(serde_json::json!({ "description": description, "prompt": prompt })),
            },
        });
        events.push(tag(
            spawn,
            AgentEvent::UserMessage {
                text: prompt.into(),
            },
        ));
        events.push(tag(
            spawn,
            AgentEvent::TextDelta {
                text: "Working on it — this keeps going until it is stopped.".into(),
            },
        ));
    }
    events
}

fn done(status: DoneStatus) -> AgentEvent {
    AgentEvent::Done {
        status,
        result: None,
        error: None,
        session_id: None,
    }
}

pub(crate) fn run(controls: RunControls) -> BoxStream<'static, Result<AgentEvent, HarnessError>> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<AgentEvent>();
    let turn = controls.turn;
    let interrupt = controls.interrupt;
    let mut commands = turn
        .subagents
        .take_receiver()
        .unwrap_or_else(SubagentCommands::none);
    tokio::spawn(async move {
        for event in opening() {
            if tx.send(event).is_err() {
                return;
            }
        }
        let mut live: Vec<&str> = SPAWNS.to_vec();
        while !live.is_empty() {
            tokio::select! {
                command = commands.next() => {
                    let SubagentCommand::Stop { spawn_id } = command;
                    let Some(at) = live.iter().position(|spawn| *spawn == spawn_id) else {
                        continue;
                    };
                    let spawn = live.remove(at);
                    let _ = tx.send(AgentEvent::ToolResult {
                        id: spawn.into(),
                        is_error: false,
                        output: None,
                        diff: None,
                    });
                    let _ = tx.send(tag(spawn, done(DoneStatus::Interrupted)));
                }
                () = turn.stop_requested() => {
                    let _ = tx.send(done(DoneStatus::Interrupted));
                    return;
                }
                () = interrupt.cancelled() => {
                    let _ = tx.send(done(DoneStatus::Interrupted));
                    return;
                }
            }
        }
        let _ = tx.send(AgentEvent::TextDelta {
            text: "Both scouts are stopped.".into(),
        });
        let _ = tx.send(done(DoneStatus::Completed));
    });
    futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|event| (Ok(event), rx))
    })
    .boxed()
}
