//! A session with several sandboxes (docs/design/cloud-sandboxes.md §3,
//! "Several sandboxes"; §10.2, §10.7): its agent added some by name to split
//! work across machines. The record's top level is the session's first
//! sandbox and `others` has the rest; the desktop's rules
//! (`crates/ui/src/cloud_sandbox/model.rs`), so both phones read as it does:
//!
//! - one line that counts them ("3 sandboxes · 2 running"), in
//!   [`crate::sandbox_line`];
//! - the sheet's switcher ([`sandbox_switcher`]): the first is "Sandbox", the
//!   others by name, each with its state dot; the sheet shows the one picked
//!   ([`sandbox_pick`]) and every call carries its name;
//! - the record put together from the synced row and the host's answers, one
//!   per sandbox ([`sandbox_session`]);
//! - transcript rows matched in the runs of the sandbox each call names
//!   ([`match_session_sandbox_runs`]);
//! - how many there may be, at an older edge ([`sandbox_limit_text`]).

use crate::cloud_sandbox::{
    SandboxCall, SandboxLine, SandboxMatch, SandboxRecord, SandboxState, SandboxTone,
    match_sandbox_runs, sandbox_busy, sandbox_state_label,
};

/// One sandbox's record, without `others`.
fn alone(record: &SandboxRecord) -> SandboxRecord {
    SandboxRecord {
        others: Vec::new(),
        more_sandboxes: 0,
        more_at_work: 0,
        ..record.clone()
    }
}

/// The session's sandboxes, the top one first, each without `others`.
fn all_of(record: &SandboxRecord) -> Vec<SandboxRecord> {
    std::iter::once(alone(record))
        .chain(record.others.iter().map(alone))
        .collect()
}

/// At work: running a command, or a background run is alive.
fn at_work(sandbox: &SandboxRecord) -> bool {
    sandbox.state == SandboxState::Running
        || sandbox.live_runs > 0
        || sandbox
            .run
            .as_ref()
            .is_some_and(|run| run.ended_at.is_none())
}

/// The session's sandboxes that aren't deleted.
pub(crate) fn live_sandboxes(record: &SandboxRecord) -> Vec<SandboxRecord> {
    all_of(record)
        .into_iter()
        .filter(|s| s.state != SandboxState::Deleted)
        .collect()
}

/// Held changes of all of the session's sandboxes: the files counted
/// together, and the name of the first sandbox that holds some (none: the
/// session's first).
pub(crate) fn held_of_all(record: &SandboxRecord) -> Option<(u32, Option<String>)> {
    let holding: Vec<SandboxRecord> = live_sandboxes(record)
        .into_iter()
        .filter(|s| s.held_patch.is_some())
        .collect();
    let first = holding.first()?;
    let files = holding
        .iter()
        .filter_map(|s| s.held_patch.as_ref())
        .map(|h| h.count())
        .sum();
    Some((files, first.name.clone()))
}

/// "3 sandboxes · 2 running", for a session with several: those listed
/// (`live`), and those the record only counts.
pub(crate) fn several_line(record: &SandboxRecord, live: &[SandboxRecord]) -> SandboxLine {
    let count = live.len() + record.more_sandboxes as usize;
    let running = live.iter().filter(|s| at_work(s)).count() + record.more_at_work as usize;
    let failed = live
        .iter()
        .filter(|s| s.state == SandboxState::Error)
        .count();
    let under_way = running > 0 || live.iter().any(|s| sandbox_busy(s.state));
    let mut lead = format!("{count} sandboxes");
    if running > 0 {
        lead.push_str(&format!(" \u{b7} {running} running"));
    } else if live.iter().any(|s| s.state == SandboxState::Idle) {
        lead.push_str(" \u{b7} ready");
    } else if live.iter().all(|s| s.state == SandboxState::Stopped) {
        lead.push_str(" \u{b7} stopped");
    }
    SandboxLine {
        lead,
        command: None,
        size: None,
        since: None,
        background: None,
        message: None,
        busy: under_way,
        tone: if failed == count {
            SandboxTone::Error
        } else if running > 0 {
            SandboxTone::Running
        } else {
            SandboxTone::Muted
        },
        stop_run_id: None,
        held: None,
        trail: (failed > 0 && failed < count).then(|| format!("{failed} couldn\u{2019}t run")),
        held_sandbox: None,
        count: count as u32,
    }
}

