//! W6 (docs/design/wsl.md §6): the WSL code on real Windows, against a real
//! distro. A Windows engine (in this process, with a temp data dir) turns the
//! distro on through the RPC a person would use, and the checks follow what
//! Settings and the New project picker would show:
//!
//! 1. detection: `ListWslDistros` lists the distro, its version and state;
//! 2. host install: the engine downloads this version's Linux tarball from a
//!    release feed (a local one, served here with its sha256 in
//!    `manifest-<version>.json`), unpacks it inside the distro and starts it;
//! 3. pairing: the distro's engine becomes a paired host, a device named
//!    "`<distro>` (WSL)" with every scope;
//! 4. paths: the distro's root is in the Windows folder browser, Windows can
//!    list it, and a project created there under `\\wsl.localhost\…` moves to
//!    the distro's device with its Linux path;
//! 5. the project: a terminal there is a Linux shell in the project's folder
//!    with the distro's own `PATH`, a mock run answers from the distro, and the
//!    distro's providers and drives are listed through the Windows engine;
//! 6. restart: a new Windows engine reuses the running distro engine and its
//!    pairing; turning the distro off forgets the host and stops the engine.
//!
//! Windows only and opt-in (it installs into the distro's `~/.halterio`):
//!
//! ```powershell
//! $env:HALTERIO_TEST_WSL_DISTRO = 'Ubuntu-22.04'
//! $env:HALTERIO_TEST_WSL_TARBALL = 'C:\…\halterio-0.5.1-linux-x86_64-engine.tar.gz'
//! cargo test -p halterio-engine --test wsl_live -- --ignored --nocapture
//! ```
//!
//! - `HALTERIO_TEST_WSL_DISTRO`: an installed distro (WSL 1 or 2) with `git`.
//! - `HALTERIO_TEST_WSL_TARBALL`: this version's Linux engine tarball
//!   (`scripts/package-linux-engine.sh`, holding
//!   `halterio-<version>-linux-<arch>-engine/halterio-engine`), built for a
//!   glibc no newer than the distro's.
//!
//! `.github/workflows/windows.yml` runs it on a `windows-2022` runner with a
//! WSL 1 Ubuntu (`wsl_live: true`): GitHub's runners can't run WSL 2.
#![cfg(windows)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use halterio_doc::{
    MessagePart, MessageRole, SessionCommandPayload, SessionMessageEntry, TranscriptFrame,
    apply_transcript_frame,
};
use halterio_engine::EngineCore;
use halterio_engine::registry::HarnessRegistry;
use halterio_harness::mock::MockHarness;
use halterio_proto::{AgentEvent, DoneStatus, HarnessId, RunRequest, SandboxLevel};
use halterio_rpc::{RpcClient, methods};
use serde_json::{Value, json};
use sha2::Digest as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::mpsc;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Install, start and pair: a cold WSL 1 distro on a two-core runner.
const CONNECT_WITHIN: Duration = Duration::from_secs(600);
/// Anything else.
const WAIT: Duration = Duration::from_secs(120);
/// The first text the production registry's mock harness streams.
const MOCK_TEXT: &str = "Streaming pipeline";

fn step(what: &str) {
    println!("\n=== W6: {what}");
}

// ---- the distro, from Windows ----

fn wsl_exe() -> PathBuf {
    halterio_engine::wsl::distros::wsl_exe().expect("wsl.exe: WSL isn't installed")
}

