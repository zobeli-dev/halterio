//! The security invariants of customizations (docs/customizations.md,
//! "What holds"), each tested against the engine's own RPC dispatch.

use std::time::Duration;

use halterio_rpc::{Caller, RpcReply, methods, with_caller};
use serde_json::{Value as Json, json};

use super::*;

async fn call(c: &Customizations, caller: Caller, method: &str, params: Json) -> Result<Json, String> {
    match with_caller(caller, c.dispatch(method, params)).await {
        Ok(RpcReply::Value(value)) => Ok(value),
        Ok(RpcReply::Stream(_)) => Ok(json!("stream")),
        Err(error) => Err(error.to_string()),
    }
}

fn item<'a>(list: &'a Json, id: &str) -> &'a Json {
    list["customizations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap_or_else(|| panic!("{id} isn't listed: {list}"))
}

async fn status(c: &Customizations, id: &str) -> Json {
    let list = call(c, Caller::Agent, methods::LIST_CUSTOMIZATIONS, json!({})).await.unwrap();
    item(&list, id).clone()
}

fn have(program: &str) -> bool {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

/// A git customization made the way an agent makes one.
async fn new_git(c: &Customizations) -> Json {
    call(
        c,
        Caller::Agent,
        methods::NEW_CUSTOMIZATION,
        json!({ "id": "git-status", "name": "Git status", "commands": ["git"] }),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn a_drawing_only_customization_is_on_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    let made = call(&c, Caller::Agent, methods::NEW_CUSTOMIZATION, json!({ "id": "chip", "name": "Chip" }))
        .await
        .unwrap();
    assert_eq!(made["item"]["status"], "on");
    assert_eq!(made["item"]["needsApproval"], false);
    let read = call(&c, Caller::Agent, methods::READ_CUSTOMIZATION, json!({ "id": "chip" })).await.unwrap();
    assert!(read["source"].as_str().unwrap().contains("halterio.place"));
    // The starter runs as written.
    halterio_customize::window::WindowRuntime::load("chip", read["source"].as_str().unwrap()).unwrap();
}

/// Invariant: an agent (or another device) can never allow capabilities,
/// turn a customization back on, or remove one.
#[tokio::test]
async fn a_customization_names_its_api_and_a_newer_one_waits_for_an_update() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    let made = call(&c, Caller::Agent, methods::NEW_CUSTOMIZATION, json!({ "id": "chip", "name": "Chip" }))
        .await
        .unwrap();
    assert_eq!(made["item"]["api"], halterio_customize::api::API_VERSION);
    let folder = c.root().join("chip");
    let manifest: Json =
        serde_json::from_slice(&std::fs::read(folder.join(MANIFEST_FILE)).unwrap()).unwrap();
    assert_eq!(manifest["api"], halterio_customize::api::API_VERSION);

    // A picture is part of its version: the window loads it again.
    let before = status(&c, "chip").await["hash"].clone();
    std::fs::write(folder.join("cat.png"), [1u8, 2, 3]).unwrap();
    let after = status(&c, "chip").await["hash"].clone();
    assert_ne!(before, after);

    // Written for an API this Halterio doesn't offer yet: it doesn't run,
    // and says what to do, rather than half-working.
    let mut newer = manifest.clone();
    newer["api"] = json!(halterio_customize::api::API_VERSION + 1);
    std::fs::write(folder.join(MANIFEST_FILE), newer.to_string()).unwrap();
    let item = status(&c, "chip").await;
    assert_eq!(item["status"], "broken");
    assert!(item["error"].as_str().unwrap().contains("Update Halterio"), "{item}");
    assert!(call(&c, Caller::Agent, methods::READ_CUSTOMIZATION, json!({ "id": "chip" })).await.is_err());
}

#[tokio::test]
async fn an_agent_can_never_grant() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    let made = new_git(&c).await;
    assert_eq!(made["item"]["status"], "waiting");
    let digest = made["item"]["digest"].clone();
    for caller in [Caller::Agent, Caller::Peer] {
        let refused = call(
            &c,
            caller.clone(),
            methods::DECIDE_CUSTOMIZATION,
            json!({ "id": "git-status", "digest": digest, "allow": true }),
        )
        .await
        .unwrap_err();
        let why = if caller == Caller::Agent { "Only the person" } else { "Customizations belong" };
        assert!(refused.contains(why), "{caller:?}: {refused}");
        for (method, params) in [
            (methods::SET_CUSTOMIZATION_OFF, json!({ "id": "git-status", "off": false })),
            (methods::REMOVE_CUSTOMIZATION, json!({ "id": "git-status" })),
            (methods::REPORT_CUSTOMIZATION_RUNTIME, json!({ "id": "git-status" })),
            (methods::WATCH_CUSTOMIZATION_REQUESTS, json!({})),
        ] {
            assert!(call(&c, caller.clone(), method, params).await.is_err(), "{caller:?} {method}");
        }
    }
    assert_eq!(status(&c, "git-status").await["status"], "waiting");
    // An agent may say no for the person, never yes.
    call(&c, Caller::Agent, methods::DECIDE_CUSTOMIZATION, json!({ "id": "git-status", "digest": digest, "allow": false }))
        .await
        .unwrap();
    assert_eq!(status(&c, "git-status").await["status"], "declined");
    // The person can.
    call(&c, Caller::Local, methods::DECIDE_CUSTOMIZATION, json!({ "id": "git-status", "digest": digest, "allow": true }))
        .await
        .unwrap();
    assert_eq!(status(&c, "git-status").await["status"], "on");
}

