//! Runs on a sandbox's engine (docs/design/cloud-sandboxes.md, "A run").
//!
//! A run is a shell command in its own process group, with its own env, a
//! deadline and a kill. Its output (stdout and stderr, interleaved) goes to a
//! file, capped, so a run outlives the call that started it and anyone can
//! read it again from any offset. While a run is alive the engine counts as
//! busy for `halterio idle` ([`busy_reason`]), so the edge never stops a
//! sandbox under a running build.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

/// Output a run's file keeps; past it, bytes are counted, not kept.
pub const OUTPUT_CAP: u64 = 256 * 1024 * 1024;
/// How long a stopped run's process group gets between TERM and KILL.
const KILL_GRACE: Duration = Duration::from_secs(5);
/// After a blocking run's shell exits, how long what it left behind may
/// still hold its output open before the group is killed.
const LEFTOVER_GRACE: Duration = Duration::from_secs(2);
/// How often a background run whose shell exited looks for its group.
const GROUP_POLL: Duration = Duration::from_secs(1);

static LIVE: AtomicUsize = AtomicUsize::new(0);
static LAST_END_MS: AtomicI64 = AtomicI64::new(0);

/// Why this engine is busy, while a sandbox run is alive.
pub fn busy_reason() -> Option<String> {
    match LIVE.load(Ordering::SeqCst) {
        0 => None,
        1 => Some("a sandbox run is going".into()),
        n => Some(format!("{n} sandbox runs are going")),
    }
}

/// Unix ms the last run ended (0: none since start), for the idle clock.
pub fn last_end_ms() -> i64 {
    LAST_END_MS.load(Ordering::SeqCst)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// How a run ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exit {
    /// `None` when a signal ended it (a stop, a timeout).
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub timed_out: bool,
    #[serde(default)]
    pub killed: bool,
    /// The engine restarted under it: what it did after that is unknown.
    #[serde(default)]
    pub lost: bool,
    /// A blocking run's shell exited and left processes in its group (a
    /// server started with `&`): they were killed with it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub leftovers: bool,
    pub duration_ms: u64,
    /// All the bytes it wrote, kept or not.
    pub bytes: u64,
}

/// What a run is asked to do.
#[derive(Debug, Clone, Default)]
pub struct Spec {
    pub run_id: String,
    pub command: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub timeout: Duration,
    /// A background run lives as long as its process group (a server
    /// started with `&` keeps it going); a blocking one ends with its
    /// shell, and what it left behind is killed.
    pub background: bool,
}

struct Live {
    /// Bytes written so far; ticks on every write.
    bytes: watch::Receiver<u64>,
    /// `Some` once it ended.
    exit: watch::Receiver<Option<Exit>>,
    stop: tokio::sync::Notify,
}

/// The runs of one sandbox engine, by run id. Clones share them.
#[derive(Clone)]
pub struct Runs {
    live: Arc<Mutex<HashMap<String, Arc<Live>>>>,
    /// Output a run's file keeps ([`OUTPUT_CAP`]).
    cap: u64,
    /// Run commands in a login shell (the image's profile sets PATH). Tests
    /// turn it off: a developer's own profile prints things.
    login: bool,
}

impl Default for Runs {
    fn default() -> Self {
        Self::with_cap(OUTPUT_CAP)
    }
}

/// A run as a reader sees it: bytes so far, and how it ended.
pub struct Watch {
    pub log: PathBuf,
    pub bytes: watch::Receiver<u64>,
    pub exit: watch::Receiver<Option<Exit>>,
}

fn log_path(dir: &Path, run_id: &str) -> PathBuf {
    dir.join(format!("{run_id}.log"))
}

fn exit_path(dir: &Path, run_id: &str) -> PathBuf {
    dir.join(format!("{run_id}.exit.json"))
}

impl Runs {
    pub fn with_cap(cap: u64) -> Self {
        Self {
            live: Arc::default(),
            cap,
            login: true,
        }
    }

    /// Commands in a plain shell, not a login one.
    pub fn plain(mut self) -> Self {
        self.login = false;
        self
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Live>>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether any of `ids` is still running.
    pub fn any_live<'a>(&self, mut ids: impl Iterator<Item = &'a str>) -> Option<String> {
        let live = self.lock();
        ids.find(|id| live.get(*id).is_some_and(|run| run.exit.borrow().is_none()))
            .map(str::to_owned)
    }

