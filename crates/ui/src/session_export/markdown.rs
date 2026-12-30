//! The Markdown transcript: a header, then the messages in order.
//!
//! Message bodies are the text the transcript's Copy action puts on the
//! clipboard: a user message as its row shows it (attachment refs and folded
//! context lifted out, file mentions as their chip names), an assistant reply's
//! text parts as written, which are already Markdown. A tool call is one line,
//! the chip's label and target, with what it holds folded in `<details>`;
//! thinking is folded the same way.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use halterio_doc::{MessagePart, MessageRole, ResultStatus, SessionMessageEntry};
use halterio_proto::{TodoStatus, ToolCall};

use super::ExportHeader;
use crate::attachments::UserImageAttachment;
use crate::badges::MessageBadge;
use crate::transcript::{RowKind, rows_for_entry, tool_chip_content};

/// Lines of a tool's output kept in the transcript; the rest is counted.
pub(super) const OUTPUT_MAX_LINES: usize = 40;
/// Characters of a tool's output kept, for output with very long lines.
pub(super) const OUTPUT_MAX_CHARS: usize = 4_000;
/// Diff lines kept per edit.
const DIFF_MAX_LINES: usize = 80;

/// How the transcript refers to the session's images and files.
pub enum AttachmentLinks<'a> {
    /// A lone Markdown file: they're named, not linked.
    Named,
    /// Inside the ZIP: doc path → name in `attachments/` for each one that
    /// was fetched. The others are named and marked as missing.
    Archive(&'a HashMap<String, String>),
}

/// A user message as its transcript row shows it.
pub(super) struct UserMessage {
    pub text: String,
    pub attachments: Arc<Vec<UserImageAttachment>>,
    pub badges: Arc<Vec<MessageBadge>>,
}

/// The user row [`rows_for_entry`] builds for `entry`: the same parsing the
/// transcript and its Copy action use.
pub(super) fn user_message(entry: &SessionMessageEntry) -> UserMessage {
    let rows = rows_for_entry(entry, false, false, &mut |_, text| {
        Arc::new(crate::markdown::parser::parse_full(text))
    });
    for row in rows {
        if let RowKind::User {
            text,
            attachments,
            badges,
            ..
        } = row.kind
        {
            return UserMessage {
                text: text.to_string(),
                attachments,
                badges,
            };
        }
    }
    UserMessage {
        text: String::new(),
        attachments: Arc::default(),
        badges: Arc::default(),
    }
}

/// The whole transcript.
pub fn render_markdown(
    header: &ExportHeader,
    entries: &[SessionMessageEntry],
    links: &AttachmentLinks<'_>,
) -> String {
    let mut out = String::with_capacity(entries.len() * 512 + 1024);
    write_header(&mut out, header);
    // The agent named on replies: the session's, then whatever a provider
    // switch moved it to.
    let mut agent = header.agent.clone();
    for entry in entries {
        let mut body = String::new();
        match entry.role {
            MessageRole::User => write_user(&mut body, entry, links),
            MessageRole::Assistant | MessageRole::System => {
                write_parts(&mut body, entry, links, &mut agent)
            }
        }
        let body = body.trim();
        if body.is_empty() {
            continue;
        }
        // Seams and the handoff card stand between the turns, unheaded, as
        // the transcript draws them.
        if entry.role == MessageRole::System {
            out.push_str(body);
            out.push_str("\n\n");
            continue;
        }
        let who = match entry.role {
            MessageRole::User => "You".to_owned(),
            _ => agent.clone().unwrap_or_else(|| "Agent".to_owned()),
        };
        out.push_str("## ");
        out.push_str(&who);
        if let Some(at) = header.format_time_ms(entry.created_at) {
            out.push_str(" · ");
            out.push_str(&at);
        }
        out.push_str("\n\n");
        out.push_str(body);
        out.push_str("\n\n");
    }
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    out.push('\n');
    out
}

