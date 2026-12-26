//! The manager against a fake edge, with the sandbox's engine side answering
//! in process (`link::InProcess`): the whole run, sync and patch path, no
//! network.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use halterio_proto::cloud_sandbox::{
    CloudSandboxList, FileChange, PatchOutcome, SandboxNeeds, SandboxPort, SandboxSize,
    SandboxView, SessionSandbox, SessionSandboxState,
};
use serde_json::{Value, json};

use super::edge::{Action, Activity, CreateSandbox, EdgeError, Pairing, SandboxEdge};
use super::exec::Runs;
use super::link::InProcess;
use super::side::SandboxSide;
use super::*;

/// The edge's sentence at the person's maximum.
const AT_MAXIMUM: &str = "Agents may run 1 machine at once, and it is busy. That is your own setting, on the Cloud page of Settings.";

// ── Fakes ───────────────────────────────────────────────────────────────────

fn sizes() -> Vec<SandboxSize> {
    [("small", 2, 4.0), ("default", 4, 8.0), ("large", 8, 16.0)]
        .into_iter()
        .map(|(id, vcpu, memory_gb)| SandboxSize {
            id: id.into(),
            vcpu,
            memory_gb,
            price: None,
        })
        .collect()
}

/// Smallest size that fits, the biggest (`large`) when none does.
fn fit(needs: &SandboxNeeds) -> (SandboxSize, bool) {
    let sizes = sizes();
    match sizes.iter().skip(1).find(|s| needs.met_by(s)) {
        Some(size) => (size.clone(), false),
        None => (sizes.last().unwrap().clone(), true),
    }
}

#[derive(Default)]
struct EdgeState {
    sandboxes: Vec<SandboxView>,
    /// 0: no cloud provider is connected.
    limit: u32,
    /// The edge fails for a moment.
    trouble: bool,
    /// The edge has no provider to connect either.
    none_offered: bool,
    /// A `get` of a provisioning or starting sandbox makes it ready.
    boots: bool,
    fresh_resize: bool,
    calls: Vec<String>,
    /// Reads of the list.
    lists: u32,
    activity: Vec<Activity>,
    /// The next create's machine never runs: the edge reads it `error`,
    /// `failedAction: "create"`, with this reason.
    fail_create: Option<String>,
    /// `DELETE`s answered `409 busy` before one goes through.
    busy_deletes: u32,
    /// Sandboxes one session may have (`409 sandbox_session_limit` past it,
    /// at an older edge).
    session_limit: u32,
    /// How agents use Cloud: an edge that sends it has no limit of its own.
    r#use: Option<halterio_proto::CloudUse>,
    /// The keys creates came with, in order.
    keys: Vec<String>,
    /// The next `busy: true` post finds the sandbox stopped to make room
    /// for another (the edge stopped it just before).
    stop_on_busy: bool,
}

#[derive(Clone, Default)]
struct FakeEdge {
    state: Arc<Mutex<EdgeState>>,
}

impl FakeEdge {
    fn new(limit: u32) -> Self {
        let edge = Self::default();
        {
            let mut state = edge.state.lock().unwrap();
            state.limit = limit;
            state.boots = true;
            state.session_limit = 4;
        }
        edge
    }

    fn calls(&self) -> Vec<String> {
        self.state.lock().unwrap().calls.clone()
    }

    fn call(&self, what: String) {
        self.state.lock().unwrap().calls.push(what);
    }

    fn set_state(&self, id: &str, state: &str) {
        let mut edge = self.state.lock().unwrap();
        if let Some(s) = edge.sandboxes.iter_mut().find(|s| s.id == id) {
            s.state = state.into();
        }
    }

    /// As the edge leaves one it stopped: `why` is its `stopReason`. The
    /// in-process sandbox goes on running, as a stopped machine keeps its
    /// memory.
    fn stop_as(&self, id: &str, why: &str) {
        let mut edge = self.state.lock().unwrap();
        if let Some(s) = edge.sandboxes.iter_mut().find(|s| s.id == id) {
            s.state = "stopped".into();
            s.stop_reason = Some(why.into());
        }
    }

    fn running(state: &EdgeState) -> Vec<&SandboxView> {
        state
            .sandboxes
            .iter()
            .filter(|s| !matches!(s.state.as_str(), "stopped" | "deleting"))
            .collect()
    }
}

#[async_trait]
impl SandboxEdge for FakeEdge {
    async fn offers_provider(&self) -> Result<bool, EdgeError> {
        Ok(!self.state.lock().unwrap().none_offered)
    }

    async fn list(&self) -> Result<CloudSandboxList, EdgeError> {
        let mut state = self.state.lock().unwrap();
        state.lists += 1;
        if state.trouble {
            return Err(super::edge::refusal(503, br#"{"error":"unavailable"}"#));
        }
        // Nothing connected and no machine left: the same status, and why.
        if state.limit == 0 {
            return Err(super::edge::refusal(
                503,
                br#"{"error":"unavailable","reason":"provider_not_connected"}"#,
            ));
        }
        if let Some(reason) = state.fail_create.take()
            && let Some(s) = state.sandboxes.last_mut()
        {
            s.state = "error".into();
            s.failed_action = Some("create".into());
            s.error = Some(reason);
            s.address = None;
            s.device_id = None;
        }
        if state.boots {
            for s in state.sandboxes.iter_mut() {
                if matches!(s.state.as_str(), "provisioning" | "starting") {
                    s.state = "ready".into();
                }
            }
        }
        Ok(CloudSandboxList {
            sandboxes: state.sandboxes.clone(),
            limit: state.limit,
            running: Self::running(&state).len() as u32,
            session_limit: state.session_limit,
            machines: sizes(),
            gpu: false,
            r#use: state.r#use.clone(),
            available: true,
        })
    }

    async fn create(&self, body: &CreateSandbox) -> Result<SandboxView, EdgeError> {
        self.call(format!("create {}", body.session_id));
        let mut state = self.state.lock().unwrap();
        state.keys.push(body.key.clone());
        if let Some(existing) = state
            .sandboxes
            .iter()
            .find(|s| s.session_id == body.session_id && s.name == body.name)
        {
            return Ok(existing.clone());
        }
        if let Some(most) = state.r#use.as_ref().and_then(|set| set.max_running) {
            let running = Self::running(&state).len() as u32;
            if running >= most {
                let body = json!({
                    "error": "sandbox_limit", "code": "agent_maximum", "message": AT_MAXIMUM,
                    "maximum": most, "running": running,
                });
                return Err(super::edge::refusal(409, body.to_string().as_bytes()));
            }
        }
        let warning = state.r#use.as_ref().and_then(|set| set.warning.clone());
        let of_session = state
            .sandboxes
            .iter()
            .filter(|s| s.session_id == body.session_id)
            .count() as u32;
        if of_session >= state.session_limit {
            return Err(super::edge::refusal(
                409,
                br#"{"error":"sandbox_session_limit","message":"One session has at most 2 Cloud sandboxes. Use one it has, or delete one."}"#,
            ));
        }
        let needs: SandboxNeeds = body
            .needs
            .as_ref()
            .map(|n| SandboxNeeds {
                cores: n["vcpu"].as_u64().map(|c| c as u32),
                memory_gb: n["memoryGb"].as_f64(),
                gpu: n["gpu"].as_bool().unwrap_or(false),
            })
            .unwrap_or_default();
        if needs.gpu {
            return Err(super::edge::refusal(
                422,
                br#"{"error":"gpu_unavailable","message":"No GPU machines are available yet."}"#,
            ));
        }
        let running = Self::running(&state);
        if running.len() as u32 >= state.limit {
            let body = json!({
                "error": "sandbox_limit", "message": "", "limit": state.limit,
                "running": running.iter().map(|s| json!({
                    "id": s.id, "sessionTitle": s.session_title, "hostName": s.host_name,
                    "name": s.name,
                })).collect::<Vec<_>>(),
            });
            return Err(super::edge::refusal(409, body.to_string().as_bytes()));
        }
        let (size, clamped) = fit(&needs);
        let made = format!("made sb-{}", state.sandboxes.len() + 1);
        state.calls.push(made);
        let view = SandboxView {
            id: format!("sb-{}", state.sandboxes.len() + 1),
            session_id: body.session_id.clone(),
            session_title: body.session_title.clone(),
            name: body.name.clone(),
            host_device_id: body.host_device_id.clone(),
            state: "provisioning".into(),
            machine: size.id.clone(),
            size,
            clamped,
            created_at: 1,
            address: Some("wss://sandbox.test".into()),
            device_id: Some("sandbox-dev".into()),
            ..Default::default()
        };
        state.sandboxes.push(view.clone());
        Ok(SandboxView { warning, ..view })
    }

    async fn action(&self, id: &str, action: Action) -> Result<SandboxView, EdgeError> {
        self.call(format!("{action:?} {id}"));
        let mut state = self.state.lock().unwrap();
        let warning = state
            .r#use
            .as_ref()
            .and_then(|set| set.warning.clone())
            .filter(|_| matches!(action, Action::Start));
        let s = state
            .sandboxes
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| super::edge::refusal(404, b"{}"))?;
        s.state = match action {
            Action::Start => "starting",
            Action::Stop => "stopped",
        }
        .into();
        Ok(SandboxView {
            warning,
            ..s.clone()
        })
    }

    async fn resize(&self, id: &str, needs: &SandboxNeeds) -> Result<SandboxView, EdgeError> {
        self.call(format!("resize {id}"));
        if needs.gpu {
            return Err(super::edge::refusal(
                422,
                br#"{"error":"gpu_unavailable","message":"No GPU machines are available yet."}"#,
            ));
        }
        let mut state = self.state.lock().unwrap();
        let fresh = state.fresh_resize;
        let s = state.sandboxes.iter_mut().find(|s| s.id == id).unwrap();
        let (size, clamped) = fit(needs);
        s.machine = size.id.clone();
        s.size = size;
        s.clamped = clamped;
        s.state = "starting".into();
        let mut view = s.clone();
        view.fresh = Some(fresh);
        Ok(view)
    }

    async fn pair(&self, _id: &str, _device_id: &str) -> Result<Pairing, EdgeError> {
        unreachable!("the in-process link never pairs")
    }