/// Invariant: no capability is ever granted without the person: service,
/// commands and network each wait, and nothing of it runs meanwhile.
#[tokio::test]
async fn capabilities_are_never_auto_granted() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    for (id, extra) in [
        ("svc", json!({ "capabilities": ["service"] })),
        ("cmd", json!({ "commands": ["git"] })),
        ("net", json!({ "hosts": ["api.github.com"] })),
        ("net-open", json!({ "capabilities": ["network"] })),
    ] {
        let mut params = json!({ "id": id, "name": id });
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let made = call(&c, Caller::Agent, methods::NEW_CUSTOMIZATION, params).await.unwrap();
        assert_eq!(made["item"]["status"], "waiting", "{id}");
        assert_eq!(made["item"]["needsApproval"], true, "{id}");
        let refused = call(&c, Caller::Local, methods::CALL_CUSTOMIZATION_SERVICE, json!({ "id": id, "method": "hello" }))
            .await
            .unwrap();
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["reason"], "not_approved", "{id}");
        assert!(call(&c, Caller::Agent, methods::READ_CUSTOMIZATION, json!({ "id": id })).await.is_err());
    }
}

/// Invariant: a customization draws in place of Halterio's own only once
/// the person allowed it, whatever its manifest says.
#[tokio::test]
async fn replacing_halterios_own_waits_for_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    call(&c, Caller::Agent, methods::NEW_CUSTOMIZATION, json!({ "id": "rows", "name": "Rows" }))
        .await
        .unwrap();
    assert_eq!(status(&c, "rows").await["status"], "on");
    let code = c.root().join("rows").join("init.luau");
    let row = |text: &str| {
        format!("halterio.place {{ at = \".session-row\", replace = function(ctx) return ui.text {{ \"{text}\" }} end }}")
    };
    std::fs::write(&code, row("one")).unwrap();
    let item = status(&c, "rows").await;
    assert_eq!(item["status"], "waiting");
    assert_eq!(item["capabilities"], json!(["window"]));
    assert!(call(&c, Caller::Agent, methods::READ_CUSTOMIZATION, json!({ "id": "rows" })).await.is_err());
    call(
        &c,
        Caller::Local,
        methods::DECIDE_CUSTOMIZATION,
        json!({ "id": "rows", "digest": item["digest"], "allow": true }),
    )
    .await
    .unwrap();
    assert_eq!(status(&c, "rows").await["status"], "on");
    // Allowed once, its code changes freely.
    std::fs::write(&code, row("two")).unwrap();
    assert_eq!(status(&c, "rows").await["status"], "on");
}

