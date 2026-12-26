//! The command card of a `sandbox_run` call (docs/design/cloud-sandboxes.md
//! §10.6): the chip reads "Sandbox" and the command, like a shell Run, and
//! its trailing edge says how the run went: a spinner while it runs, the
//! exit code (green 0, red otherwise), "Timed out", "Stopped", the time it
//! took, what it changed and the size it ran on. "Couldn’t run in a sandbox"
//! for a call that failed before a run started.
//!
//! Tool outputs never enter the synced transcript, so the run comes from the
//! session's sandbox record: each message's calls are matched once per
//! record change and transcript revision ([`model::match_calls`]), and a
//! frame only reads the match. Opening the card reads the output's end from
//! the session's host (`CloudSandboxOutput`, `fromEnd`) every few seconds
//! while the run goes; once it has ended, the run itself
//! (`CloudSandboxRuns`): the end of its output, why its changes weren't
//! brought back, what it made executable. A click on "Sandbox" opens the
//! Sandbox pane at that run.

use std::rc::Rc;

use halterio_proto::cloud_sandbox::SandboxRunSummary;

use super::*;
use crate::cloud_sandbox::model::{self, CardRun, RunCall, RunOutcome};

/// How often an open card of a live run reads its output again.
const LIVE_POLL: Duration = Duration::from_secs(2);

/// Bytes of a run's end an open card reads.
const CARD_TAIL_BYTES: u64 = 8 * 1024;

/// Lines of it the card shows.
const CARD_TAIL_LINES: usize = 20;

pub(super) type OpenSandbox = Rc<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

/// What a `sandbox_run` chip shows besides its command.
#[derive(Clone)]
pub(super) struct SandboxCard {
    pub run: Option<SandboxRunSummary>,
    pub never_ran: bool,
    /// The label's click: the Sandbox pane, at this run.
    pub open: OpenSandbox,
}

/// The matches and the output reads, kept across frames.
#[derive(Default)]
pub(super) struct SandboxCards {
    /// Per message: what it was matched for (the record's `updatedAt`, the
    /// transcript revision) and each `sandbox_run` part's run.
    matches: HashMap<String, ((i64, u64), Arc<HashMap<String, CardRun>>)>,
    /// Per run: its output's end, once read.
    outputs: HashMap<String, OutputRead>,
}

struct OutputRead {
    detail: Option<Arc<ToolDetail>>,
    _task: Task<()>,
}

/// The command of a `sandbox_run` call.
pub(super) fn run_command(call: &ToolCall) -> Option<&str> {
    match call {
        ToolCall::Mcp {
            server,
            tool,
            input,
        } if server == model::SERVER && tool == model::RUN_TOOL => Some(
            input
                .as_ref()
                .and_then(|input| input.get("command"))
                .and_then(|c| c.as_str())
                .unwrap_or_default(),
        ),
        _ => None,
    }
}

/// Which of the session's sandboxes a `sandbox_run` call ran in: its
/// `sandbox` name, none for the first.
fn run_sandbox(call: &ToolCall) -> Option<&str> {
    match call {
        ToolCall::Mcp { input, .. } => input
            .as_ref()?
            .get("sandbox")?
            .as_str()
            .filter(|s| !s.is_empty()),
        _ => None,
    }
}

/// Whether a call is one of the sandbox tools (for its glyph).
pub(super) fn is_sandbox_call(call: &ToolCall) -> bool {
    matches!(call, ToolCall::Mcp { server, tool, .. } if model::is_sandbox_tool(server, tool))
}

/// The card's invocation block: the command (and where it ran), like a Run.
pub(super) fn run_block(call: &ToolCall) -> Option<String> {
    let command = run_command(call)?;
    let cwd = match call {
        ToolCall::Mcp { input, .. } => input
            .as_ref()
            .and_then(|input| input.get("cwd"))
            .and_then(|c| c.as_str())
            .filter(|c| !c.is_empty()),
        _ => None,
    };
    Some(match cwd {
        Some(cwd) => format!("{command}\nin {cwd}"),
        None => command.to_string(),
    })
}