/// "Sandbox", or "Sandbox “arm”" for one the agent added by name.
#[uniffi::export]
pub fn sandbox_label(name: Option<String>) -> String {
    match name.filter(|n| !n.trim().is_empty()) {
        None => "Sandbox".into(),
        Some(name) => format!("Sandbox \u{201c}{name}\u{201d}"),
    }
}

/// The session's sandboxes, the top one first (the session's first, or
/// when it has none its oldest named one), each without `others`.
#[uniffi::export]
pub fn sandbox_all(record: SandboxRecord) -> Vec<SandboxRecord> {
    all_of(&record)
}

/// The sandbox named `name` (none: the session's first), without `others`;
/// the top one when there is no such sandbox (it went away, or the session
/// has no first). Its own `name` says which one it is.
#[uniffi::export]
pub fn sandbox_pick(record: SandboxRecord, name: Option<String>) -> SandboxRecord {
    all_of(&record)
        .into_iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| alone(&record))
}

/// The sandbox of the session that ran `run_id` (in its runs, or the run
/// going now), without `others`; none when no sandbox lists it.
#[uniffi::export]
pub fn sandbox_of_run(record: SandboxRecord, run_id: String) -> Option<SandboxRecord> {
    all_of(&record).into_iter().find(|s| {
        s.runs
            .iter()
            .chain(s.run.as_ref())
            .any(|run| run.id == run_id)
    })
}

/// Where a phone keeps what a host said of one sandbox (its runs, an action
/// under way): the session's id for its first, `<id>~<name>` for a named one,
/// as the host keys them.
#[uniffi::export]
pub fn sandbox_detail_key(session_id: String, name: Option<String>) -> String {
    match name {
        None => session_id,
        Some(name) => format!("{session_id}~{name}"),
    }
}

/// The session's record, from the synced row and the host's answers
/// (`CloudSandboxRuns`, asked without a name and for each named one): per
/// sandbox the newest by `updatedAt`. An answer that lists a sandbox without
/// its runs (the named ones beside the first) keeps the runs known. The
/// first stands at the top; a session without one has its oldest named one
/// there.
#[uniffi::export]
pub fn sandbox_session(
    synced: Option<SandboxRecord>,
    fresh: Vec<SandboxRecord>,
) -> Option<SandboxRecord> {
    let mut all: Vec<SandboxRecord> = Vec::new();
    // How many there are, and at work, by the row: it may not list them all.
    let live_and_working = |all: &[SandboxRecord]| {
        let live = all.iter().filter(|s| s.state != SandboxState::Deleted);
        (live.clone().count(), live.filter(|s| at_work(s)).count())
    };
    let counted = synced.as_ref().filter(|r| r.more_sandboxes > 0).map(|r| {
        let (live, working) = live_and_working(&all_of(r));
        (
            live + r.more_sandboxes as usize,
            working + r.more_at_work as usize,
        )
    });
    for record in synced.into_iter().chain(fresh) {
        for one in all_of(&record) {
            match all.iter_mut().find(|s| s.name == one.name) {
                None => all.push(one),
                Some(have) if one.updated_at > have.updated_at => {
                    let runs = (one.runs.is_empty() && !have.runs.is_empty())
                        .then(|| std::mem::take(&mut have.runs));
                    *have = one;
                    if let Some(runs) = runs {
                        have.runs = runs;
                    }
                }
                Some(_) => {}
            }
        }
    }
    let top = all.iter().position(|s| s.name.is_none()).unwrap_or(0);
    if all.is_empty() {
        return None;
    }
    let (live, working) = live_and_working(&all);
    let mut first = all.remove(top);
    first.others = all;
    // The host's answer lists the rest.
    if let Some((there, at_work)) = counted {
        first.more_sandboxes = there.saturating_sub(live) as u32;
        first.more_at_work = (at_work.saturating_sub(working) as u32).min(first.more_sandboxes);
    }
    Some(first)
}

