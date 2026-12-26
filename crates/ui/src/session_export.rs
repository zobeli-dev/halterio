//! Export a session (IM7, docs/IMPROVEMENTS.md): its main conversation as one
//! Markdown transcript, or a ZIP with that transcript, the session's document
//! model as JSON and the images and files it holds.
//!
//! Everything here is pure and runs off the main thread. It reads the session
//! doc's entries (like Find in chat, [`crate::transcript::find`]), never the
//! rows on screen, so a long session exports completely. The shell side (menu
//! row, format dialog, save panel, fetching attachments, the toast) is in
//! `shell::session_export`.
//!
//! A `request_secret` value never enters a session doc
//! (docs/design/secret-requests.md), and the export reads nothing else, so it
//! can't contain one. No other redaction is done.

mod archive;
mod markdown;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use chrono::{DateTime, FixedOffset, Utc};
use halterio_doc::{MessagePart, MessageRole, SessionMessageEntry};

pub use archive::{FetchedAttachment, build_zip};
pub use markdown::{AttachmentLinks, render_markdown};

/// What the save dialog writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    /// `.md`: one readable transcript.
    #[default]
    Markdown,
    /// `.zip`: `transcript.md`, `session.json` and `attachments/`.
    Zip,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Zip => "zip",
        }
    }

    /// The format a chosen file name asks for: its extension wins over the
    /// choice made before the save panel opened.
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension.to_ascii_lowercase().as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "zip" => Some(Self::Zip),
            _ => None,
        }
    }
}

/// The pull request attached to the session, for the header.
#[derive(Debug, Clone, PartialEq)]
pub struct PullRequestInfo {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// "open", "merged", "closed", "draft".
    pub state: String,
}

/// What the header says about the session. Built on the main thread from the
/// app's state; everything else comes from the doc.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportHeader {
    pub title: String,
    pub project: Option<String>,
    pub branch: Option<String>,
    /// The computer the session runs on, when it isn't this one.
    pub device: Option<String>,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub last_activity_at: Option<DateTime<Utc>>,
    pub pull_request: Option<PullRequestInfo>,
    /// Titles of the side chats and child sessions, named but not included.
    pub related_sessions: Vec<String>,
    pub exported_at: DateTime<Utc>,
    /// The offset dates are written in (the viewer's local one).
    pub utc_offset: FixedOffset,
}

impl ExportHeader {
    pub(crate) fn format_time(&self, at: DateTime<Utc>) -> String {
        at.with_timezone(&self.utc_offset)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    }

    fn format_time_ms(&self, ms: i64) -> Option<String> {
        DateTime::from_timestamp_millis(ms).map(|at| self.format_time(at))
    }
}

/// One image or file the session holds, to put in the ZIP's `attachments/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentRef {
    /// The path the doc names it by (on its device).
    pub path: String,
    /// The devices that may hold it, in the order to ask them.
    pub devices: Vec<String>,
    /// The name the transcript shows.
    pub name: String,
    /// Its name inside `attachments/`, unique in the archive.
    pub file_name: String,
}

/// The images and files the session's messages hold, in transcript order and
/// each once: user attachments and generated images.
pub fn collect_attachments(
    entries: &[SessionMessageEntry],
    session_device: &str,
) -> Vec<AttachmentRef> {
    let mut out: Vec<AttachmentRef> = Vec::new();
    let mut taken: HashMap<String, usize> = HashMap::new();
    let mut push = |path: &str, name: &str, owner: &str, out: &mut Vec<AttachmentRef>| {
        if path.is_empty() || out.iter().any(|known| known.path == path) {
            return;
        }
        let mut devices = Vec::new();
        for device in [owner, session_device] {
            if !device.is_empty() && !devices.iter().any(|known| known == device) {
                devices.push(device.to_owned());
            }
        }
        out.push(AttachmentRef {
            path: path.to_owned(),
            devices,
            name: name.to_owned(),
            file_name: unique_file_name(name, &mut taken),
        });
    };
    for entry in entries {
        if entry.role == MessageRole::User {
            for attachment in markdown::user_message(entry).attachments.iter() {
                // Uploads carry an 8-hex prefix the transcript doesn't show.
                let name =
                    halterio_proto::attachment_mentions::attachment_display_name(&attachment.name);
                push(&attachment.path, name, &entry.device_id, &mut out);
            }
            continue;
        }
        for part in &entry.parts {
            if let MessagePart::Image { path, name, .. } = part {
                push(path, name, &entry.device_id, &mut out);
            }
        }
    }
    out
}

/// `name` made safe inside the archive, with ` (2)` and so on for repeats.
fn unique_file_name(name: &str, taken: &mut HashMap<String, usize>) -> String {
    let clean = safe_name(name, 120);
    let clean = if clean.is_empty() {
        "attachment".to_owned()
    } else {
        clean
    };
    let key = clean.to_lowercase();
    let count = taken.entry(key).or_insert(0);
    *count += 1;
    if *count == 1 {
        return clean;
    }
    match clean.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({count}).{ext}"),
        _ => format!("{clean} ({count})"),
    }
}

/// `text` with the characters file systems refuse (or that read as a path)
/// turned into spaces, runs of white space collapsed, leading dots dropped,
/// and cut to `max` characters.
fn safe_name(text: &str, max: usize) -> String {
    let replaced: String = text
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_start_matches('.').trim();
    let cut: String = trimmed.chars().take(max).collect();
    cut.trim_end_matches(['.', ' ']).to_owned()
}

/// The save panel's suggested name: the title made safe for a file name, and
/// the date (`Fix login flow 2026-11-14.md`).
pub fn default_file_name(title: &str, date: DateTime<FixedOffset>, format: ExportFormat) -> String {
    let stem = safe_name(title, 80);
    let stem = if stem.is_empty() {
        "Session".to_owned()
    } else {
        stem
    };
    format!("{stem} {}.{}", date.format("%Y-%m-%d"), format.extension())
}

/// `session.json`: the registry row and the document's messages, as the app
/// holds them.
pub fn session_json(
    session: Option<&halterio_proto::Chat>,
    entries: &[SessionMessageEntry],
    exported_at: DateTime<Utc>,
) -> serde_json::Result<Vec<u8>> {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct SessionJson<'a> {
        format: &'static str,
        exported_at: DateTime<Utc>,
        #[serde(skip_serializing_if = "Option::is_none")]
        session: Option<&'a halterio_proto::Chat>,
        messages: &'a [SessionMessageEntry],
    }
    serde_json::to_vec_pretty(&SessionJson {
        format: "halterio-session-export/1",
        exported_at,
        session,
        messages: entries,
    })
}