    /// Start `spec`, its output in `dir`. The pid.
    pub fn start(&self, dir: &Path, spec: Spec) -> Result<Option<u32>, String> {
        if spec.run_id.is_empty()
            || !spec
                .run_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err("a run id is letters, digits, - and _".into());
        }
        if self.lock().contains_key(&spec.run_id) || log_path(dir, &spec.run_id).exists() {
            return Err(format!("run {} already exists", spec.run_id));
        }
        std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        let log = std::fs::File::create(log_path(dir, &spec.run_id))
            .map_err(|e| format!("creating the run’s log: {e}"))?;
        let mut cmd = shell(&spec.command, self.login);
        cmd.current_dir(&spec.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("HALTERIO_SANDBOX", "1")
            .kill_on_drop(true);
        for (key, value) in &spec.env {
            cmd.env(key, value);
        }
        let (mut child, group) =
            Group::spawn(cmd).map_err(|e| format!("couldn’t start the command: {e}"))?;
        let pid = child.id();
        let (bytes_tx, bytes_rx) = watch::channel(0u64);
        let (exit_tx, exit_rx) = watch::channel(None);
        let live = Arc::new(Live {
            bytes: bytes_rx,
            exit: exit_rx,
            stop: tokio::sync::Notify::new(),
        });
        self.lock().insert(spec.run_id.clone(), live.clone());
        LIVE.fetch_add(1, Ordering::SeqCst);

        let writer = Arc::new(tokio::sync::Mutex::new((
            tokio::fs::File::from_std(log),
            0u64,
        )));
        let mut readers = Vec::new();
        for pipe in [
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
        ]
        .into_iter()
        .flatten()
        {
            let writer = writer.clone();
            let bytes_tx = bytes_tx.clone();
            readers.push(tokio::spawn(copy_capped(pipe, writer, bytes_tx, self.cap)));
        }
        let exit_file = exit_path(dir, &spec.run_id);
        let started = Instant::now();
        let timeout = spec.timeout;
        let background = spec.background;
        let runs = self.clone();
        let run_id = spec.run_id.clone();
        tokio::spawn(async move {
            let ended =
                supervise(&mut child, group, &live, timeout, background, &mut readers).await;
            let bytes = *bytes_tx.borrow();
            let exit = Exit {
                exit_code: ended
                    .status
                    .and_then(|s| s.code())
                    .filter(|_| !ended.killed && !ended.timed_out),
                timed_out: ended.timed_out,
                killed: ended.killed,
                lost: false,
                leftovers: ended.leftovers,
                duration_ms: started.elapsed().as_millis() as u64,
                bytes,
            };
            if let Ok(json) = serde_json::to_vec(&exit) {
                let _ = std::fs::write(&exit_file, json);
            }
            let _ = exit_tx.send(Some(exit));
            LIVE.fetch_sub(1, Ordering::SeqCst);
            LAST_END_MS.store(now_ms(), Ordering::SeqCst);
            // Keep the ended run readable from memory a while; the files stay.
            tokio::time::sleep(Duration::from_secs(60)).await;
            runs.lock().remove(&run_id);
        });
        Ok(pid)
    }

    /// Stop a run: TERM to its process group, KILL after a grace period.
    /// Whether it was running (then it ends, whichever phase it is in: its
    /// shell, or what its shell left behind).
    pub fn stop(&self, run_id: &str) -> bool {
        let Some(live) = self.lock().get(run_id).cloned() else {
            return false;
        };
        if live.exit.borrow().is_some() {
            return false;
        }
        live.stop.notify_one();
        true
    }