/// A sandbox's state as a dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SandboxDot {
    /// Running something, or on its way somewhere: the accent.
    Working,
    /// Awake with nothing to do: green.
    Ready,
    /// It failed: red.
    Failed,
    /// Asleep, deleted, or a state this build doesn't know: faint.
    Quiet,
}

/// One button of the sheet's switcher.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxTab {
    /// What every call passes as `sandbox`: none for the session's first.
    pub name: Option<String>,
    /// "Sandbox" for the first, else its name.
    pub label: String,
    /// "Running", "Ready", "Stopped".
    pub state: String,
    pub dot: SandboxDot,
    /// "tests, Running", for a screen reader.
    pub spoken: String,
}

/// The sheet's switcher: the session's sandboxes, the first labelled
/// "Sandbox", the others by name, each with its state. Empty when the
/// session has one (no switcher then).
#[uniffi::export]
pub fn sandbox_switcher(record: SandboxRecord) -> Vec<SandboxTab> {
    if record.others.is_empty() {
        return Vec::new();
    }
    all_of(&record)
        .into_iter()
        .map(|s| {
            let label = s.name.clone().unwrap_or_else(|| "Sandbox".into());
            let working = at_work(&s);
            let state = if working {
                "Running".to_string()
            } else {
                sandbox_state_label(s.state)
            };
            let dot = if working || sandbox_busy(s.state) {
                SandboxDot::Working
            } else {
                match s.state {
                    SandboxState::Idle => SandboxDot::Ready,
                    SandboxState::Error => SandboxDot::Failed,
                    _ => SandboxDot::Quiet,
                }
            };
            SandboxTab {
                spoken: format!("{label}, {state}"),
                name: s.name,
                label,
                state,
                dot,
            }
        })
        .collect()
}

/// Which run each `sandbox_run` call of one message is (§10.6), each in
/// the runs of the sandbox it names (`sandbox`; none: the session's first),
/// by [`match_sandbox_runs`]' rule. A match says its call's sandbox.
#[uniffi::export]
pub fn match_session_sandbox_runs(
    created_at: i64,
    calls: Vec<SandboxCall>,
    record: SandboxRecord,
) -> Vec<SandboxMatch> {
    let mut by_sandbox: Vec<(Option<String>, Vec<SandboxCall>)> = Vec::new();
    for call in calls {
        match by_sandbox
            .iter_mut()
            .find(|(name, _)| *name == call.sandbox)
        {
            Some((_, same)) => same.push(call),
            None => by_sandbox.push((call.sandbox.clone(), vec![call])),
        }
    }
    let all = all_of(&record);
    by_sandbox
        .into_iter()
        .flat_map(|(name, calls)| {
            let runs = all
                .iter()
                .find(|s| s.name == name)
                .map(|s| s.runs.clone())
                .unwrap_or_default();
            match_sandbox_runs(created_at, calls, runs)
        })
        .collect()
}

