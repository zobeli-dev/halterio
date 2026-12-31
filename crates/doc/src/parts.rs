//! Message parts: the event fold, the render-only privacy policy, and continuation splitting.
//!
//! Ports of `packages/control/src/parts.ts` (fold) and
//! `packages/session-doc/src/{render-parts,messages}.ts`.

use serde::{Deserialize, Serialize};

use halterio_proto::{AgentEvent, SUBAGENT_INPUT_KEEP, ToolCall, ToolDiff, UserInputQuestion};

use crate::constants::MSG_INLINE_MAX;

/// Char cap for the tool-output SUMMARY persisted into the doc: first
/// non-empty line, nothing more. The per-part 4KB cap (c951c3e) bounded each
/// part but not the session — chat 1b65e93d measured 917KB (85%) of a 1MB doc
/// in capped outputs across 426 tool parts (docs/chat2-sync.md). Full outputs
/// live in the R2 sidecar behind `output_ref`; t3code ships an 84-char
/// summary, so 160 is generous.
pub const TOOL_OUTPUT_SUMMARY_MAX: usize = 160;

/// The doc-resident form of a tool output (docs/chat2-sync.md A1; the R2
/// sidecar is PARKED as of 2026-08-10, so this IS the whole record in the
/// doc — the full text survives only in the host's local run journal):
///
/// - Markdown code fences are stripped first — ACP harnesses fence every
///   output, so the fence is transport wrapping, never content (pre-fix,
///   every summary read "```console…").
/// - Outputs that fit [`TOOL_OUTPUT_SUMMARY_MAX`] chars ride whole — a
///   summary of a two-line output is more UI than the output.
/// - Bigger outputs keep the first non-empty line, capped, with a `…`
///   marker meaning "there was more".
///
/// `None` for blank output.
pub fn summarize_tool_output(text: &str) -> Option<String> {
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .collect();
    let stripped = kept.join("\n");
    let stripped = stripped.trim();
    if stripped.is_empty() {
        return None;
    }
    if stripped.chars().count() <= TOOL_OUTPUT_SUMMARY_MAX {
        return Some(stripped.to_owned());
    }
    // Too big to inline: first non-empty line, capped. There is always more
    // than the summary here (whole output exceeded the budget), so the
    // marker is unconditional.
    let line = stripped
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(stripped)
        .trim_end();
    let mut chars = 0usize;
    let mut end = line.len();
    for (i, _) in line.char_indices() {
        if chars == TOOL_OUTPUT_SUMMARY_MAX {
            end = i;
            break;
        }
        chars += 1;
    }
    let mut out = line[..end].to_owned();
    out.push('…');
    Some(out)
}

/// Per-file diff stats persisted in place of inline diff text (t3's shape).
/// The inline diff was the bigger bomb than outputs — 32KB/edit, unexercised
/// only because the claude harness emits none. Full diff text lives in the
/// sidecar behind `diff_ref`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDiffStat {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
}

/// Line-level add/delete counts for one file's diff.
pub fn diff_stat(diff: &ToolDiff) -> ToolDiffStat {
    let (additions, deletions) = match &diff.old_text {
        None => (diff.new_text.lines().count() as u64, 0),
        Some(old) => {
            let text_diff = similar::TextDiff::from_lines(old.as_str(), diff.new_text.as_str());
            let mut additions = 0u64;
            let mut deletions = 0u64;
            for change in text_diff.iter_all_changes() {
                match change.tag() {
                    similar::ChangeTag::Insert => additions += 1,
                    similar::ChangeTag::Delete => deletions += 1,
                    similar::ChangeTag::Equal => {}
                }
            }
            (additions, deletions)
        }
    };
    ToolDiffStat {
        path: diff.path.clone(),
        additions,
        deletions,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageStatus {
    Streaming,
    Complete,
    Aborted,
}

/// Lifecycle of a spawned subagent, carried on its spawn chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubagentStatus {
    Running,
    Done,
    Failed,
}

/// How a side chat's task ended, as its agent reported it with
/// `report_result` (Phase 7, O5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResultStatus {
    Done,
    Blocked,
    Failed,
}

impl ResultStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Blocked => "blocked",
            Self::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "done" => Some(Self::Done),
            "blocked" => Some(Self::Blocked),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// Where a side chat's work is, as its agent reported it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultArtifacts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl ResultArtifacts {
    pub fn is_empty(&self) -> bool {
        self.branch.is_none() && self.files.is_empty() && self.pr_url.is_none() && self.notes.is_none()
    }

    fn byte_len(&self) -> usize {
        self.branch.as_ref().map_or(0, String::len)
            + self.files.iter().map(String::len).sum::<usize>()
            + self.pr_url.as_ref().map_or(0, String::len)
            + self.notes.as_ref().map_or(0, String::len)
    }
}