    /// Follow `run_id` in `dir`: live from memory, else from its files (an
    /// engine restart in between makes a run with no exit file `lost`).
    pub fn watch(&self, dir: &Path, run_id: &str) -> Option<Watch> {
        let log = log_path(dir, run_id);
        if let Some(live) = self.lock().get(run_id) {
            return Some(Watch {
                log,
                bytes: live.bytes.clone(),
                exit: live.exit.clone(),
            });
        }
        let size = std::fs::metadata(&log).ok()?.len();
        let exit = std::fs::read(exit_path(dir, run_id))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Exit>(&bytes).ok())
            .unwrap_or(Exit {
                lost: true,
                bytes: size,
                ..Exit::default()
            });
        let (_, bytes) = watch::channel(size);
        let (_, exit) = watch::channel(Some(exit));
        Some(Watch { log, bytes, exit })
    }
}

impl Watch {
    /// Up to `limit` kept bytes from `offset`.
    pub async fn read(&self, offset: u64, limit: usize) -> std::io::Result<Vec<u8>> {
        read_at(&self.log, offset, limit).await
    }
}

/// How much of `bytes` ends on a whole UTF-8 character: a character cut
/// at the end (1–3 bytes of it) is left out, for the next read to finish.
/// Bytes that aren't UTF-8 at all are kept as they are.
pub fn utf8_complete(bytes: &[u8]) -> usize {
    let len = bytes.len();
    for back in 1..=len.min(4) {
        let byte = bytes[len - back];
        if byte & 0b1100_0000 == 0b1000_0000 {
            continue; // a continuation byte: look further back
        }
        let needs = match byte {
            0x00..=0x7f => 1,
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => return len,
        };
        return if back < needs { len - back } else { len };
    }
    len
}

/// How many bytes at the start of `bytes` are the rest of a character cut
/// before it (at most 3).
pub fn utf8_lead(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take(3)
        .take_while(|b| *b & 0b1100_0000 == 0b1000_0000)
        .count()
}

/// Up to `limit` bytes of `path` from `offset`.
pub async fn read_at(path: &Path, offset: u64, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    use tokio::io::AsyncSeekExt;
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut buf = vec![0u8; limit];
    let mut filled = 0;
    while filled < limit {
        let n = file.read(&mut buf[filled..]).await?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);
    Ok(buf)
}

async fn copy_capped(
    mut pipe: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
    writer: Arc<tokio::sync::Mutex<(tokio::fs::File, u64)>>,
    bytes: watch::Sender<u64>,
    cap: u64,
) {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = match pipe.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut guard = writer.lock().await;
        let (file, kept) = &mut *guard;
        let room = cap.saturating_sub(*kept) as usize;
        if room > 0 {
            let take = n.min(room);
            if file.write_all(&buf[..take]).await.is_ok() {
                *kept += take as u64;
                let _ = file.flush().await;
            }
        }
        bytes.send_modify(|total| *total += n as u64);
    }
}

/// How [`supervise`] saw a run end.
struct Ended {
    status: Option<std::process::ExitStatus>,
    killed: bool,
    timed_out: bool,
    leftovers: bool,
}

/// Watch a run to its end: its shell, then what the shell left in its
/// process group, with the deadline and a stop in force the whole time.
///
/// - A **blocking** run ends with its shell. Whatever is left in its group
///   (`sleep 600 &`, `npm run dev &`) gets [`LEFTOVER_GRACE`] to let go of
///   the output, then the group is killed: a leftover that keeps the pipe
///   open would otherwise keep the run, and the sandbox's busy flag, alive
///   for ever.
/// - A **background** run lives as long as its group: a shell that starts
///   a server with `&` and exits leaves a live run, and a stop or the
///   deadline kills the whole group. A process that leaves the group
///   (`setsid`, a double fork into a new session) is out of reach of both,
///   as it is of any process-group kill; it runs until the sandbox stops.
///
/// The output readers are aborted at the end either way, so a process
/// outside the group holding the pipe can't keep the run open.
async fn supervise(
    child: &mut tokio::process::Child,
    group: Group,
    live: &Live,
    timeout: Duration,
    background: bool,
    readers: &mut [tokio::task::JoinHandle<()>],
) -> Ended {
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let mut ended = Ended {
        status: None,
        killed: false,
        timed_out: false,
        leftovers: false,
    };
    tokio::select! {
        status = child.wait() => ended.status = status.ok(),
        () = &mut deadline => {
            ended.timed_out = true;
            ended.status = group.kill(child).await;
        }
        () = live.stop.notified() => {
            ended.killed = true;
            ended.status = group.kill(child).await;
        }
    }
    // A finished `JoinHandle` must not be polled again.
    let mut drained = false;
    if !ended.killed && !ended.timed_out {
        if background {
            // The group is the run: wait for it to empty, or for the
            // deadline or a stop.
            while group.alive() {
                tokio::select! {
                    () = tokio::time::sleep(GROUP_POLL) => {}
                    () = &mut deadline => {
                        ended.timed_out = true;
                        group.signal(true).await;
                        break;
                    }
                    () = live.stop.notified() => {
                        ended.killed = true;
                        group.signal(true).await;
                        break;
                    }
                }
            }
        } else {
            let drain = futures::future::join_all(readers.iter_mut());
            tokio::select! {
                _ = drain => drained = true,
                () = tokio::time::sleep(LEFTOVER_GRACE) => {}
                () = &mut deadline => ended.timed_out = true,
                () = live.stop.notified() => ended.killed = true,
            }
            ended.leftovers = group.alive();
            group.signal(false).await;
        }
    }
    // Whatever still holds the pipes (outside the group) doesn't hold the
    // run: what was read is kept, the rest isn't waited for.
    if !drained {
        let _ = tokio::time::timeout(
            Duration::from_millis(200),
            futures::future::join_all(readers.iter_mut()),
        )
        .await;
    }
    for reader in readers.iter() {
        reader.abort();
    }
    ended
}