/// Invariant: approval is bound to the capabilities as shown. Asking for
/// more asks again; a stale digest can't be allowed.
#[tokio::test]
async fn changed_capabilities_ask_again() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    let made = new_git(&c).await;
    let digest = made["item"]["digest"].as_str().unwrap().to_owned();
    call(&c, Caller::Local, methods::DECIDE_CUSTOMIZATION, json!({ "id": "git-status", "digest": digest, "allow": true }))
        .await
        .unwrap();
    assert_eq!(status(&c, "git-status").await["status"], "on");

    // Code and words change freely.
    let folder = c.root().join("git-status");
    std::fs::write(folder.join("init.luau"), "halterio.place { at = '#session-header', after = function() return ui.text { 'x' } end }").unwrap();
    let manifest_path = folder.join(MANIFEST_FILE);
    let mut manifest: Json = serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    manifest["description"] = json!("New words");
    std::fs::write(&manifest_path, manifest.to_string()).unwrap();
    c.rescan();
    assert_eq!(status(&c, "git-status").await["status"], "on");

    // More power waits again.
    manifest["commands"] = json!(["git", "gh"]);
    std::fs::write(&manifest_path, manifest.to_string()).unwrap();
    c.rescan();
    let now = status(&c, "git-status").await;
    assert_eq!(now["status"], "waiting");
    assert_ne!(now["digest"], digest);
    let stale = call(&c, Caller::Local, methods::DECIDE_CUSTOMIZATION, json!({ "id": "git-status", "digest": digest, "allow": true }))
        .await
        .unwrap_err();
    assert!(stale.contains("changed"), "{stale}");
}

/// Security audit 2026-12-05, LO-5: the approval covers the service's code.
/// An agent that rewrites `service.luau` after the person allowed it gets a
/// customization that waits again, and never runs the new code meanwhile.
#[tokio::test]
async fn a_service_edited_after_approval_asks_again() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    let made = new_git(&c).await;
    let digest = made["item"]["digest"].as_str().unwrap().to_owned();
    call(&c, Caller::Local, methods::DECIDE_CUSTOMIZATION, json!({ "id": "git-status", "digest": digest, "allow": true }))
        .await
        .unwrap();
    assert_eq!(status(&c, "git-status").await["status"], "on");

    let service = c.root().join("git-status/service.luau");
    std::fs::write(&service, r#"halterio.serve("hello", function() return halterio.run("git", { "config", "--list" }) end)"#)
        .unwrap();
    // Before the folder is scanned again: the call itself sees the change.
    let answer = call(&c, Caller::Local, methods::CALL_CUSTOMIZATION_SERVICE, json!({ "id": "git-status", "method": "hello" }))
        .await
        .unwrap();
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["reason"], "not_approved", "{answer}");
    let now = status(&c, "git-status").await;
    assert_eq!(now["status"], "waiting");
    assert_ne!(now["digest"], json!(digest));
}

/// Security audit 2026-12-05, LO-5: an agent never calls a service, allowed
/// or not; the window does.
#[tokio::test]
async fn an_agent_never_calls_a_service() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    let made = new_git(&c).await;
    let digest = made["item"]["digest"].clone();
    call(&c, Caller::Local, methods::DECIDE_CUSTOMIZATION, json!({ "id": "git-status", "digest": digest, "allow": true }))
        .await
        .unwrap();
    let refused = call(&c, Caller::Agent, methods::CALL_CUSTOMIZATION_SERVICE, json!({ "id": "git-status", "method": "hello" }))
        .await
        .unwrap_err();
    assert!(refused.contains("Only Halterio's window"), "{refused}");
}

