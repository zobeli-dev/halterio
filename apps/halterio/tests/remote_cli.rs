//! `halterio remote …` against a real background engine on a temp data dir:
//! enable, pair (the test plays the device), cancel a pairing with Ctrl-C,
//! list, revoke, audit and disable. Using the paired device over Direct Link
//! is covered in `crates/engine/tests/remote_link.rs`.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use halterio_remote::{Identity, Offer, PairRequest, PairingClient, Scopes};
use serde_json::Value;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Engine {
    child: Child,
    dir: tempfile::TempDir,
    port: u16,
}

impl Engine {
    fn start() -> Engine {
        let dir = tempfile::tempdir().unwrap();
        let port = free_port();
        let child = Command::new(env!("CARGO_BIN_EXE_halterio-engine"))
            .env("HALTERIO_DATA_DIR", dir.path())
            .env("HALTERIO_IPC_PORT", port.to_string())
            // Development auth with no bearer: an offline runtime.
            .env("HALTERIO_WORKOS_CLIENT_ID", "")
            .env_remove("HALTERIO_EDGE_TOKEN")
            .env("HALTERIO_EDGE_URL", "http://127.0.0.1:1")
            .env("HALTERIO_DISABLE_NOTIFICATIONS", "1")
            .env("HALTERIO_AUTO_UPDATE", "0")
            .spawn()
            .expect("start the background engine");
        let engine = Engine { child, dir, port };
        let deadline = Instant::now() + Duration::from_secs(60);
        while engine.cli(&["remote", "status"]).status.code() != Some(0) {
            assert!(Instant::now() < deadline, "the engine never served IPC");
            std::thread::sleep(Duration::from_millis(200));
        }
        engine
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_halterio"));
        command
            .args(args)
            .env("HALTERIO_DATA_DIR", self.dir.path())
            .env("HALTERIO_IPC_PORT", self.port.to_string())
            .env_remove("HALTERIO_IPC_TOKEN")
            .env_remove("HALTERIO_IPC_TOKEN_FILE")
            .stdin(Stdio::null());
        command
    }

    fn cli(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run halterio")
    }