fn write_header(out: &mut String, header: &ExportHeader) {
    let title = single_line_or(&header.title, "Untitled session");
    let _ = writeln!(out, "# {}\n", escape_inline(&title));
    let mut rows: Vec<(&str, String)> = Vec::new();
    if let Some(project) = &header.project {
        rows.push(("Project", escape_cell(project)));
    }
    if let Some(branch) = &header.branch {
        rows.push(("Branch", code_span(branch)));
    }
    if let Some(device) = &header.device {
        rows.push(("Computer", escape_cell(device)));
    }
    match (&header.agent, &header.model) {
        (Some(agent), Some(model)) => rows.push((
            "Agent",
            format!("{} · {}", escape_cell(agent), code_span(model)),
        )),
        (Some(agent), None) => rows.push(("Agent", escape_cell(agent))),
        (None, Some(model)) => rows.push(("Model", code_span(model))),
        (None, None) => {}
    }
    if let Some(at) = header.created_at {
        rows.push(("Started", header.format_time(at)));
    }
    if let Some(at) = header.last_activity_at {
        rows.push(("Last activity", header.format_time(at)));
    }
    if let Some(pr) = &header.pull_request {
        rows.push((
            "Pull request",
            format!(
                "[#{} {}]({}) ({})",
                pr.number,
                escape_link_text(&halterio_proto::view::single_line(&pr.title)).replace('|', "\\|"),
                pr.url,
                pr.state
            ),
        ));
    }
    rows.push((
        "Exported",
        format!(
            "{} (times are UTC{})",
            header.format_time(header.exported_at),
            header.utc_offset
        ),
    ));
    out.push_str("| | |\n| --- | --- |\n");
    for (label, value) in rows {
        let _ = writeln!(out, "| {label} | {value} |");
    }
    out.push('\n');
    if !header.related_sessions.is_empty() {
        out.push_str("Side chats and child sessions, not included in this export:\n\n");
        for title in &header.related_sessions {
            let title = single_line_or(title, "Untitled session");
            let _ = writeln!(out, "- “{}”", escape_inline(&title));
        }
        out.push('\n');
    }
    out.push_str("---\n\n");
}

fn write_user(out: &mut String, entry: &SessionMessageEntry, links: &AttachmentLinks<'_>) {
    let message = user_message(entry);
    if !message.text.trim().is_empty() {
        out.push_str(message.text.trim_end());
        out.push_str("\n\n");
    }
    for badge in message.badges.iter() {
        let _ = writeln!(out, "> **{}**", escape_inline(&badge.label));
        for detail in &badge.details {
            let mut line = format!("> - {}", code_span(&detail.location));
            if let Some(tag) = &detail.tag {
                let _ = write!(line, " ({})", escape_inline(tag));
            }
            if !detail.body.trim().is_empty() {
                let _ = write!(line, ": {}", single_line_or(&detail.body, ""));
            }
            out.push_str(&line);
            out.push('\n');
        }
        out.push('\n');
    }
    for attachment in message.attachments.iter() {
        let image = crate::attachments::is_image_path(&attachment.path);
        let name = halterio_proto::attachment_mentions::attachment_display_name(&attachment.name);
        write_attachment(out, &attachment.path, name, image, links);
    }
}

fn write_attachment(
    out: &mut String,
    path: &str,
    name: &str,
    image: bool,
    links: &AttachmentLinks<'_>,
) {
    let kind = if image { "Image" } else { "File" };
    let shown = escape_link_text(&single_line_or(name, "attachment"));
    match links {
        AttachmentLinks::Archive(files) => match files.get(path) {
            Some(file) => {
                let target = format!("attachments/{}", percent_encode_path(file));
                if image {
                    let _ = writeln!(out, "![{shown}]({target})\n");
                } else {
                    let _ = writeln!(out, "{kind}: [{shown}]({target})\n");
                }
            }
            None => {
                let _ = writeln!(out, "*{kind}: {shown} (not included, see README.txt)*\n");
            }
        },
        AttachmentLinks::Named => {
            let _ = writeln!(out, "*{kind}: {shown}*\n");
        }
    }
}

