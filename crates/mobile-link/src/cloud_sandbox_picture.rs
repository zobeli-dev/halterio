//! What the Computers tab shows of the agents in the cloud and the sandboxes
//! they control (docs/design/cloud-sandboxes.md §10.5, §10.7), the web's
//! `apps/web/src/ui/computers/sandbox-rules.ts`: under each computer, its
//! agents that are working, waiting on the person, or have a sandbox, newest
//! activity first, each with its sandbox; then the sandboxes the edge lists
//! whose session this phone can't see, so nothing that costs money
//! is hidden.
//!
//! The account's list is the edge's (`GET /cloud/{org}/sandboxes`, read by
//! [`crate::Account::cloud_sandboxes`]); a phone that is only paired has
//! none, and shows a session's sandbox through its host only.

use serde_json::Value;

use crate::cloud_sandbox::{
    SandboxPortInfo, SandboxRecord, SandboxState, SandboxTone, sandbox_awake_text, sandbox_busy,
    sandbox_duration_text, sandbox_size_text, sandbox_state_label,
};
use crate::cloud_sandbox_several::{sandbox_all, sandbox_limit_text};
use crate::cloud_use::{CloudAgentUse, use_of};

/// The run an edge view names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EdgeSandboxRun {
    pub id: String,
    pub command: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i32>,
}

/// One of the account's sandboxes as the edge lists it (`SandboxView`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct EdgeSandbox {
    pub id: String,
    pub session_id: String,
    pub session_title: Option<String>,
    pub host_device_id: String,
    pub host_name: Option<String>,
    /// The edge's: provisioning, ready, stopping, stopped, starting,
    /// deleting, error.
    pub state: String,
    pub machine: String,
    pub vcpu: u32,
    pub memory_gb: f64,
    pub created_at: i64,
    pub error: Option<String>,
    /// Seconds awake.
    pub seconds: f64,
    pub run: Option<EdgeSandboxRun>,
    pub ports: Vec<SandboxPortInfo>,
    /// Set for a sandbox its session added beside its first.
    #[uniffi(default)]
    pub name: Option<String>,
}

impl EdgeSandbox {
    /// The edge's states of one that runs, and is billed for.
    fn runs(&self) -> bool {
        matches!(self.state.as_str(), "provisioning" | "starting" | "ready")
    }
}

/// The account's sandboxes. `available` false: signed out, no
/// cloud provider connected, or an edge without sandboxes; show nothing.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AccountSandboxes {
    pub sandboxes: Vec<EdgeSandbox>,
    /// How many may run at once, at an older edge (no `agent_use`). 0: none
    /// can be had.
    pub limit: u32,
    /// How many run now.
    pub running: u32,
    pub available: bool,
    /// How many one session may have, at an older edge; 0 from one from
    /// before several per session (one each).
    #[uniffi(default)]
    pub session_limit: u32,
    /// How agents use Cloud: no limit but the person's own. None from an
    /// older edge.
    #[uniffi(default)]
    pub agent_use: Option<CloudAgentUse>,
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite() && *n >= 0.0)
}

