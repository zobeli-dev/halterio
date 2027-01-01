//! What the phone last knew, kept for the next launch
//! (docs/design/mobile-app.md §6.3): each computer's sessions and projects,
//! and the account's computers. The apps draw it at once and let the
//! computers' streams replace it.
//!
//! Each computer's streams are kept as JSON in the shape they came in, so the
//! apps read them with the code that reads the live ones. Only what the list
//! needs is kept ([`CHAT_FIELDS`]): no message text, no questions, and nothing
//! of what was running or waiting, which would be wrong by the next launch.
//!
//! It is the phone owner's own data, so it goes when they'd expect it to: a
//! forgotten computer's with the pairing, everything of the account at sign
//! out. The apps keep the folder out of backups.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::account::{Account, lock};
use crate::{AccountDevice, RUNTIME};

/// Streams change several times a second while a session runs; one write in
/// this long carries them all.
const WRITE_AFTER: Duration = Duration::from_secs(5);
/// The newest sessions of a computer that are kept.
const MAX_CHATS: usize = 300;

const DEVICE_FIELDS: &[&str] = &["id", "name", "platform", "capabilities"];
const SPACE_FIELDS: &[&str] = &["id", "deviceId", "path", "name", "githubRepo"];
/// Not `lastMessagePreview`: that is message text.
const CHAT_FIELDS: &[&str] = &[
    "id",
    "deviceId",
    "title",
    "archived",
    "cwd",
    "branch",
    "checkoutId",
    "config",
    "lastMessageAt",
    "createdAt",
    "lastSeenAt",
    "spaceId",
    "parentChatId",
    "continuedFrom",
    "continuedTo",
];
/// Not `hiveNeeds`: those are questions.
const PREFERENCE_FIELDS: &[&str] = &["hive", "hiveThreads", "snoozes"];

/// One of a computer's streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum SavedStream {
    /// `WatchDevices`
    Devices,
    /// `WatchSpaces`
    Spaces,
    /// `WatchChats`
    Chats,
    /// `WatchSidebarPreferences`
    Preferences,
}

/// A computer as last seen: each stream's JSON.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SavedComputer {
    pub devices: String,
    pub spaces: String,
    pub chats: String,
    pub preferences: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Computer {
    devices: Vec<Value>,
    spaces: Vec<Value>,
    chats: Vec<Value>,
    preferences: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Device {
    id: String,
    name: String,
    platform: String,
    version: Option<String>,
    last_seen_ms: Option<i64>,
}

/// The file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// The account's workspace the rest of the account's data belongs to.
    org: Option<String>,
    account_devices: Vec<Device>,
    computers: BTreeMap<String, Computer>,
}

#[derive(Default)]
struct State {
    saved: Saved,
    /// What streams said since the last write, unread: only the last counts.
    heard: HashMap<(String, SavedStream), String>,
    written: Saved,
    write_due: bool,
}

/// The store. One per app; every call is cheap enough for the main thread.
#[derive(uniffi::Object)]
pub struct SavedSessions {
    file: PathBuf,
    state: Mutex<State>,
    /// Held while writing, and taken first by what removes: nothing that was
    /// on its way to the file brings it back.
    writing: Mutex<()>,
}

#[uniffi::export]
impl SavedSessions {
    /// Kept in `directory`, which the app made and excluded from backups.
    #[uniffi::constructor]
    pub fn new(directory: String) -> Arc<Self> {
        let file = PathBuf::from(directory).join("sessions.json");
        let saved: Saved = std::fs::read(&file)
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default();
        Arc::new(SavedSessions {
            file,
            state: Mutex::new(State {
                written: saved.clone(),
                saved,
                heard: HashMap::new(),
                write_due: false,
            }),
            writing: Mutex::new(()),
        })
    }

    /// Computer `id` as last seen.
    pub fn computer(&self, id: String) -> Option<SavedComputer> {
        let state = lock(&self.state);
        let computer = state.saved.computers.get(&id)?;
        let rows = |rows: &Vec<Value>| Value::from(rows.clone()).to_string();
        Some(SavedComputer {
            devices: rows(&computer.devices),
            spaces: rows(&computer.spaces),
            chats: rows(&computer.chats),
            preferences: computer.preferences.to_string(),
        })
    }

    /// Keep what a stream of computer `id` just said. Written a moment later.
    pub fn keep(self: Arc<Self>, id: String, stream: SavedStream, json: String) {
        self.change(|state| {
            state.heard.insert((id, stream), json);
        });
    }