fn write_parts(
    out: &mut String,
    entry: &SessionMessageEntry,
    links: &AttachmentLinks<'_>,
    agent: &mut Option<String>,
) {
    for part in &entry.parts {
        match part {
            MessagePart::Text { text, .. } => {
                if text.trim().is_empty() {
                    continue;
                }
                out.push_str(text.trim_end());
                out.push_str("\n\n");
            }
            MessagePart::Reasoning { text, .. } => {
                if text.trim().is_empty() {
                    continue;
                }
                write_folded(out, "Thought process", text.trim());
            }
            MessagePart::Tool {
                call,
                is_error,
                output,
                diff,
                diff_stats,
                ..
            } => write_tool(
                out,
                call,
                *is_error,
                output.as_deref(),
                diff.as_ref(),
                diff_stats.as_deref(),
            ),
            MessagePart::Image { path, name, .. } => write_attachment(out, path, name, true, links),
            MessagePart::Visual { title, .. } => {
                let _ = writeln!(
                    out,
                    "*Visual: {}*\n",
                    escape_inline(&single_line_or(title, "untitled"))
                );
            }
            MessagePart::HtmlPage { title, .. } => {
                let _ = writeln!(
                    out,
                    "*Page: {}*\n",
                    escape_inline(&single_line_or(title, "untitled"))
                );
            }
            MessagePart::Input {
                questions,
                resolved,
                ..
            } => {
                for question in questions {
                    let header = single_line_or(&question.header, "Question");
                    let state = if *resolved {
                        "answered"
                    } else {
                        "not answered"
                    };
                    let _ = writeln!(out, "**{}** ({state})\n", escape_inline(&header));
                    if !question.question.trim().is_empty() {
                        quote(out, question.question.trim());
                    }
                    for option in &question.options {
                        let _ = writeln!(out, "- {}", escape_inline(&single_line_or(option, "")));
                    }
                    if !question.options.is_empty() {
                        out.push('\n');
                    }
                }
            }
            MessagePart::Error { message, .. } => {
                let mut text = String::from("**Error:** ");
                text.push_str(message.trim());
                quote(out, &text);
            }
            MessagePart::Fork {
                source_title, seam, ..
            } => {
                let copy = crate::fork_marker::copy(source_title, seam.as_ref());
                out.push_str("---\n\n");
                let _ = writeln!(out, "*{}: {}*\n", escape_inline(&copy.caption), escape_inline(&copy.title));
                if let Some(note) = copy.note {
                    let _ = writeln!(out, "*{}*\n", escape_inline(&note));
                }
            }
            MessagePart::Waiting {
                on, link, ended, ..
            } => {
                if !*ended {
                    let on = escape_inline(on);
                    match link {
                        Some(link) => {
                            let _ = writeln!(out, "*Waiting on {on}* ({link})\n");
                        }
                        None => {
                            let _ = writeln!(out, "*Waiting on {on}*\n");
                        }
                    }
                }
            }
            // What the agent asked with a dialog. The answer is the person's
            // next message, so its end says only when there is none.
            MessagePart::Dialog { dialog, .. } => {
                let _ = writeln!(out, "*Asked: {}*\n", escape_inline(&dialog.title));
            }
            MessagePart::DialogDone { outcome, .. } => {
                if *outcome == halterio_proto::dialogs::DialogOutcome::Withdrawn {
                    out.push_str("*Took the question back*\n\n");
                }
            }
            // A bug's proposal of another bug: the card's line, its purpose
            // under it.
            MessagePart::HiveProposal { name, purpose, .. } => {
                let _ = writeln!(out, "*Proposed a new bug: {}*\n", escape_inline(name));
                if let Some(purpose) = purpose.as_deref().filter(|p| !p.trim().is_empty()) {
                    let _ = writeln!(out, "{}\n", escape_inline(purpose));
                }
            }
            MessagePart::Switch { from, to, .. } => {
                out.push_str("---\n\n");
                let _ = writeln!(
                    out,
                    "*Switched from {} to {}*\n",
                    escape_inline(from),
                    escape_inline(to)
                );
                if !to.trim().is_empty() {
                    *agent = Some(to.clone());
                }
            }
            MessagePart::Result {
                status,
                summary,
                artifacts,
                ..
            } => {
                let status = match status {
                    ResultStatus::Done => "done",
                    ResultStatus::Blocked => "blocked",
                    ResultStatus::Failed => "failed",
                };
                let _ = writeln!(out, "**Result: {status}**\n");
                if !summary.trim().is_empty() {
                    out.push_str(summary.trim());
                    out.push_str("\n\n");
                }
                let mut facts = Vec::new();
                if let Some(branch) = &artifacts.branch {
                    facts.push(format!("- Branch: {}", code_span(branch)));
                }
                if let Some(url) = &artifacts.pr_url {
                    facts.push(format!("- Pull request: {url}"));
                }
                for file in &artifacts.files {
                    facts.push(format!("- File: {}", code_span(file)));
                }
                if let Some(notes) = &artifacts.notes {
                    facts.push(format!("- Notes: {}", single_line_or(notes, "")));
                }
                if !facts.is_empty() {
                    out.push_str(&facts.join("\n"));
                    out.push_str("\n\n");
                }
            }
            MessagePart::Handoff {
                from, to, brief, ..
            } => {
                let _ = writeln!(
                    out,
                    "**Handoff brief** ({} → {})\n",
                    escape_inline(from),
                    escape_inline(to)
                );
                if !brief.goal.trim().is_empty() {
                    let _ = writeln!(out, "Goal: {}\n", brief.goal.trim());
                }
                match &brief.summary {
                    Some(summary) if !summary.trim().is_empty() => {
                        out.push_str(summary.trim());
                        out.push_str("\n\n");
                    }
                    _ => out.push_str("*Built from the transcript alone.*\n\n"),
                }
                if !brief.files.is_empty() {
                    out.push_str("Files:\n\n");
                    for file in &brief.files {
                        let _ = writeln!(out, "- {}", code_span(file));
                    }
                    if brief.more_files > 0 {
                        let _ = writeln!(out, "- and {} more", brief.more_files);
                    }
                    out.push('\n');
                }
                if let Some(stat) = brief.diff_stat.as_deref().filter(|s| !s.trim().is_empty()) {
                    write_fenced(out, "text", stat.trim_end());
                }
                if !brief.open_questions.is_empty() {
                    out.push_str("Open questions:\n\n");
                    for question in &brief.open_questions {
                        let _ = writeln!(out, "- {}", single_line_or(question, ""));
                    }
                    out.push('\n');
                }
            }
        }
    }
}