/// Run `sh -c script` in the distro, as its default user; stdout.
fn in_distro(distro: &str, script: &str) -> String {
    let out = std::process::Command::new(wsl_exe())
        .args(["-d", distro, "--exec", "sh", "-c", script])
        .output()
        .expect("run wsl.exe");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "in {distro}: {script}\nstdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

/// The distro engines' PIDs (the ones this test's layout started).
fn distro_engines(distro: &str) -> Vec<String> {
    in_distro(
        distro,
        // The brackets keep this `sh -c` itself from matching.
        "pgrep -f '/[.]halterio/wsl-host/app/.*/[h]alterio-engine' || true",
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

// ---- a release feed ----

/// `{edge}/releases/<file>` for the given files, over plain HTTP on
/// loopback; counts the requests per path.
struct Feed {
    url: String,
    hits: Arc<Mutex<HashMap<String, usize>>>,
}

async fn serve_feed(files: HashMap<String, Vec<u8>>) -> Feed {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(Mutex::new(HashMap::new()));
    let files = Arc::new(files);
    let counted = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let files = files.clone();
            let hits = counted.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0u8; 4096];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                let line = String::from_utf8_lossy(&request);
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                *hits.lock().unwrap().entry(path.clone()).or_default() += 1;
                let body = path
                    .strip_prefix("/releases/")
                    .and_then(|file| files.get(file));
                let (status, body) = match body {
                    Some(body) => ("200 OK", body.as_slice()),
                    None => ("404 Not Found", &b"not found"[..]),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(body).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    Feed { url, hits }
}

impl Feed {
    fn hits(&self, file: &str) -> usize {
        self.hits
            .lock()
            .unwrap()
            .get(&format!("/releases/{file}"))
            .copied()
            .unwrap_or(0)
    }
}

// ---- the Windows engine ----

fn registry() -> Arc<HarnessRegistry> {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(MockHarness {
        script: vec![
            AgentEvent::TextDelta {
                text: "Windows mock".into(),
            },
            AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            },
        ],
    }));
    Arc::new(registry)
}

/// The engine as the app runs it, minus sync: remote access (which starts
/// the paired-host links), then the WSL supervisors.
async fn start_engine(data: &Path, feed: &str) -> (EngineCore, RpcClient) {
    let core = EngineCore::assemble(data, registry(), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.start_remote_access().await;
    core.wsl.start(feed);
    let client = halterio_rpc::memory_client(core.rpc_service());
    (core, client)
}

async fn call(client: &RpcClient, method: &str, params: Value) -> Value {
    client
        .call(method, params.clone())
        .await
        .unwrap_or_else(|error| panic!("{method} {params}: {error}"))
}

async fn within<F: std::future::Future>(limit: Duration, what: &str, future: F) -> F::Output {
    tokio::time::timeout(limit, future)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

/// Read `stream` until `found` picks something out of an item.
async fn wait_for<T>(
    stream: &mut mpsc::Receiver<Value>,
    what: &str,
    mut found: impl FnMut(&Value) -> Option<T>,
) -> T {
    within(WAIT, what, async {
        loop {
            let item = stream
                .recv()
                .await
                .unwrap_or_else(|| panic!("stream ended waiting for {what}"));
            if let Some(found) = found(&item) {
                return found;
            }
        }
    })
    .await
}

fn find<'a>(rows: &'a Value, key: &str, value: &str) -> Option<&'a Value> {
    rows.as_array()?.iter().find(|row| row[key] == value)
}

fn distro_view<'a>(overview: &'a Value, distro: &str) -> Option<&'a Value> {
    find(&overview["distros"], "name", distro)
}

/// Follow `WatchWslDistros` until the distro is connected; its host id.
/// Errors on the way are printed: the supervisor retries them.
async fn until_connected(client: &RpcClient, distro: &str, data: &Path) -> String {
    let mut overviews = client
        .subscribe(methods::WATCH_WSL_DISTROS, json!({}))
        .await
        .unwrap();
    let mut seen: Vec<String> = Vec::new();
    let mut last_error = None;
    let result = tokio::time::timeout(CONNECT_WITHIN, async {
        while let Some(overview) = overviews.recv().await {
            let Some(view) = distro_view(&overview, distro) else {
                continue;
            };
            let status = view["status"].as_str().unwrap_or("?").to_owned();
            if seen.last() != Some(&status) {
                println!(
                    "{distro}: {status} {}",
                    view["error"].as_str().unwrap_or("")
                );
                seen.push(status.clone());
            }
            if let Some(error) = view["error"].as_str() {
                last_error = Some(error.to_owned());
            }
            if status == "connected" {
                return view["hostId"].as_str().map(str::to_owned);
            }
        }
        None
    })
    .await;
    match result {
        Ok(Some(host)) => host,
        _ => {
            let log = data.join("wsl").join(format!("{distro}.log"));
            panic!(
                "{distro} didn't connect (statuses {seen:?}); last error: {last_error:?}\n\
                 {}:\n{}",
                log.display(),
                std::fs::read_to_string(&log).unwrap_or_default()
            );
        }
    }
}