/// The output's end as the card shows it: `notes` first (why its changes
/// weren't brought back, what it made executable), then the last lines,
/// after a line saying there is more in the Sandbox pane.
fn tail_detail(notes: &[String], text: &str, from_start: bool) -> Option<ToolDetail> {
    let mut buffer =
        crate::cloud_sandbox::output::OutputBuffer::from_offset(u64::from(!from_start));
    buffer.push(text);
    let len = buffer.len();
    if len == 0 && notes.is_empty() {
        return None;
    }
    let skip = len.saturating_sub(CARD_TAIL_LINES);
    let mut lines: Vec<SharedString> = Vec::with_capacity(notes.len() + CARD_TAIL_LINES + 2);
    // Notes are sentences: wrapped at the transcript's column budget, as
    // output lines clip rather than wrap.
    lines.extend(
        notes
            .iter()
            .flat_map(|note| wrap_words(note, CALL_WRAP_COLS))
            .map(SharedString::from),
    );
    if !notes.is_empty() && len > 0 {
        lines.push(SharedString::default());
    }
    if len > 0 && (skip > 0 || !from_start) {
        lines.push("\u{2026} the whole output is in the Sandbox pane".into());
    }
    lines.extend((skip..len).filter_map(|ix| buffer.line(ix)));
    Some(ToolDetail::Output {
        lines,
        truncated_by: 0,
    })
}