/// One tool call: the chip's label and target as the summary line, and what
/// the doc holds about it folded under it.
fn write_tool(
    out: &mut String,
    call: &ToolCall,
    is_error: bool,
    output: Option<&str>,
    diff: Option<&halterio_proto::ToolDiff>,
    diff_stats: Option<&[halterio_doc::ToolDiffStat]>,
) {
    // A program the agent started (DAN-113) reads as its transcript row.
    let (label, target) = match crate::chat_programs::model::export_title(call, is_error) {
        Some((label, target)) => (std::borrow::Cow::Owned(label), target),
        None => {
            let (label, target) = tool_chip_content(call);
            (std::borrow::Cow::Borrowed(label), target)
        }
    };
    let mut summary = format!("<b>{}</b>", escape_html(&label));
    if !target.is_empty() {
        let _ = write!(summary, " <code>{}</code>", escape_html(&target));
    }
    if is_error {
        summary.push_str(" (failed)");
    }
    let mut body = String::new();
    write_call_input(&mut body, call, &target);
    if let Some(diff) = diff {
        write_diff(&mut body, diff);
    } else if let Some(stats) = diff_stats.filter(|stats| !stats.is_empty()) {
        for stat in stats {
            let _ = writeln!(
                body,
                "- {} +{} −{}",
                code_span(&stat.path),
                stat.additions,
                stat.deletions
            );
        }
        body.push('\n');
    }
    if let Some(output) = output.filter(|output| !output.trim().is_empty()) {
        write_output(&mut body, output);
    }
    let body = body.trim();
    if body.is_empty() {
        let _ = writeln!(out, "<p>{summary}</p>\n");
    } else {
        let _ = writeln!(
            out,
            "<details>\n<summary>{summary}</summary>\n\n{body}\n\n</details>\n"
        );
    }
}

/// The parts of a call its one-line target leaves out: a plan, a todo list,
/// a long command, an MCP tool's input.
fn write_call_input(out: &mut String, call: &ToolCall, target: &str) {
    match call {
        ToolCall::Todo { items } => {
            for item in items {
                let text = single_line_or(&item.text, "");
                let _ = match item.status() {
                    TodoStatus::Completed => writeln!(out, "- [x] {text}"),
                    TodoStatus::InProgress => writeln!(out, "- [ ] {text} (in progress)"),
                    TodoStatus::Pending => writeln!(out, "- [ ] {text}"),
                };
            }
            out.push('\n');
        }
        ToolCall::Unknown {
            input: Some(input), ..
        }
        | ToolCall::Mcp {
            input: Some(input), ..
        } => {
            // A proposed plan (Claude's ExitPlanMode) is Markdown: show it as
            // written rather than as an escaped JSON string.
            if let Some(plan) = input.get("plan").and_then(|plan| plan.as_str()) {
                out.push_str(plan.trim());
                out.push_str("\n\n");
                return;
            }
            if input.as_object().is_some_and(|map| map.is_empty()) {
                return;
            }
            let json = serde_json::to_string_pretty(input).unwrap_or_default();
            write_fenced(out, "json", &json);
        }
        ToolCall::Exec { command } if command.trim() != target => {
            write_fenced(out, "sh", command.trim_end());
        }
        ToolCall::WriteFile {
            content: Some(content),
            ..
        } => write_capped(out, content),
        ToolCall::WebFetch {
            prompt: Some(prompt),
            ..
        } => {
            quote(out, prompt.trim());
        }
        _ => {}
    }
}