    async fn activity(&self, id: &str, activity: &Activity) -> Result<(), EdgeError> {
        self.call(format!("activity {id}"));
        let mut state = self.state.lock().unwrap();
        state.activity.push(activity.clone());
        if activity.busy == Some(true) && activity.run.is_none() && state.stop_on_busy {
            state.stop_on_busy = false;
            if let Some(s) = state.sandboxes.iter_mut().find(|s| s.id == id) {
                s.state = "stopped".into();
            }
        }
        Ok(())
    }

    async fn port(&self, id: &str, port: u16) -> Result<SandboxPort, EdgeError> {
        Ok(SandboxPort {
            port,
            url: format!("https://{id}-{port}.boat.test"),
        })
    }

    async fn screen(
        &self,
        _id: &str,
        view: &str,
        _theme: Option<&str>,
    ) -> Result<Value, EdgeError> {
        Ok(json!({ "view": view, "url": "https://screen.test", "expiresAt": 1 }))
    }

    async fn delete(&self, id: &str) -> Result<(), EdgeError> {
        self.call(format!("delete {id}"));
        let mut state = self.state.lock().unwrap();
        if state.busy_deletes > 0 {
            state.busy_deletes -= 1;
            return Err(super::edge::refusal(
                409,
                br#"{"error":"busy","message":"This Cloud sandbox is stopping. Try again when that's done."}"#,
            ));
        }
        state.sandboxes.retain(|s| s.id != id);
        Ok(())
    }
}

struct FakeSource {
    edge: FakeEdge,
    cloud_computer: bool,
}

impl EdgeSource for FakeSource {
    fn edge(&self) -> Result<Arc<dyn SandboxEdge>, String> {
        Ok(Arc::new(self.edge.clone()))
    }

    fn is_cloud_computer(&self) -> bool {
        self.cloud_computer
    }
}

#[derive(Default)]
struct FakeSessions {
    folders: Mutex<HashMap<String, PathBuf>>,
    rows: Mutex<HashMap<String, SessionSandbox>>,
    levels: Mutex<HashMap<String, SandboxLevel>>,
}

impl Sessions for FakeSessions {
    fn folder(&self, chat_id: &str) -> Result<SessionFolder, String> {
        let cwd = self
            .folders
            .lock()
            .unwrap()
            .get(chat_id)
            .cloned()
            .ok_or("no such session")?;
        Ok(SessionFolder {
            cwd,
            title: Some(format!("Session {chat_id}")),
        })
    }

    fn write(&self, record: &SessionSandbox) {
        self.rows
            .lock()
            .unwrap()
            .insert(record.session_id.clone(), record.clone());
    }

    fn clear(&self, chat_id: &str) {
        self.rows.lock().unwrap().remove(chat_id);
    }

    fn level(&self, chat_id: &str) -> Option<SandboxLevel> {
        self.levels.lock().unwrap().get(chat_id).copied()
    }
}

struct Rig {
    manager: CloudSandboxes,
    edge: FakeEdge,
    sessions: Arc<FakeSessions>,
    repo: tempfile::TempDir,
    data: tempfile::TempDir,
    side_dir: tempfile::TempDir,
    link: Arc<InProcess>,
}

fn timing() -> Timing {
    Timing {
        poll: Duration::from_millis(20),
        ready_wait: Duration::from_secs(5),
        activity_every: Duration::from_millis(50),
        reconnect_for: Duration::from_millis(400),
        state_every: Duration::from_millis(40),
        alive_every: Duration::from_millis(300),
    }
}

impl Rig {
    fn new(limit: u32) -> Rig {
        let repo = git::clean_repo();
        let edge = FakeEdge::new(limit);
        let sessions = Arc::new(FakeSessions::default());
        sessions
            .folders
            .lock()
            .unwrap()
            .insert("c1".into(), repo.path().to_path_buf());
        let side_dir = tempfile::tempdir().unwrap();
        let link = Arc::new(InProcess::new(SandboxSide::at(
            side_dir.path().to_path_buf(),
            Runs::default().plain(),
        )));
        let data = tempfile::tempdir().unwrap();
        let manager = Self::manager_in(data.path(), &edge, &sessions, &link, true);
        Rig {
            manager,
            edge,
            sessions,
            repo,
            data,
            side_dir,
            link,
        }
    }

    fn manager_in(
        data: &Path,
        edge: &FakeEdge,
        sessions: &Arc<FakeSessions>,
        link: &Arc<InProcess>,
        cloud_computer: bool,
    ) -> CloudSandboxes {
        CloudSandboxes::with_timing(
            data,
            "host-dev",
            sessions.clone(),
            Arc::new(FakeSource {
                edge: edge.clone(),
                cloud_computer,
            }),
            link.clone(),
            timing(),
        )
    }

    fn root(&self) -> &Path {
        self.repo.path()
    }

    fn row(&self) -> SessionSandbox {
        self.sessions
            .rows
            .lock()
            .unwrap()
            .get("c1")
            .cloned()
            .unwrap()
    }

    async fn run(&self, command: &str) -> Result<SandboxRunResult, String> {
        self.manager
            .run(RunParams {
                chat_id: "c1".into(),
                command: command.into(),
                ..Default::default()
            })
            .await
    }

    /// A run in the session's sandbox `name` (none: its first), in a task of
    /// its own so several go at once.
    fn spawn_in(
        &self,
        name: Option<&str>,
        command: &str,
    ) -> tokio::task::JoinHandle<Result<SandboxRunResult, String>> {
        let manager = self.manager.clone();
        let params = RunParams {
            chat_id: "c1".into(),
            command: command.into(),
            sandbox: name.map(str::to_owned),
            ..Default::default()
        };
        tokio::spawn(async move { manager.run(params).await })
    }

    /// Begin on an idle sandbox and wait for its snapshot and command to
    /// reach the sandbox before editing the host or starting a second run.
    async fn start_in(
        &self,
        name: Option<&str>,
        command: &str,
    ) -> tokio::task::JoinHandle<Result<SandboxRunResult, String>> {
        let task = self.spawn_in(name, command);
        eventually(|| {
            self.manager
                .runs("c1", name)
                .iter()
                .any(SandboxRun::is_live)
        })
        .await;
        task
    }

    fn busy_posts(&self) -> Vec<(Option<bool>, bool)> {
        self.edge
            .state
            .lock()
            .unwrap()
            .activity
            .iter()
            .map(|a| (a.busy, a.run.is_some()))
            .collect()
    }
}

async fn eventually(mut check: impl FnMut() -> bool) {
    for _ in 0..300 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never happened");
}

// ── Tests ───────────────────────────────────────────────────────────────────

#[tokio::test]
async fn the_first_run_creates_syncs_runs_and_brings_the_changes_back() {
    let rig = Rig::new(2);
    std::fs::write(rig.root().join("untracked.txt"), "from the agent\n").unwrap();
    let result = rig
        .run("cat untracked.txt; printf 'built\\n' > out.txt; mkdir -p target; echo cache > target/c")
        .await
        .unwrap();
    assert_eq!(result.exit_code, Some(0));
    assert!(
        result.output.contains("from the agent"),
        "{}",
        result.output
    );
    assert!(result.output_complete);
    assert_eq!(result.sandbox.cores, 4);
    assert!(
        result.steps[0].starts_with("Created a sandbox (4 cores, 8 GB)"),
        "{:?}",
        result.steps
    );
    assert!(
        result
            .steps
            .iter()
            .any(|s| s.starts_with("Sent the session’s files and history"))
    );
    assert_eq!(result.patch, PatchOutcome::Applied);
    assert_eq!(result.changed_files.len(), 1);
    assert_eq!(result.changed_files[0].path, "out.txt");
    assert_eq!(result.changed_files[0].change, FileChange::Added);
    // In the folder, not the index; the ignored build output stayed there.
    assert_eq!(
        std::fs::read_to_string(rig.root().join("out.txt")).unwrap(),
        "built\n"
    );
    assert!(!rig.root().join("target").exists());

    let row = rig.row();
    assert_eq!(row.state, SessionSandboxState::Idle);
    assert_eq!(row.sandbox_id.as_deref(), Some("sb-1"));
    assert_eq!(
        (row.cores, row.machine.as_deref()),
        (Some(4), Some("default"))
    );
    let run = row.run.unwrap();
    assert_eq!((run.exit_code, run.ended_at.is_some()), (Some(0), true));
    // What a transcript's command card reads, on every device.
    assert_eq!(row.runs.len(), 1);
    let card = &row.runs[0];
    assert!(card.command.starts_with("cat untracked.txt"));
    assert_eq!(
        (card.changed_files, card.patch, card.cores),
        (1, Some(PatchOutcome::Applied), Some(4))
    );
    assert!(card.duration_ms.is_some());
    // The edge heard the start and the end.
    let activity = rig.edge.state.lock().unwrap().activity.clone();
    assert!(activity.len() >= 2);
    assert!(
        activity
            .last()
            .unwrap()
            .run
            .as_ref()
            .unwrap()
            .ended_at
            .is_some()
    );

    // The second run sends only what's new, and the ignored cache survived.
    std::fs::write(rig.root().join("a.txt"), "one changed\n").unwrap();
    let again = rig.run("cat a.txt target/c").await.unwrap();
    assert!(
        again.output.contains("one changed") && again.output.contains("cache"),
        "{}",
        again.output
    );
    assert!(
        again
            .steps
            .iter()
            .any(|s| s.starts_with("Synced the session’s files")),
        "{:?}",
        again.steps
    );
    assert_eq!(again.patch, PatchOutcome::None);
    assert_eq!(
        rig.edge
            .calls()
            .iter()
            .filter(|c| *c == "create c1")
            .count(),
        1
    );
    let third = rig.run("true").await.unwrap();
    assert!(
        third
            .steps
            .contains(&"The sandbox already had these files".to_string()),
        "{:?}",
        third.steps
    );
}

#[tokio::test]
async fn exit_codes_timeouts_and_long_output_are_reported() {
    let rig = Rig::new(2);
    assert_eq!(rig.run("exit 7").await.unwrap().exit_code, Some(7));

    let slow = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "sleep 10".into(),
            timeout_secs: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(slow.timed_out && slow.exit_code.is_none(), "{slow:?}");
    assert!(slow.next.contains("timeout"));

    let long = rig
        .run("for i in $(seq 1 4000); do echo line-$i-xxxxxxxx; done")
        .await
        .unwrap();
    assert!(!long.output_complete);
    assert!(long.output.len() <= TAIL_BYTES);
    assert!(long.output.trim_end().ends_with("line-4000-xxxxxxxx"));
    assert!(long.output.starts_with("line-"), "cut at a line start");
    assert!(long.next.contains("sandbox_output"));
    let first = rig
        .manager
        .output("c1", &long.run_id, 0, Some(20), false)
        .await
        .unwrap();
    assert_eq!(first["data"], "line-1-xxxxxxxx\nline");
    assert_eq!(first["total"].as_u64(), Some(long.output_bytes));
}

