//! Mesh: an agent in one chat runs work on the user's other machines.
//!
//! The routing is inherited and needs nothing new: `create_chat {device}`
//! writes the chat for that host, and every later read and send goes to the
//! chat's host through the account relay (`targetDeviceId`), or over the
//! Direct Link for a computer this one paired with (the engine's
//! `remote_peers`). What an agent
//! lacked was a way to see the mesh before using it: which devices are up,
//! what each can run, and which projects live there. `mesh` answers that in
//! one call, probing every online device at once. Design:
//! docs/design/mesh.md.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::future::join_all;
use halterio_proto::view::{Indicator, effective_indicator};
use halterio_proto::{Device, HarnessId};
use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const MESH: &str = "mesh";

/// Engines heartbeat every 15 s; the Devices page shows a device as online
/// within 70 s of its last beat (`ui::settings::devices::DEVICE_ONLINE_WINDOW_SECS`).
const ONLINE_WINDOW_SECS: i64 = 70;

/// One device's catalog probe. A healthy relay answers in about a second;
/// past this the device is reported unreachable rather than holding the call.
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

pub(crate) fn catalog() -> Vec<ToolDef> {
    vec![ToolDef {
        name: MESH,
        description: "Your mesh: every device signed in to this workspace or paired with this computer, \
whether it is online, the \
harnesses connected on it and its projects, in one call. Use it before running work on another \
machine (`working` counts the chats each one is running, so prefer idle machines for new work), \
then pass a device id (and a project on that device) to create_chat or create_chats. \
Offline devices can't take work; a device whose probe failed carries `error`. A device with \
`takesAgentWork: false` (or every other device, when `enabled` is false) was kept from agents by the \
person: don't start work there.",
        input_schema: json!({ "type": "object", "properties": {} }),
    }]
}

pub(crate) fn handles(name: &str) -> bool {
    name == MESH
}

pub(crate) async fn call(halterio: &Halterio, _name: &str, _args: Value) -> anyhow::Result<Value> {
    let (devices, spaces, sessions, local, settings) = tokio::try_join!(
        halterio.devices(),
        halterio.spaces(),
        halterio.sessions(),
        halterio.local_device_id(),
        // Boxed: `Tools::call` is as large as its largest tool's future.
        Box::pin(halterio.mesh_settings())
    )?;
    // Whether an agent here may start work on `device` (Mesh, M3).
    let open = |device: &str| device == local || (settings.agents && settings.takes_work(device));
    let now = Utc::now();
    // Chats each host is running now, from the synced registry: no dial.
    let mut working: HashMap<&str, HashSet<&str>> = HashMap::new();
    for session in &sessions {
        if effective_indicator(Some(session), now) == Indicator::Working {
            working
                .entry(session.device_id.as_str())
                .or_default()
                .insert(session.chat_id.as_str());
        }
    }
    let mut devices: Vec<&Device> = devices.iter().collect();
    // This device first, then the ones that can take work, then by name.
    devices.sort_by_key(|d| {
        (
            d.id != local,
            !is_online(d, &local, now),
            d.name.to_lowercase(),
            d.id.clone(),
        )
    });
    let probes = devices.iter().map(|device| {
        let is_local = device.id == local;
        let online = is_online(device, &local, now);
        let open = open(&device.id);
        async move {
            if !online {
                return None;
            }
            // Nothing to learn from a device agents may not use.
            if !open {
                return Some(Ok(Vec::new()));
            }
            // The local catalog never crosses the relay.
            let target = (!is_local).then_some(device.id.as_str());
            Some(
                match tokio::time::timeout(PROBE_TIMEOUT, halterio.harnesses_on(target)).await {
                    Ok(Ok(harnesses)) => Ok(harnesses
                        .into_iter()
                        .filter(|h| h.id != HarnessId::Mock && h.connected())
                        .map(|h| h.id)
                        .collect::<Vec<_>>()),
                    Ok(Err(error)) => Err(format!("{error:#}")),
                    Err(_) => Err(format!("no answer within {}s", PROBE_TIMEOUT.as_secs())),
                },
            )
        }
    });
    let probes = join_all(probes).await;
    let rows: Vec<Value> = devices
        .iter()
        .zip(probes)
        .map(|(device, probe)| {
            let projects: Vec<Value> = spaces
                .iter()
                .filter(|s| s.device_id == device.id)
                .map(|s| {
                    json!({
                        "id": s.id,
                        "name": s.display_name(),
                        "path": s.path,
                        "git": s.git_detected,
                    })
                })
                .collect();
            let mut row = json!({
                "id": device.id,
                "name": device.name,
                "label": label(device, &devices),
                "platform": device.platform,
                "local": device.id == local,
                "online": probe.is_some(),
                "lastSeenAt": device.last_seen_at,
                "version": device.version,
                "working": working.get(device.id.as_str()).map_or(0, HashSet::len),
                "projects": projects,
                "takesAgentWork": open(&device.id),
            });
            match probe {
                Some(Ok(harnesses)) => row["harnesses"] = json!(harnesses),
                Some(Err(error)) => row["error"] = json!(error),
                None => {}
            }
            row
        })
        .collect();
    let others = rows
        .iter()
        .filter(|r| r["local"] == false && r["takesAgentWork"] == true && r["harnesses"].is_array())
        .count();
    Ok(json!({
        "localDeviceId": local,
        "enabled": settings.agents,
        "devices": rows,
        "note": if !settings.agents {
            "Mesh is off: the person doesn't let agents start chats on their other devices (Settings → Devices → Mesh). Do the work on this device."
        } else if others == 0 {
            "No other device can take work right now: sign in to Halterio on another machine, or start its app."
        } else {
            "Pass a device id to create_chat or create_chats (with a project on that device, or none). The child sees only that machine's files: put what it needs in the prompt, and have it push a branch or reply with its results."
        },
    }))
}