fn write_diff(out: &mut String, diff: &halterio_proto::ToolDiff) {
    let file = crate::transcript::diff_to_file(diff);
    let mut text = String::new();
    let mut lines = 0usize;
    let mut cut = 0usize;
    for hunk in &file.hunks {
        for line in std::iter::once(None).chain(hunk.lines.iter().map(Some)) {
            if lines >= DIFF_MAX_LINES {
                cut += 1;
                continue;
            }
            lines += 1;
            match line {
                None => text.push_str(&hunk.header),
                Some(line) => {
                    text.push(match line.kind {
                        crate::changes::LineKind::Add => '+',
                        crate::changes::LineKind::Del => '-',
                        crate::changes::LineKind::Context => ' ',
                        crate::changes::LineKind::Meta => '\\',
                    });
                    text.push_str(&line.text);
                }
            }
            text.push('\n');
        }
    }
    if text.trim().is_empty() {
        return;
    }
    write_fenced(out, "diff", text.trim_end());
    if cut > 0 {
        let _ = writeln!(out, "*… {cut} more diff lines*\n");
    }
}

fn write_output(out: &mut String, output: &str) {
    write_capped(out, output);
}

/// `text` in a fence, cut at [`OUTPUT_MAX_LINES`] lines or
/// [`OUTPUT_MAX_CHARS`] characters, with what was cut counted under it.
fn write_capped(out: &mut String, text: &str) {
    let text = text.trim_end();
    let total_lines = text.lines().count();
    let mut kept = String::new();
    let mut kept_lines = 0usize;
    let mut chars = 0usize;
    for line in text.lines() {
        if kept_lines == OUTPUT_MAX_LINES {
            break;
        }
        let room = OUTPUT_MAX_CHARS.saturating_sub(chars);
        if room == 0 {
            break;
        }
        let count = line.chars().count();
        if count > room {
            kept.extend(line.chars().take(room));
            kept.push('…');
            kept.push('\n');
            kept_lines += 1;
            break;
        }
        kept.push_str(line);
        kept.push('\n');
        chars += count + 1;
        kept_lines += 1;
    }
    write_fenced(out, "text", kept.trim_end());
    let cut = total_lines.saturating_sub(kept_lines);
    if cut > 0 {
        let noun = if cut == 1 { "line" } else { "lines" };
        let _ = writeln!(out, "*… {cut} more {noun}*\n");
    }
}

fn write_folded(out: &mut String, summary: &str, body: &str) {
    let _ = writeln!(
        out,
        "<details>\n<summary>{}</summary>\n\n{body}\n\n</details>\n",
        escape_html(summary)
    );
}

/// A fenced code block whose fence is longer than any run of backticks in
/// `text`, so the text can't close it.
fn write_fenced(out: &mut String, info: &str, text: &str) {
    let longest = longest_run(text, '`');
    let fence = "`".repeat(longest.max(2) + 1);
    let _ = writeln!(out, "{fence}{info}\n{text}\n{fence}\n");
}

fn quote(out: &mut String, text: &str) {
    for line in text.lines() {
        if line.trim().is_empty() {
            out.push_str(">\n");
        } else {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn longest_run(text: &str, ch: char) -> usize {
    let (mut best, mut run) = (0, 0);
    for c in text.chars() {
        if c == ch {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }
    best
}

/// An inline code span that holds any text (CommonMark: a longer fence, and
/// padding when the text starts or ends with a backtick).
fn code_span(text: &str) -> String {
    let text = halterio_proto::view::single_line(text);
    let fence = "`".repeat(longest_run(&text, '`') + 1);
    if text.starts_with('`') || text.ends_with('`') {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

fn single_line_or(text: &str, fallback: &str) -> String {
    let line = halterio_proto::view::single_line(text);
    if line.is_empty() {
        fallback.to_owned()
    } else {
        line
    }
}

/// Text that must not turn into Markdown markup or HTML.
fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '|'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_cell(text: &str) -> String {
    escape_inline(&halterio_proto::view::single_line(text))
}

fn escape_link_text(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A file name as a relative link target: spaces and the few characters a
/// Markdown link target can't hold, percent-encoded.
fn percent_encode_path(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}
