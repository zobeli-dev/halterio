//! The account's edge as Cloud computers need it, scripted: their list and
//! lifecycle, one pairing offer, the vault and what the GitHub App reaches.

use std::sync::{Arc, Mutex};

use halterio_engine::EngineCore;
use halterio_rpc::methods;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The edge for the bring-up tests: the account's computers with their
/// lifecycle (a start moves `stopped` to `starting`, which reads `ready` after
/// `polls_to_ready` more reads), a pairing offer the "computer" opened, and
/// the repositories and branches the GitHub App reaches.
#[derive(Default)]
pub struct EdgeState {
    pub computers: Vec<Value>,
    pub polls_to_ready: u32,
    /// The host's `BeginPairing` link, handed out by `…/pair`, and the
    /// device id the computer gets once paired.
    pub pairing: Option<(String, String)>,
    pub repos: Vec<Value>,
    /// The next this many reads of the list fail (the edge for a moment).
    pub failing_reads: u32,
    /// `(method, path)` of every request, in order.
    pub seen: Vec<(String, String)>,
    /// The vault: `None` isn't deployed (404); `Some(claude)` says whether a
    /// Claude plan or Anthropic key is saved for Cloud.
    pub vault_claude: Option<bool>,
}

fn edge_reply(state: &mut EdgeState, method: &str, path: &str) -> (u16, Value) {
    state.seen.push((method.to_string(), path.to_string()));
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method, segments.as_slice()) {
        ("GET", ["cloud", _, "computers"]) if state.failing_reads > 0 => {
            state.failing_reads -= 1;
            (
                503,
                json!({ "error": "unavailable", "message": "try again" }),
            )
        }
        ("GET", ["cloud", _, "computers"]) => {
            for computer in &mut state.computers {
                if computer["state"] == "starting" || computer["state"] == "provisioning" {
                    if state.polls_to_ready == 0 {
                        computer["state"] = json!("ready");
                    } else {
                        state.polls_to_ready -= 1;
                    }
                }
            }
            (200, json!({ "computers": state.computers, "limit": 2 }))
        }
        ("POST", ["cloud", _, "computers"]) => {
            let n = state.computers.len() + 1;
            let computer = json!({ "id": format!("cc-{n}"), "name": "Cloud computer",
                "state": "provisioning", "machine": "default", "createdAt": n });
            state.computers.push(computer.clone());
            (200, computer)
        }
        ("GET", ["vault", _]) => match state.vault_claude {
            None => (404, json!({ "error": "not_found" })),
            Some(claude) => {
                let connections: Vec<Value> = if claude {
                    vec![json!({ "provider": "anthropic-key", "status": "connected",
                        "updatedAt": 1, "accounts": 1, "hasActive": true })]
                } else {
                    Vec::new()
                };
                (
                    200,
                    json!({ "connections": connections, "available": true }),
                )
            }
        },
        ("POST", ["cloud", _, "computers", id, "start"]) => {
            let Some(computer) = state.computers.iter_mut().find(|c| c["id"] == *id) else {
                return (404, json!({ "error": "not_found" }));
            };
            computer["state"] = json!("starting");
            (200, computer.clone())
        }
        ("POST", ["cloud", _, "computers", id, "pair"]) => {
            let Some((link, device)) = state.pairing.clone() else {
                return (409, json!({ "error": "not_running" }));
            };
            let Some(computer) = state.computers.iter_mut().find(|c| c["id"] == *id) else {
                return (404, json!({ "error": "not_found" }));
            };
            computer["deviceId"] = json!(device);
            (
                200,
                json!({ "link": link, "address": "", "name": computer["name"] }),
            )
        }
        ("POST", ["cloud", _, "computers", _, "repos"]) => (200, json!({ "ok": true })),
        ("GET", ["vault", _, "github", "repos"]) => (200, json!({ "repos": state.repos })),
        ("GET", ["vault", _, "github", "branches"]) => {
            (200, json!({ "branches": ["main", "feature"] }))
        }
        _ => (404, json!({ "error": "not_found", "message": "no route" })),
    }
}

pub async fn stateful_edge(state: Arc<Mutex<EdgeState>>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let state = state.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = vec![0u8; 16 * 1024];
                let head = loop {
                    let Ok(n) = stream.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break String::from_utf8_lossy(&buf[..at]).to_string();
                    }
                };
                let line = head.lines().next().unwrap_or("").to_string();
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let target = parts.next().unwrap_or("");
                let path = target.split('?').next().unwrap_or("").to_string();
                let (status, reply) = edge_reply(&mut state.lock().unwrap(), &method, &path);
                let reply = reply.to_string();
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    url
}

/// Approve every pairing request `host` gets with every scope, as a Cloud
/// computer's own `halterio remote pair --approve` does.
pub fn approve_pairings(host: &EngineCore) {
    let local = halterio_rpc::memory_client(host.rpc_service());
    tokio::spawn(async move {
        let mut requests = local
            .subscribe(methods::WATCH_PAIRING_REQUESTS, json!({}))
            .await
            .unwrap();
        while let Some(view) = requests.recv().await {
            let pending = &view["pending"];
            if pending.is_null() {
                continue;
            }
            let _ = local
                .call(
                    methods::APPROVE_PAIRING,
                    json!({
                        "requestId": pending["requestId"],
                        "scopes": ["observe", "drive", "review", "workspace", "terminal",
                            "admin", "cloud"],
                        "fingerprintConfirmed": pending["confirmFingerprint"],
                    }),
                )
                .await;
        }
    });
}