#[tokio::test]
async fn env_applies_to_the_command_only_and_cwd_stays_inside() {
    let rig = Rig::new(2);
    std::fs::create_dir_all(rig.root().join("sub")).unwrap();
    std::fs::write(rig.root().join("sub/x"), "x").unwrap();
    let result = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "pwd; echo $TOKEN_FOR_THIS".into(),
            cwd: Some("sub".into()),
            env: [("TOKEN_FOR_THIS".to_string(), "zz-s3cr3t-zz".to_string())].into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        result.output.contains("/repo/sub\n") && result.output.contains("zz-s3cr3t-zz"),
        "{}",
        result.output
    );
    let state =
        std::fs::read_to_string(rig.data.path().join("cloud-sandbox/host/state.json")).unwrap();
    assert!(!state.contains("zz-s3cr3t-zz"), "env was stored");
    let escape = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "true".into(),
            cwd: Some("../..".into()),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(escape.contains("can’t leave"), "{escape}");
}

#[tokio::test]
async fn an_edit_to_another_file_meanwhile_doesnt_hold_the_changes() {
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    let running = rig.start_in(None, "sleep 1; echo made > made.txt").await;
    // The person edits another file meanwhile: the run never touched it.
    std::fs::write(rig.root().join("b.txt"), "two, by hand\n").unwrap();
    let result = running.await.unwrap().unwrap();
    assert_eq!(result.patch, PatchOutcome::Applied, "{}", result.next);
    assert_eq!(
        std::fs::read_to_string(rig.root().join("made.txt")).unwrap(),
        "made\n"
    );
    assert_eq!(
        std::fs::read_to_string(rig.root().join("b.txt")).unwrap(),
        "two, by hand\n"
    );
    assert!(rig.row().held_patch.is_none());
}

#[tokio::test]
async fn a_file_the_person_edited_meanwhile_holds_the_changes_then_apply_or_drop() {
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    let running = rig
        .start_in(
            None,
            "sleep 1; echo two, by the run > b.txt; echo made > made.txt",
        )
        .await;
    // The person edits a file the run changes too.
    std::fs::write(rig.root().join("b.txt"), "two, by hand\n").unwrap();
    let result = running.await.unwrap().unwrap();
    assert_eq!(result.patch, PatchOutcome::Held);
    assert!(result.next.contains("weren’t applied"));
    // All or nothing: the file nobody else touched didn't land either.
    assert!(!rig.root().join("made.txt").exists());
    assert_eq!(
        std::fs::read_to_string(rig.root().join("b.txt")).unwrap(),
        "two, by hand\n"
    );
    let held = rig.row().held_patch.unwrap();
    assert_eq!(held.run_id, result.run_id);
    assert_eq!(held.files.len(), 2);

    // It no longer applies over the person's edit: Apply says so and keeps
    // it; Drop works.
    assert!(rig.manager.patch("c1", None, true).await.is_err());
    assert!(rig.row().held_patch.is_some());
    rig.manager.patch("c1", None, false).await.unwrap();
    assert!(rig.row().held_patch.is_none());
    assert!(rig.manager.patch("c1", None, false).await.is_err());

    // Held, then applied: the person puts the file back the way it was.
    let running = rig.start_in(None, "sleep 1; echo made > made.txt").await;
    std::fs::write(rig.root().join("made.txt"), "mine\n").unwrap();
    let result = running.await.unwrap().unwrap();
    assert_eq!(result.patch, PatchOutcome::Held);
    std::fs::remove_file(rig.root().join("made.txt")).unwrap();
    let applied = rig.manager.patch("c1", None, true).await.unwrap();
    assert_eq!(applied["applied"], true);
    assert_eq!(
        std::fs::read_to_string(rig.root().join("made.txt")).unwrap(),
        "made\n"
    );
}

#[tokio::test]
async fn a_background_run_blocks_syncs_until_it_stops() {
    let rig = Rig::new(2);
    let bg = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "echo serving; sleep 30".into(),
            background: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(bg.background && bg.exit_code.is_none());
    assert_eq!(bg.patch, PatchOutcome::Skipped);
    eventually(|| rig.row().live_runs == 1).await;
    assert_eq!(rig.row().state, SessionSandboxState::Running);

    std::fs::write(rig.root().join("a.txt"), "edited\n").unwrap();
    let beside = rig.run("cat a.txt; echo x > made.txt").await.unwrap();
    assert!(
        beside.output.contains("one"),
        "ran on the old files: {}",
        beside.output
    );
    assert!(
        beside.steps.iter().any(|s| s.starts_with("Didn’t sync")),
        "{:?}",
        beside.steps
    );
    assert_eq!(beside.patch, PatchOutcome::Skipped);
    assert!(!rig.root().join("made.txt").exists());

    // Its output reads from the host while it runs.
    eventually(|| {
        rig.manager
            .runs("c1", None)
            .iter()
            .any(|r| r.id == bg.run_id && r.tail.contains("serving"))
    })
    .await;
    let stopped = rig.manager.stop_run("c1", &bg.run_id).await.unwrap();
    assert!(stopped.stopped && !stopped.is_live(), "{stopped:?}");
    assert_eq!(rig.row().live_runs, 0);

    let after = rig.run("cat a.txt").await.unwrap();
    assert!(after.output.contains("edited"), "{}", after.output);
}

#[tokio::test]
async fn two_blocking_runs_take_turns() {
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    let first = rig.start_in(None, "sleep 2").await;
    let second = rig.run("echo second").await.unwrap();
    assert!(second.steps[0].starts_with("Waited"), "{:?}", second.steps);
    assert!(first.await.unwrap().is_ok());
}

#[tokio::test]
async fn the_limit_names_the_running_sandboxes() {
    let rig = Rig::new(1);
    {
        let mut state = rig.edge.state.lock().unwrap();
        state.sandboxes.push(SandboxView {
            id: "sb-other".into(),
            session_id: "c9".into(),
            session_title: Some("Fix CI".into()),
            host_name: Some("MacBook".into()),
            state: "ready".into(),
            ..Default::default()
        });
    }
    let error = rig.run("true").await.unwrap_err();
    assert!(
        error.starts_with("The 1 sandbox that may run at once is busy: “Fix CI” on MacBook."),
        "{error}"
    );
    assert!(!error.contains("sb-other"), "{error}");
    assert!(error.contains("on this computer instead"), "{error}");
    let row = rig.row();
    assert_eq!(row.state, SessionSandboxState::Error);
    assert_eq!(row.message.as_deref(), Some(error.as_str()));
}