/// One rendered part of an assistant message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MessagePart {
    Text {
        id: String,
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    Image {
        id: String,
        path: String,
        name: String,
        mime_type: String,
    },
    /// An agent-authored visual (`show_visual`): a Luau script stored on the
    /// host at `path`, rendered natively. Old desktop builds' unknown-kind
    /// fallback yields an empty text part (invisible); iOS drops unknown kinds.
    Visual {
        id: String,
        path: String,
        title: String,
    },
    /// An agent's HTML page (`show_html`), stored on the host at `path`. A
    /// kind of its own, so an old build can't feed HTML to the Luau loader:
    /// old desktop builds fold it to an empty text part and iOS drops it.
    HtmlPage {
        id: String,
        path: String,
        title: String,
    },
    /// Model thinking. Carries its body in a dedicated doc field (`reasoning`,
    /// never `text`) so pre-reasoning desktop builds — whose unknown-kind
    /// fallback renders `text` as prose — degrade to an invisible empty text
    /// part instead of leaking raw thinking into the transcript. iOS drops
    /// unknown kinds entirely.
    Reasoning {
        id: String,
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    Tool {
        id: String,
        call: ToolCall,
        #[serde(default)]
        is_error: bool,
        /// True once a ToolResult arrived.
        #[serde(default)]
        resolved: bool,
        /// One-line tool output summary ([`summarize_tool_output`]). Old
        /// entries (pre-strip) still carry up to 4KB here; old app versions
        /// render this field either way, so the strip is invisible to them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        /// Inline file diff — written by pre-strip app versions only; new
        /// folds persist [`Self::Tool::diff_stats`] + `diff_ref` instead.
        /// Kept so old docs render their diffs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<ToolDiff>,
        /// Sidecar key (`{chatId}/{partId}`) of the full output — additive;
        /// stamped by [`apply_sidecar_refs`] (the fold is chat-agnostic).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_ref: Option<String>,
        /// Full-output byte length, so the UI can say "Show full output (12 KB)".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_bytes: Option<u64>,
        /// Sidecar key (`{chatId}/{partId}.diff`) of the full diff JSON.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff_ref: Option<String>,
        /// Per-file diff stats (additive replacement for inline `diff`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff_stats: Option<Vec<ToolDiffStat>>,
        /// The SUBAGENT doc id this spawn chip indexes (additive; stamped by
        /// the engine like the sidecar refs — the fold is chat-agnostic).
        /// The chip IS the index: the client learns the doc/blob id from it,
        /// there is no listing endpoint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_ref: Option<String>,
        /// Subagent lifecycle, DISTINCT from `resolved`: under the eager-done
        /// policy the spawn tool's own result lands while the subagent still
        /// runs. `running` → the ref is a live doc (watch it); `done`/
        /// `failed` → frozen (blob first, doc as fallback).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_status: Option<SubagentStatus>,
        /// One-line live tail of the subagent's latest output, folded from
        /// its tagged text deltas (capped; display-only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_tail: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Input {
        id: String,
        request_id: String,
        questions: Vec<UserInputQuestion>,
        #[serde(default)]
        resolved: bool,
    },
    Error {
        id: String,
        message: String,
    },
    /// The seam in a forked chat's transcript: everything above was copied
    /// from `source_chat_id` when the fork was cut, everything below is this
    /// chat's own. Written once by the fork RPC; renders as a labeled
    /// divider. Old desktop builds' unknown-kind fallback yields an empty
    /// text part (invisible); iOS drops unknown kinds.
    #[serde(rename_all = "camelCase")]
    Fork {
        id: String,
        source_chat_id: String,
        /// The source's title as of the fork — the transcript reads it
        /// without a registry lookup, and a later rename or delete of the
        /// source does not rewrite history.
        source_title: String,
        /// Where the cut was made and how the harness got the history
        /// (plan Q12). Absent on side-chat seams cut at the latest reply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seam: Option<crate::fork::ForkSeam>,
    },
    /// The seam where a chat changed provider: the turns above ran on
    /// `from`, the turns below run on `to`. Written by the host engine when
    /// the first run after a harness change is dispatched. Labels are
    /// display names ("Claude Code", "Codex"), frozen as of the switch.
    /// `from_harness` / `to_harness` are the harness slugs (`claude-code`,
    /// `codex`, ...) the UI draws provider logos from; absent on a seam written
    /// without them. Old builds' unknown-kind fallback yields an invisible empty
    /// text part.
    #[serde(rename_all = "camelCase")]
    Switch {
        id: String,
        from: String,
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_harness: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_harness: Option<String>,
    },
    /// A side chat's structured result (`report_result`, Phase 7 O5): a
    /// system entry the child's host appends, which its parent reads in
    /// place of the last reply. Old desktop builds' unknown-kind fallback
    /// yields an invisible empty text part; iOS drops unknown kinds.
    Result {
        id: String,
        status: ResultStatus,
        summary: String,
        #[serde(default, skip_serializing_if = "ResultArtifacts::is_empty")]
        artifacts: ResultArtifacts,
    },
    /// What a chat carried over when it changed provider (plan Q10): a card
    /// in the switch seam's entry, next to its [`Self::Switch`] marker. The
    /// same brief rides the new harness's first prompt. Old desktop builds'
    /// unknown-kind fallback yields an invisible empty text part; iOS drops
    /// unknown kinds.
    #[serde(rename_all = "camelCase")]
    Handoff {
        id: String,
        from: String,
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_harness: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_harness: Option<String>,
        brief: crate::handoff::HandoffBrief,
    },
    /// What the agent is waiting on (`waiting_on`, docs/design/waiting.md):
    /// a system entry the chat's host appends. The newest one is the chat's
    /// wait until a later one ends it, or the person sends a message. The
    /// app shows it above the composer, not in the transcript. Old desktop
    /// builds' unknown-kind fallback yields an invisible empty text part;
    /// iOS drops unknown kinds.
    #[serde(rename_all = "camelCase")]
    Waiting {
        id: String,
        /// Reads after "Waiting on": "CI on PR #314", "you to turn on
        /// Computer Use". Empty on an entry that ends a wait.
        on: String,
        /// The person has to do something; the agent can't go on alone.
        #[serde(default)]
        needs_you: bool,
        /// Where the person acts or watches: an http(s) URL, or a Halterio
        /// place (`halterio://settings/computer-use`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
        /// This entry ends the wait before it (the agent said so, or the
        /// person dismissed it).
        #[serde(default)]
        ended: bool,
    },
    /// A bug proposes another bug (`propose_bug`, docs/design/hive.md §7):
    /// a system entry the bug's host appends, drawn as a card whose button
    /// opens the New bug dialog filled in. Nothing is made until the person
    /// presses Create there. Agent text, clipped
    /// ([`crate::hive_proposal::Proposal::clipped`]). An old engine reading
    /// the doc folds it to an invisible empty text part. On the wire it goes
    /// only to a `WatchDocMessages` watcher that asked for it (`knownParts`,
    /// [`crate::known_parts`]): older desktops'
    /// frame decoder has no fallback for an unknown kind.
    #[serde(rename_all = "camelCase")]
    HiveProposal {
        id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        purpose: Option<String>,
        /// A `halterio_proto::hive::Species` name; absent: the dialog picks.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        species: Option<String>,
        #[serde(default)]
        space_ids: Vec<String>,
        #[serde(default)]
        github_repos: Vec<String>,
    },
    /// A dialog the agent asks the person with (`ask_with_dialog`,
    /// docs/design/agent-dialogs.md): a system entry the chat's host appends.
    /// The part's id is the dialog's. Agent text, clipped
    /// (`Dialog::clipped`). Sent only to a watcher that names the kind
    /// ([`crate::known_parts`]); others, and old builds reading the doc, get
    /// a line of text.
    #[serde(rename_all = "camelCase")]
    Dialog {
        id: String,
        dialog: Box<halterio_proto::dialogs::Dialog>,
    },
    /// How dialog `dialog_id` ended, with the person's answers.
    #[serde(rename_all = "camelCase")]
    DialogDone {
        id: String,
        dialog_id: String,
        outcome: halterio_proto::dialogs::DialogOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response: Option<Box<halterio_proto::dialogs::Response>>,
    },
}

impl MessagePart {
    pub fn id(&self) -> &str {
        match self {
            MessagePart::Text { id, .. }
            | MessagePart::Image { id, .. }
            | MessagePart::Visual { id, .. }
            | MessagePart::HtmlPage { id, .. }
            | MessagePart::Reasoning { id, .. }
            | MessagePart::Tool { id, .. }
            | MessagePart::Input { id, .. }
            | MessagePart::Error { id, .. }
            | MessagePart::Fork { id, .. }
            | MessagePart::Switch { id, .. }
            | MessagePart::Result { id, .. }
            | MessagePart::Handoff { id, .. }
            | MessagePart::Waiting { id, .. }
            | MessagePart::HiveProposal { id, .. }
            | MessagePart::Dialog { id, .. }
            | MessagePart::DialogDone { id, .. } => id,
        }
    }

    pub fn byte_len(&self) -> usize {
        match self {
            MessagePart::Text { text, .. } | MessagePart::Reasoning { text, .. } => text.len(),
            MessagePart::Tool {
                call,
                output,
                diff,
                diff_stats,
                ..
            } => {
                serde_json::to_vec(call).map_or(0, |v| v.len())
                    + output.as_ref().map_or(0, String::len)
                    + diff
                        .as_ref()
                        .map_or(0, |d| serde_json::to_vec(d).map_or(0, |v| v.len()))
                    + diff_stats
                        .as_ref()
                        .map_or(0, |s| serde_json::to_vec(s).map_or(0, |v| v.len()))
            }
            MessagePart::Input { questions, .. } => {
                serde_json::to_vec(questions).map_or(0, |v| v.len())
            }
            MessagePart::Image {
                id,
                path,
                name,
                mime_type,
            } => id.len() + path.len() + name.len() + mime_type.len(),
            MessagePart::Visual { id, path, title } | MessagePart::HtmlPage { id, path, title } => {
                id.len() + path.len() + title.len()
            }
            MessagePart::Error { message, .. } => message.len(),
            MessagePart::Fork {
                source_chat_id,
                source_title,
                ..
            } => source_chat_id.len() + source_title.len(),
            MessagePart::Switch { from, to, .. } => from.len() + to.len(),
            MessagePart::Result {
                summary, artifacts, ..
            } => summary.len() + artifacts.byte_len(),
            MessagePart::Handoff { from, to, brief, .. } => {
                from.len() + to.len() + brief.byte_len()
            }
            MessagePart::Waiting { on, link, .. } => {
                on.len() + link.as_ref().map_or(0, String::len)
            }
            MessagePart::HiveProposal {
                name,
                purpose,
                species,
                space_ids,
                github_repos,
                ..
            } => {
                name.len()
                    + purpose.as_ref().map_or(0, String::len)
                    + species.as_ref().map_or(0, String::len)
                    + space_ids.iter().chain(github_repos).map(String::len).sum::<usize>()
            }
            MessagePart::Dialog { dialog, .. } => {
                serde_json::to_vec(dialog).map_or(0, |v| v.len())
            }
            MessagePart::DialogDone {
                dialog_id,
                response,
                ..
            } => {
                dialog_id.len()
                    + response
                        .as_ref()
                        .map_or(0, |r| serde_json::to_vec(r).map_or(0, |v| v.len()))
            }
        }
    }
}

/// Fold one agent event into a parts accumulator, in place.
///
/// In place because the fold runs once per streamed event: rebuilding the
/// accumulator each time made long turns O(n²) in allocations.
///
/// Semantics from halterio `foldEventIntoParts`:
/// - `SessionStarted` / `Steered` reset the accumulator (turn boundary — makes replay safe).
/// - `TextDelta` appends to the trailing text part, or starts a new one if the trail is not text
///   (a tool call in between breaks the text block).
/// - `ToolCall` appends, or refreshes in place when the id already exists (SDK retry idempotence).
/// - `ToolResult` marks the matching tool part resolved / errored in place.
/// - `InputRequested` appends an input part; `InputResolved` marks it resolved.
/// - `Error` and `Done{error}` become visible error parts.
pub fn fold_event_into_parts(out: &mut Vec<MessagePart>, event: &AgentEvent) {
    match event {
        AgentEvent::SessionStarted { .. } | AgentEvent::Steered { .. } => {
            out.clear();
        }
        AgentEvent::TextDelta { text } => {
            if let Some(MessagePart::Text { text: tail, .. }) = out.last_mut() {
                tail.push_str(text);
            } else {
                let id = format!("t{}", out.len());
                out.push(MessagePart::Text {
                    id,
                    text: text.clone(),
                });
            }
        }
        AgentEvent::GeneratedImage {
            id,
            path,
            name,
            mime_type,
        } => {
            let image = MessagePart::Image {
                id: id.clone(),
                path: path.clone(),
                name: name.clone(),
                mime_type: mime_type.clone(),
            };
            if let Some(existing) = out.iter_mut().find(|p| p.id() == id) {
                *existing = image;
            } else {
                out.push(image);
            }
        }
        AgentEvent::Visual { id, path, title } => {
            let visual = MessagePart::Visual {
                id: id.clone(),
                path: path.clone(),
                title: title.clone(),
            };
            if let Some(existing) = out.iter_mut().find(|p| p.id() == id) {
                *existing = visual;
            } else {
                out.push(visual);
            }
        }
        AgentEvent::HtmlPage { id, path, title } => {
            let page = MessagePart::HtmlPage {
                id: id.clone(),
                path: path.clone(),
                title: title.clone(),
            };
            if let Some(existing) = out.iter_mut().find(|p| p.id() == id) {
                *existing = page;
            } else {
                out.push(page);
            }
        }
        AgentEvent::ReasoningDelta { text } => {
            // Empty deltas are liveness heartbeats (redacted thinking) — the
            // engine drops them before the fold, but stay tolerant here too.
            if text.is_empty() {
                return;
            }
            if let Some(MessagePart::Reasoning { text: tail, .. }) = out.last_mut() {
                tail.push_str(text);
            } else {
                let id = format!("r{}", out.len());
                out.push(MessagePart::Reasoning {
                    id,
                    text: text.clone(),
                });
            }
        }
        AgentEvent::ToolCall { id, call } => {
            if let Some(existing) = out.iter_mut().find_map(|p| match p {
                MessagePart::Tool {
                    id: pid, call: c, ..
                } if pid == id => Some(c),
                _ => None,
            }) {
                *existing = call.clone();
            } else {
                out.push(MessagePart::Tool {
                    id: id.clone(),
                    call: call.clone(),
                    is_error: false,
                    resolved: false,
                    output: None,
                    diff: None,
                    output_ref: None,
                    output_bytes: None,
                    diff_ref: None,
                    diff_stats: None,
                    subagent_ref: None,
                    subagent_status: None,
                    subagent_tail: None,
                });
            }
        }
        AgentEvent::ToolResult {
            id,
            is_error,
            output,
            diff,
        } => {
            for p in out.iter_mut() {
                if let MessagePart::Tool {
                    id: pid,
                    is_error: e,
                    resolved,
                    output: out_slot,
                    diff: diff_slot,
                    output_bytes,
                    diff_stats,
                    ..
                } = p
                    && pid == id
                {
                    *e = *is_error;
                    *resolved = true;
                    // Tool OUTPUTS never enter the doc (2026-08-10 product
                    // call: chips are one-liners — name + call info — like
                    // pre-output builds; the R2 sidecar is parked with them,
                    // docs/chat2-sync.md A2). Full text lives only in the
                    // host's run journal. Inline diffs die the same way:
                    // stats only, never text. `is_error` still folds so
                    // failed chips read as failed.
                    let _ = output; // journal-only
                    *out_slot = None;
                    *output_bytes = None;
                    *diff_slot = None;
                    *diff_stats = diff.as_ref().map(|d| vec![diff_stat(d)]);
                }
            }
        }
        AgentEvent::InputRequested {
            request_id,
            questions,
        } => {
            let id = format!("in-{request_id}");
            if !out.iter().any(|p| p.id() == id) {
                out.push(MessagePart::Input {
                    id,
                    request_id: request_id.clone(),
                    questions: questions.clone(),
                    resolved: false,
                });
            }
        }
        AgentEvent::InputResolved { request_id } => {
            for p in out.iter_mut() {
                if let MessagePart::Input {
                    request_id: rid,
                    resolved,
                    ..
                } = p
                    && rid == request_id
                {
                    *resolved = true;
                }
            }
        }
        AgentEvent::Error { message } => {
            let id = format!("e{}", out.len());
            out.push(MessagePart::Error {
                id,
                message: message.clone(),
            });
        }
        AgentEvent::Done { error, .. } => {
            if let Some(message) = error {
                let id = format!("e{}", out.len());
                out.push(MessagePart::Error {
                    id,
                    message: message.clone(),
                });
            }
        }
        // Subagent-attributed CONTENT belongs to the subagent's own doc (the
        // engine routes it there); the parent doc keeps only the spawn chip —
        // which these events refresh in place: LIFECYCLE ONLY. A live tail
        // was tried and rejected: rewriting the chip per delta batch grew
        // the parent doc's oplog for the whole subagent run and rendered as
        // distracting mid-stream fragments (user call, 2026-08-18). The
        // `subagent_tail` field stays in the schema for docs that carry it.
        AgentEvent::Subagent {
            parent_tool_use_id,
            event,
        } => {
            let status = match event.as_ref() {
                AgentEvent::Done { status, .. } => Some(match status {
                    halterio_proto::DoneStatus::Errored => SubagentStatus::Failed,
                    _ => SubagentStatus::Done,
                }),
                // A new assignment reopens a settled chip. Providers may
                // announce it with user text or a confirmed turn boundary.
                AgentEvent::UserMessage { .. } | AgentEvent::Steered { .. } => {
                    Some(SubagentStatus::Running)
                }
                _ => None,
            };
            for p in out.iter_mut() {
                if let MessagePart::Tool {
                    id,
                    call,
                    subagent_status,
                    ..
                } = p
                    && id == parent_tool_use_id
                    // Genus gate: only a SPAWN call ever carries subagent
                    // lifecycle. A driver keying bug (claude's background
                    // shells settled through the subagent subtype,
                    // 2026-08-20) must not decorate an ordinary chip.
                    && call.is_subagent_spawn()
                {
                    match status {
                        Some(s) => *subagent_status = Some(s),
                        // Any tagged traffic proves the subagent is live;
                        // never regress a terminal state.
                        None if !matches!(
                            subagent_status,
                            Some(SubagentStatus::Done) | Some(SubagentStatus::Failed)
                        ) =>
                        {
                            *subagent_status = Some(SubagentStatus::Running);
                        }
                        None => {}
                    }
                }
            }
        }
        // AvailableCommands feeds the engine's per-harness command cache, not
        // the transcript. UserMessage becomes its own doc ENTRY (the engine's
        // subagent sink writes it), never a part of the assistant message.
        AgentEvent::AssistantMessageCompleted { .. }
        | AgentEvent::Usage { .. }
        | AgentEvent::LimitReached { .. }
        | AgentEvent::PromptSuggestion { .. }
        | AgentEvent::ContextUsage { .. }
        | AgentEvent::AvailableCommands { .. }
        | AgentEvent::UserMessage { .. } => {}
    }
}

/// Stamp sidecar keys onto resolved tool parts that have sidecar content.
///
/// Separate from the fold because the fold is chat-agnostic and pure; the
/// caller (who knows the chat id) runs this right after each fold step, before
/// the parts hit the doc. Idempotent. Key shape `{chatId}/{partId}` (+
/// `.diff`) matches the edge's `/blob/{chatId}/{partId}` route.
pub fn apply_sidecar_refs(chat_id: &str, parts: &mut [MessagePart]) {
    for part in parts.iter_mut() {
        if let MessagePart::Tool {
            id,
            resolved: true,
            output_ref,
            output_bytes,
            diff_ref,
            diff_stats,
            ..
        } = part
        {
            if output_ref.is_none() && output_bytes.is_some() {
                *output_ref = Some(format!("{chat_id}/{id}"));
            }
            if diff_ref.is_none() && diff_stats.is_some() {
                *diff_ref = Some(format!("{chat_id}/{id}.diff"));
            }
        }
    }
}

/// What a [`AgentEvent::ToolResult`] owes the sidecar: the full output text
/// and/or the full diff (as JSON), keyed by part id. `None` when the event
/// carries nothing worth uploading.
#[derive(Debug, Clone, PartialEq)]
pub struct SidecarPayload {
    pub part_id: String,
    pub output: Option<String>,
    pub diff: Option<ToolDiff>,
}

pub fn sidecar_payload(event: &AgentEvent) -> Option<SidecarPayload> {
    let AgentEvent::ToolResult {
        id, output, diff, ..
    } = event
    else {
        return None;
    };
    let output = output.clone().filter(|o| !o.trim().is_empty());
    if output.is_none() && diff.is_none() {
        return None;
    }
    Some(SidecarPayload {
        part_id: id.clone(),
        output,
        diff: diff.clone(),
    })
}

/// Render-only privacy policy — strip heavy/sensitive tool inputs before a call enters the doc.
///
/// Keeps: command / path / pattern / url / query / todo items / server+tool names,
/// and a subagent spawn's model/type (see [`spawn_badge`] — a couple of short
/// identifiers the chip names the child by).
/// Drops: WriteFile content, EditFile old/new strings, WebFetch prompt, Mcp/Unknown input.
/// Full inputs remain only in the host's local run journal. Idempotent.
pub fn sanitize_tool_call(call: &ToolCall) -> ToolCall {
    match call {
        ToolCall::WriteFile { path, .. } => ToolCall::WriteFile {
            path: path.clone(),
            content: None,
        },
        ToolCall::EditFile { path, .. } => ToolCall::EditFile {
            path: path.clone(),
            old_string: None,
            new_string: None,
        },
        ToolCall::WebFetch { url, .. } => ToolCall::WebFetch {
            url: url.clone(),
            prompt: None,
        },
        ToolCall::Mcp { server, tool, input } => ToolCall::Mcp {
            server: server.clone(),
            tool: tool.clone(),
            input: spawn_badge(call)
                .or_else(|| create_chat_devices(server, tool, input.as_ref()))
                .or_else(|| sandbox_run_input(server, tool, input.as_ref()))
                .or_else(|| terminal_program_input(server, tool, input.as_ref())),
        },
        ToolCall::Unknown { name, input } => ToolCall::Unknown {
            name: unknown_tool_name(call, name, input.as_ref()),
            input: spawn_badge(call),
        },
        other => other.clone(),
    }
}

/// Longest name an unknown tool keeps in the doc.
const MAX_UNKNOWN_TOOL_NAME_CHARS: usize = 200;

/// The tools whose input is a page (docs/design/inline-html.md): megabytes,
/// and whatever the agent put in it.
const PAGE_TOOLS: [&str; 2] = ["show_html", "html_preview"];

/// An unknown tool's name as the doc keeps it. ACP agents name a call with a
/// display `title`, and some print the arguments there, so a name can be the
/// input by another door. A page tool keeps its bare name, whether the title
/// names it or only carries its `html`, and any other name is cut to a chip's
/// worth. A spawn is exempt from the first rule: its name is its task, which
/// may well mention a page tool.
fn unknown_tool_name(
    call: &ToolCall,
    name: &str,
    input: Option<&serde_json::Value>,
) -> String {
    if !call.is_subagent_spawn() {
        if let Some(tool) = PAGE_TOOLS.iter().find(|tool| name.contains(**tool)) {
            return (*tool).to_owned();
        }
        if name.contains("\"html\"") || input.is_some_and(|input| input.get("html").is_some()) {
            return PAGE_TOOLS[0].to_owned();
        }
    }
    name.chars().take(MAX_UNKNOWN_TOOL_NAME_CHARS).collect()
}

/// The only slice of a tool input allowed into the doc: a subagent spawn's
/// [`SUBAGENT_INPUT_KEEP`] keys, so the chip can say WHICH model the child
/// runs on (`Agent · haiku`) without the reader opening the subagent tab.
///
/// Everything else — the prompt above all — stays in the host's run journal,
/// so this stays a whitelist of short identifiers rather than a size cap.
/// `None` for anything that is not a spawn, and for a spawn that named
/// neither, which keeps it idempotent: re-sanitizing a sanitized call is a
/// fixpoint (the kept keys are themselves kept).
fn spawn_badge(call: &ToolCall) -> Option<serde_json::Value> {
    if !call.is_subagent_spawn() {
        return None;
    }
    let input = match call {
        ToolCall::Unknown { input, .. } | ToolCall::Mcp { input, .. } => input.as_ref()?,
        _ => return None,
    };
    let kept: serde_json::Map<String, serde_json::Value> = SUBAGENT_INPUT_KEEP
        .iter()
        .filter_map(|key| {
            let value = input.get(key)?.as_str()?.trim();
            (!value.is_empty()).then(|| ((*key).to_owned(), serde_json::Value::from(value)))
        })
        .collect();
    (!kept.is_empty()).then(|| serde_json::Value::Object(kept))
}

/// Longest `device` value a `create_chat` call keeps in the doc.
const MAX_CREATE_CHAT_DEVICE_CHARS: usize = 100;
/// Most `create_chats` requests whose `device` the doc keeps.
const MAX_CREATE_CHATS_DEVICES: usize = 32;

/// The other slice of a tool input allowed into the doc: the `device` a
/// Halterio `create_chat` (or each request of a `create_chats`) asked for, so
/// the chip can say which computer the side chat was started on (mesh M4).
/// Only that string, trimmed and capped; the prompt and everything else stay
/// in the host's journal. `None` when no request named a device, and the kept
/// shape (`{"device"}` or `{"requests": [{"device"}]}`) maps to itself, so
/// re-sanitizing is a fixpoint.
fn create_chat_devices(
    server: &str,
    tool: &str,
    input: Option<&serde_json::Value>,
) -> Option<serde_json::Value> {
    if server != "halterio" {
        return None;
    }
    let device = |value: &serde_json::Value| -> Option<serde_json::Value> {
        let device = value.get("device")?.as_str()?.trim();
        (!device.is_empty()).then(|| {
            serde_json::json!({
                "device": device.chars().take(MAX_CREATE_CHAT_DEVICE_CHARS).collect::<String>()
            })
        })
    };
    let input = input?;
    match tool {
        "create_chat" => device(input),
        "create_chats" => {
            let requests: Vec<serde_json::Value> = input
                .get("requests")?
                .as_array()?
                .iter()
                .filter_map(device)
                .take(MAX_CREATE_CHATS_DEVICES)
                .collect();
            (!requests.is_empty()).then(|| serde_json::json!({ "requests": requests }))
        }
        _ => None,
    }
}

/// Longest command a `sandbox_run` call keeps in the doc.
const MAX_SANDBOX_COMMAND_CHARS: usize = 500;

/// The slice of a Halterio `sandbox_run` call allowed into the doc, so every
/// device can draw its command card (docs/design/cloud-sandboxes.md, "The
/// transcript"): `command` (capped), `cwd`, `background` and `needs`.
/// Never `env`, which may hold a token. The kept shape maps to itself.
fn sandbox_run_input(
    server: &str,
    tool: &str,
    input: Option<&serde_json::Value>,
) -> Option<serde_json::Value> {
    if server != "halterio" || tool != "sandbox_run" {
        return None;
    }
    let input = input?;
    let command = input.get("command")?.as_str()?.trim();
    if command.is_empty() {
        return None;
    }
    let mut kept = serde_json::Map::new();
    kept.insert(
        "command".into(),
        command
            .chars()
            .take(MAX_SANDBOX_COMMAND_CHARS)
            .collect::<String>()
            .into(),
    );
    if let Some(cwd) = input.get("cwd").and_then(|c| c.as_str()).map(str::trim)
        && !cwd.is_empty()
    {
        kept.insert("cwd".into(), cwd.chars().take(200).collect::<String>().into());
    }
    if input.get("background").and_then(|b| b.as_bool()) == Some(true) {
        kept.insert("background".into(), true.into());
    }
    // Which of the session's sandboxes, so a command card reads that one's
    // runs from the record.
    if let Some(sandbox) = input
        .get("sandbox")
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| halterio_proto::cloud_sandbox::valid_sandbox_name(s))
    {
        kept.insert("sandbox".into(), sandbox.into());
    }
    if let Some(needs) = input.get("needs").and_then(|n| n.as_object()) {
        let needs: serde_json::Map<String, serde_json::Value> = ["cores", "memory_gb", "gpu"]
            .into_iter()
            .filter_map(|key| {
                let value = needs.get(key)?;
                (value.is_number() || value.is_boolean()).then(|| (key.to_owned(), value.clone()))
            })
            .collect();
        if !needs.is_empty() {
            kept.insert("needs".into(), serde_json::Value::Object(needs));
        }
    }
    Some(serde_json::Value::Object(kept))
}