/// `text` broken into lines of at most `cols` characters, at spaces when
/// it can be.
fn wrap_words(text: &str, cols: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let fits = line.chars().count() + 1 + word.chars().count() <= cols;
        if !line.is_empty() && !fits {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
        // A word longer than a line is cut where the line ends.
        while line.chars().count() > cols {
            let head: String = line.chars().take(cols).collect();
            line = line.chars().skip(cols).collect();
            lines.push(head);
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// What an ended run's card says above its output: why its changes
/// weren't brought back, what it made executable, leftovers it stopped.
fn run_notes(run: &halterio_proto::cloud_sandbox::SandboxRun) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();
    notes.extend(model::kept_back_note(run.patch, run.held_reason.as_deref()));
    notes.extend(model::executables_note(&run.executables, 8));
    if run.stopped_leftovers {
        notes.push(model::LEFTOVERS_NOTE.to_string());
    }
    notes
}

/// The notes a run's summary alone can give (an older host's run, or one
/// the host no longer keeps).
fn summary_notes(run: &SandboxRunSummary) -> Vec<String> {
    model::kept_back_note(run.patch, run.held_reason.as_deref())
        .into_iter()
        .collect()
}

use crate::cloud_sandbox::panel::{OutputPage, RunsReply};

impl Transcript {
    /// Each tool's card, for the `sandbox_run` calls among `tools` (row
    /// `row_id`); `None` for every other tool.
    pub(super) fn sandbox_cards(
        &mut self,
        row_id: &SharedString,
        tools: &[ToolItem],
        cx: &mut Context<Self>,
    ) -> Vec<Option<SandboxCard>> {
        if !tools.iter().any(|tool| run_command(&tool.call).is_some()) {
            return vec![None; tools.len()];
        }
        let Some(chat_id) = self.chat_id.clone() else {
            return vec![None; tools.len()];
        };
        let entry_id = row_id
            .rsplit_once('#')
            .map_or(row_id.as_ref(), |(entry, _)| entry)
            .to_string();
        let matches = self.sandbox_matches(&chat_id, &entry_id, cx);
        tools
            .iter()
            .map(|tool| {
                run_command(&tool.call)?;
                let card = matches
                    .get(&tool.part_id)
                    .cloned()
                    .unwrap_or(CardRun::Unknown);
                let (run, never_ran) = match card {
                    CardRun::Run(run) => (Some(run), false),
                    CardRun::NeverRan => (None, true),
                    CardRun::Unknown => (None, tool.is_error),
                };
                let target_chat = chat_id.clone();
                let run_id = run.as_ref().map(|run| run.id.clone());
                let open: OpenSandbox =
                    Rc::new(cx.listener(move |_, _: &gpui::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        cx.emit(TranscriptEvent::OpenSandbox {
                            chat_id: target_chat.clone(),
                            run_id: run_id.clone(),
                        });
                    }));
                Some(SandboxCard {
                    run,
                    never_ran,
                    open,
                })
            })
            .collect()
    }

    /// The message's calls matched to runs, from the cache while neither the
    /// record nor the transcript changed.
    fn sandbox_matches(
        &mut self,
        chat_id: &str,
        entry_id: &str,
        cx: &mut Context<Self>,
    ) -> Arc<HashMap<String, CardRun>> {
        let state = self.state.read(cx);
        let record = state.cloud_sandbox(chat_id);
        let key = (
            record.map_or(0, |record| record.updated_at),
            state.transcript_revision,
        );
        if let Some((seen, matches)) = self.sandbox.matches.get(entry_id)
            && *seen == key
        {
            return matches.clone();
        }
        let position = state
            .transcript
            .iter()
            .rposition(|entry| entry.id == entry_id);
        let matched: HashMap<String, CardRun> = match position {
            Some(ix) => {
                let entry = &state.transcript[ix];
                let until = state.transcript.get(ix + 1).map(|next| next.created_at);
                // Each call is matched against the runs of the sandbox it
                // ran in (its `sandbox` name; none: the session's first).
                let mut by_sandbox: Vec<(Option<String>, Vec<RunCall>)> = Vec::new();
                for part in &entry.parts {
                    let MessagePart::Tool { call, is_error, .. } = part else {
                        continue;
                    };
                    let Some(command) = run_command(call) else {
                        continue;
                    };
                    let name = run_sandbox(call).map(str::to_owned);
                    let call = RunCall {
                        part_id: part.id().to_owned(),
                        command: command.to_owned(),
                        is_error: *is_error,
                    };
                    match by_sandbox.iter_mut().find(|(n, _)| *n == name) {
                        Some((_, calls)) => calls.push(call),
                        None => by_sandbox.push((name, vec![call])),
                    }
                }
                by_sandbox
                    .into_iter()
                    .flat_map(|(name, calls)| {
                        let runs = record
                            .and_then(|record| record.find(name.as_deref()))
                            .map(|sandbox| sandbox.runs.as_slice())
                            .unwrap_or_default();
                        model::match_calls(entry.created_at, until, &calls, runs)
                    })
                    .collect()
            }
            None => HashMap::new(),
        };
        let matched = Arc::new(matched);
        self.sandbox
            .matches
            .insert(entry_id.to_string(), (key, matched.clone()));
        matched
    }

    /// The output's end of an open card's run, once read.
    pub(super) fn sandbox_output(&self, card: &SandboxCard) -> Option<Arc<ToolDetail>> {
        let run = card.run.as_ref()?;
        self.sandbox.outputs.get(&run.id)?.detail.clone()
    }

    /// Start reading an open card's output, once per run (and again every
    /// few seconds while it goes).
    pub(super) fn ensure_sandbox_output(&mut self, card: &SandboxCard, cx: &mut Context<Self>) {
        let Some(run) = card.run.as_ref() else {
            return;
        };
        if self.sandbox.outputs.contains_key(&run.id) {
            return;
        }
        let Some(chat_id) = self.chat_id.clone() else {
            return;
        };
        let (engine, host) = {
            let state = self.state.read(cx);
            let Some(engine) = state.engine().cloned() else {
                return;
            };
            let host = state
                .cloud_sandbox(&chat_id)
                .map(|record| record.host_device_id.clone())
                .filter(|host| !host.is_empty() && state.local_device_id.as_deref() != Some(host));
            (engine, host)
        };
        let run_id = run.id.clone();
        let params = move |extra: serde_json::Value| {
            let mut params = extra;
            params["chatId"] = chat_id.clone().into();
            if let Some(host) = &host {
                params["targetDeviceId"] = host.clone().into();
            }
            params
        };
        let key = run.id.clone();
        let mut live = run.ended_at.is_none();
        let summary = summary_notes(run);
        let task = cx.spawn(async move |this, cx| {
            let client = engine.client();
            let show = |detail: Option<ToolDetail>, cx: &mut gpui::AsyncApp| {
                this.update(cx, |transcript, cx| {
                    let Some(read) = transcript.sandbox.outputs.get_mut(&key) else {
                        return true;
                    };
                    read.detail = detail.map(Arc::new);
                    cx.notify();
                    false
                })
                .unwrap_or(true)
            };
            // While it runs: its end, one read every few seconds.
            while live {
                let mut tail = client
                    .call_as::<OutputPage>(
                        halterio_rpc::methods::CLOUD_SANDBOX_OUTPUT,
                        params(serde_json::json!({
                            "runId": run_id, "fromEnd": true, "limit": CARD_TAIL_BYTES,
                        })),
                    )
                    .await;
                // An older host reads from the start: ask for the end by
                // offset.
                if let Ok(page) = &tail
                    && page.missed_end(CARD_TAIL_BYTES)
                {
                    tail = client
                        .call_as::<OutputPage>(
                            halterio_rpc::methods::CLOUD_SANDBOX_OUTPUT,
                            params(serde_json::json!({
                                "runId": run_id,
                                "offset": page.length().saturating_sub(CARD_TAIL_BYTES),
                                "limit": CARD_TAIL_BYTES,
                            })),
                        )
                        .await;
                }
                let Ok(tail) = tail else {
                    return;
                };
                if show(tail_detail(&[], &tail.data, tail.offset == 0), cx) {
                    return;
                }
                live = tail.live;
                if live {
                    cx.background_executor().timer(LIVE_POLL).await;
                }
            }
            // Ended: the run as the host keeps it, its output's end with it.
            let runs = client
                .call_as::<RunsReply>(
                    halterio_rpc::methods::CLOUD_SANDBOX_RUNS,
                    params(serde_json::json!({})),
                )
                .await;
            let detail = match runs
                .ok()
                .and_then(|reply| reply.runs.into_iter().find(|r| r.id == run_id))
            {
                Some(run) => tail_detail(
                    &run_notes(&run),
                    &run.tail,
                    run.output_bytes <= run.tail.len() as u64,
                ),
                // An older host, or a run it no longer keeps: its end alone.
                None => {
                    let Ok(tail) = client
                        .call_as::<OutputPage>(
                            halterio_rpc::methods::CLOUD_SANDBOX_OUTPUT,
                            params(serde_json::json!({
                                "runId": run_id, "fromEnd": true, "limit": CARD_TAIL_BYTES,
                            })),
                        )
                        .await
                    else {
                        show(tail_detail(&summary, "", true), cx);
                        return;
                    };
                    tail_detail(&summary, &tail.data, tail.offset == 0)
                }
            };
            show(detail, cx);
        });
        self.sandbox.outputs.insert(
            run.id.clone(),
            OutputRead {
                detail: None,
                _task: task,
            },
        );
    }
}

/// The trailing edge of a `sandbox_run` chip: how the run went, how long,
/// what it changed, its size. Fixed footprint; the command truncates first.
pub(super) fn sandbox_trailing(
    card: &SandboxCard,
    theme: &Theme,
    view: gpui::EntityId,
    cx: &mut gpui::App,
) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = Vec::new();
    let faint = |text: String| {
        div()
            .flex_none()
            .h(px(18.0))
            .flex()
            .items_center()
            .text_size(px(11.5))
            .text_color(theme.text_faint)
            .child(SharedString::from(text))
            .into_any_element()
    };
    let Some(run) = &card.run else {
        if card.never_ran {
            out.push(
                div()
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(theme.danger)
                    .child("Couldn\u{2019}t run in a sandbox")
                    .into_any_element(),
            );
        }
        return out;
    };
    let outcome = RunOutcome::of_summary(run);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut meta: Vec<String> = vec![model::format_duration(model::run_duration(run, now_ms))];
    meta.extend(model::run_changes(
        run.changed_files,
        run.patch,
        run.held_reason.as_deref(),
    ));
    if let Some(cores) = run.cores {
        meta.push(model::cores_label(cores));
    }
    out.push(faint(meta.join(" \u{b7} ")));
    out.push(match outcome.label() {
        None => div()
            .flex_none()
            .child(crate::loaders::wing_spinner(
                format!("sandbox-run-chip-{}", run.id),
                2.0,
                theme.glyph,
                view,
                cx,
            ))
            .into_any_element(),
        Some(label) => div()
            .flex_none()
            .h(px(18.0))
            .px(px(5.0))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .bg(match outcome {
                RunOutcome::Passed => theme.success.opacity(0.12),
                RunOutcome::Failed(_) | RunOutcome::TimedOut => theme.danger.opacity(0.12),
                _ => theme.ink(0.06),
            })
            .font_family(theme.font_mono.clone())
            .text_size(px(11.0))
            .text_color(match outcome {
                RunOutcome::Passed => theme.success,
                RunOutcome::Failed(_) | RunOutcome::TimedOut => theme.danger,
                _ => theme.text_muted,
            })
            .child(SharedString::from(label))
            .into_any_element(),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_card_reads_its_command_and_shows_the_end_of_the_output() {
        let call = ToolCall::Mcp {
            server: "halterio".into(),
            tool: "sandbox_run".into(),
            input: Some(serde_json::json!({"command": "cargo test", "cwd": "crates/engine"})),
        };
        assert_eq!(run_command(&call), Some("cargo test"));
        assert_eq!(
            run_block(&call).as_deref(),
            Some("cargo test\nin crates/engine")
        );
        assert!(is_sandbox_call(&call));
        let other = ToolCall::Mcp {
            server: "github".into(),
            tool: "sandbox_run".into(),
            input: None,
        };
        assert_eq!(run_command(&other), None);
        let text: String = (0..30).map(|i| format!("line {i}\n")).collect();
        let Some(ToolDetail::Output { lines, .. }) = tail_detail(&[], &text, true) else {
            panic!("no detail");
        };
        assert_eq!(lines.len(), CARD_TAIL_LINES + 1);
        assert!(lines[0].contains("Sandbox pane"));
        assert_eq!(lines.last().unwrap().as_ref(), "line 29");
        let Some(ToolDetail::Output { lines, .. }) = tail_detail(&[], "ok\n", true) else {
            panic!("no detail");
        };
        assert_eq!(lines.len(), 1);
        // An ended run's notes come first, a blank line before its output.
        let notes = vec!["Made executable: run.sh".to_string()];
        let Some(ToolDetail::Output { lines, .. }) = tail_detail(&notes, "ok\n", true) else {
            panic!("no detail");
        };
        assert_eq!(
            lines.iter().map(|l| l.as_ref()).collect::<Vec<_>>(),
            vec!["Made executable: run.sh", "", "ok"]
        );
        let long = "This session is Read only, so the run’s changes stayed in the sandbox; nothing in the folder changed.";
        let wrapped = wrap_words(long, 80);
        assert_eq!(wrapped.len(), 2);
        assert!(wrapped.iter().all(|line| line.chars().count() <= 80));
        assert_eq!(wrapped.join(" "), long);
        assert_eq!(wrap_words(&"x".repeat(170), 80).len(), 3);
        // A run of a Read only session says so even without output.
        let Some(ToolDetail::Output { lines, .. }) = tail_detail(&notes[..1], "", true) else {
            panic!("no detail");
        };
        assert_eq!(lines.len(), 1);
    }
}

#[cfg(feature = "sandbox-card-fixture")]
impl Transcript {
    /// Fixtures: show `entries` as the selected session's conversation.
    pub fn fixture_sandbox_conversation(
        &mut self,
        chat_id: &str,
        entries: Vec<halterio_doc::SessionMessageEntry>,
        cx: &mut Context<Self>,
    ) {
        let chat_id = chat_id.to_string();
        self.state.update(cx, |state, _| {
            state.selected_chat = Some(chat_id);
            state.transcript_replayed = true;
            state.transcript = entries;
            state.transcript_revision = state.transcript_revision.wrapping_add(1);
        });
        self.sync(cx);
        cx.notify();
    }

    /// Fixtures: open every tool group and every `sandbox_run` card, with
    /// `outputs` (run id, text, the notes its full run gives) as their runs'
    /// read output. False while the rows aren't built yet.
    pub fn fixture_sandbox_open(
        &mut self,
        outputs: Vec<(String, String, Vec<String>)>,
        cards: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut any = false;
        for row in &self.rows {
            let RowKind::ToolGroup { tools, .. } = &row.kind else {
                continue;
            };
            any = true;
            self.folds.insert(
                row.id.clone(),
                FoldState {
                    open: Some(true),
                    ..Default::default()
                },
            );
            for (ix, tool) in tools.iter().enumerate() {
                if cards && run_command(&tool.call).is_some() {
                    self.tool_details.insert(
                        SharedString::from(format!("{}#d{ix}", row.id)),
                        FoldState {
                            open: Some(true),
                            ..Default::default()
                        },
                    );
                }
            }
        }
        for (run, text, notes) in outputs {
            self.sandbox.outputs.insert(
                run,
                OutputRead {
                    detail: tail_detail(&notes, &text, true).map(Arc::new),
                    _task: Task::ready(()),
                },
            );
        }
        cx.notify();
        any
    }
}