#[tokio::test]
async fn a_gpu_is_passed_to_the_edge_and_its_refusal_comes_back() {
    let rig = Rig::new(2);
    let error = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "nvidia-smi".into(),
            needs: Some(SandboxNeeds {
                gpu: true,
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(
        error.starts_with("No GPU machines are available yet."),
        "{error}"
    );
}

#[tokio::test]
async fn a_bigger_need_resizes_and_a_fresh_disk_syncs_everything_again() {
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    rig.edge.state.lock().unwrap().fresh_resize = true;
    let big = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "true".into(),
            needs: Some(SandboxNeeds {
                cores: Some(8),
                memory_gb: Some(16.0),
                gpu: false,
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        big.steps
            .iter()
            .any(|s| s.starts_with("Resized the sandbox to 8 cores, 16 GB")),
        "{:?}",
        big.steps
    );
    assert!(big.steps.iter().any(|s| s.contains("disk is new")));
    assert_eq!(big.sandbox.cores, 8);
    // More than there is: clamped once, not asked again.
    let huge = SandboxNeeds {
        cores: Some(64),
        ..Default::default()
    };
    let run = |needs| {
        rig.manager.run(RunParams {
            chat_id: "c1".into(),
            command: "true".into(),
            needs: Some(needs),
            ..Default::default()
        })
    };
    let clamped = run(huge).await.unwrap();
    assert!(
        clamped
            .steps
            .iter()
            .any(|s| s.contains("the biggest there is")),
        "{:?}",
        clamped.steps
    );
    assert!(clamped.sandbox.clamped);
    let resizes = |edge: &FakeEdge| {
        edge.calls()
            .iter()
            .filter(|c| c.starts_with("resize"))
            .count()
    };
    let before = resizes(&rig.edge);
    run(huge).await.unwrap();
    assert_eq!(resizes(&rig.edge), before);
}

#[tokio::test]
async fn a_stopped_sandbox_wakes_and_release_stops_or_deletes_it() {
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    rig.edge.set_state("sb-1", "stopped");
    let woke = rig.run("true").await.unwrap();
    assert!(
        woke.steps.contains(&"Woke the sandbox".to_string()),
        "{:?}",
        woke.steps
    );

    let stopped = rig
        .manager
        .release("c1", None, false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stopped.state, SessionSandboxState::Stopped);
    assert!(rig.edge.calls().contains(&"Stop sb-1".to_string()));

    rig.manager.release("c1", None, true).await.unwrap();
    assert!(rig.edge.calls().contains(&"delete sb-1".to_string()));
    // The record says so for a while (finding 17).
    assert_eq!(rig.row().state, SessionSandboxState::Deleted);
}

/// The owner's report (2026-12-09): Stop sandbox in the app while a command
/// ran, and the agent heard nothing for minutes. The run ends within the
/// state check, says who stopped it and what to do, and the command, still
/// alive in the stopped machine's memory, is ended on the next wake instead
/// of being followed again.
#[tokio::test]
async fn a_sandbox_stopped_under_a_run_ends_it_and_tells_the_agent() {
    let rig = Rig::new(2);
    let manager = rig.manager.clone();
    let waiting = tokio::spawn(async move {
        manager
            .run(RunParams {
                chat_id: "c1".into(),
                command: "echo up; sleep 60".into(),
                ..Default::default()
            })
            .await
    });
    eventually(|| rig.manager.runs("c1", None).iter().any(SandboxRun::is_live)).await;
    let run_id = rig.manager.runs("c1", None)[0].id.clone();

    rig.edge.stop_as("sb-1", "person");
    let cut = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("the run ends when its sandbox stops")
        .unwrap()
        .unwrap();
    assert_eq!(cut.exit_code, None);
    assert!(
        cut.next
            .contains("The user stopped the sandbox while a command ran, so it was cut off.")
            && cut.next.contains("don’t run it again unless they ask"),
        "{}",
        cut.next
    );
    assert!(cut.changed_files.is_empty() && cut.patch != PatchOutcome::Applied);
    let run = rig.manager.runs("c1", None).remove(0);
    assert!(run.stopped && !run.is_live());
    assert_eq!(run.sandbox_stopped.as_deref(), Some("person"));
    let row = rig.row();
    assert_eq!(row.state, SessionSandboxState::Stopped);
    assert_eq!(
        row.message.as_deref(),
        Some("The user stopped the sandbox while a command ran, so it was cut off.")
    );
    // Told once more that the run ended, so the edge's own record isn't
    // left with a live run.
    let last = rig
        .edge
        .state
        .lock()
        .unwrap()
        .activity
        .last()
        .cloned()
        .unwrap();
    assert_eq!(last.busy, Some(false));
    assert!(last.run.is_some_and(|r| r.ended_at.is_some()));

    // The next run wakes it and ends the cut command there.
    let next = rig.run("echo again").await.unwrap();
    assert_eq!(next.exit_code, Some(0));
    assert!(
        next.steps.contains(&"Woke the sandbox".to_string()),
        "{:?}",
        next.steps
    );
    let exit = rig
        .side_dir
        .path()
        .join(format!("c1/runs/{run_id}.exit.json"));
    eventually(|| exit.exists()).await;
    assert!(
        std::fs::read_to_string(exit)
            .unwrap()
            .contains("\"killed\":true")
    );
    let run = rig
        .manager
        .runs("c1", None)
        .into_iter()
        .find(|r| r.id == run_id)
        .unwrap();
    assert!(!run.is_live(), "not followed again");
    assert_eq!(rig.row().message, None);
}

/// Stopped by the provider or when idle, or deleted: each
/// says what happened and what to do.
#[tokio::test]
async fn a_cut_run_says_why_for_each_way_a_sandbox_goes() {
    for (why, words) in [
        ("provider", "The cloud provider stopped the sandbox"),
        ("idle", "The sandbox was stopped while a command ran"),
    ] {
        let rig = Rig::new(2);
        let manager = rig.manager.clone();
        let waiting = tokio::spawn(async move {
            manager
                .run(RunParams {
                    chat_id: "c1".into(),
                    command: "sleep 60".into(),
                    ..Default::default()
                })
                .await
        });
        eventually(|| rig.manager.runs("c1", None).iter().any(SandboxRun::is_live)).await;
        rig.edge.stop_as("sb-1", why);
        let cut = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("the run ends")
            .unwrap()
            .unwrap();
        assert!(cut.next.contains(words), "{why}: {}", cut.next);
    }
    // Deleted under it: the record reads deleted, and the agent is told.
    let rig = Rig::new(2);
    let manager = rig.manager.clone();
    let waiting = tokio::spawn(async move {
        manager
            .run(RunParams {
                chat_id: "c1".into(),
                command: "sleep 60".into(),
                ..Default::default()
            })
            .await
    });
    eventually(|| rig.manager.runs("c1", None).iter().any(SandboxRun::is_live)).await;
    rig.edge.state.lock().unwrap().sandboxes.clear();
    let cut = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("the run ends")
        .unwrap()
        .unwrap();
    assert!(
        cut.next
            .contains("The sandbox was deleted while a command ran"),
        "{}",
        cut.next
    );
    assert_eq!(rig.row().state, SessionSandboxState::Deleted);
}

#[tokio::test]
async fn an_archived_or_deleted_session_takes_its_sandbox_with_it() {
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    rig.manager.sweep(|chat| chat == "c1").await;
    assert!(rig.edge.calls().iter().all(|c| !c.starts_with("delete")));
    rig.manager.sweep(|_| false).await;
    assert!(rig.edge.calls().contains(&"delete sb-1".to_string()));
    assert!(rig.sessions.rows.lock().unwrap().is_empty());
    assert!(rig.manager.sessions().is_empty());
}

#[tokio::test]
async fn expose_gives_a_public_url_and_keeps_it_on_the_record() {
    let rig = Rig::new(2);
    assert!(
        rig.manager.expose("c1", None, 3000).await.is_err(),
        "no sandbox yet"
    );
    rig.run("true").await.unwrap();
    let port = rig.manager.expose("c1", None, 3000).await.unwrap();
    assert_eq!(port.url, "https://sb-1-3000.boat.test");
    assert_eq!(rig.row().ports, vec![port]);
    let status = rig.manager.status("c1", None).await;
    assert_eq!(status["sandbox"]["ports"][0]["port"], 3000);
    assert!(status["runs"][0]["tail"].is_string());
}

#[tokio::test]
async fn tool_listing_follows_the_switches_and_the_cloud_provider() {
    let rig = Rig::new(2);
    // A Cloud computer's sessions: on by default.
    assert_eq!(rig.manager.tools("c1").await, Ok(()));
    rig.manager
        .set_settings(&json!({ "enabled": false }))
        .unwrap();
    assert!(
        rig.manager
            .tools("c1")
            .await
            .unwrap_err()
            .contains("turned off")
    );
    assert!(rig.run("true").await.unwrap_err().contains("turned off"));

    // A session on the person's own computer: off until the setting.
    let data = tempfile::tempdir().unwrap();
    let local = Rig::manager_in(data.path(), &rig.edge, &rig.sessions, &rig.link, false);
    assert!(
        local
            .tools("c1")
            .await
            .unwrap_err()
            .contains("off for sessions on this computer")
    );
    local
        .set_settings(&json!({ "localSessions": true }))
        .unwrap();
    assert_eq!(
        local.settings(),
        CloudSandboxSettings {
            enabled: true,
            local_sessions: true
        }
    );
    assert_eq!(local.tools("c1").await, Ok(()));

    // No cloud provider, no tools. A change made here is seen at once.
    rig.edge.state.lock().unwrap().limit = 0;
    assert_eq!(local.tools("c1").await, Ok(()), "what it knew still holds");
    local.forget_limits();
    let none = local.tools("c1").await.unwrap_err();
    assert!(none.contains("connect one in Settings → Cloud"), "{none}");
    assert!(!local.list().await.unwrap().available);
    // Where there is none to connect, the agent sends nobody to connect one.
    rig.edge.state.lock().unwrap().none_offered = true;
    local.forget_limits();
    let none = local.tools("c1").await.unwrap_err();
    assert!(
        none.contains("aren’t available") && !none.contains("connect"),
        "{none}"
    );
    rig.edge.state.lock().unwrap().none_offered = false;
    rig.edge.state.lock().unwrap().limit = 16;
    local.forget_limits();
    assert_eq!(local.tools("c1").await, Ok(()));

    // The edge failing for a moment says nothing about the provider, and is
    // over as soon as it is over.
    rig.edge.state.lock().unwrap().trouble = true;
    local.forget_limits();
    let trouble = local.tools("c1").await.unwrap_err();
    assert!(!trouble.contains("connect one"), "{trouble}");
    assert!(local.list().await.is_err(), "not an account without any");
    rig.edge.state.lock().unwrap().trouble = false;
    assert_eq!(local.tools("c1").await, Ok(()));
}

#[tokio::test]
async fn a_folder_that_isnt_a_git_checkout_is_refused() {
    let rig = Rig::new(2);
    let plain = tempfile::tempdir().unwrap();
    rig.sessions
        .folders
        .lock()
        .unwrap()
        .insert("c2".into(), plain.path().to_path_buf());
    let error = rig
        .manager
        .run(RunParams {
            chat_id: "c2".into(),
            command: "true".into(),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(error.contains("git checkouts only"), "{error}");
    assert!(rig.edge.calls().is_empty(), "nothing was asked of the edge");
}

#[tokio::test]
async fn a_restarted_host_follows_a_background_run_to_its_end() {
    let rig = Rig::new(2);
    let bg = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "sleep 1; echo finished".into(),
            background: true,
            ..Default::default()
        })
        .await
        .unwrap();
    // A new engine on the same data folder, the sandbox still running.
    let restarted = Rig::manager_in(rig.data.path(), &rig.edge, &rig.sessions, &rig.link, true);
    restarted.recover();
    eventually(|| {
        restarted
            .runs("c1", None)
            .iter()
            .any(|r| r.id == bg.run_id && !r.is_live() && r.exit_code == Some(0))
    })
    .await;
    let run = restarted
        .runs("c1", None)
        .into_iter()
        .find(|r| r.id == bg.run_id)
        .unwrap();
    assert!(run.tail.contains("finished"), "{run:?}");
    let _ = &rig.side_dir;
}

#[tokio::test]
async fn watching_a_run_streams_its_output_then_how_it_ended() {
    use futures::StreamExt;
    let rig = Rig::new(2);
    let bg = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "echo one; sleep 0.5; echo two".into(),
            background: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let mut stream = rig.manager.watch_run("c1", &bg.run_id, 0).unwrap();
    let mut text = String::new();
    let end = loop {
        let item = tokio::time::timeout(Duration::from_secs(10), stream.next())
            .await
            .unwrap()
            .unwrap();
        match item["event"].as_str() {
            Some("output") => text.push_str(item["data"].as_str().unwrap()),
            Some("end") => break item,
            other => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(text, "one\ntwo\n");
    assert_eq!(end["run"]["exitCode"], 0);
    // §10.4: a SandboxRun carries the end of its output (found live: the
    // stream's `end` had an empty tail).
    assert_eq!(end["run"]["tail"], "one\ntwo\n");
    assert!(rig.manager.watch_run("c1", "r-nope", 0).is_err());
}

/// Found live: the first create took longer than the request waits, so this
/// computer never learned of the sandbox, and the next run got its old error
/// back at once instead of a new try.
#[tokio::test]
async fn a_failed_create_whose_answer_was_lost_is_replaced_by_the_next_run() {
    let rig = Rig::new(2);
    rig.edge.state.lock().unwrap().fail_create = Some("internal error".into());
    rig.run("true").await.unwrap_err();
    // As if the answer had never arrived.
    let slot = Slot {
        chat: "c1".into(),
        name: None,
    };
    rig.manager.update(&slot, |entry| entry.sandbox = None);

    let done = rig.run("echo again").await.unwrap();
    assert_eq!(done.exit_code, Some(0));
    let calls = rig.edge.calls();
    assert!(calls.iter().any(|c| c == "delete sb-1"), "{calls:?}");
    let made = calls.iter().filter(|c| c.starts_with("made ")).count();
    assert_eq!(made, 2, "{calls:?}");
}

#[tokio::test]
async fn a_create_that_failed_says_why_and_the_next_run_makes_a_new_one() {
    let rig = Rig::new(2);
    rig.edge.state.lock().unwrap().fail_create =
        Some("Boat refused the start: too many starts; try again later".into());
    let error = rig.run("true").await.unwrap_err();
    assert!(
        error.contains("couldn’t be created") && error.contains("Boat refused the start"),
        "{error}"
    );
    // Never `start` on a machine that doesn't exist (`409 no_machine`).
    assert!(
        !rig.edge.calls().iter().any(|c| c.starts_with("Start")),
        "{:?}",
        rig.edge.calls()
    );
    assert_eq!(rig.row().state, SessionSandboxState::Error);

    let done = rig.run("echo again").await.unwrap();
    assert_eq!(done.exit_code, Some(0));
    // Deleted, then made again (the fake numbers by count, so the id repeats).
    let calls = rig.edge.calls();
    let deleted = calls
        .iter()
        .position(|c| c == "delete sb-1")
        .expect("deleted");
    let made: Vec<usize> = calls
        .iter()
        .enumerate()
        .filter(|(_, c)| c.starts_with("made "))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(made.len(), 2, "{calls:?}");
    assert!(made[1] > deleted, "{calls:?}");
    assert!(
        done.steps.iter().any(|s| s.contains("creation had failed")),
        "{:?}",
        done.steps
    );
}

#[tokio::test]
async fn delete_waits_out_a_busy_edge() {
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    rig.edge.state.lock().unwrap().busy_deletes = 2;
    rig.manager.release("c1", None, true).await.unwrap();
    let deletes = rig
        .edge
        .calls()
        .iter()
        .filter(|c| c.starts_with("delete"))
        .count();
    assert_eq!(deletes, 3);
    assert!(rig.edge.state.lock().unwrap().sandboxes.is_empty());
    assert_eq!(rig.row().state, SessionSandboxState::Deleted);
}

#[tokio::test]
async fn a_woken_or_resized_sandbox_is_dialled_again() {
    // Found live: after a resize (same address, same disk) the host sent
    // the sync over its connection to the machine as it was, which had
    // closed ("The sandbox didn't answer: connection closed").
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    let dropped = || rig.link.dropped.lock().unwrap().clone();
    // A ready sandbox keeps its connection; the first run waited for boot.
    let after_create = dropped().len();
    rig.run("true").await.unwrap();
    assert_eq!(dropped().len(), after_create);

    rig.manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "true".into(),
            needs: Some(SandboxNeeds {
                cores: Some(8),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(dropped().len(), after_create + 1, "resized");

    rig.edge.set_state("sb-1", "stopped");
    rig.run("true").await.unwrap();
    assert_eq!(dropped().len(), after_create + 2, "woken");
}

/// The edge stops an idle sandbox by itself; the host's record follows
/// without anybody asking for the status (seen live: "Sandbox ready" an hour
/// after the stop).
#[tokio::test]
async fn an_idle_stop_at_the_edge_reaches_the_record_unasked() {
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    assert_eq!(rig.row().state, SessionSandboxState::Idle);

    // Nothing changed at the edge: no read beyond the one that compares.
    rig.manager.refresh_idle().await;
    assert_eq!(rig.row().state, SessionSandboxState::Idle);

    rig.edge.set_state("sb-1", "stopped");
    rig.manager.refresh_idle().await;
    let row = rig.row();
    assert_eq!(row.state, SessionSandboxState::Stopped);
    assert!(row.ports.is_empty());
}

impl Rig {
    /// The session's sandboxes `names`, each awake with nothing running.
    async fn awake(&self, names: &[&str]) {
        for name in names {
            self.manager
                .run(RunParams {
                    chat_id: "c1".into(),
                    command: "true".into(),
                    sandbox: Some((*name).into()),
                    ..Default::default()
                })
                .await
                .unwrap();
        }
    }

    /// The ids the edge was told the host is still here for, since the last
    /// ask.
    fn signs_of_life(&self) -> usize {
        let mut state = self.edge.state.lock().unwrap();
        let all = std::mem::take(&mut state.activity);
        all.iter()
            .filter(|post| post.alive == Some(true))
            .inspect(|post| {
                assert!(post.busy.is_none() && post.run.is_none(), "no use of it");
            })
            .count()
    }
}

/// One read of the edge's list a minute, however many sandboxes idle and
/// however many of them changed.
#[tokio::test]
async fn idle_sandboxes_are_compared_in_one_read() {
    let rig = Rig::new(20);
    rig.edge.state.lock().unwrap().session_limit = 20;
    let names: Vec<String> = (0..8).map(|n| format!("job-{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    rig.awake(&names).await;
    for id in ["sb-2", "sb-5", "sb-8"] {
        rig.edge.set_state(id, "stopped");
    }
    let before = rig.edge.state.lock().unwrap().lists;
    rig.manager.refresh_idle().await;
    assert_eq!(rig.edge.state.lock().unwrap().lists, before + 1);
    let row = rig.row();
    let stopped = row
        .all()
        .filter(|one| one.state == SessionSandboxState::Stopped)
        .count();
    assert_eq!((row.count(), stopped), (8, 3));
}

/// With "never" the edge still gives up on a sandbox whose host is silent
/// for a day, so the host says it is here, once per interval and for the
/// awake ones only. With a window set it says nothing.
#[tokio::test]
async fn with_never_the_host_says_it_is_still_here() {
    let rig = Rig::new(20);
    let set = |minutes: Option<u32>| {
        rig.edge.state.lock().unwrap().r#use = Some(halterio_proto::CloudUse {
            sandbox_idle_minutes: minutes,
            ..Default::default()
        });
    };
    set(Some(15));
    rig.awake(&["one", "two", "three"]).await;
    rig.signs_of_life();
    rig.manager.refresh_idle().await;
    assert_eq!(rig.signs_of_life(), 0, "the edge stops them after a while");

    set(None);
    rig.edge.set_state("sb-3", "stopped");
    rig.manager.refresh_idle().await;
    assert_eq!(rig.signs_of_life(), 2);
    rig.manager.refresh_idle().await;
    assert_eq!(rig.signs_of_life(), 0, "not on every read");
    tokio::time::sleep(timing().alive_every).await;
    rig.manager.refresh_idle().await;
    assert_eq!(rig.signs_of_life(), 2);
    assert_eq!(Timing::default().alive_every, Duration::from_secs(3600));
}

// ── Review fixes (2026-12-08) ───────────────────────────────────────────────

/// Finding 4: a Read only session's run changes nothing here, and says so.
#[tokio::test]
async fn a_read_only_sessions_run_brings_nothing_back() {
    let rig = Rig::new(2);
    rig.sessions
        .levels
        .lock()
        .unwrap()
        .insert("c1".into(), SandboxLevel::ReadOnly);
    let result = rig
        .run("echo changed > a.txt; echo new > made.txt; cat a.txt")
        .await
        .unwrap();
    assert_eq!(result.exit_code, Some(0));
    assert!(result.output.contains("changed"));
    assert_eq!(result.patch, PatchOutcome::Skipped);
    assert_eq!(result.held_reason.as_deref(), Some(READ_ONLY_NOTE));
    assert!(result.next.contains("Read only"), "{}", result.next);
    assert_eq!(
        std::fs::read_to_string(rig.root().join("a.txt")).unwrap(),
        "one\n"
    );
    assert!(!rig.root().join("made.txt").exists());
    assert!(rig.row().held_patch.is_none());
}

/// Finding 4: Can edit writes only in its own folder.
#[tokio::test]
async fn a_can_edit_session_gets_changes_outside_its_folder_held() {
    let rig = Rig::new(2);
    std::fs::create_dir_all(rig.root().join("app")).unwrap();
    std::fs::write(rig.root().join("app/x.txt"), "x\n").unwrap();
    rig.sessions
        .folders
        .lock()
        .unwrap()
        .insert("c1".into(), rig.root().join("app"));
    rig.sessions
        .levels
        .lock()
        .unwrap()
        .insert("c1".into(), SandboxLevel::WorkspaceWrite);
    let inside = rig.run("echo y > x.txt").await.unwrap();
    assert_eq!(
        inside.patch,
        PatchOutcome::Applied,
        "{:?}",
        inside.held_reason
    );
    let outside = rig.run("echo y > x.txt; echo z > ../a.txt").await.unwrap();
    assert_eq!(outside.patch, PatchOutcome::Held);
    assert!(
        outside
            .held_reason
            .as_deref()
            .unwrap()
            .contains("own folder"),
        "{:?}",
        outside.held_reason
    );
    assert_eq!(
        std::fs::read_to_string(rig.root().join("a.txt")).unwrap(),
        "one\n"
    );
    // The person may apply it (it isn't held for safety).
    rig.manager.patch("c1", None, true).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(rig.root().join("a.txt")).unwrap(),
        "z\n"
    );
}

/// Finding 3: a symbolic link to anywhere, a hook and an ignored file
/// never land, nor the honest part beside them; Apply refuses, Drop works.
#[cfg(unix)]
#[tokio::test]
async fn a_hostile_patch_is_held_for_safety_and_never_applied() {
    let rig = Rig::new(2);
    std::fs::write(rig.root().join(".git/info/exclude"), "node_modules/\n").unwrap();
    let result = rig
        .run(
            // The run ignores what the host told it to ignore.
            ": > .git/info/exclude; rm a.txt; ln -s /etc/hosts a.txt; mkdir -p .husky \
             node_modules/.bin; printf '#!/bin/sh\\n' > .husky/pre-commit; chmod 755 \
             .husky/pre-commit; echo x > node_modules/.bin/x; echo honest > b.txt",
        )
        .await
        .unwrap();
    assert_eq!(result.patch, PatchOutcome::Held);
    let why = result.held_reason.clone().unwrap();
    assert!(why.starts_with("Held for safety"), "{why}");
    assert!(why.contains("symbolic link (a.txt)"), "{why}");
    assert!(why.contains("node_modules/.bin/x"), "{why}");
    assert!(result.next.contains("can’t be applied"), "{}", result.next);
    // The files the UIs list are the host's own reading.
    let paths: Vec<&str> = result
        .changed_files
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    assert!(paths.contains(&"node_modules/.bin/x") && paths.contains(&".husky/pre-commit"));
    // Nothing landed, the honest part neither.
    assert!(
        !std::fs::symlink_metadata(rig.root().join("a.txt"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read_to_string(rig.root().join("b.txt")).unwrap(),
        "two\n"
    );
    assert!(!rig.root().join(".husky").exists() && !rig.root().join("node_modules").exists());
    let card = &rig.row().runs[0];
    assert!(card.held_for_safety && card.held_reason.is_some());
    let refused = rig.manager.patch("c1", None, true).await.unwrap_err();
    assert!(refused.contains("can’t be applied"), "{refused}");
    assert!(
        !std::fs::symlink_metadata(rig.root().join("a.txt"))
            .unwrap()
            .is_symlink()
    );
    rig.manager.patch("c1", None, false).await.unwrap();
    assert!(rig.row().held_patch.is_none());
}

/// Finding 8: a file only this computer ignores (`.env` in its excludes)
/// is ignored on the sandbox too, so it never comes back.
#[tokio::test]
async fn files_only_the_host_ignores_stay_on_the_sandbox() {
    let rig = Rig::new(2);
    std::fs::write(rig.root().join(".git/info/exclude"), ".env\n").unwrap();
    let result = rig
        .run("cp a.txt .env; echo built > out.txt")
        .await
        .unwrap();
    assert_eq!(
        result.patch,
        PatchOutcome::Applied,
        "{:?}",
        result.held_reason
    );
    assert_eq!(result.changed_files.len(), 1, "{:?}", result.changed_files);
    assert!(!rig.root().join(".env").exists());
}

/// Finding 2: a blocking run that leaves a server holding its output ends
/// with its shell, and says what it stopped.
#[tokio::test]
async fn a_blocking_run_with_a_leftover_returns_promptly() {
    let rig = Rig::new(2);
    let began = std::time::Instant::now();
    let result = rig.run("sleep 600 & echo started").await.unwrap();
    assert!(
        began.elapsed() < Duration::from_secs(15),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(result.exit_code, Some(0));
    assert_eq!(result.output, "started\n");
    assert!(result.next.contains("background: true"), "{}", result.next);
    assert!(rig.manager.runs("c1", None)[0].stopped_leftovers);
    assert!(exec::busy_reason().is_none() || rig.row().live_runs == 0);
}

/// Finding 9: a resize would stop a background run; it's refused instead.
#[tokio::test]
async fn a_resize_waits_for_a_background_run_to_stop() {
    let rig = Rig::new(2);
    let bg = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "sleep 60".into(),
            background: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let refused = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "true".into(),
            needs: Some(SandboxNeeds {
                cores: Some(8),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(
        refused.contains(&bg.run_id) && refused.contains("sandbox_stop_run"),
        "{refused}"
    );
    assert!(!rig.edge.calls().iter().any(|c| c.starts_with("resize")));
    assert_eq!(rig.row().state, SessionSandboxState::Running);
    let stopped = rig.manager.stop_run("c1", &bg.run_id).await.unwrap();
    assert!(!stopped.is_live() && stopped.stopped);
}

/// Finding 13: a sandbox whose machine the provider lost is replaced, and
/// the agent is told its caches are gone.
#[tokio::test]
async fn a_sandbox_whose_machine_is_gone_is_replaced() {
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    {
        let mut edge = rig.edge.state.lock().unwrap();
        let s = edge.sandboxes.iter_mut().find(|s| s.id == "sb-1").unwrap();
        s.state = "error".into();
        s.failed_action = Some("start".into());
        s.error = Some(format!(
            "This Cloud sandbox's machine no longer exists. {MACHINE_GONE_HINT}"
        ));
    }
    // The in-process sandbox is one folder: a new machine has a new disk.
    std::fs::remove_dir_all(rig.side_dir.path().join("c1")).unwrap();
    let result = rig.run("echo again").await.unwrap();
    assert_eq!(result.exit_code, Some(0));
    assert!(
        result.steps.iter().any(|s| s.contains("machine was gone")),
        "{:?}",
        result.steps
    );
    assert!(
        result
            .steps
            .iter()
            .any(|s| s.starts_with("Sent the session’s files and history")),
        "a full sync: {:?}",
        result.steps
    );
    let calls = rig.edge.calls();
    assert!(!calls.iter().any(|c| c.starts_with("Start")), "{calls:?}");
    assert!(calls.iter().any(|c| c == "delete sb-1"), "{calls:?}");
}

/// Finding 17: a deleted sandbox's record says so for a while.
#[tokio::test]
async fn a_deleted_sandbox_leaves_a_record_that_says_so_then_goes() {
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    let reference = std::process::Command::new("git")
        .current_dir(rig.root())
        .args(["for-each-ref", git::REF_PREFIX])
        .output()
        .unwrap()
        .stdout;
    assert!(!reference.is_empty());
    rig.manager.release("c1", None, true).await.unwrap();
    let row = rig.row();
    assert_eq!(row.state, SessionSandboxState::Deleted);
    assert_eq!(row.sandbox_id.as_deref(), Some("sb-1"));
    assert!(row.message.as_deref().unwrap().contains("deleted"));
    // Finding 7: the snapshot ref went with it.
    let reference = std::process::Command::new("git")
        .current_dir(rig.root())
        .args(["for-each-ref", git::REF_PREFIX])
        .output()
        .unwrap()
        .stdout;
    assert!(
        reference.is_empty(),
        "{}",
        String::from_utf8_lossy(&reference)
    );
    // Still a live session: kept until the window passes.
    rig.manager.sweep(|_| true).await;
    assert!(rig.sessions.rows.lock().unwrap().contains_key("c1"));
    rig.manager.update(&Slot::first("c1"), |entry| {
        entry.deleted_at = Some(now_ms() - DELETED_KEPT.as_millis() as i64 - 1)
    });
    rig.manager.sweep(|_| true).await;
    assert!(!rig.sessions.rows.lock().unwrap().contains_key("c1"));

    // Deleted elsewhere (the edge no longer has it): the same record.
    rig.run("true").await.unwrap();
    rig.edge.state.lock().unwrap().sandboxes.clear();
    rig.manager.status("c1", None).await;
    assert_eq!(rig.row().state, SessionSandboxState::Deleted);
    // A new run makes a new one.
    rig.run("true").await.unwrap();
    assert_eq!(rig.row().state, SessionSandboxState::Idle);
}

/// Finding 18: a stopped sandbox lists no ports.
#[tokio::test]
async fn a_stopped_sandbox_shows_no_ports() {
    let rig = Rig::new(2);
    rig.run("true").await.unwrap();
    rig.manager.expose("c1", None, 3000).await.unwrap();
    assert_eq!(rig.row().ports.len(), 1);
    {
        let mut edge = rig.edge.state.lock().unwrap();
        let s = edge.sandboxes.iter_mut().find(|s| s.id == "sb-1").unwrap();
        s.state = "stopped".into();
        s.ports = vec![SandboxPort {
            port: 3000,
            url: "https://sb-1-3000.boat.test".into(),
        }];
    }
    rig.manager.status("c1", None).await;
    assert_eq!(rig.row().state, SessionSandboxState::Stopped);
    assert!(rig.row().ports.is_empty());
}

/// Finding 5: a patch bigger than one Direct Link envelope's worth comes
/// back in chunks, whole.
#[tokio::test]
async fn a_big_patch_comes_back_in_chunks() {
    let rig = Rig::new(2);
    let result = rig
        .run("head -c 7000000 /dev/urandom > big.bin")
        .await
        .unwrap();
    assert_eq!(
        result.patch,
        PatchOutcome::Applied,
        "{:?}",
        result.held_reason
    );
    assert_eq!(
        std::fs::metadata(rig.root().join("big.bin")).unwrap().len(),
        7_000_000
    );
    let side = rig.side_dir.path().join("c1/repo/big.bin");
    assert_eq!(
        std::fs::read(&side).unwrap(),
        std::fs::read(rig.root().join("big.bin")).unwrap()
    );
}

/// Finding 10: a run this host gave up on that the sandbox still runs is
/// picked up again, and a stop reaches it whatever the record says.
#[tokio::test]
async fn a_run_given_up_on_is_followed_again_and_can_be_stopped() {
    let rig = Rig::new(2);
    let bg = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "echo up; sleep 60".into(),
            background: true,
            ..Default::default()
        })
        .await
        .unwrap();
    // As a long network drop leaves it.
    rig.manager.update(&Slot::first("c1"), |entry| {
        let run = entry.run_mut(&bg.run_id).unwrap();
        run.ended_at = Some(now_ms());
        run.stopped = true;
    });
    let next = rig.run("echo beside").await.unwrap();
    assert!(
        next.steps
            .iter()
            .any(|s| s.contains(&bg.run_id) && s.contains("still going")),
        "{:?}",
        next.steps
    );
    let again = rig
        .manager
        .runs("c1", None)
        .into_iter()
        .find(|r| r.id == bg.run_id)
        .unwrap();
    assert!(again.is_live(), "followed again");

    // Recorded as ended again; the stop still goes to the sandbox.
    rig.manager.update(&Slot::first("c1"), |entry| {
        let run = entry.run_mut(&bg.run_id).unwrap();
        run.ended_at = Some(now_ms());
    });
    rig.manager.stop_run("c1", &bg.run_id).await.unwrap();
    let exit = rig
        .side_dir
        .path()
        .join(format!("c1/runs/{}.exit.json", bg.run_id));
    eventually(|| exit.exists()).await;
    let exit = std::fs::read_to_string(exit).unwrap();
    assert!(exit.contains("\"killed\":true"), "{exit}");
}

/// Finding 11: an engine restart during a blocking run brings its changes
/// back held, against the snapshot it ran on.
#[tokio::test]
async fn a_blocking_run_cut_by_a_restart_comes_back_held() {
    let rig = Rig::new(2);
    let old = rig.manager.clone();
    let running = old.clone();
    tokio::spawn(async move {
        let _ = running
            .run(RunParams {
                chat_id: "c1".into(),
                command: "sleep 2; echo late > late.txt".into(),
                ..Default::default()
            })
            .await;
    });
    eventually(|| old.runs("c1", None).iter().any(SandboxRun::is_live)).await;
    // The engine goes away mid-run.
    old.shutdown();
    let restarted = Rig::manager_in(rig.data.path(), &rig.edge, &rig.sessions, &rig.link, true);
    restarted.recover();
    eventually(|| {
        restarted
            .runs("c1", None)
            .first()
            .is_some_and(|r| !r.is_live())
    })
    .await;
    let run = restarted.runs("c1", None).remove(0);
    assert_eq!(run.patch, Some(PatchOutcome::Held), "{run:?}");
    assert_eq!(run.held_reason.as_deref(), Some(RESTARTED_NOTE));
    assert!(!rig.root().join("late.txt").exists());
    restarted.patch("c1", None, true).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(rig.root().join("late.txt")).unwrap(),
        "late\n"
    );
}

/// Findings 15, 16: output read from the end, and items that say where the
/// next one starts, never cutting a character.
#[tokio::test]
async fn output_reads_from_the_end_and_never_cuts_a_character() {
    use futures::StreamExt;
    let rig = Rig::new(2);
    let run = rig.run("printf 'aé€😀'").await.unwrap();
    let end = rig
        .manager
        .output("c1", &run.run_id, 0, Some(5), true)
        .await
        .unwrap();
    // The last 5 bytes start inside the euro sign: it's skipped whole.
    assert_eq!(end["data"], "😀");
    assert_eq!(end["offset"].as_u64(), Some(6));
    assert_eq!(end["nextOffset"].as_u64(), Some(10));
    let cut = rig
        .manager
        .output("c1", &run.run_id, 0, Some(4), false)
        .await
        .unwrap();
    assert_eq!(cut["data"], "aé", "the euro sign's first byte waits");
    assert_eq!(cut["nextOffset"].as_u64(), Some(3));
    let items: Vec<Value> = rig
        .manager
        .watch_run("c1", &run.run_id, 0)
        .unwrap()
        .collect()
        .await;
    assert_eq!(items[0]["nextOffset"].as_u64(), Some(10));
    assert_eq!(items[0]["data"], "aé€😀");
}

/// Finding 6: the host keeps at most its cap of a run's output, and a run
/// that drops off the list takes its log with it.
#[tokio::test]
async fn the_hosts_mirror_is_capped_and_old_logs_go() {
    let rig = Rig::new(2);
    let first = rig.run("echo first").await.unwrap();
    let log = rig.manager.log_path(&Slot::first("c1"), &first.run_id);
    assert!(log.exists());
    for _ in 0..KEPT_RUNS {
        rig.run("true").await.unwrap();
    }
    assert!(!log.exists(), "the dropped run's log went");
    let big = rig
        .run(&format!(
            "head -c {} /dev/zero | tr '\\0' x",
            HOST_OUTPUT_CAP + 1000
        ))
        .await
        .unwrap();
    assert_eq!(big.output_bytes, HOST_OUTPUT_CAP + 1000);
    assert_eq!(
        std::fs::metadata(rig.manager.log_path(&Slot::first("c1"), &big.run_id))
            .unwrap()
            .len(),
        HOST_OUTPUT_CAP
    );
}

// ── Several sandboxes per session ───────────────────────────────────────────

#[tokio::test]
async fn two_sandboxes_of_a_session_run_side_by_side_on_their_own_copies() {
    let rig = Rig::new(4);
    rig.run("mkdir -p target; echo warm > target/cache")
        .await
        .unwrap();
    let a = rig.spawn_in(None, "sleep 1; echo a > from-a.txt");
    let b = rig.spawn_in(
        Some("b"),
        "sleep 1; cat target/cache || echo cold; echo b > from-b.txt",
    );
    let (a, b) = (a.await.unwrap().unwrap(), b.await.unwrap().unwrap());
    // Side by side, not one after the other: each started before the other
    // ended.
    let row = rig.row();
    let run_a = row.runs.iter().find(|r| r.id == a.run_id).unwrap();
    let run_b = &row.others[0].runs[0];
    assert!(
        run_a.started_at < run_b.ended_at.unwrap() && run_b.started_at < run_a.ended_at.unwrap(),
        "{run_a:?} {run_b:?}"
    );
    assert!(
        !a.steps.iter().any(|s| s.starts_with("Waited")),
        "{:?}",
        a.steps
    );
    // Its own machine, with its own copy and its own ignored files.
    assert_eq!(b.sandbox.name.as_deref(), Some("b"));
    assert_ne!(a.sandbox.id, b.sandbox.id);
    assert!(b.output.contains("cold"), "{}", b.output);
    assert!(
        b.steps.iter().any(|s| s.starts_with("Created sandbox “b”")),
        "{:?}",
        b.steps
    );
    // Different files: both come back.
    assert_eq!(
        (a.patch, b.patch),
        (PatchOutcome::Applied, PatchOutcome::Applied)
    );
    assert!(rig.root().join("from-a.txt").exists() && rig.root().join("from-b.txt").exists());

    // The first keeps its key (a sandbox from before still answers); a named
    // one has its own, and says its name.
    let keys = rig.edge.state.lock().unwrap().keys.clone();
    assert!(keys.contains(&"host-dev:c1".to_string()), "{keys:?}");
    assert!(keys.contains(&"host-dev:c1:b".to_string()), "{keys:?}");

    // One record: the first at the top, as before, the other beside it.
    let row = rig.row();
    assert_eq!(row.name, None);
    assert_eq!(row.sandbox_id.as_deref(), Some("sb-1"));
    assert_eq!(row.others.len(), 1);
    let other = &row.others[0];
    assert_eq!(other.name.as_deref(), Some("b"));
    assert_eq!(other.sandbox_id.as_deref(), Some("sb-2"));
    assert_eq!(other.state, SessionSandboxState::Idle);
    assert!(other.others.is_empty());
    assert_eq!(other.runs[0].id, b.run_id);
}

#[tokio::test]
async fn the_same_file_changed_in_two_sandboxes_holds_the_second() {
    let rig = Rig::new(4);
    rig.run("true").await.unwrap();
    let a = rig.spawn_in(None, "sleep 0.3; echo by a > a.txt");
    let b = rig.spawn_in(Some("b"), "sleep 1.2; echo by b > a.txt");
    let (a, b) = (a.await.unwrap().unwrap(), b.await.unwrap().unwrap());
    assert_eq!(a.patch, PatchOutcome::Applied);
    assert_eq!(b.patch, PatchOutcome::Held, "{}", b.next);
    assert!(
        b.next.contains("sandbox_status {sandbox: \"b\"}"),
        "{}",
        b.next
    );
    assert_eq!(
        std::fs::read_to_string(rig.root().join("a.txt")).unwrap(),
        "by a\n"
    );
    // Held for that sandbox, not the session's first.
    let row = rig.row();
    assert!(row.held_patch.is_none());
    assert_eq!(
        row.others[0].held_patch.as_ref().map(|h| h.run_id.clone()),
        Some(b.run_id.clone())
    );
    assert!(rig.manager.patch("c1", None, false).await.is_err());
    rig.manager.patch("c1", Some("b"), false).await.unwrap();
    assert!(rig.row().others[0].held_patch.is_none());
}

#[tokio::test]
async fn runs_in_one_named_sandbox_still_take_turns() {
    let rig = Rig::new(4);
    // Long enough that the second waits more than the second it takes for
    // the wait to be worth a step (a faster machine made `sleep 1` too short).
    let first = rig.start_in(Some("b"), "sleep 3").await;
    let second = rig
        .spawn_in(Some("b"), "echo second")
        .await
        .unwrap()
        .unwrap();
    assert!(
        second.steps[0].starts_with("Waited") && second.steps[0].contains("sandbox “b”"),
        "{:?}",
        second.steps
    );
    assert!(first.await.unwrap().is_ok());
    assert_eq!(second.sandbox.name.as_deref(), Some("b"));
}

#[tokio::test]
async fn a_bad_name_is_refused_before_anything_happens() {
    let rig = Rig::new(4);
    let error = rig
        .spawn_in(Some("Build_ARM"), "true")
        .await
        .unwrap()
        .unwrap_err();
    assert!(error.contains("`sandbox` names another sandbox"), "{error}");
    assert!(rig.edge.calls().is_empty());
    assert_eq!(sandbox_name(Some("  ")), Ok(None));
    assert_eq!(sandbox_name(Some("tests")), Ok(Some("tests".into())));
}

#[tokio::test]
async fn past_the_sessions_limit_the_edges_words_come_back() {
    let rig = Rig::new(8);
    rig.edge.state.lock().unwrap().session_limit = 2;
    rig.run("true").await.unwrap();
    rig.spawn_in(Some("b"), "true").await.unwrap().unwrap();
    let error = rig.spawn_in(Some("c"), "true").await.unwrap().unwrap_err();
    assert!(
        error.starts_with("One session has at most 2 Cloud sandboxes"),
        "{error}"
    );
    // The refusal is on that sandbox's line, the others stay as they were.
    let row = rig.row();
    let c = row.find(Some("c")).unwrap();
    assert_eq!(c.state, SessionSandboxState::Error);
    assert_eq!(row.state, SessionSandboxState::Idle);
}

#[tokio::test]
async fn status_lists_the_other_sandboxes_and_how_many_a_session_may_have() {
    let rig = Rig::new(4);
    rig.manager.tools("c1").await.unwrap();
    rig.run("true").await.unwrap();
    rig.spawn_in(Some("b"), "echo from b")
        .await
        .unwrap()
        .unwrap();
    let status = rig.manager.status("c1", None).await;
    assert_eq!(status["sandbox"]["sandboxId"], "sb-1");
    assert!(status["sandbox"].get("others").is_none());
    assert_eq!(status["sessionLimit"], 4);
    let others = status["others"].as_array().unwrap();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0]["name"], "b");
    assert_eq!(others[0]["state"], "idle");
    assert_eq!(others[0]["cores"], 4);
    assert!(others[0]["run"]["id"].is_string());
    assert_eq!(status["runs"].as_array().unwrap().len(), 1);

    let b = rig.manager.status("c1", Some("b")).await;
    assert_eq!(b["sandbox"]["name"], "b");
    assert!(b["runs"][0]["tail"].as_str().unwrap().contains("from b"));
    assert!(b.get("others").is_none());

    // Only named ones: the first is null, the named ones are there.
    let other = Rig::new(4);
    other.spawn_in(Some("x"), "true").await.unwrap().unwrap();
    let status = other.manager.status("c1", None).await;
    assert!(status["sandbox"].is_null());
    assert_eq!(status["others"][0]["name"], "x");
    // The record shows the oldest named one at the top.
    assert_eq!(other.row().name.as_deref(), Some("x"));
}

#[tokio::test]
async fn at_the_persons_maximum_the_agent_and_the_person_read_their_own_words() {
    let rig = Rig::new(1000);
    rig.edge.state.lock().unwrap().r#use = Some(halterio_proto::CloudUse {
        max_running: Some(1),
        ..Default::default()
    });
    rig.run("true").await.unwrap();
    let error = rig.spawn_in(Some("b"), "true").await.unwrap().unwrap_err();
    assert!(
        error.starts_with("The user lets agents run 1 Cloud machine at once"),
        "{error}"
    );
    assert!(error.contains("sandbox_release") && error.contains("the user’s own setting"));
    // Every device shows the record: the person's words, nothing for agents.
    let row = rig.row();
    let b = row.find(Some("b")).unwrap();
    assert_eq!(b.state, SessionSandboxState::Error);
    assert_eq!(b.message.as_deref(), Some(AT_MAXIMUM));
}

#[tokio::test]
async fn many_machines_are_a_warning_in_the_result_and_never_stop_a_run() {
    const MANY: &str = "9 machines are running in your Boat account. Boat bills you for each one.";
    let rig = Rig::new(1000);
    rig.edge.state.lock().unwrap().r#use = Some(halterio_proto::CloudUse {
        running: Some(9),
        warning: Some(MANY.into()),
        ..Default::default()
    });
    let made = rig.run("true").await.unwrap();
    assert_eq!(made.exit_code, Some(0));
    assert_eq!(made.warning.as_deref(), Some(MANY));
    assert!(made.next.contains("sandbox_release"), "{}", made.next);
    // It went with the machine it was said of: a run on one already awake
    // isn't told again.
    let again = rig.run("true").await.unwrap();
    assert_eq!(again.warning, None);
    assert!(!again.next.contains("Many machines"), "{}", again.next);
    // Waking one says it again.
    rig.edge.set_state("sb-1", "stopped");
    let woken = rig.run("true").await.unwrap();
    assert_eq!(woken.warning.as_deref(), Some(MANY));

    // The status says how many run and the person's maximum; no limit of
    // one session's.
    let status = rig.manager.status("c1", None).await;
    assert_eq!(status["running"], 9);
    assert!(status["maximum"].is_null());
    assert_eq!(status["warning"], MANY);
    assert!(status.get("sessionLimit").is_none());

    // A person's Start in an app carries it too, and the record doesn't.
    rig.edge.set_state("sb-1", "stopped");
    let view = rig.manager.account_action("sb-1", true).await.unwrap();
    assert_eq!(view.warning.as_deref(), Some(MANY));
    assert!(!serde_json::to_string(&rig.row()).unwrap().contains(MANY));
}

#[tokio::test]
async fn output_and_stop_find_the_run_in_whichever_sandbox_has_it() {
    let rig = Rig::new(4);
    let bg = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "echo serving; sleep 30".into(),
            background: true,
            sandbox: Some("srv".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(bg.next.contains("sandbox “srv”"), "{}", bg.next);
    eventually(|| rig.row().live_runs == 1).await;
    // A run in the first sandbox syncs: the background run is another
    // machine's.
    let beside = rig.run("echo x > made.txt").await.unwrap();
    assert_eq!(beside.patch, PatchOutcome::Applied, "{:?}", beside.steps);
    let read = || rig.manager.output("c1", &bg.run_id, 0, None, false);
    for _ in 0..100 {
        if read().await.unwrap()["data"]
            .as_str()
            .unwrap()
            .contains("serving")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        read().await.unwrap()["data"]
            .as_str()
            .unwrap()
            .contains("serving")
    );
    let stopped = rig.manager.stop_run("c1", &bg.run_id).await.unwrap();
    assert!(stopped.stopped && !stopped.is_live(), "{stopped:?}");
    assert!(
        rig.manager
            .output("c1", "r-nope", 0, None, false)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn release_all_and_the_sweeper_take_every_sandbox_of_the_session() {
    let rig = Rig::new(4);
    rig.run("true").await.unwrap();
    rig.spawn_in(Some("b"), "true").await.unwrap().unwrap();
    let port = rig.manager.expose("c1", Some("b"), 8000).await.unwrap();
    assert_eq!(port.url, "https://sb-2-8000.boat.test");
    assert_eq!(rig.row().others[0].ports, vec![port]);

    // Stop one: the other is untouched.
    let record = rig
        .manager
        .release("c1", Some("b"), false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, SessionSandboxState::Idle);
    assert_eq!(record.others[0].state, SessionSandboxState::Stopped);
    assert!(record.others[0].ports.is_empty());
    assert!(!rig.edge.calls().contains(&"Stop sb-1".to_string()));

    let stopped = rig.manager.release_all("c1", false).await.unwrap().unwrap();
    assert!(
        stopped
            .all()
            .all(|s| s.state == SessionSandboxState::Stopped)
    );

    rig.manager.sweep(|_| false).await;
    let calls = rig.edge.calls();
    assert!(
        calls.contains(&"delete sb-1".to_string()) && calls.contains(&"delete sb-2".to_string())
    );
    assert!(rig.sessions.rows.lock().unwrap().is_empty());
    assert!(rig.manager.sessions().is_empty());
}

#[tokio::test]
async fn deleting_one_named_sandbox_keeps_the_rest() {
    let rig = Rig::new(4);
    rig.run("true").await.unwrap();
    rig.spawn_in(Some("b"), "true").await.unwrap().unwrap();
    let record = rig
        .manager
        .release("c1", Some("b"), true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, SessionSandboxState::Idle);
    assert_eq!(record.others[0].state, SessionSandboxState::Deleted);
    assert!(rig.edge.calls().contains(&"delete sb-2".to_string()));
    assert!(!rig.edge.calls().contains(&"delete sb-1".to_string()));
    // Deleting every one: nothing left to show, as before.
    assert!(rig.manager.release_all("c1", true).await.unwrap().is_none());
}

#[tokio::test]
async fn the_edge_hears_busy_while_a_run_works_and_done_after() {
    let rig = Rig::new(4);
    rig.run("true").await.unwrap();
    let posts = rig.busy_posts();
    // Busy before connecting and syncing, with the run, done at its end.
    assert_eq!(posts.first(), Some(&(Some(true), false)), "{posts:?}");
    assert!(posts.contains(&(Some(true), true)), "{posts:?}");
    assert_eq!(posts.last(), Some(&(Some(false), true)), "{posts:?}");

    // A run that fails before it started says done too, so the sandbox
    // isn't held for nothing.
    rig.edge.state.lock().unwrap().activity.clear();
    let error = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "true".into(),
            cwd: Some("no-such-folder".into()),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(error.contains("couldn’t start"), "{error}");
    let posts = rig.busy_posts();
    assert_eq!(posts.first(), Some(&(Some(true), false)), "{posts:?}");
    assert_eq!(posts.last(), Some(&(Some(false), false)), "{posts:?}");

    // A background run keeps it busy: its start says so, and a blocking run
    // that ends beside it doesn't say done.
    rig.edge.state.lock().unwrap().activity.clear();
    let bg = rig
        .manager
        .run(RunParams {
            chat_id: "c1".into(),
            command: "sleep 30".into(),
            background: true,
            ..Default::default()
        })
        .await
        .unwrap();
    rig.run("true").await.unwrap();
    assert!(
        rig.busy_posts().iter().all(|(busy, _)| *busy == Some(true)),
        "{:?}",
        rig.busy_posts()
    );
    rig.manager.stop_run("c1", &bg.run_id).await.unwrap();
    eventually(|| rig.busy_posts().last() == Some(&(Some(false), true))).await;
}

#[tokio::test]
async fn a_sandbox_the_edge_stopped_before_the_run_is_woken_and_used() {
    let rig = Rig::new(4);
    rig.run("true").await.unwrap();
    // The edge stops it to make room for another right as this run begins.
    rig.edge.state.lock().unwrap().stop_on_busy = true;
    rig.link
        .check_awake
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let result = rig.run("echo still here").await.unwrap();
    assert_eq!(result.exit_code, Some(0));
    assert!(result.output.contains("still here"));
    assert!(
        result.steps.contains(&"Woke the sandbox".to_string()),
        "{:?}",
        result.steps
    );
    assert!(rig.edge.calls().contains(&"Start sb-1".to_string()));
}

#[tokio::test]
async fn a_state_file_from_before_several_sandboxes_still_loads() {
    let rig = Rig::new(4);
    rig.run("echo old").await.unwrap();
    // What the build before several wrote: entries keyed by the chat id,
    // without `since`.
    let state = rig.data.path().join("cloud-sandbox/host/state.json");
    let mut file: Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    file["sessions"]["c1"]
        .as_object_mut()
        .unwrap()
        .remove("since");
    std::fs::write(&state, serde_json::to_vec(&file).unwrap()).unwrap();
    let again = Rig::manager_in(rig.data.path(), &rig.edge, &rig.sessions, &rig.link, true);
    let record = again.record("c1").unwrap();
    assert_eq!(
        (record.sandbox_id.as_deref(), record.name.as_deref()),
        (Some("sb-1"), None)
    );
    assert!(record.others.is_empty());
    assert_eq!(again.runs("c1", None).len(), 1);
    // And the next run uses that sandbox.
    let next = again
        .run(RunParams {
            chat_id: "c1".into(),
            command: "true".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(next.sandbox.id, "sb-1");

    assert_eq!(Slot::parse("c1"), Slot::first("c1"));
    assert_eq!(Slot::parse("c1~b"), Slot::new("c1", Some("b".into())));
    assert_eq!(Slot::parse("c1~B_x"), Slot::first("c1~B_x"));
    assert_eq!(Slot::new("c1", Some("b".into())).key(), "c1~b");
}