/// The slice of a Halterio terminal tool call allowed into the doc, so every
/// device can draw its row (docs/design/agent-terminals.md, "For the apps"):
/// `terminal_run` keeps `command` (capped), `name` (cleaned like a tab label)
/// and `cwd`; `terminal_output` and `terminal_stop` keep only `terminal`.
/// Never `env`, which may hold a token. The kept shape maps to itself.
fn terminal_program_input(
    server: &str,
    tool: &str,
    input: Option<&serde_json::Value>,
) -> Option<serde_json::Value> {
    if server != "halterio" {
        return None;
    }
    let input = input?;
    let text = |key: &str, max: usize| {
        input
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(|v| serde_json::Value::from(v.chars().take(max).collect::<String>()))
    };
    let mut kept = serde_json::Map::new();
    match tool {
        "terminal_run" => {
            kept.insert(
                "command".into(),
                text("command", halterio_proto::chat_programs::COMMAND_MAX_CHARS)?,
            );
            if let Some(name) = input
                .get("name")
                .and_then(|n| n.as_str())
                .and_then(halterio_proto::chat_programs::clean_name)
            {
                kept.insert("name".into(), name.into());
            }
            if let Some(cwd) = text("cwd", 200) {
                kept.insert("cwd".into(), cwd);
            }
        }
        "terminal_output" | "terminal_stop" => {
            kept.insert("terminal".into(), text("terminal", 100)?);
        }
        _ => return None,
    }
    Some(serde_json::Value::Object(kept))
}