    /// Run and expect success; returns stdout.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.cli(args);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "halterio {args:?} failed: {}\n{stdout}",
            String::from_utf8_lossy(&out.stderr)
        );
        stdout
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        serde_json::from_str(&self.ok(&args)).expect("json output")
    }

    /// Run and expect failure; returns stderr.
    fn fails(&self, args: &[&str]) -> String {
        let out = self.cli(args);
        assert!(!out.status.success(), "halterio {args:?} succeeded");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let stopped = runtime.block_on(async {
            let client = halterio_rpc::connect_ipc(self.port, Some(self.dir.path())).await?;
            client
                .call(halterio_rpc::methods::STOP_ENGINE, serde_json::json!({}))
                .await
        });
        if stopped.is_ok() {
            let deadline = Instant::now() + Duration::from_secs(30);
            while Instant::now() < deadline {
                if self.child.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `pair --json` running in the background, read one event at a time.
struct Pairing {
    child: Child,
    lines: std::io::Lines<BufReader<std::process::ChildStdout>>,
}

impl Pairing {
    fn start(engine: &Engine, args: &[&str]) -> Pairing {
        let mut child = engine
            .command(args)
            .stdout(Stdio::piped())
            .spawn()
            .expect("run halterio remote pair");
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Pairing { child, lines }
    }

    fn event(&mut self) -> Value {
        let line = self
            .lines
            .next()
            .expect("pair ended early")
            .expect("read pair output");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"))
    }

    fn wait(mut self) -> std::process::ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                panic!("halterio remote pair didn't exit");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

async fn pair_as_phone(offer: &Offer) -> halterio_remote::Result<halterio_remote::PairedHost> {
    let identity = Identity::generate()?;
    let request = PairRequest {
        name: "Test phone".into(),
        platform: "ios".into(),
        app_version: "0.0.0".into(),
        requested_scopes: None,
    };
    halterio_remote::client::pair(
        &offer.addrs[0],
        &identity,
        PairingClient::Offer(offer.clone()),
        &request,
    )
    .await
}

#[test]
fn no_engine_is_a_clear_error() {
    let out = Command::new(env!("CARGO_BIN_EXE_halterio"))
        .args(["remote", "status"])
        .env("HALTERIO_DATA_DIR", tempfile::tempdir().unwrap().path())
        .env("HALTERIO_IPC_PORT", free_port().to_string())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no engine listening"), "{stderr}");
}

#[test]
fn enable_pair_list_revoke_and_disable() {
    let engine = Engine::start();
    let status = engine.json(&["remote", "status"]);
    assert_eq!(status["enabled"], false, "{status}");
    assert!(
        engine
            .fails(&["remote", "pair"])
            .contains("halterio remote enable"),
    );
    // `all` asks first; with no terminal and no --yes it refuses.
    assert!(
        engine
            .fails(&["remote", "enable", "--bind", "all"])
            .contains("--yes")
    );

    let remote_port = free_port().to_string();
    let text = engine.ok(&[
        "remote",
        "enable",
        "--bind",
        "127.0.0.1",
        "--port",
        &remote_port,
    ]);
    assert!(text.contains("Remote access: on, listening"), "{text}");
    assert!(text.contains(&format!("127.0.0.1:{remote_port}")), "{text}");
    let status = engine.json(&["remote", "status"]);
    let host_fingerprint = status["fingerprint"].as_str().unwrap().to_string();

    // Pair, approving from the command line, saving it under another name.
    let mut pairing = Pairing::start(
        &engine,
        &[
            "remote",
            "pair",
            "--approve",
            "--name",
            "CI phone",
            "--json",
        ],
    );
    let offer_event = pairing.event();
    assert_eq!(offer_event["event"], "offer", "{offer_event}");
    assert_eq!(offer_event["hostFingerprint"], host_fingerprint.as_str());
    assert_eq!(offer_event["code"].as_str().unwrap().len(), 14);
    let offer = Offer::parse(offer_event["uri"].as_str().unwrap()).unwrap();
    assert_eq!(offer.addrs, [format!("127.0.0.1:{remote_port}")]);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let host = runtime.block_on(pair_as_phone(&offer)).expect("paired");
    assert_eq!(host.scopes, Scopes::phone());
    let request = pairing.event();
    assert_eq!(request["event"], "request", "{request}");
    assert_eq!(request["name"], "Test phone");
    let paired = pairing.event();
    assert_eq!(paired["event"], "paired", "{paired}");
    assert_eq!(paired["device"]["name"], "CI phone");
    assert!(pairing.wait().success());

    // Ctrl-C closes the offer: nobody can pair with it afterwards.
    #[cfg(unix)]
    {
        let mut pairing = Pairing::start(&engine, &["remote", "pair", "--json"]);
        let offer_event = pairing.event();
        let offer = Offer::parse(offer_event["uri"].as_str().unwrap()).unwrap();
        // Let it subscribe and install its handler before the signal.
        std::thread::sleep(Duration::from_millis(500));
        unsafe { libc::kill(pairing.child.id() as i32, libc::SIGINT) };
        assert_eq!(pairing.event()["event"], "cancelled");
        assert_eq!(pairing.wait().code(), Some(130));
        assert!(runtime.block_on(pair_as_phone(&offer)).is_err());
    }

    let list = engine.json(&["remote", "list"]);
    let devices = list["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 1, "{list}");
    assert_eq!(devices[0]["name"], "CI phone");
    assert_eq!(
        devices[0]["scopes"],
        serde_json::json!(["observe", "drive", "review"])
    );
    let text = engine.ok(&["remote", "list"]);
    assert!(text.contains("CI phone") && text.contains("ios"), "{text}");

    assert!(
        engine
            .fails(&["remote", "revoke", "nobody"])
            .contains("no paired device")
    );
    let text = engine.ok(&["remote", "revoke", "ci phone"]);
    assert!(text.starts_with("Revoked CI phone"), "{text}");
    let list = engine.json(&["remote", "list"]);
    assert_eq!(list["devices"][0]["revoked"], true, "{list}");

    let id = list["devices"][0]["id"].as_str().unwrap();
    let audit = engine.json(&["remote", "audit", id]);
    assert!(audit["entries"].is_array(), "{audit}");

    let text = engine.ok(&["remote", "disable"]);
    assert!(text.contains("off"), "{text}");
    assert_eq!(engine.json(&["remote", "status"])["listening"], false);
    assert!(
        engine
            .fails(&["remote", "pair"])
            .contains("halterio remote enable")
    );
}
