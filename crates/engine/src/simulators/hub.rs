//! The Expo Device Hub process. One per engine, bound to a loopback port and
//! started with `--require-token`: serve-sim exposes a shell-exec route, so
//! nothing may reach the hub without the session token it prints at startup,
//! which only this engine and its own viewport hold.
//!
//! A hub left running by an engine that died without stopping it is stopped
//! by the next one (`hub.json` records its pid and entry). On Windows the
//! harness process type puts the hub in a job that dies with the engine.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use halterio_harness::npm_tools::NpmTool;
use halterio_harness::process::{Child, Command, Stdio};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_util::sync::CancellationToken;

use super::sdk::AndroidSdk;

/// The pinned hub (t3code pins the same release).
pub const HUB: NpmTool = NpmTool {
    package: "expo-device-hub",
    version: "0.19.0-canary-20261023-1357114",
    bin: "expo-device-hub",
};

const READY_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_GRACE: Duration = Duration::from_secs(5);

/// A hub that answered `/readyz`.
#[derive(Debug)]
pub struct StartedHub {
    pub child: Child,
    pub origin: String,
    pub token: String,
    pub started: Instant,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct HubStateFile {
    pid: u32,
    port: u16,
    entry: String,
}

fn state_path(state_dir: &Path) -> PathBuf {
    state_dir.join("hub.json")
}

fn reserve_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

/// The startup line carrying the token: `Local: http://localhost:N/?token=T`.
pub fn token_from_line(line: &str) -> Option<String> {
    let start = line.find("?token=")? + "?token=".len();
    let token: String = line[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    (!token.is_empty()).then_some(token)
}

/// Only a Mac can list Apple simulators; elsewhere the hub's attempt would
/// surface as an error on every listing.
fn platform_args() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &[]
    } else {
        &["--platform", "android"]
    }
}

/// `-camera-* emulated` for SDK emulators too old for the image-file
/// cameras the hub wires by default.
async fn camera_overrides(sdk: &AndroidSdk) -> Option<String> {
    let emulator = sdk.emulator_path()?;
    let mut args = Vec::new();
    for facing in ["front", "back"] {
        let mut cmd = Command::new(&emulator);
        cmd.arg(format!("-help-camera-{facing}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(5), cmd.output()).await
        else {
            continue;
        };
        let help = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if output.status.success() && help.contains("emulated") && !help.contains("imagefile") {
            args.push(format!("-camera-{facing} emulated"));
        }
    }
    (!args.is_empty()).then(|| args.join(" "))
}

/// The hub's PATH: the SDK's tools first, so it finds `adb` and `emulator`,
/// then node's directory, the user's login-shell PATH and ours.
fn hub_path(sdk: &AndroidSdk, node: &Path) -> Option<std::ffi::OsString> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(root) = &sdk.root {
        dirs.push(root.join("platform-tools"));
        dirs.push(root.join("emulator"));
    }
    if let Some(dir) = node.parent() {
        dirs.push(dir.to_path_buf());
    }
    if let Some(user) = halterio_harness::npm_tools::user_path() {
        dirs.extend(std::env::split_paths(&user));
    }
    if let Some(own) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&own));
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|dir| seen.insert(dir.clone()));
    std::env::join_paths(dirs).ok()
}

#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

#[cfg(unix)]
fn terminate(pid: u32) {
    // SAFETY: SIGTERM lets the hub stop its serve-sim and serve-emu helpers.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
}

/// Stop a hub a previous engine left behind. The pid must still run our
/// entry: pids are recycled.
async fn reap_stale(state_dir: &Path) {
    let path = state_path(state_dir);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return;
    };
    let _ = std::fs::remove_file(&path);
    #[cfg(unix)]
    {
        let Ok(previous) = serde_json::from_str::<HubStateFile>(&raw) else {
            return;
        };
        if !pid_alive(previous.pid) {
            return;
        }
        let output = tokio::process::Command::new("ps")
            .args(["-o", "command=", "-p", &previous.pid.to_string()])
            .stdin(std::process::Stdio::null())
            .output()
            .await;
        if let Ok(output) = output
            && String::from_utf8_lossy(&output.stdout).contains(&previous.entry)
        {
            tracing::warn!(
                pid = previous.pid,
                port = previous.port,
                "stopping a device hub left behind by a previous engine"
            );
            terminate(previous.pid);
        }
    }
    #[cfg(not(unix))]
    let _ = raw;
}