/// Deterministic continuation id: `"{root}#c{n}"`.
pub fn continuation_id(root: &str, index: usize) -> String {
    format!("{root}#c{index}")
}

/// Split an oversized parts list into chunks each under `MSG_INLINE_MAX` bytes.
///
/// Splitting happens at part boundaries; an oversized text part is itself chunked at char
/// boundaries. Returns one Vec per resulting entry — the first keeps the root id, the rest are
/// continuations (`continuation_id(root, i)`), matching `splitMessageEntry` in halterio.
pub fn split_parts(parts: &[MessagePart]) -> Vec<Vec<MessagePart>> {
    let mut chunks: Vec<Vec<MessagePart>> = vec![Vec::new()];
    let mut current_bytes = 0usize;

    let push_part = |chunks: &mut Vec<Vec<MessagePart>>, current: &mut usize, part: MessagePart| {
        let len = part.byte_len();
        if *current > 0 && *current + len > MSG_INLINE_MAX {
            chunks.push(Vec::new());
            *current = 0;
        }
        *current += len;
        chunks.last_mut().unwrap().push(part);
    };

    for part in parts {
        // Both text-bodied kinds chunk the same way; extended thinking can
        // exceed the cap just as easily as a long reply.
        let (id, text, reasoning) = match part {
            MessagePart::Text { id, text } if text.len() > MSG_INLINE_MAX => (id, text, false),
            MessagePart::Reasoning { id, text } if text.len() > MSG_INLINE_MAX => (id, text, true),
            other => {
                push_part(&mut chunks, &mut current_bytes, other.clone());
                continue;
            }
        };
        // Chunk oversized text at char boundaries.
        let mut start = 0usize;
        let mut piece = 0usize;
        while start < text.len() {
            let mut end = (start + MSG_INLINE_MAX).min(text.len());
            while end < text.len() && !text.is_char_boundary(end) {
                end -= 1;
            }
            // Guard: ensure forward progress on pathological boundaries.
            if end <= start {
                end = text.len();
            }
            let sub_id = if piece == 0 {
                id.clone()
            } else {
                format!("{id}~{piece}")
            };
            let body = text[start..end].to_string();
            let sub = if reasoning {
                MessagePart::Reasoning {
                    id: sub_id,
                    text: body,
                }
            } else {
                MessagePart::Text {
                    id: sub_id,
                    text: body,
                }
            };
            push_part(&mut chunks, &mut current_bytes, sub);
            start = end;
            piece += 1;
        }
    }
    chunks
}