    /// The app no longer knows computer `id`. Gone from the phone on return.
    pub fn forget(&self, id: String) {
        let writing = lock(&self.writing);
        let mut state = lock(&self.state);
        state.saved.computers.remove(&id);
        state.heard.retain(|(computer, _), _| *computer != id);
        drop(state);
        self.write(&writing);
    }

    /// The phone is signed in with `account`: its computers as last listed,
    /// none of them known to be online. Another account's data goes.
    pub fn signed_in(&self, account: Arc<Account>, paired: Vec<String>) -> Vec<AccountDevice> {
        self.enter(&account.inner.org_id, &paired)
    }

    /// The account's computers as it just listed them.
    pub fn keep_account_devices(self: Arc<Self>, devices: Vec<AccountDevice>) {
        self.change(|state| {
            if state.saved.org.is_some() {
                state.saved.account_devices = devices
                    .into_iter()
                    .map(|device| Device {
                        id: device.id,
                        name: device.name,
                        platform: device.platform,
                        version: device.version,
                        last_seen_ms: device.last_seen_ms,
                    })
                    .collect();
            }
        });
    }

    /// Signed out: everything of the account goes, its Cloud computers on
    /// the `paired` ones included. Gone from the phone on return.
    pub fn signed_out(&self, paired: Vec<String>) {
        let writing = lock(&self.writing);
        self.leave(&writing, &paired);
        self.write(&writing);
    }
}

impl SavedSessions {
    fn enter(&self, org: &str, paired: &[String]) -> Vec<AccountDevice> {
        let writing = lock(&self.writing);
        let known = lock(&self.state).saved.org.clone();
        if known.as_deref() != Some(org) {
            if known.is_some() {
                self.leave(&writing, paired);
            }
            lock(&self.state).saved.org = Some(org.to_owned());
            self.write(&writing);
            return Vec::new();
        }
        let state = lock(&self.state);
        let devices = state.saved.account_devices.iter().cloned();
        devices
            .map(|device| AccountDevice {
                id: device.id,
                name: device.name,
                platform: device.platform,
                version: device.version,
                last_seen_ms: device.last_seen_ms,
                online: false,
            })
            .collect()
    }

    fn change(self: Arc<Self>, change: impl FnOnce(&mut State)) {
        let mut state = lock(&self.state);
        change(&mut state);
        if std::mem::replace(&mut state.write_due, true) {
            return;
        }
        drop(state);
        RUNTIME.spawn(async move {
            tokio::time::sleep(WRITE_AFTER).await;
            lock(&self.state).write_due = false;
            let _ = tokio::task::spawn_blocking(move || self.write(&lock(&self.writing))).await;
        });
    }

    /// Drop what belongs to the account.
    fn leave(&self, writing: &MutexGuard<()>, paired: &[String]) {
        self.read_heard(writing);
        let saved = &mut lock(&self.state).saved;
        saved.org = None;
        saved.account_devices.clear();
        saved.computers.retain(|id, _| paired.contains(id));
        for (id, computer) in &mut saved.computers {
            *computer = shown_of(id, computer, false);
        }
    }

    /// Take in what the streams said. Reads it outside the state's lock,
    /// which the main thread waits for.
    fn read_heard(&self, _: &MutexGuard<()>) {
        let heard = std::mem::take(&mut lock(&self.state).heard);
        let read: Vec<_> = heard
            .into_iter()
            .filter_map(|((id, stream), json)| Some((id, stream, serde_json::from_str(&json).ok()?)))
            .collect();
        let mut state = lock(&self.state);
        for (id, stream, value) in read {
            state.saved.computers.entry(id).or_default().take(stream, value);
        }
    }

    fn write(&self, writing: &MutexGuard<()>) {
        self.read_heard(writing);
        let saved = {
            let state = lock(&self.state);
            let saved = shown(&state.saved);
            if saved == state.written {
                return;
            }
            saved
        };
        let written = (|| {
            if let Some(directory) = self.file.parent() {
                std::fs::create_dir_all(directory)?;
            }
            let temporary = self.file.with_extension("tmp");
            std::fs::write(&temporary, serde_json::to_vec(&saved)?)?;
            std::fs::rename(&temporary, &self.file)
        })();
        match written {
            Ok(()) => lock(&self.state).written = saved,
            // A locked iPhone refuses; the next change tries again.
            Err(err) => tracing::info!(error = %err, "saved sessions: not written"),
        }
    }
}