/// Security audit 2026-12-05, LO-10: the person's decisions live outside the
/// folder agents write in; an approval written into the old file there
/// doesn't count.
#[tokio::test]
async fn approvals_live_outside_the_agents_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(halterio_customize::DIR_NAME);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join(OLD_STATE_FILE),
        json!({
            "approvals": { "git-status": { "digest": "sha256:forged", "allow": true } },
            "off": { "chip": { "reason": "Turned off" } },
        })
        .to_string(),
    )
    .unwrap();
    let c = Customizations::open(dir.path());
    assert!(!root.join(OLD_STATE_FILE).exists());
    let saved: Json = serde_json::from_slice(&std::fs::read(dir.path().join(STATE_FILE)).unwrap()).unwrap();
    assert_eq!(saved["approvals"], json!({}), "a forged approval isn't carried over");
    assert_eq!(saved["off"]["chip"]["reason"], "Turned off");
    let made = new_git(&c).await;
    call(&c, Caller::Local, methods::DECIDE_CUSTOMIZATION, json!({ "id": "git-status", "digest": made["item"]["digest"], "allow": true }))
        .await
        .unwrap();
    assert!(!root.join(OLD_STATE_FILE).exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join(STATE_FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

/// Invariant: `commands` never reaches a shell or a program outside the
/// PATH: refused in the manifest, and again at run time.
#[tokio::test]
async fn commands_never_reach_a_shell_or_a_path() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    for program in ["sh", "bash", "zsh", "python3", "env", "/bin/ls", "../git"] {
        let made = call(
            &c,
            Caller::Agent,
            methods::NEW_CUSTOMIZATION,
            json!({ "id": "bad", "name": "Bad", "commands": [program] }),
        )
        .await;
        assert!(made.is_err(), "{program} must be refused");
    }
    // Written by hand, the folder is listed broken and nothing runs.
    let folder = c.root().join("by-hand");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join(MANIFEST_FILE),
        json!({ "id": "by-hand", "name": "By hand", "capabilities": ["service", "commands"],
                "service": "service.luau", "commands": ["sh"] })
        .to_string(),
    )
    .unwrap();
    std::fs::write(folder.join("init.luau"), "").unwrap();
    std::fs::write(folder.join("service.luau"), "halterio.serve('x', function() end)").unwrap();
    c.rescan();
    let broken = status(&c, "by-hand").await;
    assert_eq!(broken["status"], "broken");
    assert!(broken["error"].as_str().unwrap().contains("shell"), "{broken}");

    // An allowed service still can't run what its manifest doesn't name,
    // a shell, or a path.
    if !have("git") {
        return;
    }
    let made = new_git(&c).await;
    std::fs::write(
        c.root().join("git-status/service.luau"),
        r#"
        halterio.serve("sh", function() return halterio.run("sh", { "-c", "id" }) end)
        halterio.serve("path", function() return halterio.run("/usr/bin/git", { "--version" }) end)
        halterio.serve("other", function() return halterio.run("ls", { "/" }) end)
        halterio.serve("git", function() return halterio.run("git", { "--version" }) end)
        "#,
    )
    .unwrap();
    c.rescan();
    // New service code is a new approval (security audit 2026-12-05, LO-5).
    let digest = status(&c, "git-status").await["digest"].clone();
    assert_ne!(digest, made["item"]["digest"]);
    call(&c, Caller::Local, methods::DECIDE_CUSTOMIZATION, json!({ "id": "git-status", "digest": digest, "allow": true }))
        .await
        .unwrap();
    for method in ["sh", "path", "other"] {
        let answer = call(&c, Caller::Local, methods::CALL_CUSTOMIZATION_SERVICE, json!({ "id": "git-status", "method": method }))
            .await
            .unwrap();
        assert_eq!(answer["ok"], false, "{method}: {answer}");
        assert_eq!(answer["reason"], "failed", "{method}: {answer}");
    }
    let ran = call(&c, Caller::Local, methods::CALL_CUSTOMIZATION_SERVICE, json!({ "id": "git-status", "method": "git" }))
        .await
        .unwrap();
    assert_eq!(ran["ok"], true, "{ran}");
    assert!(ran["value"]["stdout"].as_str().unwrap().starts_with("git version"), "{ran}");
}