#[cfg(all(test, windows))]
mod windows_fixture;
#[cfg(all(test, windows))]
use windows_fixture::{Group, shell};

#[cfg(not(all(test, windows)))]
struct Group {
    #[cfg(unix)]
    pid: Option<u32>,
}

#[cfg(not(all(test, windows)))]
impl Group {
    fn spawn(mut cmd: tokio::process::Command) -> std::io::Result<(tokio::process::Child, Self)> {
        #[cfg(unix)]
        cmd.process_group(0);
        let child = cmd.spawn()?;
        let group = Self {
            #[cfg(unix)]
            pid: child.id(),
        };
        Ok((child, group))
    }

    /// Whether any process is left in the group.
    fn alive(&self) -> bool {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // SAFETY: signal 0 only asks whether the group has a member.
            return unsafe { libc::killpg(pid as libc::pid_t, 0) } == 0;
        }
        false
    }

    /// End what is left of a run's group whose shell already exited: at once
    /// (`gentle: false`), or TERM first and KILL after [`KILL_GRACE`].
    async fn signal(&self, gentle: bool) {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            if gentle && self.alive() {
                // SAFETY: signals the process group this module's spawn created.
                unsafe {
                    libc::killpg(pid as libc::pid_t, libc::SIGTERM);
                }
                let deadline = Instant::now() + KILL_GRACE;
                while self.alive() && Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            if self.alive() {
                // SAFETY: as above.
                unsafe {
                    libc::killpg(pid as libc::pid_t, libc::SIGKILL);
                }
            }
        }
        #[cfg(not(unix))]
        let _ = gentle;
    }

    async fn kill(&self, child: &mut tokio::process::Child) -> Option<std::process::ExitStatus> {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // SAFETY: signals the process group this module's spawn created.
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGTERM);
            }
            if let Ok(status) = tokio::time::timeout(KILL_GRACE, child.wait()).await {
                // The shell is gone; take whatever it left in its group too.
                unsafe {
                    libc::killpg(pid as libc::pid_t, libc::SIGKILL);
                }
                return status.ok();
            }
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
            }
        }
        let _ = child.start_kill();
        tokio::time::timeout(KILL_GRACE, child.wait())
            .await
            .ok()
            .and_then(Result::ok)
    }
}

#[cfg(unix)]
fn shell(command: &str, login: bool) -> tokio::process::Command {
    // A login shell, so the image's profile puts its toolchains on PATH.
    let bash = Path::new("/bin/bash");
    let mut cmd = if bash.exists() {
        let mut cmd = tokio::process::Command::new(bash);
        cmd.arg(if login { "-lc" } else { "-c" });
        cmd
    } else {
        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.arg("-c");
        cmd
    };
    cmd.arg(command);
    cmd
}