impl Computer {
    fn take(&mut self, stream: SavedStream, value: Value) {
        match stream {
            SavedStream::Devices => self.devices = rows(value, DEVICE_FIELDS),
            SavedStream::Spaces => self.spaces = rows(without_deleted(value), SPACE_FIELDS),
            SavedStream::Chats => self.chats = newest(rows(value, CHAT_FIELDS)),
            SavedStream::Preferences => self.preferences = only(value, PREFERENCE_FIELDS),
        }
    }
}

/// What the app shows of it, which is all that is written: a host lists
/// devices and sessions the phone doesn't (the apps' `refilterChats`).
fn shown(saved: &Saved) -> Saved {
    let mut shown = saved.clone();
    for (id, computer) in &mut shown.computers {
        *computer = shown_of(id, computer, saved.org.is_some());
    }
    shown
}

/// A computer's own rows and those of the devices it relays; of its Cloud
/// computers only with the account.
fn shown_of(id: &str, computer: &Computer, signed_in: bool) -> Computer {
    let can = |device: &Value, capability: &str| {
        device["capabilities"]
            .as_array()
            .is_some_and(|all| all.iter().any(|one| one == capability))
    };
    let mut shown = computer.clone();
    shown.devices.retain(|device| {
        device["id"] == id
            || (can(device, "relayed-device") && (signed_in || !can(device, "cloud-computer")))
    });
    let mut ids: HashSet<&str> = shown.devices.iter().filter_map(|d| d["id"].as_str()).collect();
    ids.insert(id);
    let here = |row: &Value| row["deviceId"].as_str().is_some_and(|device| ids.contains(device));
    shown.spaces.retain(here);
    shown.chats.retain(here);
    shown
}

fn only(value: Value, fields: &[&str]) -> Value {
    let Value::Object(mut from) = value else {
        return Value::Null;
    };
    let kept: Map<String, Value> = fields
        .iter()
        .filter_map(|field| Some(((*field).to_owned(), from.remove(*field)?)))
        .collect();
    kept.into()
}

fn rows(value: Value, fields: &[&str]) -> Vec<Value> {
    let Value::Array(rows) = value else {
        return Vec::new();
    };
    rows.into_iter().map(|row| only(row, fields)).collect()
}

fn without_deleted(mut value: Value) -> Value {
    if let Value::Array(rows) = &mut value {
        rows.retain(|row| row["deletedAt"].is_null());
    }
    value
}

