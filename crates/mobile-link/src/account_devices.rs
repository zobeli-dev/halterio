//! The account's computers, read from the registry room
//! (docs/registry-sync.md, edge/src/registry-room.ts): the `devices` rows
//! every signed-in engine writes, and the room's presence beats.
//!
//! The phone only reads, over plain HTTPS (`GET /registry/{org}/rows`): it
//! never writes a `devices` row or beats presence, so it never shows up as a
//! device on the account, as the web app doesn't.

use std::collections::HashMap;

use serde::Deserialize;

use crate::account::{Account, endpoint, http};
use crate::{LinkError, on_runtime};

/// A presence beat counts for this long (the web app's rule; engines beat
/// every 15 s).
const PRESENCE_FRESH_MS: i64 = 45_000;
/// A computer that hasn't been seen for this long is left out of the list:
/// the account's rows outlive reinstalls and test setups.
const FORGOTTEN_AFTER_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Before believing a computer without a fresh beat is off, ask its relay
/// room (`GET /device/{id}/status`), as the desktop does: beats are memory
/// only in the registry room and ride a connection that can be down while
/// the relay works. Only computers seen this recently are worth the ask.
const STATUS_WINDOW_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const STATUS_ASKS: usize = 8;
/// The desktop's cadence (`RELAY_PROBE_INTERVAL_MS`): with a computer really
/// off, each poll would ask again.
const STATUS_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// How long the last list says which computers aren't connected (the apps
/// read it again well inside this while they are open).
const DISCONNECTED_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// A computer of the account the phone can reach through the relay.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountDevice {
    /// Its engine's device id: what the relay and its sessions' rows name.
    pub id: String,
    pub name: String,
    /// `macos`, `linux`, `windows`.
    pub platform: String,
    /// The Halterio release it runs, when it said.
    pub version: Option<String>,
    /// When it was last seen, in ms since the epoch.
    pub last_seen_ms: Option<i64>,
    /// It is signed in and running now.
    pub online: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceFields {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    platform: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    last_seen_at: Option<f64>,
    #[serde(default)]
    created_at: Option<f64>,
    #[serde(default)]
    capabilities: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct Row {
    kind: String,
    id: String,
    #[serde(default)]
    deleted: bool,
    #[serde(default)]
    fields: serde_json::Value,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Rows {
    seq: u64,
    #[serde(default)]
    full: bool,
    #[serde(default)]
    rows: Vec<Row>,
    #[serde(default)]
    presence: HashMap<String, f64>,
}

/// The `devices` rows as last read, and where to read on from.
#[derive(Default)]
pub(crate) struct RegistryMirror {
    cursor: Option<u64>,
    devices: HashMap<String, DeviceFields>,
    presence: HashMap<String, i64>,
    /// What the relay last said about who holds a connection, and when.
    connected: HashMap<String, bool>,
    asked_at: Option<std::time::Instant>,
}

impl RegistryMirror {
    pub(crate) fn apply(&mut self, rows: Rows) {
        if rows.full {
            self.devices.clear();
        }
        for row in rows.rows {
            if row.kind != "devices" {
                continue;
            }
            if row.deleted {
                self.devices.remove(&row.id);
            } else if let Ok(fields) = serde_json::from_value(row.fields) {
                self.devices.insert(row.id, fields);
            }
        }
        self.cursor = Some(rows.seq);
        self.presence = rows
            .presence
            .into_iter()
            .map(|(device, at)| (device, at as i64))
            .collect();
    }

    /// Whether computer `id`'s row, as last read, advertises `capability`;
    /// `None` without a row (not read yet, or not in the registry).
    pub(crate) fn supports(&self, id: &str, capability: &str) -> Option<bool> {
        self.devices.get(id).map(|fields| {
            fields
                .capabilities
                .iter()
                .flatten()
                .any(|value| value == capability)
        })
    }

    fn fresh(&self, id: &str, now_ms: i64) -> bool {
        self.presence
            .get(id)
            .is_some_and(|at| now_ms - at <= PRESENCE_FRESH_MS)
    }

    /// The computers known not to be connected at `now_ms`: no fresh beat,
    /// and the relay said so or they were last seen too long ago to ask it.
    /// One this registry doesn't list (it's in another of the person's
    /// workspaces) or the relay didn't answer for isn't known.
    fn disconnected(&self, now_ms: i64) -> std::collections::HashSet<String> {
        self.devices
            .iter()
            .filter(|(id, fields)| dialable(id, fields) && !self.fresh(id, now_ms))
            .filter(|(id, fields)| match self.connected.get(*id) {
                Some(connected) => !connected,
                None => self
                    .last_seen(id, fields)
                    .is_none_or(|seen| now_ms - seen > STATUS_WINDOW_MS),
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn last_seen(&self, id: &str, fields: &DeviceFields) -> Option<i64> {
        [fields.last_seen_at, fields.created_at]
            .into_iter()
            .flatten()
            .map(|ms| ms as i64)
            .chain(self.presence.get(id).copied())
            .max()
    }

    /// The computers to list at `now_ms` (the edge's clock): the ones an
    /// engine can be reached on, online first, then the most recently seen.
    pub(crate) fn computers(&self, now_ms: i64) -> Vec<AccountDevice> {
        let mut computers: Vec<AccountDevice> = self
            .devices
            .iter()
            .filter(|(id, fields)| dialable(id, fields))
            .map(|(id, fields)| AccountDevice {
                id: id.clone(),
                name: fields
                    .name
                    .clone()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| "Computer".into()),
                platform: fields.platform.clone().unwrap_or_default(),
                version: fields.version.clone().filter(|v| !v.is_empty()),
                last_seen_ms: self.last_seen(id, fields),
                online: self.fresh(id, now_ms),
            })
            .filter(|device| {
                device.online
                    || device
                        .last_seen_ms
                        .is_some_and(|seen| now_ms - seen <= FORGOTTEN_AFTER_MS)
            })
            .collect();
        computers.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then(b.last_seen_ms.cmp(&a.last_seen_ms))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });
        computers
    }
}

/// Whether an engine answers on this device's relay room: a computer, not a
/// phone, not a Cloud session machine, and not a row another computer wrote
/// for a device only it can reach (the web app's `dialable`).
fn dialable(id: &str, fields: &DeviceFields) -> bool {
    let platform = fields.platform.as_deref().unwrap_or_default();
    if matches!(platform, "ios" | "android" | "ipados" | "cloud") || id.starts_with("cloud-") {
        return false;
    }
    !fields.capabilities.iter().flatten().any(|capability| {
        matches!(
            capability.as_str(),
            "direct-link-host" | "relayed-device" | "cloud-account" | "cloud-session"
        )
    })
}

/// The edge's clock from a reply's `Date` header, so a phone whose clock is
/// off still reads presence right.
fn server_now(response: &reqwest::Response) -> i64 {
    response
        .headers()
        .get(reqwest::header::DATE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| chrono::DateTime::parse_from_rfc2822(value).ok())
        .map(|date| date.timestamp_millis())
        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
}

impl crate::account::Inner {
    /// The computers known not to be connected to the account when they were
    /// last listed; none when that was too long ago to say anything about now.
    pub(crate) fn disconnected_computers(&self) -> std::collections::HashSet<String> {
        crate::account::lock(&self.disconnected)
            .as_ref()
            .filter(|(at, _)| at.elapsed() < DISCONNECTED_FOR)
            .map(|(_, disconnected)| disconnected.clone())
            .unwrap_or_default()
    }
}

#[uniffi::export]
impl Account {
    /// The account's computers, as the registry room has them now. Cheap to
    /// call again: after the first read it asks only for what changed.
    pub async fn computers(&self) -> Result<Vec<AccountDevice>, LinkError> {
        let inner = self.inner.clone();
        // A read from before the phone slept or changed network asks again.
        on_runtime(async move { crate::wake::until_fresh(|| inner.read_computers()).await }).await
    }
}

impl crate::account::Inner {
    async fn read_computers(self: &std::sync::Arc<Self>) -> Result<Vec<AccountDevice>, LinkError> {
        let token = self.bearer().await?;
        // One read at a time: each moves the cursor.
        let mut mirror = self.registry.lock().await;
        let mut request = http()
            .get(endpoint(
                &self.edge_url,
                &format!("registry/{}/rows", self.org_id),
            ))
            .bearer_auth(&token);
        if let Some(cursor) = mirror.cursor {
            request = request.query(&[("since", cursor)]);
        }
        let response = request.send().await.map_err(crate::account::network)?;
        let now = server_now(&response);
        let value = crate::account::reply(response).await?;
        let rows: Rows = serde_json::from_value(value).map_err(crate::account::malformed)?;
        mirror.apply(rows);
        *crate::account::lock(&self.relay_noise) = mirror
            .devices
            .keys()
            .filter_map(|id| {
                let speaks = mirror.supports(id, halterio_rpc::device_room::RELAY_NOISE_V1)?;
                Some((id.clone(), speaks))
            })
            .collect();
        let mut computers = mirror.computers(now);
        // A fresh beat is proof. Without one, the relay knows whether
        // the computer holds a connection to it.
        let ask = mirror
            .asked_at
            .is_none_or(|at| at.elapsed() >= STATUS_EVERY);
        if ask {
            let asks = computers
                .iter()
                .filter(|computer| {
                    !computer.online
                        && computer
                            .last_seen_ms
                            .is_some_and(|seen| now - seen <= STATUS_WINDOW_MS)
                })
                .take(STATUS_ASKS)
                .map(|computer| {
                    let url =
                        endpoint(&self.edge_url, &format!("device/{}/status", computer.id));
                    let token = token.clone();
                    let id = computer.id.clone();
                    async move {
                        let connected =
                            crate::account::send(http().get(url).bearer_auth(token))
                                .await
                                .ok()
                                .and_then(|value| value.get("hostConnected")?.as_bool())?;
                        Some((id, connected))
                    }
                });
            mirror.connected = futures::future::join_all(asks)
                .await
                .into_iter()
                .flatten()
                .collect();
            mirror.asked_at = Some(std::time::Instant::now());
        }
        for computer in &mut computers {
            if mirror.connected.get(&computer.id).copied().unwrap_or(false) {
                computer.online = true;
            }
        }
        computers.sort_by_key(|computer| !computer.online);
        *crate::account::lock(&self.disconnected) =
            Some((std::time::Instant::now(), mirror.disconnected(now)));
        Ok(computers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn rows(value: serde_json::Value) -> Rows {
        serde_json::from_value(value).unwrap()
    }

    fn device(id: &str, fields: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "kind": "devices", "id": id, "seq": 1, "deleted": false, "fields": fields, "clocks": {} })
    }

    #[test]
    fn lists_computers_online_first_and_leaves_out_what_no_engine_answers_on() {
        let mut mirror = RegistryMirror::default();
        mirror.apply(rows(serde_json::json!({
            "seq": 9, "full": true, "gcFloor": 0,
            "rows": [
                device("mac", serde_json::json!({ "name": "Studio", "platform": "macos", "lastSeenAt": NOW - 60_000, "version": "0.6.0", "capabilities": [] })),
                device("box", serde_json::json!({ "name": "Build box", "platform": "linux", "lastSeenAt": NOW - 3_600_000 })),
                device("phone", serde_json::json!({ "name": "iPhone", "platform": "ios", "lastSeenAt": NOW })),
                device("cloud-s1", serde_json::json!({ "name": "", "platform": "cloud", "capabilities": ["cloud-session"] })),
                device("cc-engine", serde_json::json!({ "name": "Cloud computer", "platform": "linux", "lastSeenAt": NOW, "capabilities": ["direct-link-host"] })),
                device("wsl", serde_json::json!({ "name": "Ubuntu", "platform": "linux", "lastSeenAt": NOW, "capabilities": ["relayed-device"] })),
                device("old", serde_json::json!({ "name": "Old laptop", "platform": "macos", "lastSeenAt": NOW - 40 * 86_400_000_i64 })),
                { "kind": "chats", "id": "c1", "seq": 2, "deleted": false, "fields": { "title": "x" }, "clocks": {} },
            ],
            "presence": { "box": NOW - 5_000, "mac": NOW - 120_000 }
        })));
        let computers = mirror.computers(NOW);
        assert_eq!(
            computers
                .iter()
                .map(|c| (c.id.as_str(), c.online))
                .collect::<Vec<_>>(),
            vec![("box", true), ("mac", false)]
        );
        assert_eq!(computers[1].name, "Studio");
        assert_eq!(computers[1].version.as_deref(), Some("0.6.0"));
        // A beat is newer than the row's own last-seen.
        assert_eq!(computers[0].last_seen_ms, Some(NOW - 5_000));
        assert_eq!(mirror.cursor, Some(9));
    }

    /// "Isn't connected there now" is only said of a computer the account
    /// knows it of: otherwise one that does show the request is left out.
    #[test]
    fn only_a_computer_known_to_be_off_counts_as_disconnected() {
        let mut mirror = RegistryMirror::default();
        let seen = |ago: i64| serde_json::json!({ "platform": "macos", "lastSeenAt": NOW - ago });
        mirror.apply(rows(serde_json::json!({
            "seq": 1, "full": true,
            "rows": [
                device("beating", seen(3_600_000)),
                device("relay-yes", seen(3_600_000)),
                device("relay-no", seen(3_600_000)),
                device("no-answer", seen(3_600_000)),
                device("long-gone", seen(40 * 86_400_000)),
                device("never-seen", serde_json::json!({ "platform": "macos" })),
                device("wsl", serde_json::json!({ "platform": "linux", "capabilities": ["relayed-device"] })),
            ],
            "presence": { "beating": NOW - 5_000 }
        })));
        // A stale "no" gives way to a fresh beat.
        mirror.connected = [("relay-yes", true), ("relay-no", false), ("beating", false)]
            .map(|(id, connected)| (id.to_string(), connected))
            .into();
        let mut off: Vec<_> = mirror.disconnected(NOW).into_iter().collect();
        off.sort();
        assert_eq!(off, ["long-gone", "never-seen", "relay-no"]);
    }

    #[test]
    fn a_delta_changes_only_what_it_names_and_a_full_read_replaces_all() {
        let mut mirror = RegistryMirror::default();
        mirror.apply(rows(serde_json::json!({
            "seq": 3, "full": true,
            "rows": [
                device("a", serde_json::json!({ "name": "A", "platform": "macos", "lastSeenAt": NOW })),
                device("b", serde_json::json!({ "name": "B", "platform": "linux", "lastSeenAt": NOW })),
            ],
            "presence": {}
        })));
        mirror.apply(rows(serde_json::json!({
            "seq": 5, "full": false,
            "rows": [
                device("a", serde_json::json!({ "name": "A renamed", "platform": "macos", "lastSeenAt": NOW })),
                { "kind": "devices", "id": "b", "seq": 5, "deleted": true, "fields": {}, "clocks": {} },
            ],
            "presence": { "a": NOW }
        })));
        let computers = mirror.computers(NOW);
        assert_eq!(computers.len(), 1);
        assert_eq!(
            (computers[0].name.as_str(), computers[0].online),
            ("A renamed", true)
        );

        mirror.apply(rows(serde_json::json!({
            "seq": 1, "full": true,
            "rows": [device("c", serde_json::json!({ "name": "C", "platform": "windows", "lastSeenAt": NOW }))],
        })));
        assert_eq!(
            mirror
                .computers(NOW)
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["c"]
        );
        assert_eq!(mirror.cursor, Some(1));
    }

    #[test]
    fn a_nameless_row_still_lists() {
        let mut mirror = RegistryMirror::default();
        mirror.apply(rows(serde_json::json!({
            "seq": 1, "full": true,
            "rows": [device("x", serde_json::json!({ "platform": "linux", "createdAt": NOW - 1000 }))],
        })));
        let computers = mirror.computers(NOW);
        assert_eq!(computers[0].name, "Computer");
        assert_eq!(computers[0].last_seen_ms, Some(NOW - 1000));
    }
}