/// An older edge's limits: "Up to 16 sandboxes run at once, 8 for one
/// session." One from before several per session says no `sessionLimit` (one each).
#[uniffi::export]
pub fn sandbox_limit_text(limit: u32, session_limit: u32) -> String {
    if session_limit > 1 {
        format!("Up to {limit} sandboxes run at once, {session_limit} for one session.")
    } else {
        format!("Up to {limit} sandboxes run at once.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud_sandbox::{record, sandbox_line, sandbox_records, sandbox_runs_reply};
    use serde_json::json;

    /// A session with its first sandbox running `cargo test`, a named one
    /// running too, one asleep and one deleted.
    fn several() -> SandboxRecord {
        record(
            "s",
            &json!({
                "sandboxId": "sb-1", "hostDeviceId": "h", "state": "running", "cores": 8, "updatedAt": 10,
                "run": { "id": "r-1", "command": "cargo test", "startedAt": 1 },
                "runs": [{ "id": "r-1", "command": "cargo test", "startedAt": 1 }],
                "others": [
                    { "name": "shard-2", "sandboxId": "sb-2", "hostDeviceId": "h", "state": "running", "updatedAt": 10,
                      "run": { "id": "r-2", "command": "cargo test -- --shard 2", "startedAt": 2 },
                      "runs": [{ "id": "r-2", "command": "cargo test -- --shard 2", "startedAt": 2 }] },
                    { "name": "arm", "sandboxId": "sb-3", "hostDeviceId": "h", "state": "stopped", "updatedAt": 10,
                      "heldPatch": { "runId": "r-3", "files": [{ "path": "a" }, { "path": "b" }], "at": 1 } },
                    { "name": "old", "sandboxId": "sb-4", "hostDeviceId": "h", "state": "deleted", "updatedAt": 10 },
                    { "name": "bad" }
                ]
            }),
        )
        .unwrap()
    }

    #[test]
    fn the_record_reads_its_named_sandboxes() {
        let record = several();
        assert_eq!(record.name, None);
        let names: Vec<_> = record.others.iter().map(|s| s.name.as_deref()).collect();
        // A bad entry costs the entry.
        assert_eq!(names, [Some("shard-2"), Some("arm"), Some("old")]);
        assert!(record.others.iter().all(|s| s.others.is_empty()));
        // From the sidebar preferences too.
        let prefs = json!({ "cloudSandboxes": [{ "sessionId": "s", "hostDeviceId": "h", "state": "idle",
            "others": [{ "name": "b", "hostDeviceId": "h", "state": "idle" }] }] });
        assert_eq!(sandbox_records(prefs.to_string())[0].others.len(), 1);
    }

    #[test]
    fn several_sandboxes_read_as_one_line_that_counts_them() {
        let mut rec = several();
        let line = sandbox_line(rec.clone());
        // A deleted one isn't counted.
        assert_eq!(line.lead, "3 sandboxes · 2 running");
        assert_eq!(
            (line.count, line.tone, line.busy),
            (3, SandboxTone::Running, true)
        );
        assert_eq!((line.command, line.stop_run_id), (None, None));
        // The held changes of all of them, and which one Review opens.
        assert_eq!(
            line.held.as_deref(),
            Some("2 changed files weren’t applied")
        );
        assert_eq!(line.held_sandbox.as_deref(), Some("arm"));

        rec.state = SandboxState::Idle;
        rec.run = None;
        rec.others[0].state = SandboxState::Error;
        rec.others[0].run = None;
        let line = sandbox_line(rec.clone());
        assert_eq!(line.lead, "3 sandboxes · ready");
        assert_eq!(line.trail.as_deref(), Some("1 couldn’t run"));
        assert_eq!((line.tone, line.busy), (SandboxTone::Muted, false));

        rec.state = SandboxState::Stopped;
        rec.others[0].state = SandboxState::Stopped;
        assert_eq!(sandbox_line(rec.clone()).lead, "3 sandboxes · stopped");

        // Only a named one left: its own line.
        rec.state = SandboxState::Deleted;
        rec.others = vec![SandboxRecord {
            state: SandboxState::Idle,
            cores: Some(4),
            held_patch: None,
            ..rec.others[1].clone()
        }];
        let line = sandbox_line(rec.clone());
        assert_eq!((line.lead.as_str(), line.count), ("Sandbox ready", 1));
        assert_eq!(line.size.as_deref(), Some("4 cores"));

        // One sandbox: the line as it always read.
        let one = record(
            "s",
            &json!({ "hostDeviceId": "h", "state": "idle", "cores": 4 }),
        )
        .unwrap();
        let line = sandbox_line(one);
        assert_eq!(
            (line.lead.as_str(), line.count, line.trail),
            ("Sandbox ready", 1, None)
        );
    }

    /// A long record lists what fits and counts the rest, sandboxes and held
    /// files both.
    #[test]
    fn those_the_record_only_counts_are_counted_until_the_host_lists_them() {
        let row = |name: &str, state: &str, at: i64| json!({ "name": name, "sandboxId": format!("sb-{name}"), "hostDeviceId": "h", "state": state, "updatedAt": at });
        let synced = record(
            "s",
            &json!({
                "sandboxId": "sb-1", "hostDeviceId": "h", "state": "idle", "updatedAt": 10,
                "others": [row("a", "running", 10)], "moreSandboxes": 3, "moreAtWork": 2,
                "heldPatch": { "runId": "r", "files": [{ "path": "a" }], "moreFiles": 40, "at": 1 },
            }),
        )
        .unwrap();
        let line = sandbox_line(synced.clone());
        assert_eq!(
            (line.lead.as_str(), line.count),
            ("5 sandboxes · 3 running", 5)
        );
        assert_eq!(
            line.held.as_deref(),
            Some("41 changed files weren’t applied")
        );
        // Not of the one picked.
        assert_eq!(sandbox_pick(synced.clone(), None).more_sandboxes, 0);
        // Nothing fresh: as the row has it.
        let same = sandbox_session(Some(synced.clone()), vec![]).unwrap();
        assert_eq!((same.more_sandboxes, same.more_at_work), (3, 2));
        // The host's answer lists them all.
        let answer = json!({ "sandbox": { "sandboxId": "sb-1", "hostDeviceId": "h", "state": "idle", "updatedAt": 11 },
            "others": [row("a", "running", 11), row("b", "running", 11), row("c", "running", 11), row("d", "idle", 11)] });
        let fresh = sandbox_runs_reply("s".into(), answer.to_string()).unwrap();
        let whole = sandbox_session(Some(synced), vec![fresh.sandbox.unwrap()]).unwrap();
        assert_eq!((whole.more_sandboxes, whole.others.len()), (0, 4));
        assert_eq!(sandbox_line(whole).lead, "5 sandboxes · 3 running");
    }

    #[test]
    fn the_switcher_names_each_with_its_state() {
        let tabs = sandbox_switcher(several());
        let read: Vec<_> = tabs
            .iter()
            .map(|t| (t.label.as_str(), t.state.as_str(), t.dot))
            .collect();
        assert_eq!(
            read,
            [
                ("Sandbox", "Running", SandboxDot::Working),
                ("shard-2", "Running", SandboxDot::Working),
                ("arm", "Stopped", SandboxDot::Quiet),
                ("old", "Deleted", SandboxDot::Quiet),
            ]
        );
        assert_eq!(tabs[0].name, None);
        assert_eq!(tabs[1].spoken, "shard-2, Running");
        // One sandbox: no switcher.
        let one = record("s", &json!({ "hostDeviceId": "h", "state": "idle" })).unwrap();
        assert!(sandbox_switcher(one).is_empty());
    }

    #[test]
    fn picking_one_and_finding_a_runs_sandbox() {
        let rec = several();
        let arm = sandbox_pick(rec.clone(), Some("arm".into()));
        assert_eq!(
            (arm.name.as_deref(), arm.state),
            (Some("arm"), SandboxState::Stopped)
        );
        assert!(arm.others.is_empty());
        let first = sandbox_pick(rec.clone(), None);
        assert_eq!(
            (first.name, first.sandbox_id.as_deref()),
            (None, Some("sb-1"))
        );
        // Gone: the top one.
        assert_eq!(sandbox_pick(rec.clone(), Some("gone".into())).name, None);
        assert_eq!(
            sandbox_of_run(rec.clone(), "r-2".into()).and_then(|s| s.name),
            Some("shard-2".into())
        );
        assert!(sandbox_of_run(rec.clone(), "r-9".into()).is_none());
        assert_eq!(sandbox_all(rec).len(), 4);
        assert_eq!(sandbox_label(None), "Sandbox");
        assert_eq!(sandbox_label(Some("arm".into())), "Sandbox “arm”");
        assert_eq!(sandbox_detail_key("s".into(), None), "s");
        assert_eq!(sandbox_detail_key("s".into(), Some("arm".into())), "s~arm");
    }

    #[test]
    fn the_session_is_put_together_from_the_row_and_the_hosts_answers() {
        let synced = several();
        // The first asked without a name: the host lists the named ones
        // beside it, without runs.
        let first = sandbox_runs_reply(
            "s".into(),
            json!({
                "sandbox": { "sandboxId": "sb-1", "hostDeviceId": "h", "state": "idle", "updatedAt": 20,
                             "runs": [{ "id": "r-1", "command": "cargo test", "startedAt": 1, "endedAt": 5, "exitCode": 0 }] },
                "others": [{ "name": "shard-2", "sandboxId": "sb-2", "hostDeviceId": "h", "state": "idle", "updatedAt": 20 }],
                "sessionLimit": 2, "hoursUsed": 1, "runs": []
            })
            .to_string(),
        )
        .unwrap()
        .sandbox
        .unwrap();
        assert_eq!(first.others.len(), 1);
        // A named one asked by name: that one alone.
        let arm = sandbox_runs_reply(
            "s".into(),
            json!({ "sandbox": { "name": "arm", "sandboxId": "sb-3", "hostDeviceId": "h", "state": "starting", "updatedAt": 30 },
                    "runs": [] })
            .to_string(),
        )
        .unwrap()
        .sandbox
        .unwrap();
        let session = sandbox_session(Some(synced), vec![first, arm]).unwrap();
        assert_eq!(
            (session.name.clone(), session.state),
            (None, SandboxState::Idle)
        );
        let shard = &session.others[0];
        // Newer, and the runs the row knew stay.
        assert_eq!((shard.state, shard.runs.len()), (SandboxState::Idle, 1));
        assert_eq!(session.others[1].state, SandboxState::Starting);
        assert_eq!(session.others.len(), 3);
        // Nothing known: nothing.
        assert!(sandbox_session(None, vec![]).is_none());
        // No first: the oldest named one at the top.
        let named = sandbox_runs_reply(
            "s".into(),
            json!({ "sandbox": null, "runs": [],
                    "others": [{ "name": "a", "hostDeviceId": "h", "state": "idle" },
                               { "name": "b", "hostDeviceId": "h", "state": "idle" }] })
            .to_string(),
        )
        .unwrap()
        .sandbox
        .unwrap();
        assert_eq!(named.name.as_deref(), Some("a"));
        assert_eq!(named.others.len(), 1);
    }

    #[test]
    fn calls_match_the_runs_of_the_sandbox_they_name() {
        let rec = several();
        let call = |id: &str, command: &str, sandbox: Option<&str>| SandboxCall {
            id: id.into(),
            command: command.into(),
            failed: false,
            sandbox: sandbox.map(str::to_string),
        };
        let matches = match_session_sandbox_runs(
            0,
            vec![
                call("a", "cargo test", None),
                call("b", "cargo test -- --shard 2", Some("shard-2")),
                // Not in the first's runs.
                call("c", "cargo test -- --shard 2", None),
            ],
            rec,
        );
        let found: Vec<_> = matches
            .iter()
            .map(|m| (m.id.as_str(), m.run.id.as_str(), m.sandbox.as_deref()))
            .collect();
        assert_eq!(found, [("a", "r-1", None), ("b", "r-2", Some("shard-2"))]);
    }

    #[test]
    fn the_limit_reads_with_its_numbers() {
        assert_eq!(
            sandbox_limit_text(16, 8),
            "Up to 16 sandboxes run at once, 8 for one session."
        );
        assert_eq!(sandbox_limit_text(2, 0), "Up to 2 sandboxes run at once.");
    }
}