/// This engine's own device is always online; another device is online
/// within [`ONLINE_WINDOW_SECS`] of its last heartbeat (clock skew forward
/// counts as online, as on the Devices page).
pub(crate) fn is_online(device: &Device, local_device_id: &str, now: DateTime<Utc>) -> bool {
    device.id == local_device_id
        || device
            .last_seen_at
            .is_some_and(|at| now.signed_duration_since(at).num_seconds() <= ONLINE_WINDOW_SECS)
}

/// The device's name, plus a short id when another device has the same
/// name (several dev bundles on one computer, a reinstall).
fn label(device: &Device, all: &[&Device]) -> String {
    let twins = all
        .iter()
        .filter(|d| d.name.eq_ignore_ascii_case(&device.name))
        .count();
    if twins > 1 {
        format!("{} ({})", device.name, crate::halterio::short(&device.id))
    } else {
        device.name.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::halterio::Origin;
    use async_trait::async_trait;
    use futures::StreamExt;
    use halterio_rpc::{RpcError, RpcReply, RpcService, memory_client, methods};
    use std::sync::{Arc, Mutex};

    /// Laptop (this engine, stale heartbeat), Studio (online), Studio again
    /// (online, its relay failing) and Old (offline).
    #[derive(Default)]
    struct Mesh {
        probed: Mutex<Vec<String>>,
        /// `GetMeshSettings`; `None` is an engine from before Mesh M3.
        settings: Option<Value>,
    }

    #[async_trait]
    impl RpcService for Mesh {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            let stream = |item: Value| RpcReply::Stream(futures::stream::iter(vec![item]).boxed());
            let now = Utc::now();
            let target = params["targetDeviceId"]
                .as_str()
                .unwrap_or("local")
                .to_owned();
            Ok(match method {
                methods::LOCAL_DEVICE => RpcReply::Value(json!({ "deviceId": "dev-laptop" })),
                methods::GET_MESH_SETTINGS => match &self.settings {
                    Some(settings) => RpcReply::Value(settings.clone()),
                    None => return Err(RpcError::UnknownMethod(method.into())),
                },
                methods::WATCH_DEVICES => stream(json!([
                    { "id": "dev-old", "name": "Old", "platform": "linux",
                      "lastSeenAt": now - chrono::TimeDelta::days(3) },
                    { "id": "dev-studio-b", "name": "Studio", "platform": "macos", "lastSeenAt": now },
                    { "id": "dev-studio-a", "name": "Studio", "platform": "macos",
                      "lastSeenAt": now - chrono::TimeDelta::seconds(20) },
                    { "id": "dev-laptop", "name": "Laptop", "platform": "macos",
                      "lastSeenAt": now - chrono::TimeDelta::hours(1) },
                ])),
                methods::WATCH_SESSIONS => stream(json!([
                    { "chatId": "c1", "deviceId": "dev-studio-a", "status": "working", "updatedAt": now },
                    { "chatId": "c2", "deviceId": "dev-studio-a", "status": "working", "updatedAt": now },
                    { "chatId": "c3", "deviceId": "dev-laptop", "status": "idle", "updatedAt": now },
                ])),
                methods::WATCH_SPACES => stream(json!([
                    { "id": "space-a", "deviceId": "dev-studio-a", "path": "/src/app",
                      "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z" },
                    { "id": "space-l", "deviceId": "dev-laptop", "path": "/src/app",
                      "name": "App", "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z" },
                ])),
                methods::LIST_HARNESSES => {
                    self.probed.lock().unwrap().push(target.clone());
                    match target.as_str() {
                        "dev-studio-b" => {
                            return Err(RpcError::Transport("peer dev-studio-b: link lost".into()));
                        }
                        "dev-studio-a" => RpcReply::Value(json!([
                            { "id": "codex", "name": "Codex", "installed": true },
                            { "id": "cursor", "name": "Cursor", "installed": true, "enabled": false },
                        ])),
                        _ => RpcReply::Value(json!([
                            { "id": "claude-code", "name": "Claude Code", "installed": true },
                            { "id": "mock", "name": "Mock", "installed": true },
                        ])),
                    }
                }
                other => return Err(RpcError::UnknownMethod(other.into())),
            })
        }
    }

    fn halterio(world: Arc<Mesh>) -> Halterio {
        Halterio::with_client(memory_client(world), Origin::default())
    }

    #[tokio::test]
    async fn mesh_lists_devices_with_what_each_can_run() {
        let world = Arc::new(Mesh::default());
        let mesh = call(&halterio(world.clone()), MESH, json!({}))
            .await
            .unwrap();
        assert_eq!(mesh["localDeviceId"], "dev-laptop");
        let devices = mesh["devices"].as_array().unwrap();
        let ids: Vec<&str> = devices.iter().map(|d| d["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            ["dev-laptop", "dev-studio-a", "dev-studio-b", "dev-old"],
            "local first, then online, then by name"
        );

        let laptop = &devices[0];
        assert_eq!(laptop["local"], true);
        assert_eq!(
            laptop["online"], true,
            "a stale heartbeat never hides this device"
        );
        assert_eq!(laptop["label"], "Laptop");
        assert_eq!(
            laptop["harnesses"],
            json!(["claude-code"]),
            "mock is never offered"
        );
        assert_eq!(laptop["projects"][0]["name"], "App");
        assert_eq!(laptop["working"], 0);

        let studio = &devices[1];
        assert_eq!(studio["label"], "Studio (dev-stud)", "twins get a short id");
        assert_eq!(
            studio["harnesses"],
            json!(["codex"]),
            "disabled harnesses are left out"
        );
        assert_eq!(studio["projects"][0]["id"], "space-a");
        assert_eq!(studio["working"], 2);

        let failing = &devices[2];
        assert_eq!(failing["online"], true);
        assert!(failing.get("harnesses").is_none());
        assert!(
            failing["error"].as_str().unwrap().contains("link lost"),
            "{failing}"
        );

        let old = &devices[3];
        assert_eq!(old["online"], false);
        assert!(old.get("harnesses").is_none() && old.get("error").is_none());

        let mut probed = world.probed.lock().unwrap().clone();
        probed.sort();
        assert_eq!(
            probed,
            ["dev-studio-a", "dev-studio-b", "local"],
            "offline devices are never dialed, and this device's catalog stays local"
        );
        assert!(
            mesh["note"]
                .as_str()
                .unwrap()
                .starts_with("Pass a device id")
        );
    }

    #[tokio::test]
    async fn devices_kept_from_agents_say_so_and_are_not_probed() {
        let world = Arc::new(Mesh {
            settings: Some(json!({ "agents": true, "refusing": ["dev-studio-a"] })),
            ..Mesh::default()
        });
        let mesh = call(&halterio(world.clone()), MESH, json!({}))
            .await
            .unwrap();
        assert_eq!(mesh["enabled"], true);
        let row = |id: &str| {
            mesh["devices"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["id"] == id)
                .unwrap()
                .clone()
        };
        assert_eq!(row("dev-studio-a")["takesAgentWork"], false);
        assert_eq!(row("dev-studio-b")["takesAgentWork"], true);
        assert_eq!(row("dev-laptop")["takesAgentWork"], true, "this device");
        assert!(
            !world
                .probed
                .lock()
                .unwrap()
                .iter()
                .any(|t| t == "dev-studio-a")
        );

        // Off for every device: only this one is open, and the note says so.
        let world = Arc::new(Mesh {
            settings: Some(json!({ "agents": false, "refusing": [] })),
            ..Mesh::default()
        });
        let mesh = call(&halterio(world.clone()), MESH, json!({}))
            .await
            .unwrap();
        assert_eq!(mesh["enabled"], false);
        assert!(mesh["note"].as_str().unwrap().starts_with("Mesh is off"));
        assert_eq!(*world.probed.lock().unwrap(), ["local"]);
    }

    #[tokio::test]
    async fn devices_resolve_by_unique_id_prefix() {
        let halterio = halterio(Arc::new(Mesh::default()));
        let resolve = |key: &'static str| {
            let halterio = &halterio;
            async move { halterio.resolve_device_id(Some(key)).await }
        };
        assert_eq!(resolve("dev-laptop").await.unwrap(), "dev-laptop");
        assert_eq!(
            resolve("laptop").await.unwrap(),
            "dev-laptop",
            "names first"
        );
        assert_eq!(resolve("DEV-O").await.unwrap(), "dev-old");
        assert_eq!(resolve("dev-studio-a").await.unwrap(), "dev-studio-a");
        let twins = resolve("Studio").await.unwrap_err().to_string();
        assert!(twins.contains("2 devices are named"), "{twins}");
        let ambiguous = resolve("dev-stu").await.unwrap_err().to_string();
        assert!(ambiguous.contains("2 device ids start with"), "{ambiguous}");
        let short = resolve("dev").await.unwrap_err().to_string();
        assert!(
            short.contains("no device matches"),
            "too short for a prefix: {short}"
        );
    }

    #[test]
    fn online_window_matches_the_devices_page() {
        let now = Utc::now();
        let device = |seen: Option<DateTime<Utc>>| Device {
            id: "dev-x".into(),
            name: "X".into(),
            platform: "linux".into(),
            last_seen_at: seen,
            created_at: None,
            version: None,
            cursor_sdk_version: None,
            capabilities: Vec::new(),
        };
        let ago = |secs| Some(now - chrono::TimeDelta::seconds(secs));
        assert!(is_online(&device(ago(70)), "dev-local", now));
        assert!(!is_online(&device(ago(71)), "dev-local", now));
        assert!(!is_online(&device(None), "dev-local", now));
        assert!(is_online(
            &device(Some(now + chrono::TimeDelta::seconds(30))),
            "dev-local",
            now
        ));
        assert!(is_online(&device(None), "dev-x", now), "the local device");
    }
}