fn edge_sandbox(value: &Value) -> Option<EdgeSandbox> {
    let id = text(&value["id"])?;
    let size = &value["size"];
    let run = &value["run"];
    Some(EdgeSandbox {
        id,
        session_id: text(&value["sessionId"]).unwrap_or_default(),
        session_title: text(&value["sessionTitle"]),
        host_device_id: text(&value["hostDeviceId"]).unwrap_or_default(),
        host_name: text(&value["hostName"]),
        state: text(&value["state"]).unwrap_or_else(|| "error".into()),
        machine: text(&value["machine"]).unwrap_or_default(),
        vcpu: number(&size["vcpu"]).unwrap_or(0.0) as u32,
        memory_gb: number(&size["memoryGb"]).unwrap_or(0.0),
        created_at: number(&value["createdAt"]).unwrap_or(0.0) as i64,
        error: text(&value["error"]),
        seconds: number(&value["seconds"]).unwrap_or(0.0),
        run: text(&run["id"]).and_then(|id| {
            Some(EdgeSandboxRun {
                id,
                command: run["command"].as_str()?.to_string(),
                started_at: number(&run["startedAt"])? as i64,
                ended_at: number(&run["endedAt"]).map(|n| n as i64),
                exit_code: run["exitCode"].as_i64().and_then(|c| i32::try_from(c).ok()),
            })
        }),
        ports: value["ports"]
            .as_array()
            .map(|ports| {
                ports
                    .iter()
                    .filter_map(|p| {
                        Some(SandboxPortInfo {
                            port: u16::try_from(p["port"].as_u64()?).ok()?,
                            url: text(&p["url"])?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        name: text(&value["name"]),
    })
}

/// The account's list from `Account::cloud_sandboxes`' JSON (the edge's
/// `GET /cloud/{org}/sandboxes`, with `available`).
#[uniffi::export]
pub fn account_sandboxes(json: String) -> AccountSandboxes {
    let value: Value = serde_json::from_str(&json).unwrap_or(Value::Null);
    if !value.is_object() {
        return AccountSandboxes {
            sandboxes: Vec::new(),
            limit: 0,
            running: 0,
            available: false,
            session_limit: 0,
            agent_use: None,
        };
    }
    AccountSandboxes {
        sandboxes: value["sandboxes"]
            .as_array()
            .map(|list| list.iter().filter_map(edge_sandbox).collect())
            .unwrap_or_default(),
        limit: number(&value["limit"]).unwrap_or(0.0) as u32,
        running: number(&value["running"]).unwrap_or(0.0) as u32,
        // The edge's route answering at all means it has sandboxes.
        available: value["available"].as_bool().unwrap_or(true),
        session_limit: number(&value["sessionLimit"]).unwrap_or(0.0) as u32,
        agent_use: use_of(&value),
    }
}

/// A lifecycle runs at the edge: poll at the busy rate.
#[uniffi::export]
pub fn edge_sandbox_busy(state: String) -> bool {
    matches!(
        state.as_str(),
        "provisioning" | "starting" | "stopping" | "deleting"
    )
}

/// How an edge state reads on a row without a record.
#[uniffi::export]
pub fn edge_sandbox_state_label(state: String) -> String {
    match state.as_str() {
        "provisioning" => "Creating sandbox…",
        "starting" => "Starting sandbox…",
        "ready" => "Ready",
        "stopping" => "Stopping sandbox…",
        "stopped" => "Stopped",
        "deleting" => "Deleting sandbox…",
        "error" => "Couldn’t start",
        _ => "Sandbox",
    }
    .into()
}

/// How often the Computers tab asks the edge again, in ms: 3 s while one is
/// transitional (or a session's record is), 30 s otherwise.
#[uniffi::export]
pub fn account_sandboxes_poll_ms(
    account: Option<AccountSandboxes>,
    records: Vec<SandboxRecord>,
) -> u64 {
    let edge_busy = account.is_some_and(|a| {
        a.sandboxes
            .iter()
            .any(|s| edge_sandbox_busy(s.state.clone()))
    });
    let record_busy = records.iter().any(|r| sandbox_busy(r.state));
    if edge_busy || record_busy {
        3_000
    } else {
        30_000
    }
}

/// A sandbox row: what is known from the session's record and the edge's
/// view, and what the edge's calls can do now (they work while the host
/// sleeps).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxRow {
    /// The edge's id, when the edge lists it: the actions need it.
    pub id: Option<String>,
    /// The session it belongs to, when known.
    pub session_id: Option<String>,
    /// "Running", "Ready", "Stopped", "Creating sandbox…".
    pub state: String,
    pub busy: bool,
    pub tone: SandboxTone,
    /// The command of the run going now.
    pub running: Option<String>,
    /// "8 cores, 16 GB".
    pub size: Option<String>,
    /// "Awake 1 h 30 min in total".
    pub awake: Option<String>,
    /// The record's or the edge's one line about what failed.
    pub error: Option<String>,
    pub can_start: bool,
    pub can_stop: bool,
    pub can_delete: bool,
    /// For "Other sandboxes": the session's title and where it runs ("Fix
    /// CI · arm" for a named one).
    pub title: String,
    pub host_name: Option<String>,
    /// Set for a sandbox its session added beside its first: rows show it
    /// beside the session's title.
    #[uniffi(default)]
    pub name: Option<String>,
}

/// "Fix CI", or "Fix CI · arm" for a sandbox the session added by name.
fn titled(title: &str, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("{title} \u{b7} {name}"),
        None => title.to_string(),
    }
}

/// One sandbox row from what is known.
#[uniffi::export]
pub fn sandbox_row(record: Option<SandboxRecord>, edge: Option<EdgeSandbox>) -> SandboxRow {
    let edge_busy = edge
        .as_ref()
        .is_some_and(|e| edge_sandbox_busy(e.state.clone()));
    // While the edge moves it (starting, stopping, deleting) its word wins.
    let live_run = if edge_busy {
        None
    } else if let Some(run) = record
        .as_ref()
        .and_then(|r| r.run.as_ref())
        .filter(|r| r.ended_at.is_none())
    {
        Some(run.command.clone())
    } else {
        edge.as_ref()
            .filter(|e| e.state == "ready")
            .and_then(|e| e.run.as_ref())
            .filter(|r| r.ended_at.is_none())
            .map(|r| r.command.clone())
    };
    // Stopped or started from a phone or the web, the session's host hears of
    // it at its next run. The row's buttons follow the edge, so its state does.
    let behind = matches!(
        (
            record.as_ref().map(|r| r.state),
            edge.as_ref().map(|e| e.state.as_str())
        ),
        (Some(SandboxState::Idle), Some("stopped")) | (Some(SandboxState::Stopped), Some("ready"))
    );
    let (state, busy, tone) = match (&record, &edge) {
        (Some(r), _) if !edge_busy && !behind => (
            if r.state == SandboxState::Running || live_run.is_some() {
                "Running".to_string()
            } else {
                sandbox_state_label(r.state)
            },
            sandbox_busy(r.state) || live_run.is_some(),
            if r.state == SandboxState::Error {
                SandboxTone::Error
            } else if live_run.is_some() {
                SandboxTone::Running
            } else {
                SandboxTone::Muted
            },
        ),
        (_, Some(e)) => (
            if live_run.is_some() {
                "Running".to_string()
            } else {
                edge_sandbox_state_label(e.state.clone())
            },
            edge_busy || live_run.is_some(),
            if e.state == "error" {
                SandboxTone::Error
            } else if live_run.is_some() {
                SandboxTone::Running
            } else {
                SandboxTone::Muted
            },
        ),
        _ => ("Sandbox".to_string(), false, SandboxTone::Muted),
    };
    let size = match (&edge, &record) {
        (Some(e), _) if e.vcpu > 0 => sandbox_size_text(Some(e.vcpu), Some(e.memory_gb)),
        (_, Some(r)) => sandbox_size_text(r.cores, r.memory_gb),
        _ => None,
    };
    let seconds = record
        .as_ref()
        .map_or(0.0, |r| r.seconds)
        .max(edge.as_ref().map_or(0.0, |e| e.seconds));
    let error = record
        .as_ref()
        .filter(|r| r.state == SandboxState::Error)
        .and_then(|r| r.message.clone())
        .or_else(|| {
            edge.as_ref()
                .filter(|e| e.state == "error")
                .and_then(|e| e.error.clone())
        });
    let name = record
        .as_ref()
        .and_then(|r| r.name.clone())
        .or_else(|| edge.as_ref().and_then(|e| e.name.clone()));
    let (can_start, can_stop, can_delete) = match &edge {
        None => (false, false, false),
        Some(_) if edge_busy => (false, false, false),
        Some(e) if e.state == "ready" => (false, true, true),
        Some(_) => (true, false, true),
    };
    SandboxRow {
        id: edge.as_ref().map(|e| e.id.clone()),
        session_id: record.as_ref().map(|r| r.session_id.clone()).or_else(|| {
            edge.as_ref()
                .map(|e| e.session_id.clone())
                .filter(|s| !s.is_empty())
        }),
        state,
        busy,
        tone,
        running: live_run,
        size,
        awake: sandbox_awake_text(seconds),
        error,
        can_start,
        can_stop,
        can_delete,
        title: titled(
            &edge
                .as_ref()
                .and_then(|e| e.session_title.clone())
                .unwrap_or_else(|| "A session this phone can’t see".into()),
            name.as_deref(),
        ),
        host_name: edge.as_ref().and_then(|e| e.host_name.clone()),
        name,
    }
}

/// What a session's indicator says on the Computers tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AgentActivity {
    Working,
    WaitingOnYou,
    Errored,
    Done,
}

/// A session the phone lists, as the Computers tab needs it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudAgentSession {
    pub id: String,
    pub title: String,
    /// "Claude Code · Opus 5.5".
    pub agent: String,
    /// The device it runs on (a Cloud computer's, or a computer's).
    pub device_id: String,
    /// That device's name, for "Other sandboxes".
    pub device_name: Option<String>,
    pub activity: AgentActivity,
    /// When the turn going now started, for "Working 4 min".
    pub working_since: Option<i64>,
    /// Newest activity, for the order.
    pub updated_at: i64,
    /// Archived or settled: shown only for its sandbox.
    pub settled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AgentRow {
    pub session_id: String,
    pub title: String,
    pub agent: String,
    /// "Working 4 min", "Waiting on you", "Stopped with an error", "Done".
    pub status: String,
    pub activity: AgentActivity,
    /// The session's first sandbox (or, without one, its oldest named one).
    pub sandbox: Option<SandboxRow>,
    /// The ones it added by name, oldest first.
    #[uniffi(default)]
    pub more: Vec<SandboxRow>,
}

/// One computer's agents.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ComputerAgents {
    pub device_id: String,
    /// Newest activity first.
    pub agents: Vec<AgentRow>,
    /// "3 agents working · 2 sandboxes"; none when there is neither.
    pub summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudSandboxPicture {
    pub computers: Vec<ComputerAgents>,
    /// The edge's sandboxes whose session this phone can't open, last.
    pub others: Vec<SandboxRow>,
    /// "3 sandboxes running", at an older edge "3 of 16 sandboxes running";
    /// none when sandboxes aren't offered.
    pub summary: Option<String>,
    /// An older edge's limits: "Up to 16 sandboxes run at once, 8 for one
    /// session."; none where there are none, and when sandboxes aren't
    /// offered.
    #[uniffi(default)]
    pub limit: Option<String>,
}

fn status(session: &CloudAgentSession, now_ms: i64) -> String {
    match session.activity {
        AgentActivity::Working => match session.working_since {
            Some(since) => format!("Working {}", sandbox_duration_text(now_ms - since)),
            None => "Working".into(),
        },
        AgentActivity::WaitingOnYou => "Waiting on you".into(),
        AgentActivity::Errored => "Stopped with an error".into(),
        AgentActivity::Done => "Done".into(),
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Group the account's sessions and sandboxes by computer. On a Cloud
/// computer (`cloud_device_ids`) an agent shows when it works, waits on the
/// person, or has a sandbox; on the person's own computers only for a
/// sandbox. A computer the phone can't open (`openable_device_ids`) has no
/// page: its sessions' sandboxes go to "Other sandboxes", named by the
/// session and the computer.
#[uniffi::export]
pub fn cloud_sandbox_picture(
    sessions: Vec<CloudAgentSession>,
    cloud_device_ids: Vec<String>,
    openable_device_ids: Vec<String>,
    records: Vec<SandboxRecord>,
    account: Option<AccountSandboxes>,
    now_ms: i64,
) -> CloudSandboxPicture {
    let list: Vec<EdgeSandbox> = account
        .as_ref()
        .filter(|a| a.available)
        .map(|a| a.sandboxes.clone())
        .unwrap_or_default();
    let listed = account.as_ref().is_some_and(|a| a.available);
    let mut known = std::collections::HashSet::new();
    let mut computers: Vec<ComputerAgents> = Vec::new();
    let mut others: Vec<(i64, SandboxRow)> = Vec::new();
    let mut sorted = sessions;
    sorted.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
    for session in &sorted {
        let record = records.iter().find(|r| r.session_id == session.id).cloned();
        let mut rows = session_rows(session, record, &list, &mut known, listed);
        let has_sandbox = !rows.is_empty();
        let active = !session.settled
            && matches!(
                session.activity,
                AgentActivity::Working | AgentActivity::WaitingOnYou
            );
        let cloud = cloud_device_ids.contains(&session.device_id);
        if !(has_sandbox || (cloud && active)) {
            continue;
        }
        if !openable_device_ids.contains(&session.device_id) {
            for mut row in rows {
                row.title = titled(&session.title, row.name.as_deref());
                row.host_name = row.host_name.or_else(|| session.device_name.clone());
                others.push((session.updated_at, row));
            }
            continue;
        }
        let sandbox = (!rows.is_empty()).then(|| rows.remove(0));
        let row = AgentRow {
            session_id: session.id.clone(),
            title: session.title.clone(),
            agent: session.agent.clone(),
            status: status(session, now_ms),
            activity: session.activity,
            sandbox,
            more: rows,
        };
        match computers
            .iter_mut()
            .find(|c| c.device_id == session.device_id)
        {
            Some(computer) => computer.agents.push(row),
            None => computers.push(ComputerAgents {
                device_id: session.device_id.clone(),
                agents: vec![row],
                summary: None,
            }),
        }
    }
    for computer in &mut computers {
        let working = computer
            .agents
            .iter()
            .filter(|a| a.activity == AgentActivity::Working)
            .count();
        let sandboxes = computer
            .agents
            .iter()
            .map(|a| usize::from(a.sandbox.is_some()) + a.more.len())
            .sum();
        let mut parts = Vec::new();
        if working > 0 {
            parts.push(format!("{} working", count(working, "agent", "agents")));
        }
        if sandboxes > 0 {
            parts.push(count(sandboxes, "sandbox", "sandboxes"));
        }
        computer.summary = (!parts.is_empty()).then(|| parts.join(" · "));
    }
    for edge in list.iter().filter(|e| !known.contains(&e.id)) {
        let at = edge.run.as_ref().map_or(edge.created_at, |r| r.started_at);
        others.push((at, sandbox_row(None, Some(edge.clone()))));
    }
    others.sort_by_key(|o| std::cmp::Reverse(o.0));
    let offered = account.filter(|a| a.available && a.limit > 0);
    let summary = offered.as_ref().map(|a| {
        if a.agent_use.is_none() {
            return format!("{} of {} sandboxes running", a.running, a.limit);
        }
        // `running` counts the machines of Cloud sessions too.
        match a.sandboxes.iter().filter(|s| s.runs()).count() {
            0 => "No sandboxes running".into(),
            running => format!("{} running", count(running, "sandbox", "sandboxes")),
        }
    });
    let limit = offered
        .filter(|a| a.agent_use.is_none())
        .map(|a| sandbox_limit_text(a.limit, a.session_limit));
    CloudSandboxPicture {
        computers,
        others: others.into_iter().map(|(_, row)| row).collect(),
        summary,
        limit,
    }
}

/// A session's sandbox rows: each of its record's (a named one that is
/// deleted left out) with the edge's view of it, then views of the
/// session's that the record doesn't know yet. The first one first.
/// `listed`: the edge did answer with its list.
fn session_rows(
    session: &CloudAgentSession,
    record: Option<SandboxRecord>,
    list: &[EdgeSandbox],
    known: &mut std::collections::HashSet<String>,
    listed: bool,
) -> Vec<SandboxRow> {
    let mut found: Vec<(Option<SandboxRecord>, Option<EdgeSandbox>)> = Vec::new();
    let sandboxes = record.map(sandbox_all).unwrap_or_default();
    for (ix, one) in sandboxes.into_iter().enumerate() {
        if ix > 0 && one.state == SandboxState::Deleted {
            continue;
        }
        let edge = list
            .iter()
            .find(|e| !known.contains(&e.id) && one.sandbox_id.as_deref() == Some(e.id.as_str()))
            .or_else(|| {
                list.iter().find(|e| {
                    !known.contains(&e.id) && e.session_id == session.id && e.name == one.name
                })
            })
            .cloned();
        if let Some(edge) = &edge {
            known.insert(edge.id.clone());
        } else if listed
            && one.sandbox_id.is_some()
            && matches!(
                one.state,
                SandboxState::Idle | SandboxState::Stopped | SandboxState::Error
            )
        {
            // At rest and no longer at the edge: deleted from a phone or the
            // web, or kept long enough. Its host hears of it later. A new one
            // is busy first, and polled then, so the edge's list has it by
            // the time it is idle.
            continue;
        }
        found.push((Some(one), edge));
    }
    for edge in list {
        if !known.contains(&edge.id) && edge.session_id == session.id && edge.state != "deleting" {
            known.insert(edge.id.clone());
            found.push((None, Some(edge.clone())));
        }
    }
    let name = |(r, e): &(Option<SandboxRecord>, Option<EdgeSandbox>)| {
        r.as_ref()
            .and_then(|r| r.name.clone())
            .or_else(|| e.as_ref().and_then(|e| e.name.clone()))
    };
    if let Some(first) = found.iter().position(|f| name(f).is_none()) {
        let first = found.remove(first);
        found.insert(0, first);
    }
    found
        .into_iter()
        .map(|(record, edge)| sandbox_row(record, edge))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud_sandbox::record;
    use serde_json::json;

    fn edge_row(over: Value) -> Value {
        let mut base = json!({
            "id": "sb-1", "sessionId": "s1", "hostDeviceId": "h", "state": "ready", "machine": "large",
            "size": { "id": "large", "vcpu": 8, "memoryGb": 16 }, "createdAt": 0, "seconds": 5400, "ports": []
        });
        for (k, v) in over.as_object().unwrap() {
            base[k] = v.clone();
        }
        base
    }

    fn edge(over: Value) -> EdgeSandbox {
        edge_sandbox(&edge_row(over)).unwrap()
    }

    fn session(
        id: &str,
        device: &str,
        activity: AgentActivity,
        updated_at: i64,
    ) -> CloudAgentSession {
        CloudAgentSession {
            id: id.into(),
            title: format!("Session {id}"),
            agent: "Claude Code · Opus 5.5".into(),
            device_id: device.into(),
            device_name: Some(format!("Computer {device}")),
            activity,
            working_since: Some(0),
            updated_at,
            settled: false,
        }
    }

    #[test]
    fn the_account_list_reads_the_contracts_live_answer() {
        let list = account_sandboxes(json!({
            "available": true, "gpu": false, "limit": 2, "machines": [], "running": 1,
            "sandboxes": [{
                "address": "wss://box", "awakeSince": 1796701873510u64, "createdAt": 1796701873510u64, "deviceId": "ec81",
                "hostDeviceId": "9257", "hostName": "cs-live-mac", "id": "sb-d45d", "machine": "default",
                "ports": [{ "port": 8000, "url": "https://box-8000.on.boat.dev" }],
                "run": { "command": "date -u +%T; sleep 420", "id": "r-0841dfac", "startedAt": 1796702505660u64 },
                "seconds": 531, "sessionId": "de52", "sessionTitle": "cs-live a",
                "size": { "id": "default", "memoryGb": 8, "rate": 1, "price": "$0.036 an hour", "vcpu": 4 }, "state": "ready", "version": "0.10.0"
            }]
        }).to_string());
        assert!(list.available);
        assert_eq!((list.limit, list.running), (2, 1));
        let s = &list.sandboxes[0];
        assert_eq!(
            (s.vcpu, s.memory_gb, s.host_name.as_deref()),
            (4, 8.0, Some("cs-live-mac"))
        );
        assert_eq!(s.run.as_ref().unwrap().ended_at, None);
        assert_eq!(s.ports.len(), 1);
        // The phone's own "not here" answer, and garbage.
        assert!(
            !account_sandboxes(
                json!({ "sandboxes": [], "limit": 0, "available": false }).to_string()
            )
            .available
        );
        assert!(!account_sandboxes("".into()).available);
    }

    #[test]
    fn actions_follow_the_edges_state() {
        let row = |state: &str| sandbox_row(None, Some(edge(json!({ "state": state }))));
        let actions = |r: SandboxRow| (r.can_start, r.can_stop, r.can_delete);
        assert_eq!(actions(row("ready")), (false, true, true));
        assert_eq!(actions(row("stopped")), (true, false, true));
        assert_eq!(actions(row("error")), (true, false, true));
        assert_eq!(actions(row("stopping")), (false, false, false));
        assert_eq!(actions(sandbox_row(None, None)), (false, false, false));
    }

    #[test]
    fn a_row_reads_the_record_and_the_edge_while_it_moves() {
        let rec = record(
            "s1",
            &json!({ "hostDeviceId": "h", "state": "running", "sandboxId": "sb-1", "cores": 8, "memoryGb": 16, "seconds": 3600, "run": { "id": "r", "command": "cargo test", "startedAt": 1 } }),
        );
        let row = sandbox_row(rec.clone(), Some(edge(json!({}))));
        assert_eq!(row.state, "Running");
        assert_eq!(row.running.as_deref(), Some("cargo test"));
        assert_eq!((row.busy, row.tone), (true, SandboxTone::Running));
        assert_eq!(row.size.as_deref(), Some("8 cores, 16 GB"));
        assert_eq!(row.awake.as_deref(), Some("Awake 1 h 30 min in total"));
        let moving = sandbox_row(rec, Some(edge(json!({ "state": "stopping" }))));
        assert_eq!(
            (moving.state.as_str(), moving.busy, moving.can_stop),
            ("Stopping sandbox…", true, false)
        );
        let stopped = sandbox_row(
            None,
            Some(edge(json!({ "state": "stopped", "seconds": 0 }))),
        );
        assert_eq!(
            (stopped.state.as_str(), stopped.busy, stopped.awake),
            ("Stopped", false, None)
        );
        // Stopped (then started) from a phone: the session's host hasn't
        // written it down yet.
        let at = |state: &str| {
            record(
                "s1",
                &json!({ "hostDeviceId": "h", "state": state, "sandboxId": "sb-1" }),
            )
        };
        let row = sandbox_row(at("idle"), Some(edge(json!({ "state": "stopped" }))));
        assert_eq!((row.state.as_str(), row.can_start), ("Stopped", true));
        let row = sandbox_row(at("stopped"), Some(edge(json!({}))));
        assert_eq!((row.state.as_str(), row.can_stop), ("Ready", true));
        let failed = record(
            "s1",
            &json!({ "hostDeviceId": "h", "state": "error", "message": "No GPU machines are available yet." }),
        );
        let row = sandbox_row(failed, None);
        assert_eq!(
            (row.state.as_str(), row.tone, row.error.as_deref()),
            (
                "Couldn’t run",
                SandboxTone::Error,
                Some("No GPU machines are available yet.")
            )
        );
    }

    #[test]
    fn twelve_agents_eight_sandboxes_and_orphans_last() {
        // A Cloud computer with 12 sessions: 8 with a sandbox. One more
        // sandbox whose session the phone lists on a computer it can't
        // open, and one whose session it can't see at all.
        let mut sessions = Vec::new();
        let mut records = Vec::new();
        let mut list = Vec::new();
        for i in 0..12 {
            let id = format!("c{i}");
            let activity = match i % 3 {
                0 => AgentActivity::Working,
                1 => AgentActivity::WaitingOnYou,
                _ => AgentActivity::Done,
            };
            sessions.push(session(&id, "cloud-1", activity, 100 + i));
            if i < 8 {
                records.push(record(&id, &json!({ "hostDeviceId": "cloud-1", "state": "idle", "sandboxId": format!("sb-{id}"), "cores": 4, "memoryGb": 8 })).unwrap());
                list.push(edge(json!({ "id": format!("sb-{id}"), "sessionId": id })));
            }
        }
        // Done and no sandbox on a Cloud computer: not shown. Working on a
        // person's own computer without a sandbox: not shown.
        sessions.push(session("mine", "mac", AgentActivity::Working, 50));
        sessions.push(session("away", "laptop", AgentActivity::Done, 40));
        records.push(
            record(
                "away",
                &json!({ "hostDeviceId": "laptop", "state": "stopped" }),
            )
            .unwrap(),
        );
        list.push(edge(json!({ "id": "sb-ghost", "sessionId": "ghost", "sessionTitle": "Fix CI", "hostName": "Attic", "state": "stopped" })));
        let account = AccountSandboxes {
            sandboxes: list,
            limit: 4,
            running: 3,
            available: true,
            session_limit: 0,
            agent_use: None,
        };
        let picture = cloud_sandbox_picture(
            sessions,
            vec!["cloud-1".into()],
            vec!["cloud-1".into(), "mac".into()],
            records,
            Some(account),
            60_000,
        );
        assert_eq!(picture.summary.as_deref(), Some("3 of 4 sandboxes running"));
        assert_eq!(picture.computers.len(), 1);
        let cloud = &picture.computers[0];
        // 8 with a sandbox, and the two waiting on the person without one;
        // the two done without one aren't shown.
        assert_eq!(cloud.agents.len(), 10);
        assert_eq!(cloud.agents[0].session_id, "c10");
        assert_eq!(
            cloud.summary.as_deref(),
            Some("4 agents working · 8 sandboxes")
        );
        assert_eq!(
            cloud
                .agents
                .iter()
                .find(|a| a.session_id == "c0")
                .unwrap()
                .status,
            "Working 1 min"
        );
        // The orphans: the session on a computer without a page, then the edge's own.
        assert_eq!(picture.others.len(), 2);
        let away = picture
            .others
            .iter()
            .find(|o| o.session_id.as_deref() == Some("away"))
            .unwrap();
        assert_eq!(
            (away.title.as_str(), away.host_name.as_deref()),
            ("Session away", Some("Computer laptop"))
        );
        let ghost = picture
            .others
            .iter()
            .find(|o| o.id.as_deref() == Some("sb-ghost"))
            .unwrap();
        assert_eq!(
            (
                ghost.title.as_str(),
                ghost.host_name.as_deref(),
                ghost.can_start
            ),
            ("Fix CI", Some("Attic"), true)
        );
    }

    #[test]
    fn a_session_with_several_sandboxes_lists_each_with_its_name() {
        let rec = record(
            "s1",
            &json!({ "hostDeviceId": "cloud-1", "state": "running", "sandboxId": "sb-1",
                     "run": { "id": "r", "command": "cargo test", "startedAt": 1 },
                     "others": [
                        { "name": "shard-2", "hostDeviceId": "cloud-1", "state": "idle", "sandboxId": "sb-2" },
                        { "name": "old", "hostDeviceId": "cloud-1", "state": "deleted", "sandboxId": "sb-old" }
                     ] }),
        )
        .unwrap();
        // The edge knows one more the record doesn't yet, and one on a
        // computer the phone can't open.
        let list = vec![
            edge(json!({ "id": "sb-1", "sessionId": "s1" })),
            edge(json!({ "id": "sb-2", "sessionId": "s1", "name": "shard-2" })),
            edge(json!({ "id": "sb-3", "sessionId": "s1", "name": "arm", "state": "stopped" })),
            edge(
                json!({ "id": "sb-9", "sessionId": "ghost", "sessionTitle": "Fix CI", "name": "docs", "hostName": "Attic" }),
            ),
        ];
        let account = account_sandboxes(
            json!({ "sandboxes": [], "limit": 4, "running": 2, "sessionLimit": 2 }).to_string(),
        );
        assert_eq!(account.session_limit, 2);
        let picture = cloud_sandbox_picture(
            vec![session("s1", "cloud-1", AgentActivity::Working, 10)],
            vec!["cloud-1".into()],
            vec!["cloud-1".into()],
            vec![rec],
            Some(AccountSandboxes {
                sandboxes: list,
                ..account
            }),
            0,
        );
        let agent = &picture.computers[0].agents[0];
        let first = agent.sandbox.as_ref().unwrap();
        assert_eq!(
            (first.id.as_deref(), first.name.as_deref()),
            (Some("sb-1"), None)
        );
        // A deleted named one isn't listed.
        let more: Vec<_> = agent
            .more
            .iter()
            .map(|r| (r.id.as_deref(), r.name.as_deref(), r.state.as_str()))
            .collect();
        assert_eq!(
            more,
            [
                (Some("sb-2"), Some("shard-2"), "Ready"),
                (Some("sb-3"), Some("arm"), "Stopped")
            ]
        );
        assert_eq!(
            picture.computers[0].summary.as_deref(),
            Some("1 agent working · 3 sandboxes")
        );
        assert_eq!(picture.others.len(), 1);
        assert_eq!(picture.others[0].title, "Fix CI · docs");
        assert_eq!(picture.summary.as_deref(), Some("2 of 4 sandboxes running"));
        assert_eq!(
            picture.limit.as_deref(),
            Some("Up to 4 sandboxes run at once, 2 for one session.")
        );
    }

    #[test]
    fn a_sandbox_at_rest_that_the_edge_no_longer_has_is_gone_once_it_answered() {
        let rows = |available: bool, state: &str| {
            let rec = json!({ "hostDeviceId": "mac", "state": state, "sandboxId": "sb-1" });
            let account = json!({ "sandboxes": [], "limit": 1000, "available": available });
            cloud_sandbox_picture(
                vec![session("s1", "mac", AgentActivity::Done, 10)],
                vec![],
                vec!["mac".into()],
                vec![record("s1", &rec).unwrap()],
                Some(account_sandboxes(account.to_string())),
                0,
            )
            .computers
            .len()
        };
        for state in ["stopped", "idle", "error"] {
            assert_eq!(rows(true, state), 0, "{state}");
            assert_eq!(rows(false, state), 1, "{state}");
        }
        // One being made isn't in the edge's last answer yet.
        assert_eq!(rows(true, "creating"), 1);
    }

    #[test]
    fn without_a_limit_the_sandboxes_that_run_are_counted() {
        let picture = |running: usize| {
            let states = ["ready", "provisioning", "starting"];
            let list: Vec<Value> = states[..running]
                .iter()
                .chain(&["stopped", "error"])
                .enumerate()
                .map(|(ix, state)| edge_row(json!({ "id": format!("sb-{ix}"), "state": state })))
                .collect();
            // `running` has the machines of Cloud sessions in it.
            let account = account_sandboxes(
                json!({ "sandboxes": list, "limit": 1000, "sessionLimit": 1000, "running": running + 2,
                        "use": { "maxRunning": null, "running": running + 2 } })
                .to_string(),
            );
            cloud_sandbox_picture(vec![], vec![], vec![], vec![], Some(account), 0)
        };
        assert_eq!(picture(3).summary.as_deref(), Some("3 sandboxes running"));
        assert_eq!(picture(1).summary.as_deref(), Some("1 sandbox running"));
        assert_eq!(picture(0).summary.as_deref(), Some("No sandboxes running"));
        assert_eq!(picture(3).limit, None);
    }

    #[test]
    fn signed_out_or_an_edge_without_sandboxes_shows_no_summary() {
        let picture = cloud_sandbox_picture(vec![], vec![], vec![], vec![], None, 0);
        assert_eq!(picture.summary, None);
        let off = AccountSandboxes {
            sandboxes: vec![],
            limit: 0,
            running: 0,
            available: false,
            session_limit: 0,
            agent_use: None,
        };
        assert_eq!(
            cloud_sandbox_picture(vec![], vec![], vec![], vec![], Some(off), 0).summary,
            None
        );
        assert_eq!(account_sandboxes_poll_ms(None, vec![]), 30_000);
        let busy = AccountSandboxes {
            sandboxes: vec![edge(json!({ "state": "starting" }))],
            limit: 2,
            running: 1,
            available: true,
            session_limit: 0,
            agent_use: None,
        };
        assert_eq!(account_sandboxes_poll_ms(Some(busy), vec![]), 3_000);
    }
}
