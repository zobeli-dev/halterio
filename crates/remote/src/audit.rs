//! The last [`AUDIT_LEN`] calls paired devices made, and what happened around
//! them: pairings, connections, revokes, access changes and blocked addresses
//! (design §3, `ListRemoteAudit`; security review R-13).
//!
//! Kept in memory and appended to `{data_dir}/remote/audit.jsonl`, one entry
//! per line. Loading keeps the newest entries; the file is rewritten once it
//! holds twice as many, so it stays small without a write per call.
//!
//! Entries with no paired device (a blocked address, a pairing request that
//! wasn't approved) come from parties that haven't authenticated. At most
//! [`MAX_ANONYMOUS`] of them are kept, so they can't push the paired devices'
//! history out of the ring.

use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// Entries kept.
pub const AUDIT_LEN: usize = 500;
/// Entries without a paired device kept, out of [`AUDIT_LEN`].
pub const MAX_ANONYMOUS: usize = 50;
/// Longest method name, chat id or detail kept, in bytes.
pub const MAX_FIELD: usize = 128;
pub const AUDIT_FILE: &str = "audit.jsonl";

/// How a call ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Answered, or a stream started.
    Ok,
    /// Refused by the scope policy.
    Denied,
    /// The handler failed.
    Error,
}

/// Something other than a call (security review R-13).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Event {
    /// The person at the host approved a pairing request.
    Paired,
    /// The person at the host rejected one. No device id; `detail` is the
    /// name it asked under.
    PairingRejected,
    /// Nobody answered in time, or the device left first. Like
    /// [`Event::PairingRejected`].
    PairingAbandoned,
    /// A session started, from `address`.
    Connected,
    /// A session ended.
    Disconnected,
    Revoked,
    /// New scopes; `detail` lists them.
    AccessChanged,
    /// New name; `detail` is it.
    Renamed,
    /// An address failed too many handshakes and is refused for a while.
    Blocked,
    /// A command or queued message in a synced chat doc wasn't run: its
    /// signature didn't check out (docs/design/one-connection-model.md
    /// §5.2). `device_id` is the signer it named, `chat_id` the chat and
    /// `detail` why.
    RowRefused,
}

impl Event {
    pub fn name(self) -> &'static str {
        match self {
            Event::Paired => "paired",
            Event::PairingRejected => "pairingRejected",
            Event::PairingAbandoned => "pairingAbandoned",
            Event::Connected => "connected",
            Event::Disconnected => "disconnected",
            Event::Revoked => "revoked",
            Event::AccessChanged => "accessChanged",
            Event::Renamed => "renamed",
            Event::Blocked => "blocked",
            Event::RowRefused => "rowRefused",
        }
    }
}

/// One call, or one [`Event`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    /// Unix seconds.
    pub at: u64,
    /// The paired device. Empty for an event from a party that isn't one.
    #[serde(default)]
    pub device_id: String,
    /// The call's method. Empty for an event.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    /// The device a call was for, when it named another one than this
    /// computer (`targetDeviceId`, passed on from here; security review
    /// D-07).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_device_id: Option<String>,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<Event>,
    /// The peer's IP address, for connections and blocks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl AuditEntry {
    /// A call by `device_id`. Long fields are cut to [`MAX_FIELD`] bytes.
    pub fn call(
        at: u64,
        device_id: impl Into<String>,
        method: &str,
        chat_id: Option<&str>,
        outcome: Outcome,
    ) -> AuditEntry {
        AuditEntry {
            at,
            device_id: device_id.into(),
            method: clip(method).to_string(),
            chat_id: chat_id.map(|id| clip(id).to_string()),
            target_device_id: None,
            outcome,
            event: None,
            address: None,
            detail: None,
        }
    }

    /// An event for `device_id` (empty when there is no paired device).
    pub fn event(at: u64, device_id: impl Into<String>, event: Event) -> AuditEntry {
        let outcome = match event {
            Event::PairingRejected | Event::Blocked | Event::RowRefused => Outcome::Denied,
            _ => Outcome::Ok,
        };
        AuditEntry {
            at,
            device_id: device_id.into(),
            method: String::new(),
            chat_id: None,
            target_device_id: None,
            outcome,
            event: Some(event),
            address: None,
            detail: None,
        }
    }

    pub fn with_address(mut self, ip: std::net::IpAddr) -> AuditEntry {
        self.address = Some(ip.to_string());
        self
    }

    /// The call was for `device_id`, not this computer.
    pub fn with_target(mut self, device_id: &str) -> AuditEntry {
        self.target_device_id = Some(clip(device_id).to_string());
        self
    }

    pub fn with_detail(mut self, detail: &str) -> AuditEntry {
        self.detail = Some(clip(detail).to_string());
        self
    }

    /// No paired device: an unauthenticated party.
    pub fn is_anonymous(&self) -> bool {
        self.device_id.is_empty()
    }

    /// One line for people: the method for a call, a phrase for an event
    /// ("connected from 192.168.1.9").
    pub fn summary(&self) -> String {
        let Some(event) = self.event else {
            return match &self.target_device_id {
                Some(target) => format!("{} on {target}", self.method),
                None => self.method.clone(),
            };
        };
        let detail = self.detail.as_deref().unwrap_or_default();
        let from = self
            .address
            .as_deref()
            .map(|a| format!(" from {a}"))
            .unwrap_or_default();
        match event {
            Event::Paired => format!("paired with {detail}"),
            Event::PairingRejected => format!("pairing request from \"{detail}\" rejected"),
            Event::PairingAbandoned => format!("pairing request from \"{detail}\" not answered"),
            Event::Connected => format!("connected{from}"),
            Event::Disconnected => format!("disconnected{from}"),
            Event::Revoked => "revoked".into(),
            Event::AccessChanged if detail.is_empty() => "access removed".into(),
            Event::AccessChanged => format!("access changed to {detail}"),
            Event::Renamed => format!("renamed to \"{detail}\""),
            Event::Blocked => format!("blocked{from} after failed handshakes"),
            Event::RowRefused if detail.is_empty() => "message refused".into(),
            Event::RowRefused => detail.to_string(),
        }
    }
}