/// The [`MAX_CHATS`] last used. Engines write RFC 3339 in UTC, which sorts as
/// text.
fn newest(mut chats: Vec<Value>) -> Vec<Value> {
    if chats.len() > MAX_CHATS {
        let used = |chat: &Value| {
            let at = chat["lastMessageAt"].as_str().or(chat["createdAt"].as_str());
            at.unwrap_or_default().to_owned()
        };
        chats.sort_by_cached_key(|chat| std::cmp::Reverse(used(chat)));
        chats.truncate(MAX_CHATS);
    }
    chats
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn open(dir: &tempfile::TempDir) -> Arc<SavedSessions> {
        SavedSessions::new(dir.path().join("Saved").to_string_lossy().into_owned())
    }

    /// What the streams say, and the write without its delay.
    fn keep(store: &SavedSessions, id: &str) {
        let devices = json!([
            { "id": id, "name": "Desk", "platform": "macos", "capabilities": [], "publicKey": "k" },
            { "id": "wsl", "name": "Ubuntu", "capabilities": ["relayed-device"] },
            { "id": "cloud", "name": "Cloud", "capabilities": ["relayed-device", "cloud-computer"] },
            { "id": "peer", "name": "Another", "capabilities": [] },
        ]);
        let spaces = json!([
            { "id": "s", "deviceId": id, "path": "/app" },
            { "id": "old", "deviceId": id, "path": "/old", "deletedAt": "2026-12-01T00:00:00Z" },
        ]);
        let chat = |chat: &str, device: &str| {
            json!({
                "id": chat, "deviceId": device, "title": format!("Title {chat}"),
                "lastMessagePreview": "SECRET", "unknown": "SECRET",
            })
        };
        let chats = json!([chat("a", id), chat("b", "wsl"), chat("c", "cloud"), chat("d", "peer")]);
        let preferences = json!({
            "hive": [{ "sessionId": "a" }], "hiveNeeds": [{ "text": "SECRET" }], "snoozes": [],
        });
        for (stream, json) in [
            (SavedStream::Devices, devices),
            (SavedStream::Spaces, spaces),
            (SavedStream::Chats, chats),
            (SavedStream::Preferences, preferences),
        ] {
            let heard = &mut lock(&store.state).heard;
            heard.insert((id.into(), stream), json.to_string());
        }
        store.write(&lock(&store.writing));
    }

    fn chats(store: &SavedSessions, id: &str) -> Option<Vec<String>> {
        let rows: Vec<Value> = serde_json::from_str(&store.computer(id.into())?.chats).unwrap();
        Some(rows.iter().map(|row| row["id"].as_str().unwrap().into()).collect())
    }

    fn on_disk(dir: &tempfile::TempDir) -> String {
        std::fs::read_to_string(dir.path().join("Saved/sessions.json")).unwrap()
    }

    #[test]
    fn the_next_launch_reads_it_back_without_any_message_text() {
        let dir = tempfile::tempdir().unwrap();
        keep(&open(&dir), "mac");
        assert!(on_disk(&dir).contains("Title a"));
        assert!(!on_disk(&dir).contains("SECRET"));
        let again = open(&dir);
        assert_eq!(chats(&again, "mac").unwrap(), ["a", "b"]);
        let saved = again.computer("mac".into()).unwrap();
        assert!(!saved.spaces.contains("old"));
        assert!(saved.preferences.contains("sessionId"));
        assert_eq!(again.computer("other".into()), None);
    }

    #[test]
    fn signing_out_leaves_only_what_pairing_gives() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        assert!(store.enter("org", &[]).is_empty());
        keep(&store, "mac");
        keep(&store, "account-mac");
        assert_eq!(chats(&open(&dir), "mac").unwrap(), ["a", "b", "c"]);
        store.signed_out(vec!["mac".into()]);
        for store in [store, open(&dir)] {
            assert_eq!(chats(&store, "mac").unwrap(), ["a", "b"]);
            assert_eq!(chats(&store, "account-mac"), None);
        }
        assert!(!on_disk(&dir).contains("account-mac"));
        assert!(!on_disk(&dir).contains("Title c"));
    }

    #[test]
    fn another_account_never_sees_the_last_one_s() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        store.enter("org", &[]);
        lock(&store.state).saved.account_devices = vec![Device {
            id: "mac".into(),
            ..Device::default()
        }];
        keep(&store, "mac");
        let again = open(&dir).enter("org", &[]);
        assert_eq!(again.len(), 1);
        assert!(!again[0].online);
        let other = open(&dir);
        assert!(other.enter("other", &[]).is_empty());
        assert_eq!(chats(&open(&dir), "mac"), None);
    }

    #[test]
    fn a_forgotten_computer_is_gone_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        keep(&store, "mac");
        let late = json!([{ "id": "a", "deviceId": "mac", "title": "Title late" }]).to_string();
        let heard = (("mac".to_owned(), SavedStream::Chats), late);
        lock(&store.state).heard.extend([heard]);
        store.forget("mac".into());
        store.write(&lock(&store.writing));
        assert!(!on_disk(&dir).contains("Title"));
    }

    #[test]
    fn only_the_newest_sessions_are_kept() {
        let chats = (0..MAX_CHATS + 50)
            .map(|n| json!({ "id": n, "lastMessageAt": format!("2026-01-01T00:00:00.{n:06}Z") }))
            .collect();
        let kept = newest(chats);
        assert_eq!(kept.len(), MAX_CHATS);
        assert_eq!(kept[0]["id"], MAX_CHATS + 49);
    }

    #[test]
    fn a_damaged_file_is_an_empty_one() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("Saved")).unwrap();
        std::fs::write(dir.path().join("Saved/sessions.json"), "{ nope").unwrap();
        let store = open(&dir);
        assert_eq!(store.computer("mac".into()), None);
        keep(&store, "mac");
        assert!(chats(&open(&dir), "mac").is_some());
    }

    /// Through the exported calls, debounce included.
    #[tokio::test]
    async fn a_stream_is_written_a_moment_later() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        for title in ["one", "two"] {
            let chats = json!([{ "id": "a", "deviceId": "mac", "title": title }]).to_string();
            store.clone().keep("mac".into(), SavedStream::Chats, chats);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(open(&dir).computer("mac".into()), None, "not yet");
        tokio::time::sleep(WRITE_AFTER + Duration::from_millis(500)).await;
        assert!(on_disk(&dir).contains("two"));
    }
}