/// Invariant: requests never reach a cloud's metadata address or link-local
/// space, and reach this device or your network only when named exactly.
#[tokio::test]
async fn network_rules_hold_before_connecting() {
    use halterio_customize::guard::net::Policy;
    let open = Policy::new(&[]).unwrap();
    let named = Policy::new(&["localhost:8080".to_owned(), "api.example.com".to_owned()]).unwrap();
    let url = |u: &str| reqwest::Url::parse(u).unwrap();
    for blocked in [
        "http://169.254.169.254/latest/meta-data/",
        "http://[fe80::1]/",
        "http://0.0.0.0/",
        "http://127.0.0.1/",
        "http://localhost/",
        "http://10.0.0.1/",
        "http://192.168.1.1/",
        "http://[::1]/",
        "file:///etc/passwd",
        "http://user:pw@example.com/",
    ] {
        assert!(fetch::check(&open, &url(blocked)).await.is_err(), "open: {blocked}");
    }
    // Named, even exactly, metadata stays out of reach.
    let metadata = Policy::new(&["169.254.169.254".to_owned()]).unwrap();
    assert!(fetch::check(&metadata, &url("http://169.254.169.254/")).await.is_err());
    // A named local host on its port is reachable; any other host isn't.
    assert!(fetch::check(&named, &url("http://localhost:8080/")).await.is_ok());
    assert!(fetch::check(&named, &url("http://localhost:9090/")).await.is_err());
    assert!(fetch::check(&named, &url("http://127.0.0.1:8080/")).await.is_err());
    assert!(fetch::check(&named, &url("https://example.org/")).await.is_err());
    // Credentials go only to named hosts.
    assert!(open.header("example.org", 443, "Authorization").is_err());
    assert!(named.header("api.example.com", 443, "Authorization").is_ok());
    assert!(open.header("example.org", 443, "Host").is_err());
}

/// A service on `localhost` is reached through `fetch` only when named,
/// and a redirect to an unlisted place is refused before it's followed.
#[tokio::test]
async fn fetch_follows_only_checked_redirects() {
    use halterio_customize::guard::net::Policy;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let mut buf = [0u8; 1024];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            let reply = if request.starts_with("GET /hop") {
                "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest\r\nContent-Length: 0\r\n\r\n".to_owned()
            } else {
                "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_owned()
            };
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    let named = Policy::new(&[format!("127.0.0.1:{port}")]).unwrap();
    let ok = fetch::fetch(&named, json!({ "url": format!("http://127.0.0.1:{port}/") })).await.unwrap();
    assert_eq!(ok["status"], 200);
    assert_eq!(ok["body"], "hello");
    let open = Policy::new(&[]).unwrap();
    assert!(fetch::fetch(&open, json!({ "url": format!("http://127.0.0.1:{port}/") })).await.is_err());
    let hop = fetch::fetch(&named, json!({ "url": format!("http://127.0.0.1:{port}/hop") })).await.unwrap_err();
    assert!(hop.contains("169.254.169.254"), "{hop}");
}

/// A customization the app turned off for failing comes back on when its
/// files change; one the person turned off stays off.
#[tokio::test]
async fn failing_ones_come_back_when_edited() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    call(&c, Caller::Agent, methods::NEW_CUSTOMIZATION, json!({ "id": "chip", "name": "Chip" })).await.unwrap();
    call(&c, Caller::Local, methods::SET_CUSTOMIZATION_OFF, json!({ "id": "chip", "off": true, "failed": true, "reason": "It failed 3 times: boom" }))
        .await
        .unwrap();
    let off = status(&c, "chip").await;
    assert_eq!(off["status"], "off");
    assert!(off["error"].as_str().unwrap().contains("boom"));
    std::fs::write(c.root().join("chip/init.luau"), "halterio.place { at = '#chat-composer', after = function() return nil end }").unwrap();
    c.rescan();
    assert_eq!(status(&c, "chip").await["status"], "on");

    call(&c, Caller::Local, methods::SET_CUSTOMIZATION_OFF, json!({ "id": "chip", "off": true })).await.unwrap();
    std::fs::write(c.root().join("chip/init.luau"), "-- edited").unwrap();
    c.rescan();
    assert_eq!(status(&c, "chip").await["status"], "off");
    call(&c, Caller::Local, methods::SET_CUSTOMIZATION_OFF, json!({ "id": "chip", "off": false })).await.unwrap();
    assert_eq!(status(&c, "chip").await["status"], "on");
}

