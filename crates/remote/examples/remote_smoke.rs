//! The paired device in `scripts/remote-smoke.sh`. The script plays the person
//! at the host with `halterio remote enable/pair/audit/revoke`; this side only
//! talks Direct Link, like a phone.
//!
//! - `drive <addr> <offer-uri> <cwd> <device-dir>` pairs with the offer, keeps
//!   its key and the host's in `<device-dir>`, resumes, checks that a scope it
//!   lacks is refused, and runs the mock harness to completion.
//! - `resume <addr> <device-dir>` passes when the host refuses the device
//!   (after the script revoked it).
//!
//! Prints `PASS`/`FAIL` lines and exits nonzero on failure.

use std::path::Path;
use std::time::Duration;

use halterio_remote::{Identity, Offer, PairRequest, PairedHost, PairingClient, client};
use halterio_rpc::{RpcClient, methods};
use serde_json::{Value, json};

const STEP_TIMEOUT: Duration = Duration::from_secs(60);

fn fail(message: &str) -> ! {
    eprintln!("FAIL: {message}");
    std::process::exit(1);
}

fn pass(message: &str) {
    println!("PASS: {message}");
}

async fn call(client: &RpcClient, method: &str, params: Value) -> Value {
    client
        .call(method, params)
        .await
        .unwrap_or_else(|err| fail(&format!("{method}: {err}")))
}

/// Read `method`'s stream until `found` picks something out of an item.
async fn wait_stream<T>(
    client: &RpcClient,
    method: &str,
    params: Value,
    what: &str,
    mut found: impl FnMut(&Value) -> Option<T>,
) -> T {
    let wait = async {
        loop {
            let mut rx = client
                .subscribe(method, params.clone())
                .await
                .unwrap_or_else(|err| fail(&format!("{what}: subscribe {method}: {err}")));
            while let Some(item) = rx.recv().await {
                if let Some(found) = found(&item) {
                    return found;
                }
            }
            // The engine may end a watch at a lifecycle boundary; resubscribe.
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    tokio::time::timeout(STEP_TIMEOUT, wait)
        .await
        .unwrap_or_else(|_| fail(&format!("{what}: timed out")))
}

fn device(dir: &str) -> (Identity, std::path::PathBuf) {
    let identity = Identity::load_or_create(Path::new(dir))
        .unwrap_or_else(|err| fail(&format!("identity: {err}")));
    (identity, Path::new(dir).join("host.json"))
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["drive", addr, uri, cwd, dir] => drive(addr, uri, cwd, dir).await,
        ["resume", addr, dir] => refused(addr, dir).await,
        _ => fail(
            "usage: remote_smoke drive <addr> <offer-uri> <cwd> <device-dir> | resume <addr> <device-dir>",
        ),
    }
}

async fn drive(addr: &str, uri: &str, cwd: &str, dir: &str) {
    // 1. Pair while the host's `halterio remote pair --approve` waits.
    let offer = Offer::parse(uri).unwrap_or_else(|err| fail(&format!("offer: {err}")));
    let (identity, host_file) = device(dir);
    let request = PairRequest {
        name: "Smoke phone".into(),
        platform: "ios".into(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        requested_scopes: None,
    };
    let paired = tokio::time::timeout(
        STEP_TIMEOUT,
        client::pair(addr, &identity, PairingClient::Offer(offer), &request),
    )
    .await
    .unwrap_or_else(|_| fail("pairing: timed out"))
    .unwrap_or_else(|err| fail(&format!("pairing: {err}")));
    let saved = serde_json::to_string(&paired).unwrap_or_else(|err| fail(&err.to_string()));
    std::fs::write(&host_file, saved).unwrap_or_else(|err| fail(&format!("save the host: {err}")));
    pass(&format!(
        "paired with {} for {:?}",
        paired.name, paired.scopes
    ));

    // 2. Resume and drive one run.
    let link = client::resume(addr, &identity, &paired.host_key)
        .await
        .unwrap_or_else(|err| fail(&format!("resume: {err}")));
    let remote = link.client();
    let host_id = paired.device_id.as_str();
    let seen = call(remote, methods::LOCAL_DEVICE, json!({})).await;
    if seen["deviceId"] != host_id {
        fail(&format!("resumed to {seen}, expected {host_id}"));
    }
    // A phone settles sessions; deleting a project needs `admin`.
    match remote
        .call(
            methods::MUTATE,
            json!({ "op": "deleteSpace", "spaceId": "none" }),
        )
        .await
    {
        Err(err) if err.to_string().contains("needs the admin scope") => {}
        other => fail(&format!("Mutate deleteSpace without admin: {other:?}")),
    }
    pass("a scope the device lacks is refused");
    let chat_id = uuid::Uuid::new_v4().to_string();
    call(
        remote,
        methods::MUTATE,
        json!({
            "op": "createChat",
            "chatId": chat_id,
            "deviceId": host_id,
            "config": { "harness": "mock", "model": null, "reasoning": null, "sandbox": "workspace-write" },
        }),
    )
    .await;
    call(
        remote,
        methods::QUEUE_COMMAND,
        json!({
            "chatId": chat_id,
            "command": {
                "kind": "run",
                "messageId": uuid::Uuid::new_v4().to_string(),
                "request": {
                    "prompt": "remote smoke: report in",
                    "model": null,
                    "reasoning": null,
                    "cwd": cwd,
                    "sandbox": "workspace-write",
                    "autoApprove": true,
                    "resume": null,
                },
            },
        }),
    )
    .await;
    pass("run queued over Direct Link");
    wait_stream(
        remote,
        methods::WATCH_SESSIONS,
        json!({}),
        "the run to complete",
        |sessions| {
            sessions.as_array()?.iter().find(|s| {
                s["chatId"] == chat_id.as_str()
                    && s["status"] == "idle"
                    && !s["lastCompletedTurn"].is_null()
            })?;
            Some(())
        },
    )
    .await;
    // The first frame of a transcript watch is the whole transcript.
    let transcript = wait_stream(
        remote,
        methods::WATCH_DOC_MESSAGES,
        json!({ "chatId": chat_id }),
        "the transcript",
        |frame| frame.get("reset").cloned(),
    )
    .await;
    let replied = transcript.as_array().is_some_and(|entries| {
        entries
            .iter()
            .any(|e| e["role"] == "assistant" && e["status"] == "complete")
    });
    if !replied {
        fail(&format!("no complete assistant reply: {transcript}"));
    }
    pass("the mock harness run completed");

    println!("PASS: drove a run over Direct Link");
}

async fn refused(addr: &str, dir: &str) {
    let (identity, host_file) = device(dir);
    let text = std::fs::read_to_string(&host_file)
        .unwrap_or_else(|err| fail(&format!("read {}: {err}", host_file.display())));
    let paired: PairedHost =
        serde_json::from_str(&text).unwrap_or_else(|err| fail(&format!("host.json: {err}")));
    if client::resume(addr, &identity, &paired.host_key)
        .await
        .is_ok()
    {
        fail("a revoked device resumed");
    }
    pass("the revoked device can't resume");
}