#[cfg(not(any(unix, all(test, windows))))]
fn shell(command: &str, _login: bool) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("cmd.exe");
    cmd.arg("/C").arg(command);
    cmd
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;

    fn spec(id: &str, command: &str, cwd: &Path, timeout: Duration) -> Spec {
        Spec {
            run_id: id.into(),
            command: command.into(),
            cwd: cwd.to_path_buf(),
            env: Vec::new(),
            timeout,
            background: false,
        }
    }

    async fn ended(runs: &Runs, dir: &Path, id: &str) -> Exit {
        let mut watch = runs.watch(dir, id).unwrap();
        loop {
            if let Some(exit) = watch.exit.borrow().clone() {
                return exit;
            }
            watch.exit.changed().await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_run_reports_its_exit_code_output_and_env() {
        let dir = tempfile::tempdir().unwrap();
        let runs = Runs::default().plain();
        let mut run = spec(
            "r1",
            "echo out; echo err >&2; echo $ONLY_HERE; exit 3",
            dir.path(),
            Duration::from_secs(30),
        );
        run.env = vec![("ONLY_HERE".into(), "secret-ish".into())];
        runs.start(dir.path(), run).unwrap();
        assert!(busy_reason().is_some());
        let exit = ended(&runs, dir.path(), "r1").await;
        assert_eq!(exit.exit_code, Some(3));
        let text = String::from_utf8(
            read_at(&dir.path().join("r1.log"), 0, 1 << 20)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(
            text.contains("out\n") && text.contains("err\n") && text.contains("secret-ish"),
            "{text}"
        );
        assert_eq!(exit.bytes, text.len() as u64);
        // Readable again after it ended, from any offset.
        let watch = runs.watch(dir.path(), "r1").unwrap();
        assert_eq!(watch.read(1, 3).await.unwrap(), &text.as_bytes()[1..4]);
        assert!(
            runs.start(
                dir.path(),
                spec("r1", "true", dir.path(), Duration::from_secs(1))
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn a_timeout_kills_the_whole_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let runs = Runs::default().plain();
        let marker = dir.path().join("child-ran");
        let command = "(sleep 3; touch child-ran) & sleep 30";
        runs.start(
            dir.path(),
            spec("r2", command, dir.path(), Duration::from_millis(300)),
        )
        .unwrap();
        let exit = ended(&runs, dir.path(), "r2").await;
        assert!(exit.timed_out && exit.exit_code.is_none(), "{exit:?}");
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!marker.exists(), "the background child outlived the kill");
    }

    #[tokio::test]
    async fn a_stopped_background_run_reads_as_killed() {
        let dir = tempfile::tempdir().unwrap();
        let runs = Runs::default().plain();
        runs.start(
            dir.path(),
            spec(
                "r3",
                "echo up; sleep 60",
                dir.path(),
                Duration::from_secs(600),
            ),
        )
        .unwrap();
        assert_eq!(
            runs.any_live(["x", "r3"].into_iter()).as_deref(),
            Some("r3")
        );
        let mut watch = runs.watch(dir.path(), "r3").unwrap();
        while *watch.bytes.borrow() == 0 {
            watch.bytes.changed().await.unwrap();
        }
        assert!(runs.stop("r3"));
        let exit = ended(&runs, dir.path(), "r3").await;
        assert!(exit.killed && exit.exit_code.is_none());
        assert_eq!(runs.any_live(["r3"].into_iter()), None);
        assert!(!runs.stop("r3"));
    }

    fn alive(pid_file: &Path) -> bool {
        let pid: i32 = std::fs::read_to_string(pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        #[cfg(windows)]
        return windows_fixture::pid_alive(pid);
        #[cfg(unix)]
        // SAFETY: signal 0 only asks whether the process exists.
        unsafe {
            libc::kill(pid, 0) == 0
        }
    }

    /// Review finding 2: a blocking run whose shell leaves a process holding
    /// its output (`npm run dev &`) used to wait for end-of-file for ever.
    #[tokio::test]
    async fn a_blocking_run_ends_with_its_shell_and_takes_its_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let runs = Runs::default().plain();
        let pid = dir.path().join("pid");
        let command = "sleep 600 & echo $! > pid; echo started";
        let began = Instant::now();
        runs.start(
            dir.path(),
            spec("r6", command, dir.path(), Duration::from_secs(600)),
        )
        .unwrap();
        let exit = ended(&runs, dir.path(), "r6").await;
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(exit.exit_code, Some(0), "{exit:?}");
        assert!(
            exit.leftovers && !exit.killed && !exit.timed_out,
            "{exit:?}"
        );
        let text = read_at(&dir.path().join("r6.log"), 0, 1024).await.unwrap();
        assert_eq!(text, b"started\n");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!alive(&pid), "the leftover outlived its run");
    }

    /// A background run is its process group: a server started with `&`
    /// keeps it live after the shell exits, and a stop or the deadline
    /// still reaches it.
    #[tokio::test]
    async fn a_background_run_lives_with_its_group_and_a_stop_still_ends_it() {
        let dir = tempfile::tempdir().unwrap();
        let runs = Runs::default().plain();
        let pid = dir.path().join("pid");
        let command = "sleep 600 & echo $! > pid; echo started";
        let mut background = spec("r7", command, dir.path(), Duration::from_secs(600));
        background.background = true;
        runs.start(dir.path(), background).unwrap();
        let mut watch = runs.watch(dir.path(), "r7").unwrap();
        while *watch.bytes.borrow() == 0 {
            watch.bytes.changed().await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(watch.exit.borrow().is_none(), "its group still runs");
        assert!(alive(&pid));
        assert!(
            runs.stop("r7"),
            "a stop after the shell exited is a real one"
        );
        let exit = ended(&runs, dir.path(), "r7").await;
        assert!(exit.killed && exit.exit_code.is_none(), "{exit:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!alive(&pid));

        // The deadline too.
        let mut short = spec(
            "r8",
            "sleep 600 & echo up",
            dir.path(),
            Duration::from_millis(1500),
        );
        short.background = true;
        runs.start(dir.path(), short).unwrap();
        let exit = ended(&runs, dir.path(), "r8").await;
        assert!(exit.timed_out, "{exit:?}");

        // A group that empties ends the run by itself.
        let mut done = spec(
            "r9",
            "sleep 1 & echo up",
            dir.path(),
            Duration::from_secs(60),
        );
        done.background = true;
        runs.start(dir.path(), done).unwrap();
        let exit = ended(&runs, dir.path(), "r9").await;
        assert_eq!(exit.exit_code, Some(0), "{exit:?}");
    }

    #[test]
    fn utf8_characters_are_never_cut() {
        let text = "a€b😀".as_bytes(); // 1 + 3 + 1 + 4 bytes
        assert_eq!(utf8_complete(text), text.len());
        assert_eq!(utf8_complete(&text[..2]), 1, "half a euro sign waits");
        assert_eq!(utf8_complete(&text[..3]), 1);
        assert_eq!(utf8_complete(&text[..4]), 4);
        assert_eq!(utf8_complete(&text[..8]), 5, "three bytes of four wait");
        assert_eq!(utf8_complete(&[0xff, 0xfe]), 2, "not UTF-8: kept");
        assert_eq!(utf8_lead(&text[2..]), 2);
        assert_eq!(utf8_lead(text), 0);
    }

    #[tokio::test]
    async fn output_past_the_cap_is_counted_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let runs = Runs::with_cap(1000).plain();
        runs.start(
            dir.path(),
            spec(
                "r5",
                "head -c 5000 /dev/zero",
                dir.path(),
                Duration::from_secs(30),
            ),
        )
        .unwrap();
        let exit = ended(&runs, dir.path(), "r5").await;
        assert_eq!((exit.exit_code, exit.bytes), (Some(0), 5000));
        assert_eq!(
            std::fs::metadata(dir.path().join("r5.log")).unwrap().len(),
            1000
        );
    }

    #[tokio::test]
    async fn a_run_with_no_exit_file_after_a_restart_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("r4.log"), "half").unwrap();
        let watch = Runs::default().watch(dir.path(), "r4").unwrap();
        let exit = watch.exit.borrow().clone().unwrap();
        assert!(exit.lost && exit.bytes == 4);
        assert!(Runs::default().watch(dir.path(), "nope").is_none());
    }
}