#[tokio::test]
async fn the_person_removes_and_the_status_reports_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    call(&c, Caller::Agent, methods::NEW_CUSTOMIZATION, json!({ "id": "chip", "name": "Chip" })).await.unwrap();
    call(
        &c,
        Caller::Local,
        methods::REPORT_CUSTOMIZATION_RUNTIME,
        json!({ "id": "chip", "placements": [{ "at": "#chat-composer", "count": 1 }], "error": null }),
    )
    .await
    .unwrap();
    let report = call(&c, Caller::Agent, methods::CUSTOMIZATION_STATUS, json!({ "id": "chip", "snapshot": true }))
        .await
        .unwrap();
    assert_eq!(report["runtime"]["placements"][0]["count"], 1);
    assert!(report["snapshot"]["error"].as_str().unwrap().contains("No Halterio window"));
    call(&c, Caller::Local, methods::REMOVE_CUSTOMIZATION, json!({ "id": "chip" })).await.unwrap();
    let list = call(&c, Caller::Agent, methods::LIST_CUSTOMIZATIONS, json!({})).await.unwrap();
    assert!(list["customizations"].as_array().unwrap().is_empty());
}

/// A service stops when idle and starts again on the next call, keeping
/// its store.
#[tokio::test]
async fn services_stop_when_idle_and_keep_their_store() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    c.inner.services.set_idle(Duration::from_millis(100));
    call(&c, Caller::Agent, methods::NEW_CUSTOMIZATION, json!({ "id": "counter", "name": "Counter", "capabilities": ["service"] }))
        .await
        .unwrap();
    std::fs::write(
        c.root().join("counter/service.luau"),
        r#"halterio.serve("bump", function() local n = (halterio.get("n") or 0) + 1 halterio.set("n", n) return n end)"#,
    )
    .unwrap();
    c.rescan();
    let digest = status(&c, "counter").await["digest"].clone();
    call(&c, Caller::Local, methods::DECIDE_CUSTOMIZATION, json!({ "id": "counter", "digest": digest, "allow": true }))
        .await
        .unwrap();
    let bump = || call(&c, Caller::Local, methods::CALL_CUSTOMIZATION_SERVICE, json!({ "id": "counter", "method": "bump" }));
    assert_eq!(bump().await.unwrap()["value"], 1);
    assert_eq!(bump().await.unwrap()["value"], 2);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let s = call(&c, Caller::Agent, methods::CUSTOMIZATION_STATUS, json!({ "id": "counter" })).await.unwrap();
    assert_eq!(s["serviceStatus"]["running"], false, "{s}");
    assert_eq!(bump().await.unwrap()["value"], 3);
    let unknown = call(&c, Caller::Local, methods::CALL_CUSTOMIZATION_SERVICE, json!({ "id": "counter", "method": "nope" }))
        .await
        .unwrap();
    assert_eq!(unknown["reason"], "unknown_method");
}

/// Security review 2026-11-26, A-05: another device reaches none of them,
/// not even the list, over the relay or Direct Link.
#[tokio::test]
async fn another_device_reaches_no_customization() {
    let dir = tempfile::tempdir().unwrap();
    let c = Customizations::open(dir.path());
    new_git(&c).await;
    for caller in [Caller::Peer, Caller::DirectLink { device_id: "phone".into() }] {
        for (method, params) in [
            (methods::LIST_CUSTOMIZATIONS, json!({})),
            (methods::READ_CUSTOMIZATION, json!({ "id": "git-status" })),
            (methods::NEW_CUSTOMIZATION, json!({ "id": "chip", "name": "Chip" })),
            (methods::CALL_CUSTOMIZATION_SERVICE, json!({ "id": "git-status", "method": "git" })),
            (methods::CUSTOMIZATION_STATUS, json!({ "id": "git-status", "snapshot": true })),
        ] {
            let refused = call(&c, caller.clone(), method, params).await.unwrap_err();
            assert!(refused.contains("Customizations belong"), "{caller:?} {method}: {refused}");
        }
    }
}