/// Start the hub from its installed entry and wait until it answers.
pub async fn start(entry: &Path, state_dir: &Path, sdk: &AndroidSdk) -> Result<StartedHub, String> {
    reap_stale(state_dir).await;
    std::fs::create_dir_all(state_dir)
        .map_err(|e| format!("could not create {}: {e}", state_dir.display()))?;
    let (node, mut args) = halterio_harness::npm_tools::launch(entry).map_err(|e| e.to_string())?;
    let port = reserve_port().map_err(|e| format!("could not reserve a loopback port: {e}"))?;
    args.extend(
        [
            "--port",
            &port.to_string(),
            "--host",
            "127.0.0.1",
            "--require-token",
            "--hide-sidebar",
            "--hide-boot-device",
        ]
        .map(str::to_string),
    );
    args.extend(platform_args().iter().map(|a| a.to_string()));

    let mut cmd = Command::new(&node);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    halterio_harness::compose_child_path(&mut cmd, &node);
    if let Some(path) = hub_path(sdk, &node) {
        cmd.env("PATH", path);
    }
    cmd.env("FORCE_COLOR", "0").env("NO_COLOR", "1");
    if let Some(root) = &sdk.root {
        cmd.env("ANDROID_HOME", root);
        if let Some(overrides) = camera_overrides(sdk).await {
            let extra = std::env::var("EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS").unwrap_or_default();
            let joined = [overrides, extra]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            cmd.env("EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS", joined);
        }
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        // SSH sessions can lack the directory where the emulator publishes
        // its gRPC token.
        use std::os::unix::fs::MetadataExt;
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let dir = format!("/run/user/{uid}");
        if std::fs::metadata(&dir).is_ok_and(|m| m.is_dir() && m.uid() == uid) {
            cmd.env("XDG_RUNTIME_DIR", dir);
        }
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not start the device hub: {e}"))?;
    let pid = child.id().unwrap_or_default();
    let (token_tx, token_rx) = tokio::sync::oneshot::channel::<String>();
    if let Some(stdout) = child.stdout.take() {
        tokio::spawn(async move {
            let mut token_tx = Some(token_tx);
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(token) = token_from_line(&line)
                    && let Some(tx) = token_tx.take()
                {
                    let _ = tx.send(token);
                    continue;
                }
                let line = line.trim();
                if !line.is_empty() {
                    tracing::debug!(target: "halterio_engine::simulators::hub", pid, "{line}");
                }
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let line = line.trim();
                if !line.is_empty() {
                    tracing::debug!(target: "halterio_engine::simulators::hub", pid, "{line}");
                }
            }
        });
    }

    let origin = format!("http://127.0.0.1:{port}");
    let ready = async {
        let token = token_rx
            .await
            .map_err(|_| "the device hub exited before it was ready".to_string())?;
        let http = reqwest::Client::new();
        loop {
            let answered = http
                .get(format!("{origin}/readyz"))
                .timeout(Duration::from_secs(2))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success());
            if answered {
                return Ok::<_, String>(token);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let token = match tokio::time::timeout(READY_TIMEOUT, ready).await {
        Ok(Ok(token)) => token,
        Ok(Err(e)) => {
            stop(child).await;
            return Err(e);
        }
        Err(_) => {
            stop(child).await;
            return Err(format!(
                "the device hub did not answer within {} seconds",
                READY_TIMEOUT.as_secs()
            ));
        }
    };
    let record = HubStateFile {
        pid,
        port,
        entry: entry.display().to_string(),
    };
    if let Ok(json) = serde_json::to_string(&record) {
        let _ = std::fs::write(state_path(state_dir), json);
    }
    tracing::info!(pid, port, "device hub started");
    Ok(StartedHub {
        child,
        origin,
        token,
        started: Instant::now(),
    })
}

/// Stop a hub: SIGTERM first so it stops its helpers, then kill.
pub async fn stop(mut child: Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        terminate(pid);
        if tokio::time::timeout(STOP_GRACE, child.wait()).await.is_ok() {
            return;
        }
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
}

/// Wait for the hub to exit, or stop it when `cancel` fires. `true` when it
/// exited by itself.
pub async fn supervise(mut child: Child, cancel: CancellationToken, state_dir: PathBuf) -> bool {
    let exited = tokio::select! {
        status = child.wait() => {
            tracing::warn!(?status, "device hub exited");
            true
        }
        _ = cancel.cancelled() => false,
    };
    if !exited {
        stop(child).await;
    }
    let _ = std::fs::remove_file(state_path(&state_dir));
    exited
}