// ---- runs and terminals ----

fn run_command(prompt: &str, cwd: &str) -> Value {
    serde_json::to_value(SessionCommandPayload::Run {
        request: RunRequest {
            account: None,
            mcp: None,
            prompt: prompt.into(),
            harness: Some(HarnessId::Mock),
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: cwd.into(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
        },
        message_id: uuid::Uuid::new_v4().to_string(),
    })
    .unwrap()
}

fn assistant_text(entries: &[SessionMessageEntry]) -> String {
    entries
        .iter()
        .filter(|entry| entry.role == MessageRole::Assistant)
        .flat_map(|entry| &entry.parts)
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// `params` for `target`, as the terminal panel sends them
/// (`crates/ui/src/terminal/panel.rs`, `with_target`).
fn targeted(mut params: Value, target: Option<&str>) -> Value {
    if let Some(target) = target {
        params["targetDeviceId"] = json!(target);
    }
    params
}

/// Write `input` to the terminal and read until a line `done` accepts is
/// printed; everything read, also when it never comes.
async fn terminal_until(
    client: &RpcClient,
    target: Option<&str>,
    terminal: &str,
    input: &str,
    done: impl Fn(&str) -> bool,
) -> String {
    let mut stream = client
        .subscribe(
            methods::SUBSCRIBE_TERMINAL,
            targeted(json!({ "terminalId": terminal }), target),
        )
        .await
        .unwrap();
    call(
        client,
        methods::WRITE_TERMINAL,
        targeted(
            json!({ "terminalId": terminal, "data": BASE64.encode(input) }),
            target,
        ),
    )
    .await;
    let mut transcript = Vec::new();
    let _ = tokio::time::timeout(WAIT, async {
        while let Some(item) = stream.recv().await {
            if item["type"] == "data" {
                transcript.extend(BASE64.decode(item["data"].as_str().unwrap()).unwrap());
            }
            if String::from_utf8_lossy(&transcript).lines().any(&done) {
                return;
            }
        }
    })
    .await;
    String::from_utf8_lossy(&transcript).into_owned()
}

/// Checks that don't stop the test: each run on a Windows runner is
/// expensive, so one run reports every independent failure it finds.
#[derive(Default)]
struct Checks(Vec<String>);

impl Checks {
    fn check(&mut self, ok: bool, what: impl std::fmt::Display) {
        if ok {
            println!("ok: {what}");
        } else {
            println!("FAILED: {what}");
            self.0.push(what.to_string());
        }
    }

    fn finish(self) {
        assert!(
            self.0.is_empty(),
            "{} checks failed:\n{}",
            self.0.len(),
            self.0.join("\n")
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs Windows with a WSL distro and a Linux engine tarball; see the module docs"]
async fn a_wsl_distro_becomes_a_device_of_its_own() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();
    let distro = std::env::var("HALTERIO_TEST_WSL_DISTRO")
        .expect("HALTERIO_TEST_WSL_DISTRO: the distro to test, e.g. Ubuntu-22.04");
    let tarball_path = std::env::var("HALTERIO_TEST_WSL_TARBALL")
        .expect("HALTERIO_TEST_WSL_TARBALL: this version's Linux engine tarball");
    let tarball = std::fs::read(&tarball_path).expect("read the tarball");
    let arch = in_distro(&distro, "uname -m").trim().to_owned();
    let file = format!("halterio-{VERSION}-linux-{arch}-engine.tar.gz");
    let manifest_file = format!("manifest-{VERSION}.json");
    let manifest = json!({
        "version": VERSION,
        "files": { &file: { "sha256": format!("{:x}", sha2::Sha256::digest(&tarball)) } },
    });
    let feed = serve_feed(HashMap::from([
        (
            manifest_file.clone(),
            serde_json::to_vec(&manifest).unwrap(),
        ),
        (file.clone(), tarball),
    ]))
    .await;
    let mut checks = Checks::default();

    // A clean slate in the distro: no engine of an earlier run, and a repo.
    for pid in distro_engines(&distro) {
        in_distro(&distro, &format!("kill {pid} || true"));
    }
    let home = in_distro(
        &distro,
        r#"set -e
rm -rf "$HOME/.halterio/wsl-host" "$HOME/w6"
mkdir -p "$HOME/w6/repo"
cd "$HOME/w6/repo"
git init -q
echo w6 > README.md
git add README.md
git -c user.name=W6 -c user.email=w6@example.invalid commit -qm init
printf '%s\n' "$HOME""#,
    )
    .trim()
    .to_owned();
    let repo = format!("{home}/w6/repo");

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let (core, client) = start_engine(&data, &feed.url).await;
    let windows_id = core.device_id.clone();

    step("detection");
    let overview = call(&client, methods::LIST_WSL_DISTROS, json!({})).await;
    println!("{overview:#}");
    assert_eq!(overview["available"], true, "{overview}");
    let view = distro_view(&overview, &distro).unwrap_or_else(|| panic!("{distro} isn't listed"));
    checks.check(
        view["hidden"] == false,
        format!("{distro} isn't hidden: {view}"),
    );
    checks.check(
        view["enabled"] == false,
        format!("{distro} starts off: {view}"),
    );
    checks.check(
        view["status"] == "off",
        format!("{distro}'s status is off: {view}"),
    );
    let version = view["version"].as_u64().unwrap_or(0);
    checks.check(
        matches!(version, 1 | 2),
        format!("{distro}'s WSL version: {view}"),
    );
    println!("{distro} is WSL {version}, {}", view["state"]);

    step("W4: a Windows terminal running the WSL shell");
    let win_folder = dir.path().join("win folder");
    std::fs::create_dir_all(&win_folder).unwrap();
    match client
        .call(methods::SET_TERMINAL_SHELL, json!({ "shell": "wsl" }))
        .await
    {
        Ok(status) => {
            println!("{status}");
            // A Windows folder, and one in the distro (a project there that
            // stayed on the Windows device, as when the distro is off).
            let in_distro_folder = halterio_engine::wsl::paths::to_unc(&distro, &repo).unwrap();
            for (n, (cwd, expected)) in [
                (
                    win_folder.display().to_string(),
                    "/win folder-end".to_owned(),
                ),
                (in_distro_folder, format!("w4-Linux-{repo}-end")),
            ]
            .into_iter()
            .enumerate()
            {
                let opened = client
                    .call(
                        methods::OPEN_TERMINAL,
                        json!({
                            "chatId": format!("w6-wsl-shell-{n}"),
                            "cols": 100,
                            "rows": 30,
                            "cwd": cwd,
                        }),
                    )
                    .await;
                let terminal = match opened {
                    Ok(terminal) => terminal,
                    Err(error) => {
                        checks.check(
                            false,
                            format!("OpenTerminal with the WSL shell in {cwd}: {error}"),
                        );
                        continue;
                    }
                };
                let terminal_id = terminal["id"].as_str().unwrap().to_owned();
                let out = terminal_until(
                    &client,
                    None,
                    &terminal_id,
                    "printf 'w4-%s-%s-end\\n' \"$(uname -s)\" \"$(pwd)\"\r",
                    |line| line.contains("w4-") && !line.contains('%') && line.contains("-end"),
                )
                .await;
                println!("{out}");
                checks.check(
                    out.contains("w4-Linux-/") && out.contains(&expected),
                    format!("the WSL shell starts in {cwd}: {out:?}"),
                );
                let _ = client
                    .call(
                        methods::CLOSE_TERMINAL,
                        json!({ "terminalId": terminal_id }),
                    )
                    .await;
            }
            let _ = client
                .call(
                    methods::SET_TERMINAL_SHELL,
                    json!({ "shell": "commandPrompt" }),
                )
                .await;
        }
        Err(error) => checks.check(false, format!("SetTerminalShell wsl: {error}")),
    }

    step("paths");
    let unc = halterio_engine::wsl::paths::to_unc(&distro, &repo).unwrap();
    let back = halterio_engine::wsl::paths::parse_unc(&unc).unwrap();
    checks.check(
        back.distro == distro && back.path == repo,
        format!("{unc} maps back to {repo} in {distro}: {back:?}"),
    );
    for spelling in [unc.clone(), unc.replacen("wsl.localhost", "wsl$", 1)] {
        let readme = Path::new(&spelling).join("README.md");
        let read = std::fs::read_to_string(&readme);
        println!("{} from Windows: {read:?}", readme.display());
        if spelling == unc {
            checks.check(
                read.is_ok_and(|text| text.trim() == "w6"),
                format!("Windows reads {}", readme.display()),
            );
        }
    }

    step("turn on: install, start, pair");
    let reply = call(
        &client,
        methods::SET_WSL_DISTRO_ENABLED,
        json!({ "name": distro, "enabled": true }),
    )
    .await;
    checks.check(
        distro_view(&reply, &distro).is_some_and(|view| view["enabled"] == true),
        format!("SetWslDistroEnabled answers it turned on: {reply}"),
    );
    let host = until_connected(&client, &distro, &data).await;
    println!("{distro} is device {host}");
    checks.check(
        feed.hits(&manifest_file) == 1,
        format!("{manifest_file} read once: {}", feed.hits(&manifest_file)),
    );
    checks.check(
        feed.hits(&file) == 1,
        format!("{file} downloaded once: {}", feed.hits(&file)),
    );
    let downloads = data.join("wsl").join("downloads");
    let left: Vec<_> = std::fs::read_dir(&downloads)
        .map(|dir| dir.filter_map(Result::ok).map(|e| e.file_name()).collect())
        .unwrap_or_default();
    checks.check(
        left.is_empty(),
        format!("no download left behind: {left:?}"),
    );
    let engine = format!("{home}/.halterio/wsl-host/app/{VERSION}/halterio-engine");
    let reported = in_distro(&distro, &format!("'{engine}' --version"));
    checks.check(
        reported.trim() == format!("halterio-engine {VERSION}"),
        format!("{engine} is this version: {reported}"),
    );
    println!(
        "distros.json: {}",
        std::fs::read_to_string(data.join("wsl").join("distros.json")).unwrap_or_default()
    );

    step("the distro's device");
    let mut devices = client
        .subscribe(methods::WATCH_DEVICES, json!({}))
        .await
        .unwrap();
    let device = wait_for(&mut devices, "the distro's device row", |rows| {
        find(rows, "id", &host).cloned()
    })
    .await;
    println!("{device}");
    checks.check(
        device["name"] == format!("{distro} (WSL)").as_str(),
        format!("the device is named \"{distro} (WSL)\": {device}"),
    );
    checks.check(
        device["platform"] == "linux",
        format!("the device is Linux: {device}"),
    );
    let hosts = call(&client, methods::LIST_REMOTE_HOSTS, json!({})).await;
    let paired = find(&hosts["hosts"], "id", &host);
    println!("paired host: {paired:?}");
    checks.check(
        paired.is_some(),
        format!("{host} is a paired host: {hosts}"),
    );

    step("providers in the distro");
    match client
        .call(methods::LIST_HARNESSES, json!({ "targetDeviceId": host }))
        .await
    {
        Ok(harnesses) => {
            let ids: Vec<&str> = harnesses
                .as_array()
                .map(|list| list.iter().filter_map(|h| h["id"].as_str()).collect())
                .unwrap_or_default();
            println!("harnesses: {ids:?}");
            checks.check(
                ids.contains(&"claude-code"),
                format!("the distro lists Claude Code: {harnesses}"),
            );
        }
        Err(error) => checks.check(false, format!("ListHarnesses on the distro: {error}")),
    }

    step("drives: the distro in Windows' browser, Windows' drives in the distro's");
    let drives = call(&client, methods::LIST_DRIVES, json!({})).await;
    println!("Windows: {drives}");
    let root = find(&drives["drives"], "name", &format!("{distro} (WSL)"))
        .and_then(|drive| drive["path"].as_str())
        .map(str::to_owned);
    checks.check(
        root.is_some(),
        format!("Windows' browser has a root for {distro}: {drives}"),
    );
    let root = root.unwrap_or_else(|| halterio_engine::wsl::paths::to_unc(&distro, "/").unwrap());
    match client
        .call(methods::LIST_FOLDERS, json!({ "path": root }))
        .await
    {
        Ok(listing) => {
            println!("{root}: {listing}");
            checks.check(
                find(&listing["entries"], "name", "etc").is_some(),
                format!("Windows lists {root}: {listing}"),
            );
        }
        Err(error) => checks.check(false, format!("Windows lists {root}: {error}")),
    }
    match client
        .call(methods::LIST_DRIVES, json!({ "targetDeviceId": host }))
        .await
    {
        Ok(theirs) => {
            println!("{distro}: {theirs}");
            checks.check(
                find(&theirs["drives"], "path", "/mnt/c").is_some(),
                format!("the distro's browser has C: at /mnt/c: {theirs}"),
            );
            checks.check(
                find(&theirs["drives"], "path", "/mnt/wsl").is_none(),
                format!("the distro's browser leaves out /mnt/wsl: {theirs}"),
            );
        }
        Err(error) => checks.check(false, format!("ListDrives on the distro: {error}")),
    }

    step("a project under \\\\wsl.localhost moves to the distro");
    let mut spaces = client
        .subscribe(methods::WATCH_SPACES, json!({}))
        .await
        .unwrap();
    let picked = format!("{root}{}", repo.replace('/', "\\"));
    println!("picked {picked}");
    call(
        &client,
        methods::MUTATE,
        json!({
            "op": "createSpace",
            "spaceId": "w6-space",
            "deviceId": windows_id,
            "path": picked,
            "gitDetected": true,
        }),
    )
    .await;
    let space = wait_for(&mut spaces, "the project", |rows| {
        find(rows, "id", "w6-space").cloned()
    })
    .await;
    println!("{space}");
    assert_eq!(
        space["deviceId"],
        host.as_str(),
        "the project stayed on Windows: {space}"
    );
    checks.check(
        space["path"] == repo.as_str(),
        format!("the project's path is {repo}: {space}"),
    );

    step("a terminal in the project");
    call(
        &client,
        methods::MUTATE,
        json!({ "op": "createChat", "chatId": "w6-chat", "spaceId": "w6-space" }),
    )
    .await;
    // Addressed to the chat's device, as the terminal panel does.
    match client
        .call(
            methods::OPEN_TERMINAL,
            targeted(
                json!({ "chatId": "w6-chat", "cols": 100, "rows": 30 }),
                Some(&host),
            ),
        )
        .await
    {
        Ok(terminal) => {
            println!("{terminal}");
            checks.check(
                terminal["cwd"] == repo.as_str(),
                format!("the terminal opens in {repo}: {terminal}"),
            );
            let login = in_distro(&distro, r#"getent passwd "$(id -u)" | cut -d: -f7"#);
            let login = login
                .trim()
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            checks.check(
                terminal["shell"] == login.as_str(),
                format!("the terminal runs the login shell, {login}: {terminal}"),
            );
            let terminal_id = terminal["id"].as_str().unwrap().to_owned();
            // The typed line echoes too; only the printed one has no `%`.
            let out = terminal_until(
                &client,
                Some(&host),
                &terminal_id,
                "printf 'w6-%s-%s-' \"$(uname -s)\" \"$(pwd)\"; case \":$PATH:\" in *:/mnt/[a-z]/*) echo windows-path;; *) echo linux-path;; esac\n",
                |line| line.contains("w6-") && !line.contains('%') && line.trim_end().ends_with("-path"),
            )
            .await;
            println!("{out}");
            checks.check(
                out.contains(&format!("w6-Linux-{repo}-linux-path")),
                format!("a Linux shell in {repo} with the distro's own PATH: {out:?}"),
            );
            let _ = client
                .call(
                    methods::CLOSE_TERMINAL,
                    targeted(json!({ "terminalId": terminal_id }), Some(&host)),
                )
                .await;
        }
        Err(error) => checks.check(false, format!("OpenTerminal in the project: {error}")),
    }

    step("a run in the distro");
    let mut doc = client
        .subscribe(methods::WATCH_DOC_MESSAGES, json!({ "chatId": "w6-chat" }))
        .await
        .unwrap();
    call(
        &client,
        methods::QUEUE_COMMAND,
        json!({ "chatId": "w6-chat", "command": run_command("hello from Windows", &repo) }),
    )
    .await;
    let mut entries = Vec::new();
    let replied = tokio::time::timeout(WAIT, async {
        while !assistant_text(&entries).contains(MOCK_TEXT) {
            let Some(item) = doc.recv().await else { return };
            let frame: TranscriptFrame = serde_json::from_value(item).unwrap();
            apply_transcript_frame(&mut entries, frame).unwrap();
        }
    })
    .await;
    let text = assistant_text(&entries);
    checks.check(
        replied.is_ok() && text.contains(MOCK_TEXT) && !text.contains("Windows mock"),
        format!("the distro's mock harness answers: {text:?}"),
    );
    checks.check(
        core.workspace.chat("w6-chat").unwrap().is_none(),
        "the chat lives on the distro, not on Windows",
    );

    step("a new Windows engine reuses the distro's engine and pairing");
    let before = distro_engines(&distro);
    checks.check(
        before.len() == 1,
        format!("one engine runs in {distro}: {before:?}"),
    );
    drop((devices, spaces, doc, client));
    core.shutdown().await;
    drop(core);
    let (core, client) = start_engine(&data, &feed.url).await;
    let again = until_connected(&client, &distro, &data).await;
    checks.check(
        again == host,
        format!("resumed {host} instead of pairing again ({again})"),
    );
    let after = distro_engines(&distro);
    checks.check(
        after == before,
        format!("the distro's engine kept running: {before:?} → {after:?}"),
    );
    checks.check(
        feed.hits(&file) == 1,
        format!("not downloaded again: {}", feed.hits(&file)),
    );
    let reached = client
        .call(methods::LIST_HARNESSES, json!({ "targetDeviceId": again }))
        .await;
    checks.check(
        reached.is_ok(),
        format!("the distro answers after the restart: {reached:?}"),
    );

    step("turn off");
    let reply = call(
        &client,
        methods::SET_WSL_DISTRO_ENABLED,
        json!({ "name": distro, "enabled": false }),
    )
    .await;
    checks.check(
        distro_view(&reply, &distro).is_some_and(|view| view["status"] == "off"),
        format!("{distro} is off: {reply}"),
    );
    let hosts = call(&client, methods::LIST_REMOTE_HOSTS, json!({})).await;
    checks.check(
        find(&hosts["hosts"], "id", &again).is_none(),
        format!("the host is forgotten: {hosts}"),
    );
    let stopped = tokio::time::timeout(WAIT, async {
        while !distro_engines(&distro).is_empty() {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
    .await;
    checks.check(
        stopped.is_ok(),
        format!("the distro's engine stops: {:?}", distro_engines(&distro)),
    );
    let drives = call(&client, methods::LIST_DRIVES, json!({})).await;
    checks.check(
        find(&drives["drives"], "name", &format!("{distro} (WSL)")).is_none(),
        format!("the root leaves Windows' browser: {drives}"),
    );

    core.shutdown().await;
    checks.finish();
}