/// `text` cut to [`MAX_FIELD`] bytes on a character boundary (security
/// review R-04: a peer chooses method names and chat ids).
pub fn clip(text: &str) -> &str {
    if text.len() <= MAX_FIELD {
        return text;
    }
    let mut end = MAX_FIELD;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The audit ring.
pub struct Audit {
    path: Option<PathBuf>,
    state: Mutex<State>,
}

struct State {
    entries: VecDeque<AuditEntry>,
    /// Lines in the file.
    lines: usize,
}

impl Audit {
    /// Load `{data_dir}/remote/audit.jsonl`. Unreadable lines are skipped: the
    /// log is a record, not state the host depends on.
    pub fn load(data_dir: &Path) -> Audit {
        let path = data_dir.join("remote").join(AUDIT_FILE);
        let mut entries = VecDeque::new();
        let mut lines = 0;
        if let Ok(file) = std::fs::File::open(&path) {
            for line in std::io::BufReader::new(file).lines() {
                let Ok(line) = line else { break };
                lines += 1;
                if let Ok(entry) = serde_json::from_str::<AuditEntry>(&line) {
                    push(&mut entries, entry);
                }
            }
        }
        Audit {
            path: Some(path),
            state: Mutex::new(State { entries, lines }),
        }
    }

    /// An audit that isn't saved (tests).
    pub fn in_memory() -> Audit {
        Audit {
            path: None,
            state: Mutex::new(State {
                entries: VecDeque::new(),
                lines: 0,
            }),
        }
    }

    pub fn record(&self, entry: AuditEntry) {
        let mut state = self.state.lock().unwrap();
        push(&mut state.entries, entry.clone());
        let Some(path) = &self.path else { return };
        let result = if state.lines + 1 >= 2 * AUDIT_LEN {
            let text: String = state
                .entries
                .iter()
                .map(|e| serde_json::to_string(e).expect("entries serialize") + "\n")
                .collect();
            halterio_rpc::ipc_auth::write_token(path, &text).map(|()| {
                state.lines = state.entries.len();
            })
        } else {
            append(path, &entry).map(|()| state.lines += 1)
        };
        if let Err(err) = result {
            tracing::warn!(error = %err, "remote: writing the audit log failed");
        }
    }

    /// Newest first, optionally for one device.
    pub fn list(&self, device_id: Option<&str>) -> Vec<AuditEntry> {
        let state = self.state.lock().unwrap();
        state
            .entries
            .iter()
            .rev()
            .filter(|e| device_id.is_none_or(|id| e.device_id == id))
            .cloned()
            .collect()
    }
}

/// Add `entry`, dropping the oldest one, or the oldest anonymous one when
/// `entry` is anonymous and [`MAX_ANONYMOUS`] are kept already.
fn push(entries: &mut VecDeque<AuditEntry>, entry: AuditEntry) {
    if entry.is_anonymous() {
        let mut anonymous = entries.iter().enumerate().filter(|(_, e)| e.is_anonymous());
        if let Some((oldest, _)) = anonymous.next()
            && anonymous.count() + 1 >= MAX_ANONYMOUS
        {
            entries.remove(oldest);
        }
    }
    if entries.len() >= AUDIT_LEN {
        entries.pop_front();
    }
    entries.push_back(entry);
}

fn append(path: &Path, entry: &AuditEntry) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = options.open(path)?;
    let mut line = serde_json::to_string(entry).expect("entries serialize");
    line.push('\n');
    file.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(i: u64, device: &str) -> AuditEntry {
        AuditEntry::call(i, device, "WatchChats", None, Outcome::Ok)
    }

    #[test]
    fn the_ring_keeps_the_newest_and_survives_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let audit = Audit::load(dir.path());
        for i in 0..(2 * AUDIT_LEN as u64 + 10) {
            audit.record(entry(i, if i % 2 == 0 { "a" } else { "b" }));
        }
        let all = audit.list(None);
        assert_eq!(all.len(), AUDIT_LEN);
        assert_eq!(all[0].at, 2 * AUDIT_LEN as u64 + 9);
        assert!(audit.list(Some("a")).iter().all(|e| e.device_id == "a"));

        let path = dir.path().join("remote").join(AUDIT_FILE);
        let lines = std::fs::read_to_string(&path).unwrap().lines().count();
        assert!(lines < 2 * AUDIT_LEN, "{lines}");

        let reloaded = Audit::load(dir.path());
        assert_eq!(reloaded.list(None), all);
    }

    #[test]
    fn a_damaged_line_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let audit = Audit::load(dir.path());
        audit.record(entry(1, "a"));
        let path = dir.path().join("remote").join(AUDIT_FILE);
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("{not json\n");
        std::fs::write(&path, text).unwrap();
        let audit = Audit::load(dir.path());
        audit.record(entry(2, "a"));
        assert_eq!(audit.list(None).len(), 2);
    }

    /// Security review R-13: events are recorded and survive a reload, and
    /// calls from before events existed still load.
    #[test]
    fn events_round_trip_next_to_old_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote").join(AUDIT_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "{\"at\":1,\"deviceId\":\"a\",\"method\":\"WatchChats\",\"outcome\":\"ok\"}\n",
        )
        .unwrap();
        let audit = Audit::load(dir.path());
        audit.record(
            AuditEntry::event(2, "a", Event::Connected)
                .with_address("192.168.1.9".parse().unwrap()),
        );
        audit.record(
            AuditEntry::event(3, "", Event::Blocked).with_address("10.0.0.7".parse().unwrap()),
        );
        let all = Audit::load(dir.path()).list(None);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].event, Some(Event::Blocked));
        assert_eq!(all[0].outcome, Outcome::Denied);
        assert!(all[0].is_anonymous());
        assert_eq!(all[1].event, Some(Event::Connected));
        assert_eq!(all[1].address.as_deref(), Some("192.168.1.9"));
        assert_eq!(all[2].method, "WatchChats");
        assert_eq!(all[2].event, None);
        let line = std::fs::read_to_string(&path).unwrap();
        assert!(
            line.lines()
                .nth(1)
                .unwrap()
                .contains("\"event\":\"connected\""),
            "{line}"
        );
    }

    /// R-13: anyone who can reach the port can get an address blocked, so
    /// those entries are capped and can't push out a device's history.
    #[test]
    fn anonymous_events_cant_flush_the_ring() {
        let audit = Audit::in_memory();
        for i in 0..10 {
            audit.record(entry(i, "phone"));
        }
        for i in 0..(AUDIT_LEN as u64 * 3) {
            audit.record(AuditEntry::event(100 + i, "", Event::Blocked));
        }
        let all = audit.list(None);
        assert_eq!(
            all.iter().filter(|e| e.is_anonymous()).count(),
            MAX_ANONYMOUS
        );
        assert_eq!(audit.list(Some("phone")).len(), 10);
        // The newest anonymous entries are the ones kept.
        assert_eq!(all[0].at, 100 + AUDIT_LEN as u64 * 3 - 1);
        // Reloading applies the same cap.
        let dir = tempfile::tempdir().unwrap();
        let saved = Audit::load(dir.path());
        for entry in all.iter().rev() {
            saved.record(entry.clone());
        }
        assert_eq!(Audit::load(dir.path()).list(None), all);
    }

    #[test]
    fn summaries_read_as_phrases() {
        let ip: std::net::IpAddr = "192.168.1.9".parse().unwrap();
        for (entry, text) in [
            (entry(1, "a"), "WatchChats"),
            (
                AuditEntry::event(1, "a", Event::Connected).with_address(ip),
                "connected from 192.168.1.9",
            ),
            (
                AuditEntry::event(1, "a", Event::Paired).with_detail("observe,drive"),
                "paired with observe,drive",
            ),
            (
                AuditEntry::event(1, "", Event::PairingRejected).with_detail("Pixel"),
                "pairing request from \"Pixel\" rejected",
            ),
            (
                AuditEntry::event(1, "a", Event::AccessChanged).with_detail(""),
                "access removed",
            ),
            (
                AuditEntry::event(1, "", Event::Blocked).with_address(ip),
                "blocked from 192.168.1.9 after failed handshakes",
            ),
        ] {
            assert_eq!(entry.summary(), text);
        }
    }

    #[test]
    fn long_fields_are_clipped_on_a_character_boundary() {
        let long = "é".repeat(MAX_FIELD);
        let entry = AuditEntry::call(1, "a", &long, Some(&long), Outcome::Ok).with_detail(&long);
        assert!(entry.method.len() <= MAX_FIELD && entry.method.len() >= MAX_FIELD - 1);
        assert_eq!(entry.chat_id.as_deref(), Some(entry.method.as_str()));
        assert_eq!(entry.detail.as_deref(), Some(entry.method.as_str()));
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        Audit::load(dir.path()).record(entry(1, "a"));
        let mode = std::fs::metadata(dir.path().join("remote").join(AUDIT_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