/// Render-time inverse of splitting: concatenate continuation entries' parts in list order.
pub fn join_continuations(entries: Vec<Vec<MessagePart>>) -> Vec<MessagePart> {
    entries.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_delta(s: &str) -> AgentEvent {
        AgentEvent::TextDelta { text: s.into() }
    }

    #[test]
    fn reasoning_deltas_fold_into_their_own_part() {
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ReasoningDelta {
                text: "let me ".into(),
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ReasoningDelta {
                text: "think".into(),
            },
        );
        // Empty deltas (redacted-thinking heartbeats) never mint a part.
        fold_event_into_parts(&mut parts, &AgentEvent::ReasoningDelta { text: "".into() });
        assert_eq!(parts.len(), 1);
        assert_eq!(
            parts[0],
            MessagePart::Reasoning {
                id: "r0".into(),
                text: "let me think".into()
            }
        );
        // Text breaks the reasoning block; a later thought starts a new part.
        fold_event_into_parts(&mut parts, &text_delta("Answer"));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ReasoningDelta {
                text: "more".into(),
            },
        );
        assert_eq!(parts.len(), 3);
        assert!(matches!(
            &parts[2],
            MessagePart::Reasoning { id, text } if id == "r2" && text == "more"
        ));
    }

    #[test]
    fn oversized_reasoning_splits_like_text() {
        let big = "x".repeat(MSG_INLINE_MAX + 10);
        let parts = vec![MessagePart::Reasoning {
            id: "r0".into(),
            text: big,
        }];
        let chunks = split_parts(&parts);
        let flat = join_continuations(chunks);
        assert!(flat.len() >= 2, "{}", flat.len());
        assert!(
            flat.iter()
                .all(|p| matches!(p, MessagePart::Reasoning { .. }))
        );
        assert!(flat.iter().all(|p| p.byte_len() <= MSG_INLINE_MAX));
        assert_eq!(flat[1].id(), "r0~1");
    }

    #[test]
    fn generated_image_fold_is_ordered_atomic_and_idempotent() {
        let mut parts = vec![];
        fold_event_into_parts(&mut parts, &text_delta("before"));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "i".into(),
                call: ToolCall::Unknown {
                    name: "Generate image".into(),
                    input: None,
                },
            },
        );
        let event = AgentEvent::GeneratedImage {
            id: "i:image".into(),
            path: "/uploads/i.png".into(),
            name: "generated.png".into(),
            mime_type: "image/png".into(),
        };
        fold_event_into_parts(&mut parts, &event);
        fold_event_into_parts(&mut parts, &text_delta("after"));
        fold_event_into_parts(&mut parts, &event);
        assert_eq!(parts.len(), 4);
        assert!(matches!(&parts[2], MessagePart::Image { id, .. } if id == "i:image"));
        assert_eq!(join_continuations(split_parts(&parts)), parts);
    }

    #[test]
    fn text_deltas_merge_until_broken_by_tool() {
        let mut parts = Vec::new();
        fold_event_into_parts(&mut parts, &text_delta("Hello "));
        fold_event_into_parts(&mut parts, &text_delta("world"));
        assert_eq!(parts.len(), 1);
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "tool-1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
            },
        );
        fold_event_into_parts(&mut parts, &text_delta("after"));
        assert_eq!(parts.len(), 3);
        match &parts[2] {
            MessagePart::Text { text, .. } => assert_eq!(text, "after"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn session_started_resets_accumulator() {
        let mut parts = Vec::new();
        fold_event_into_parts(&mut parts, &text_delta("junk"));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::SessionStarted {
                harness: halterio_proto::HarnessId::Mock,
                model: "m".into(),
                tools: vec![],
                cwd: "/".into(),
                session_id: "s".into(),
                assistant_message_id: "a".into(),
            },
        );
        assert!(parts.is_empty());
    }

    #[test]
    fn tool_call_refresh_is_idempotent() {
        let call = AgentEvent::ToolCall {
            id: "t".into(),
            call: ToolCall::Exec {
                command: "ls".into(),
            },
        };
        let mut once = Vec::new();
        fold_event_into_parts(&mut once, &call);
        let mut twice = once.clone();
        fold_event_into_parts(&mut twice, &call);
        assert_eq!(once, twice);
    }

    #[test]
    fn tool_result_marks_resolution() {
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "t".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t".into(),
                is_error: true,
                output: None,
                diff: None,
            },
        );
        match &parts[0] {
            MessagePart::Tool {
                is_error, resolved, ..
            } => {
                assert!(*is_error);
                assert!(*resolved);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn sanitize_strips_heavy_inputs_and_is_idempotent() {
        let call = ToolCall::WriteFile {
            path: "/x".into(),
            content: Some("secret".into()),
        };
        let clean = sanitize_tool_call(&call);
        assert_eq!(
            clean,
            ToolCall::WriteFile {
                path: "/x".into(),
                content: None
            }
        );
        assert_eq!(sanitize_tool_call(&clean), clean);
    }

    /// A Halterio `create_chat` keeps only the device it asked for, so the
    /// chip can name the computer (mesh M4); the prompt never enters the doc.
    #[test]
    fn sanitize_keeps_only_the_device_of_a_create_chat() {
        let one = ToolCall::Mcp {
            server: "halterio".into(),
            tool: "create_chat".into(),
            input: Some(serde_json::json!({
                "device": " Studio ", "prompt": "secret plan", "worktree": true
            })),
        };
        let clean = sanitize_tool_call(&one);
        let ToolCall::Mcp { input, .. } = &clean else {
            panic!("unexpected {clean:?}")
        };
        assert_eq!(input, &Some(serde_json::json!({"device": "Studio"})));
        assert_eq!(sanitize_tool_call(&clean), clean);

        let many = ToolCall::Mcp {
            server: "halterio".into(),
            tool: "create_chats".into(),
            input: Some(serde_json::json!({"requests": [
                {"device": "Studio", "prompt": "a"},
                {"prompt": "b"},
                {"device": "x".repeat(500), "prompt": "c"},
            ]})),
        };
        let clean = sanitize_tool_call(&many);
        let ToolCall::Mcp { input, .. } = &clean else {
            panic!("unexpected {clean:?}")
        };
        assert_eq!(
            input,
            &Some(serde_json::json!({"requests": [
                {"device": "Studio"},
                {"device": "x".repeat(MAX_CREATE_CHAT_DEVICE_CHARS)},
            ]}))
        );
        assert!(!serde_json::to_string(&clean).unwrap().contains("prompt"));
        assert_eq!(sanitize_tool_call(&clean), clean);

        // No device, another tool or another server: nothing is kept.
        for call in [
            ToolCall::Mcp {
                server: "halterio".into(),
                tool: "create_chat".into(),
                input: Some(serde_json::json!({"prompt": "local"})),
            },
            ToolCall::Mcp {
                server: "halterio".into(),
                tool: "send_message".into(),
                input: Some(serde_json::json!({"device": "Studio", "text": "hi"})),
            },
            ToolCall::Mcp {
                server: "other".into(),
                tool: "create_chat".into(),
                input: Some(serde_json::json!({"device": "Studio"})),
            },
        ] {
            let ToolCall::Mcp { input, .. } = sanitize_tool_call(&call) else {
                unreachable!()
            };
            assert_eq!(input, None);
        }
    }

    /// A page reaches the doc as one `html` part. As tool input it stays in
    /// the host's journal, under every name a harness calls the tool by.
    #[test]
    fn sanitize_drops_a_pages_input_however_the_harness_names_the_tool() {
        let input = serde_json::json!({
            "title": "Latency",
            "html": "<!doctype html><p>a secret</p>",
            "assets": { "logo.png": "docs/logo.png" },
        });
        for tool in ["show_html", "html_preview"] {
            let call = ToolCall::Mcp {
                server: "halterio".into(),
                tool: tool.into(),
                input: Some(input.clone()),
            };
            let clean = sanitize_tool_call(&call);
            assert_eq!(
                clean,
                ToolCall::Mcp {
                    server: "halterio".into(),
                    tool: tool.into(),
                    input: None,
                }
            );
            assert_eq!(sanitize_tool_call(&clean), clean);
            // opencode prefixes the server, and the rest arrive as Unknown.
            for name in [tool.to_owned(), format!("halterio_{tool}")] {
                let clean = sanitize_tool_call(&ToolCall::Unknown {
                    name,
                    input: Some(input.clone()),
                });
                assert_eq!(
                    clean,
                    ToolCall::Unknown {
                        name: tool.into(),
                        input: None,
                    }
                );
                assert_eq!(sanitize_tool_call(&clean), clean);
            }
        }
    }

    /// ACP agents name a call with a display `title`, and `name` survives
    /// sanitizing, so a title that prints the arguments is the input again.
    #[test]
    fn sanitize_drops_a_page_printed_in_a_tool_title() {
        let html = serde_json::json!({ "title": "t", "html": "<p>a secret</p>" });
        for (name, input) in [
            (
                format!("show_html (halterio MCP Server) {html}"),
                Some(html.clone()),
            ),
            (format!("html_preview: {html}"), None),
            // Nothing in it names the tool. Only the shape gives it away.
            (html.to_string(), Some(html.clone())),
            (html.to_string(), None),
            ("Show the report".to_owned(), Some(html.clone())),
        ] {
            let clean = sanitize_tool_call(&ToolCall::Unknown { name, input });
            let ToolCall::Unknown { name, input } = &clean else {
                unreachable!()
            };
            assert!(!name.contains("secret"), "{name}");
            assert!(input.is_none());
            assert_eq!(sanitize_tool_call(&clean), clean);
        }
    }

    #[test]
    fn sanitize_bounds_any_tool_name_but_leaves_a_spawn_its_task() {
        let clean = sanitize_tool_call(&ToolCall::Unknown {
            name: "x".repeat(MAX_UNKNOWN_TOOL_NAME_CHARS + 1),
            input: None,
        });
        let ToolCall::Unknown { name, .. } = &clean else {
            unreachable!()
        };
        assert_eq!(name.chars().count(), MAX_UNKNOWN_TOOL_NAME_CHARS);
        assert_eq!(sanitize_tool_call(&clean), clean);

        let spawn = ToolCall::Unknown {
            name: "Agent: wire up show_html".into(),
            input: Some(serde_json::json!({ "model": "haiku", "prompt": "secret" })),
        };
        let clean = sanitize_tool_call(&spawn);
        assert!(clean.is_subagent_spawn());
        let ToolCall::Unknown { name, .. } = &clean else {
            unreachable!()
        };
        assert_eq!(name, "Agent: wire up show_html");
        assert_eq!(clean.subagent_model(), Some("haiku"));
    }

    /// The fold replaces a page by id rather than adding a second one.
    #[test]
    fn a_page_folds_by_id() {
        let page = |path: &str| AgentEvent::HtmlPage {
            id: "h:1".into(),
            path: path.into(),
            title: "t".into(),
        };
        let mut parts = vec![];
        fold_event_into_parts(&mut parts, &page("/a"));
        fold_event_into_parts(&mut parts, &page("/b"));
        assert_eq!(parts.len(), 1);
        assert!(matches!(&parts[0], MessagePart::HtmlPage { path, .. } if path == "/b"));
        assert_eq!(parts[0].id(), "h:1");
        assert_eq!(parts[0].byte_len(), "h:1".len() + "/b".len() + "t".len());
    }

    /// A spawn keeps the two short identifiers its chip names the child by and
    /// drops the prompt — the whole point of the whitelist. Still a fixpoint.
    #[test]
    fn sanitize_keeps_a_spawns_model_and_drops_its_prompt() {
        let call = ToolCall::Unknown {
            name: "Agent: Explore theme system".into(),
            input: Some(serde_json::json!({
                "description": "Explore theme system",
                "subagent_type": "Explore",
                "model": "haiku",
                "prompt": "a very long private prompt",
            })),
        };
        let clean = sanitize_tool_call(&call);
        assert_eq!(
            clean,
            ToolCall::Unknown {
                name: "Agent: Explore theme system".into(),
                input: Some(serde_json::json!({
                    "model": "haiku",
                    "subagent_type": "Explore",
                })),
            }
        );
        assert_eq!(clean.subagent_model(), Some("haiku"));
        assert_eq!(sanitize_tool_call(&clean), clean);
    }

    /// An ordinary tool's input still goes, even when it happens to carry a
    /// `model` argument — the badge is gated on the spawn genus, not the key.
    #[test]
    fn sanitize_still_strips_a_non_spawn_carrying_a_model_argument() {
        let call = ToolCall::Unknown {
            name: "SomeTool".into(),
            input: Some(serde_json::json!({ "model": "haiku", "prompt": "secret" })),
        };
        assert_eq!(
            sanitize_tool_call(&call),
            ToolCall::Unknown {
                name: "SomeTool".into(),
                input: None,
            }
        );
    }

    /// A spawn that named no model keeps no input at all — `None`, not an
    /// empty object, so the doc gains nothing and the fixpoint is exact.
    #[test]
    fn sanitize_drops_a_spawn_input_that_names_nothing_worth_keeping() {
        let call = ToolCall::Unknown {
            name: "Agent".into(),
            input: Some(serde_json::json!({ "prompt": "secret", "model": "  " })),
        };
        let clean = sanitize_tool_call(&call);
        assert_eq!(
            clean,
            ToolCall::Unknown {
                name: "Agent".into(),
                input: None,
            }
        );
        assert_eq!(clean.subagent_model(), None);
    }

    #[test]
    fn split_and_join_round_trip() {
        let big = "x".repeat(MSG_INLINE_MAX * 2 + 100);
        let parts = vec![
            MessagePart::Text {
                id: "t0".into(),
                text: big.clone(),
            },
            MessagePart::Tool {
                id: "tool-1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
                is_error: false,
                resolved: true,
                output: None,
                diff: None,
                output_ref: None,
                output_bytes: None,
                diff_ref: None,
                diff_stats: None,
                subagent_ref: None,
                subagent_status: None,
                subagent_tail: None,
            },
        ];
        let chunks = split_parts(&parts);
        assert!(
            chunks.len() >= 3,
            "expected >=3 chunks, got {}",
            chunks.len()
        );
        for chunk in &chunks {
            let bytes: usize = chunk.iter().map(|p| p.byte_len()).sum();
            assert!(bytes <= MSG_INLINE_MAX, "chunk over cap: {bytes}");
        }
        let joined = join_continuations(chunks);
        let text: String = joined
            .iter()
            .filter_map(|p| match p {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, big);
        assert!(matches!(joined.last().unwrap(), MessagePart::Tool { .. }));
    }

    #[test]
    fn continuation_ids_are_deterministic() {
        assert_eq!(continuation_id("m1", 1), "m1#c1");
    }

    // ── A1 strip (docs/chat2-sync.md) ───────────────────────────────────────

    #[test]
    fn summarize_inlines_small_outputs_and_marks_big_cuts() {
        assert_eq!(summarize_tool_output(""), None);
        assert_eq!(summarize_tool_output("  \n\t\n"), None);
        assert_eq!(summarize_tool_output("one line"), Some("one line".into()));
        // Small multi-line outputs ride whole — no summary, no "…".
        assert_eq!(
            summarize_tool_output("\n\nfirst real\nsecond"),
            Some("first real\nsecond".into())
        );
        assert_eq!(
            summarize_tool_output("only line\n\n  \n"),
            Some("only line".into())
        );
        // Markdown fences are transport wrapping, never content: stripped
        // even when they'd otherwise be the first line, and a fence-only
        // output is blank.
        assert_eq!(
            summarize_tool_output("```console\nreal content\n```"),
            Some("real content".into())
        );
        assert_eq!(summarize_tool_output("```\n```"), None);
        // Big outputs: first non-empty (post-fence) line + unconditional "…".
        let big = format!("```console\nhead line\n{}\n```", "x".repeat(300));
        assert_eq!(summarize_tool_output(&big), Some("head line…".into()));
        let long = "x".repeat(TOOL_OUTPUT_SUMMARY_MAX + 40);
        let summary = summarize_tool_output(&long).unwrap();
        assert_eq!(summary.chars().count(), TOOL_OUTPUT_SUMMARY_MAX + 1);
        assert!(summary.ends_with('…'));
        // Char-boundary safety on multibyte input.
        let wide = "é".repeat(TOOL_OUTPUT_SUMMARY_MAX + 5);
        let summary = summarize_tool_output(&wide).unwrap();
        assert_eq!(summary.chars().count(), TOOL_OUTPUT_SUMMARY_MAX + 1);
    }

    #[test]
    fn diff_stat_counts_line_changes() {
        let stat = diff_stat(&ToolDiff {
            path: "/w/a.rs".into(),
            old_text: Some("a\nb\nc\n".into()),
            new_text: "a\nB\nc\nd\n".into(),
        });
        assert_eq!(stat.path, "/w/a.rs");
        assert_eq!(stat.additions, 2); // B + d
        assert_eq!(stat.deletions, 1); // b
        // New file: every line is an addition.
        let stat = diff_stat(&ToolDiff {
            path: "/w/new.rs".into(),
            old_text: None,
            new_text: "one\ntwo\n".into(),
        });
        assert_eq!((stat.additions, stat.deletions), (2, 0));
    }

    #[test]
    fn fold_strips_output_to_summary_and_diff_to_stats() {
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "t".into(),
                call: ToolCall::Exec {
                    command: "cargo test".into(),
                },
            },
        );
        let full = "running 42 tests\n".repeat(300); // ~5KB, was 4KB inline pre-strip
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t".into(),
                is_error: false,
                output: Some(full.clone()),
                diff: Some(ToolDiff {
                    path: "/w/a.rs".into(),
                    old_text: Some("a\n".into()),
                    new_text: "b\n".into(),
                }),
            },
        );
        match &parts[0] {
            MessagePart::Tool {
                output,
                output_bytes,
                diff,
                diff_stats,
                ..
            } => {
                // One-liner chips: outputs never enter the doc at all
                // (journal-only); diff text neither — stats survive.
                assert_eq!(output.as_deref(), None);
                assert_eq!(*output_bytes, None);
                assert!(diff.is_none(), "inline diff text must not enter the doc");
                let stats = diff_stats.as_ref().unwrap();
                assert_eq!(stats.len(), 1);
                assert_eq!((stats[0].additions, stats[0].deletions), (1, 1));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn sidecar_refs_stamp_once_and_only_where_content_exists() {
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
            },
        );
        // Unresolved: no refs yet.
        apply_sidecar_refs("chat-9", &mut parts);
        assert!(matches!(
            &parts[0],
            MessagePart::Tool {
                output_ref: None,
                diff_ref: None,
                ..
            }
        ));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t1".into(),
                is_error: false,
                output: Some("hello".into()),
                diff: Some(ToolDiff {
                    path: "/w/a".into(),
                    old_text: None,
                    new_text: "x\n".into(),
                }),
            },
        );
        apply_sidecar_refs("chat-9", &mut parts);
        apply_sidecar_refs("chat-9", &mut parts); // idempotent
        match &parts[0] {
            MessagePart::Tool {
                output_ref,
                diff_ref,
                ..
            } => {
                // One-liner fold: outputs never reach the doc, so there is
                // no output content to key even after resolution; diff
                // STATS exist, so the diff ref still stamps.
                assert_eq!(output_ref.as_deref(), None);
                assert_eq!(diff_ref.as_deref(), Some("chat-9/t1.diff"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn subagent_events_refresh_the_spawn_chip_in_place() {
        use halterio_proto::DoneStatus;
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "toolu_sub".into(),
                call: ToolCall::Unknown {
                    name: "Agent".into(),
                    input: None,
                },
            },
        );
        // Tagged traffic marks the chip running — and ONLY that: the tail
        // stays untouched (per-delta chip rewrites polluted the parent doc).
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Subagent {
                parent_tool_use_id: "toolu_sub".into(),
                event: Box::new(AgentEvent::TextDelta {
                    text: "scanning\nfound 3 issues".into(),
                }),
            },
        );
        match &parts[0] {
            MessagePart::Tool {
                subagent_status,
                subagent_tail,
                ..
            } => {
                assert_eq!(*subagent_status, Some(SubagentStatus::Running));
                assert_eq!(*subagent_tail, None);
            }
            other => panic!("{other:?}"),
        }
        // A tagged Done is terminal; later traffic must not regress it.
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Subagent {
                parent_tool_use_id: "toolu_sub".into(),
                event: Box::new(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                }),
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Subagent {
                parent_tool_use_id: "toolu_sub".into(),
                event: Box::new(AgentEvent::TextDelta {
                    text: "late flush".into(),
                }),
            },
        );
        match &parts[0] {
            MessagePart::Tool {
                subagent_status, ..
            } => assert_eq!(*subagent_status, Some(SubagentStatus::Done)),
            other => panic!("{other:?}"),
        }
        // A confirmed follow-up can reopen the same chip without user text.
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Subagent {
                parent_tool_use_id: "toolu_sub".into(),
                event: Box::new(AgentEvent::Steered {
                    assistant_message_id: None,
                    next_assistant_message_id: None,
                }),
            },
        );
        assert!(matches!(
            &parts[0],
            MessagePart::Tool {
                subagent_status: Some(SubagentStatus::Running),
                ..
            }
        ));
        // Content never leaked into the parent parts.
        assert_eq!(parts.len(), 1);
    }

    #[test]
    fn subagent_events_never_decorate_a_non_spawn_chip() {
        // Mis-keyed tagged traffic (claude's background shells settled
        // through the subagent subtype, 2026-08-20) must not stamp lifecycle
        // onto an ordinary tool chip — the genus gate is the CALL.
        use halterio_proto::DoneStatus;
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "toolu_bash".into(),
                call: ToolCall::Exec {
                    command: "git clone …".into(),
                },
            },
        );
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::Subagent {
                parent_tool_use_id: "toolu_bash".into(),
                event: Box::new(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                }),
            },
        );
        match &parts[0] {
            MessagePart::Tool {
                subagent_status, ..
            } => assert_eq!(*subagent_status, None),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn sidecar_payload_carries_full_texts() {
        assert_eq!(
            sidecar_payload(&AgentEvent::TextDelta { text: "x".into() }),
            None
        );
        assert_eq!(
            sidecar_payload(&AgentEvent::ToolResult {
                id: "t".into(),
                is_error: false,
                output: Some("   \n".into()),
                diff: None,
            }),
            None,
            "blank output uploads nothing"
        );
        let payload = sidecar_payload(&AgentEvent::ToolResult {
            id: "t".into(),
            is_error: true,
            output: Some("full output".into()),
            diff: None,
        })
        .unwrap();
        assert_eq!(payload.part_id, "t");
        assert_eq!(payload.output.as_deref(), Some("full output"));
    }
    #[test]
    fn a_sandbox_run_keeps_its_command_and_never_its_env() {
        let call = ToolCall::Mcp {
            server: "halterio".into(),
            tool: "sandbox_run".into(),
            input: Some(serde_json::json!({
                "command": "  cargo test  ", "cwd": "crates/x", "background": true,
                "needs": {"cores": 8, "memory_gb": 16, "gpu": false, "note": "x"},
                "env": {"NPM_TOKEN": "secret"}, "timeout_secs": 900, "sandbox": "shard-2"
            })),
        };
        let kept = sanitize_tool_call(&call);
        let ToolCall::Mcp { input, .. } = &kept else { panic!("{kept:?}") };
        assert_eq!(
            input.as_ref().unwrap(),
            &serde_json::json!({
                "command": "cargo test", "cwd": "crates/x", "background": true,
                "sandbox": "shard-2",
                "needs": {"cores": 8, "memory_gb": 16, "gpu": false}
            })
        );
        assert_eq!(sanitize_tool_call(&kept), kept, "a fixpoint");
        let other = ToolCall::Mcp {
            server: "other".into(),
            tool: "sandbox_run".into(),
            input: Some(serde_json::json!({ "command": "x" })),
        };
        let ToolCall::Mcp { input, .. } = sanitize_tool_call(&other) else { unreachable!() };
        assert_eq!(input, None);
    }

    #[test]
    fn a_terminal_run_keeps_its_command_name_and_cwd_and_never_its_env() {
        let mcp = |tool: &str, input: serde_json::Value| ToolCall::Mcp {
            server: "halterio".into(),
            tool: tool.into(),
            input: Some(input),
        };
        let input = |call: &ToolCall| match call {
            ToolCall::Mcp { input, .. } => input.clone(),
            other => panic!("{other:?}"),
        };
        let run = mcp(
            "terminal_run",
            serde_json::json!({
                "command": "  pnpm dev  ", "name": " web\n server ", "cwd": "apps/web",
                "shell": "powerShell", "env": {"API_TOKEN": "secret"},
                "wait_for": "ready", "wait_secs": 20
            }),
        );
        let kept = sanitize_tool_call(&run);
        assert_eq!(
            input(&kept).unwrap(),
            serde_json::json!({ "command": "pnpm dev", "name": "web server", "cwd": "apps/web" })
        );
        assert_eq!(sanitize_tool_call(&kept), kept, "a fixpoint");
        let long = mcp("terminal_run", serde_json::json!({ "command": "x".repeat(900) }));
        let long = input(&sanitize_tool_call(&long)).unwrap();
        assert_eq!(long["command"].as_str().unwrap().len(), 500);
        let blank = mcp("terminal_run", serde_json::json!({ "command": " " }));
        assert_eq!(input(&sanitize_tool_call(&blank)), None);

        for tool in ["terminal_output", "terminal_stop"] {
            let call = mcp(
                tool,
                serde_json::json!({ "terminal": "web", "offset": 4, "wait_for": "x" }),
            );
            let kept = sanitize_tool_call(&call);
            assert_eq!(input(&kept).unwrap(), serde_json::json!({ "terminal": "web" }));
            assert_eq!(sanitize_tool_call(&kept), kept, "a fixpoint");
        }
        let list = mcp("terminal_list", serde_json::json!({}));
        assert_eq!(input(&sanitize_tool_call(&list)), None);
        let elsewhere = ToolCall::Mcp {
            server: "other".into(),
            tool: "terminal_run".into(),
            input: Some(serde_json::json!({ "command": "x" })),
        };
        assert_eq!(input(&sanitize_tool_call(&elsewhere)), None);
    }
}
