//! Live memory and CPU against the performance budget (plan item Q2,
//! docs/design/quality-of-life.md §3.1): the numbers on Settings → About →
//! Performance, and the performance part of the diagnostics a bug report
//! carries (with whether the app stayed over budget).
//!
//! The budget is Q1's (`docs/performance/budget.json`), measured the same
//! way (`halterio_engine::process_usage`). Only the UI and the engine count
//! against it; agent CLIs and the other processes the engine starts are
//! shown, not budgeted, because Halterio doesn't control them.
//!
//! Sampling stays cheap so this page can't break the budget it shows: one
//! check every [`CHECK_INTERVAL`] (the UI's own counters and one RPC for the
//! engine's, no process-table walk), and the full picture every
//! [`LIVE_INTERVAL`] only while the page is on screen.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::{Context, Entity, Task};
use halterio_engine::process_usage::{
    self, ChildTree, MEMORY_KIND, MemoryKind, ProcessSample, UsageReport,
};
use halterio_proto::{HarnessId, SessionStatus};
use halterio_rpc::methods;
use serde::Deserialize;

use crate::state::AppState;

/// While the page is open.
pub const LIVE_INTERVAL: Duration = Duration::from_secs(2);
/// Otherwise: just enough to notice a sustained breach.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(15);
/// How long the app must stay over budget before the diagnostics say so.
pub const SUSTAINED: Duration = Duration::from_secs(60);
/// A longer silence between readings (the Mac slept, the app hung) starts
/// the count again rather than bridging it.
const MAX_GAP: Duration = Duration::from_secs(45);
/// Memory chart points: five minutes of live readings.
const HISTORY: usize = 150;
/// The page counts as open while it rendered this recently.
const VIEWED_WITHIN: Duration = Duration::from_secs(5);

const MIB: f64 = 1024.0 * 1024.0;

/// The two Q1 budgets that make sense in a running app. The others (cold
/// start, soak growth, frame times) need the bench.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Budget {
    /// Idle memory, UI + engine.
    pub memory_bytes: u64,
    /// Idle CPU with the window in the background, UI + engine, % of a core.
    pub idle_cpu_percent: f64,
}

impl Budget {
    pub fn get() -> Budget {
        static BUDGET: std::sync::OnceLock<Budget> = std::sync::OnceLock::new();
        *BUDGET.get_or_init(|| {
            parse_budget(include_str!("../../../docs/performance/budget.json")).expect(
                "docs/performance/budget.json has idleMemoryMiB and backgroundIdleCpuPercent",
            )
        })
    }

    pub fn memory_mib(&self) -> f64 {
        self.memory_bytes as f64 / MIB
    }
}

fn parse_budget(json: &str) -> Option<Budget> {
    #[derive(Deserialize)]
    struct File {
        budgets: Vec<Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        max: f64,
    }
    let file: File = serde_json::from_str(json).ok()?;
    let max = |id: &str| file.budgets.iter().find(|b| b.id == id).map(|b| b.max);
    Some(Budget {
        memory_bytes: (max("idleMemoryMiB")? * MIB) as u64,
        idle_cpu_percent: max("backgroundIdleCpuPercent")?,
    })
}

/// Everything sampled at one moment.
#[derive(Clone, Debug)]
pub struct Reading {
    pub at: Instant,
    pub memory: MemoryKind,
    pub ui: Option<ProcessSample>,
    /// `None` when no engine answered.
    pub engine: Option<ProcessSample>,
    /// Only in live readings.
    pub children: Vec<ChildTree>,
    /// Live readings walk the process table; checks don't.
    pub live: bool,
}

impl Reading {
    pub fn new(
        at: Instant,
        ui: Option<ProcessSample>,
        report: Option<UsageReport>,
        live: bool,
    ) -> Self {
        let (memory, engine, children) = match report {
            Some(report) => (report.memory, report.engine, report.children),
            None => (MEMORY_KIND, None, Vec::new()),
        };
        Self {
            at,
            memory,
            ui,
            engine,
            children,
            live,
        }
    }

    /// The engine runs inside the UI process (one pid): count it once.
    pub fn engine_in_process(&self) -> bool {
        matches!((&self.ui, &self.engine), (Some(ui), Some(engine)) if ui.pid == engine.pid)
    }

    /// The budgeted processes, each once.
    fn budgeted(&self) -> Vec<&ProcessSample> {
        let mut out: Vec<&ProcessSample> = self.ui.iter().collect();
        if !self.engine_in_process() {
            out.extend(self.engine.iter());
        }
        out
    }

    /// UI + engine memory; `None` before anything was sampled.
    pub fn budgeted_memory(&self) -> Option<u64> {
        let budgeted = self.budgeted();
        (!budgeted.is_empty()).then(|| budgeted.iter().map(|p| p.memory_bytes).sum())
    }
}

/// CPU used between two samples of one process, in % of one core. `None`
/// when they aren't the same process or no time passed.
pub fn cpu_percent(before: &ProcessSample, after: &ProcessSample, wall: Duration) -> Option<f64> {
    if before.pid != after.pid || before.start != after.start || wall.is_zero() {
        return None;
    }
    Some(after.cpu_ns.saturating_sub(before.cpu_ns) as f64 / wall.as_nanos() as f64 * 100.0)
}

/// [`cpu_percent`] over a set of processes: each one found in `before`
/// contributes; one that started in between has no rate yet.
fn group_cpu_percent(
    before: &[&ProcessSample],
    after: &[&ProcessSample],
    wall: Duration,
) -> Option<f64> {
    let mut total = None;
    for now in after {
        if let Some(then) = before
            .iter()
            .find(|p| p.pid == now.pid && p.start == now.start)
            && let Some(rate) = cpu_percent(then, now, wall)
        {
            *total.get_or_insert(0.0) += rate;
        }
    }
    total
}

/// One line on the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub label: String,
    pub harness: Option<HarnessId>,
    /// Processes summed into this row.
    pub processes: usize,
    pub memory_bytes: u64,
    pub cpu_percent: Option<f64>,
}

/// The page's numbers, from the latest reading and the one before it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Figures {
    /// The UI, or "UI and engine" when the engine runs in-process.
    pub ui: Option<Row>,
    pub engine: Option<Row>,
    /// One row per agent CLI process the engine started, largest first.
    pub harnesses: Vec<Row>,
    /// Terminal shells, tool servers and the rest, summed.
    pub other: Option<Row>,
    pub budgeted_memory: Option<u64>,
    pub budgeted_cpu: Option<f64>,
}

pub fn figures(before: Option<&Reading>, now: &Reading) -> Figures {
    let wall = before.map(|b| now.at.saturating_duration_since(b.at));
    let rate =
        |then: Option<&ProcessSample>, sample: &ProcessSample| cpu_percent(then?, sample, wall?);
    let in_process = now.engine_in_process();
    let ui = now.ui.as_ref().map(|sample| Row {
        label: if in_process { "UI and engine" } else { "UI" }.into(),
        harness: None,
        processes: 1,
        memory_bytes: sample.memory_bytes,
        cpu_percent: rate(before.and_then(|b| b.ui.as_ref()), sample),
    });
    let engine = (!in_process)
        .then_some(now.engine.as_ref())
        .flatten()
        .map(|sample| Row {
            label: "Engine".into(),
            harness: None,
            processes: 1,
            memory_bytes: sample.memory_bytes,
            cpu_percent: rate(before.and_then(|b| b.engine.as_ref()), sample),
        });
    // Children only appear in live readings; a rate needs a live one before.
    let before_children: Vec<&ProcessSample> = before
        .filter(|b| b.live)
        .map(|b| b.children.iter().flat_map(|t| &t.processes).collect())
        .unwrap_or_default();
    let tree_row = |tree: &ChildTree| Row {
        label: tree
            .harness
            .map(|h| crate::automations::harness_label(h).to_string())
            .unwrap_or_else(|| tree.name.clone()),
        harness: tree.harness,
        processes: tree.processes.len(),
        memory_bytes: tree.processes.iter().map(|p| p.memory_bytes).sum(),
        cpu_percent: wall.and_then(|wall| {
            group_cpu_percent(
                &before_children,
                &tree.processes.iter().collect::<Vec<_>>(),
                wall,
            )
        }),
    };
    let mut harnesses: Vec<Row> = now
        .children
        .iter()
        .filter(|t| t.harness.is_some())
        .map(tree_row)
        .collect();
    harnesses.sort_by(|a, b| b.memory_bytes.cmp(&a.memory_bytes));
    let others: Vec<Row> = now
        .children
        .iter()
        .filter(|t| t.harness.is_none())
        .map(tree_row)
        .collect();
    let other = (!others.is_empty()).then(|| Row {
        label: "Other processes".into(),
        harness: None,
        processes: others.iter().map(|r| r.processes).sum(),
        memory_bytes: others.iter().map(|r| r.memory_bytes).sum(),
        cpu_percent: others
            .iter()
            .filter_map(|r| r.cpu_percent)
            .reduce(|a, b| a + b),
    });
    let budgeted_cpu =
        before.and_then(|b| group_cpu_percent(&b.budgeted(), &now.budgeted(), wall?));
    Figures {
        ui,
        engine,
        harnesses,
        other,
        budgeted_memory: now.budgeted_memory(),
        budgeted_cpu,
    }
}

/// "Over budget for at least [`SUSTAINED`]" for one measure.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Breach {
    over_since: Option<Instant>,
    last: Option<Instant>,
    sustained: bool,
}

impl Breach {
    /// Record a reading: `Some(true)` over budget, `Some(false)` within it,
    /// `None` when the budget doesn't apply right now (it starts over).
    /// Returns whether [`Self::sustained`] changed.
    pub fn observe(&mut self, at: Instant, over: Option<bool>) -> bool {
        let was = self.sustained;
        let continuous = self
            .last
            .is_some_and(|last| at.saturating_duration_since(last) <= MAX_GAP);
        self.last = Some(at);
        if over == Some(true) {
            let since = match self.over_since {
                Some(since) if continuous => since,
                _ => at,
            };
            self.over_since = Some(since);
            self.sustained = at.saturating_duration_since(since) >= SUSTAINED;
        } else {
            self.over_since = None;
            self.sustained = false;
        }
        was != self.sustained
    }

    pub fn sustained(&self) -> bool {
        self.sustained
    }
}

pub fn format_mib(bytes: u64) -> String {
    let mib = bytes as f64 / MIB;
    if mib >= 100.0 {
        format!("{mib:.0}")
    } else {
        format!("{mib:.1}")
    }
}

pub fn format_cpu(percent: f64) -> String {
    if percent >= 10.0 {
        format!("{percent:.0}%")
    } else {
        format!("{percent:.1}%")
    }
}

/// One memory chart point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    /// UI + engine.
    pub budgeted: u64,
}

/// The app-wide sampler behind the page and the diagnostics.
pub struct Performance {
    state: Entity<AppState>,
    last: Option<Reading>,
    figures: Figures,
    history: VecDeque<Point>,
    memory: Breach,
    idle_cpu: Breach,
    viewed_at: Option<Instant>,
    live: bool,
    task: Option<Task<()>>,
}

impl Performance {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            state,
            last: None,
            figures: Figures::default(),
            history: VecDeque::new(),
            memory: Breach::default(),
            idle_cpu: Breach::default(),
            viewed_at: None,
            live: false,
            task: None,
        };
        // Unit tests drive the shell's engine channel request by request;
        // a background check would land among their requests. The sampler's
        // own tests start it with `start_checks`.
        if !cfg!(test) {
            this.start_checks(cx);
        }
        this
    }

    /// The background checks. The first waits a full interval: nothing to
    /// add to startup, which is already over its budget
    /// (docs/performance-budget.md).
    fn start_checks(&mut self, cx: &mut Context<Self>) {
        self.restart(Some(CHECK_INTERVAL), cx);
    }

    /// A page with no sampler: shows `figures` as given (fixtures, tests),
    /// `over` as a sustained memory breach.
    pub fn fixed(
        state: Entity<AppState>,
        figures: Figures,
        history: Vec<Point>,
        over: bool,
    ) -> Self {
        Self {
            state,
            last: None,
            figures,
            history: history.into(),
            memory: Breach {
                sustained: over,
                ..Breach::default()
            },
            idle_cpu: Breach::default(),
            viewed_at: None,
            live: false,
            task: None,
        }
    }

    pub fn figures(&self) -> &Figures {
        &self.figures
    }

    pub fn history(&self) -> impl Iterator<Item = &Point> {
        self.history.iter()
    }

    pub fn memory_kind(&self) -> MemoryKind {
        self.last.as_ref().map_or(MEMORY_KIND, |r| r.memory)
    }

    /// The page rendered: sample at the live rate until it stops rendering.
    pub fn viewed(&mut self, cx: &mut Context<Self>) {
        self.viewed_at = Some(Instant::now());
        if !self.live && self.task.is_some() && self.wants_live(cx) {
            self.live = true;
            self.restart(None, cx);
        }
    }

    /// The page rendered lately, in a window that's in front. A page left
    /// open behind other apps keeps the check rate: live sampling there would
    /// cost the idle CPU the budget watches.
    fn wants_live(&self, cx: &gpui::App) -> bool {
        self.viewed_at
            .is_some_and(|at| at.elapsed() <= VIEWED_WITHIN)
            && self.state.read(cx).viewport_focused()
    }

    /// (Re)start the loop: a reading after `delay`, or right away.
    fn restart(&mut self, delay: Option<Duration>, cx: &mut Context<Self>) {
        self.task = Some(cx.spawn(async move |this, cx| {
            if let Some(delay) = delay {
                cx.background_executor().timer(delay).await;
            }
            loop {
                let Ok((live, engine)) = this.update(cx, |this, cx| {
                    this.live = this.wants_live(cx);
                    (this.live, this.state.read(cx).engine().cloned())
                }) else {
                    return;
                };
                let report = match engine {
                    Some(engine) => engine
                        .client()
                        .call(
                            methods::PROCESS_USAGE,
                            serde_json::json!({ "children": live }),
                        )
                        .await
                        .ok()
                        .and_then(|value| serde_json::from_value::<UsageReport>(value).ok()),
                    None => None,
                };
                let ui = cx
                    .background_executor()
                    .spawn(async { process_usage::sample_self() })
                    .await;
                let reading = Reading::new(Instant::now(), ui, report, live);
                if this
                    .update(cx, |this, cx| this.record(reading, cx))
                    .is_err()
                {
                    return;
                }
                cx.background_executor()
                    .timer(if live { LIVE_INTERVAL } else { CHECK_INTERVAL })
                    .await;
            }
        }));
    }

    fn record(&mut self, reading: Reading, cx: &mut Context<Self>) {
        let figures = figures(self.last.as_ref(), &reading);
        let budget = Budget::get();
        let memory_over = figures
            .budgeted_memory
            .map(|bytes| bytes > budget.memory_bytes);
        // The CPU budget is for an idle app in the background: a turn in
        // progress, or the window in front, legitimately costs more.
        let idle = {
            let state = self.state.read(cx);
            !state.viewport_focused()
                && !state
                    .sessions
                    .iter()
                    .any(|s| s.status == SessionStatus::Working)
        };
        let cpu_over = idle
            .then_some(figures.budgeted_cpu)
            .flatten()
            .map(|cpu| cpu > budget.idle_cpu_percent);
        let changed = self.memory.observe(reading.at, memory_over)
            | self.idle_cpu.observe(reading.at, cpu_over);
        if reading.live {
            if let Some(budgeted) = figures.budgeted_memory {
                if self.history.len() == HISTORY {
                    self.history.pop_front();
                }
                self.history.push_back(Point { budgeted });
            }
        }
        self.figures = figures;
        self.last = Some(reading);
        // Only an open page redraws for a reading; a check stays silent.
        if self.live || changed {
            cx.notify();
        }
    }

    /// The performance section of the diagnostics.
    pub fn diagnostics(&self) -> serde_json::Value {
        let budget = Budget::get();
        let row = |row: &Row| {
            serde_json::json!({
                "label": row.label,
                "harness": row.harness,
                "processes": row.processes,
                "memoryMiB": round(row.memory_bytes as f64 / MIB),
                "cpuPercent": row.cpu_percent.map(round),
            })
        };
        let f = &self.figures;
        serde_json::json!({
            "memoryMeasure": self.memory_kind(),
            "budget": {
                "memoryMiB": round(budget.memory_mib()),
                "idleCpuPercent": budget.idle_cpu_percent,
            },
            "budgeted": {
                "memoryMiB": f.budgeted_memory.map(|b| round(b as f64 / MIB)),
                "cpuPercent": f.budgeted_cpu.map(round),
            },
            "ui": f.ui.as_ref().map(row),
            "engine": f.engine.as_ref().map(row),
            "harnesses": f.harnesses.iter().map(row).collect::<Vec<_>>(),
            "other": f.other.as_ref().map(row),
            "peakMemoryMiB": self.history.iter().map(|p| p.budgeted).max().map(|b| round(b as f64 / MIB)),
            "overBudget": {
                "memory": self.memory.sustained(),
                "idleCpu": self.idle_cpu.sustained(),
            },
        })
    }
}

fn round(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    fn sample(pid: u32, cpu_ms: u64, mib: u64) -> ProcessSample {
        ProcessSample {
            pid,
            start: Some(1),
            cpu_ns: cpu_ms * 1_000_000,
            memory_bytes: mib * 1024 * 1024,
        }
    }

    fn reading(
        at: Instant,
        ui: ProcessSample,
        engine: Option<ProcessSample>,
        children: Vec<ChildTree>,
    ) -> Reading {
        let live = !children.is_empty();
        Reading::new(
            at,
            Some(ui),
            Some(UsageReport {
                memory: MemoryKind::Footprint,
                engine,
                children,
            }),
            live,
        )
    }

    fn approx(value: Option<f64>, expected: f64) {
        let value = value.expect("a rate");
        assert!((value - expected).abs() < 1e-9, "{value} != {expected}");
    }

    #[test]
    fn the_budget_is_q1s() {
        let budget = Budget::get();
        assert_eq!(budget.memory_bytes, 250 * 1024 * 1024);
        assert_eq!(budget.idle_cpu_percent, 1.0);
        assert_eq!(parse_budget(r#"{"budgets":[]}"#), None);
    }

    #[test]
    fn cpu_is_a_share_of_one_core_and_needs_the_same_process() {
        let wall = Duration::from_secs(2);
        // 20 ms of CPU in 2 s is 1% of a core.
        assert_eq!(
            cpu_percent(&sample(1, 100, 0), &sample(1, 120, 0), wall),
            Some(1.0)
        );
        // Two cores' worth.
        assert_eq!(
            cpu_percent(&sample(1, 0, 0), &sample(1, 4000, 0), wall),
            Some(200.0)
        );
        // A reused pid is a different process.
        let mut reused = sample(1, 120, 0);
        reused.start = Some(2);
        assert_eq!(cpu_percent(&sample(1, 100, 0), &reused, wall), None);
        assert_eq!(
            cpu_percent(&sample(1, 100, 0), &sample(2, 120, 0), wall),
            None
        );
        assert_eq!(
            cpu_percent(&sample(1, 100, 0), &sample(1, 120, 0), Duration::ZERO),
            None
        );
        // A counter can't run backwards; treat it as idle, not as a huge rate.
        assert_eq!(
            cpu_percent(&sample(1, 120, 0), &sample(1, 100, 0), wall),
            Some(0.0)
        );
    }

    fn tree(
        pid: u32,
        name: &str,
        harness: Option<HarnessId>,
        processes: Vec<ProcessSample>,
    ) -> ChildTree {
        ChildTree {
            pid,
            name: name.into(),
            harness,
            processes,
        }
    }

    #[test]
    fn figures_split_budgeted_processes_from_the_engines_children() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_secs(2);
        let before = reading(
            t0,
            sample(10, 1000, 120),
            Some(sample(20, 500, 60)),
            vec![
                tree(
                    30,
                    "claude",
                    Some(HarnessId::ClaudeCode),
                    vec![sample(30, 0, 300), sample(31, 0, 50)],
                ),
                tree(40, "zsh", None, vec![sample(40, 0, 5)]),
            ],
        );
        let now = reading(
            t1,
            sample(10, 1020, 122),
            Some(sample(20, 540, 61)),
            vec![
                // The MCP server under Claude started in between: no rate yet.
                tree(
                    30,
                    "claude",
                    Some(HarnessId::ClaudeCode),
                    vec![
                        sample(30, 200, 310),
                        sample(31, 20, 50),
                        sample(32, 999, 40),
                    ],
                ),
                tree(
                    50,
                    "codex",
                    Some(HarnessId::Codex),
                    vec![sample(50, 7, 500)],
                ),
                tree(40, "zsh", None, vec![sample(40, 2, 5)]),
                tree(60, "agent-desktop", None, vec![sample(60, 0, 20)]),
            ],
        );
        let f = figures(Some(&before), &now);
        let ui = f.ui.unwrap();
        assert_eq!(ui.label, "UI");
        approx(ui.cpu_percent, 1.0);
        let engine = f.engine.unwrap();
        approx(engine.cpu_percent, 2.0);
        assert_eq!(f.budgeted_memory, Some(183 * 1024 * 1024));
        approx(f.budgeted_cpu, 3.0);
        // Largest first; Codex is new, so it has no rate.
        assert_eq!(f.harnesses[0].label, "Codex");
        assert_eq!(f.harnesses[0].cpu_percent, None);
        assert_eq!(f.harnesses[1].label, "Claude Code");
        assert_eq!(f.harnesses[1].processes, 3);
        assert_eq!(f.harnesses[1].memory_bytes, 400 * 1024 * 1024);
        approx(f.harnesses[1].cpu_percent, 11.0);
        let other = f.other.unwrap();
        assert_eq!((other.processes, other.memory_bytes), (2, 25 * 1024 * 1024));
        approx(other.cpu_percent, 0.1);

        // The first reading has no rates at all.
        let first = figures(None, &before);
        assert_eq!(first.ui.unwrap().cpu_percent, None);
        assert_eq!(first.budgeted_cpu, None);
        assert_eq!(first.budgeted_memory, Some(180 * 1024 * 1024));
    }

    #[test]
    fn an_in_process_engine_counts_once() {
        let t0 = Instant::now();
        let now = reading(t0, sample(10, 0, 150), Some(sample(10, 0, 150)), Vec::new());
        let f = figures(None, &now);
        assert_eq!(f.ui.unwrap().label, "UI and engine");
        assert_eq!(f.engine, None);
        assert_eq!(f.budgeted_memory, Some(150 * 1024 * 1024));
        // No engine connected: the UI alone.
        let alone = Reading::new(t0, Some(sample(10, 0, 90)), None, false);
        assert_eq!(
            figures(None, &alone).budgeted_memory,
            Some(90 * 1024 * 1024)
        );
        assert_eq!(Reading::new(t0, None, None, false).budgeted_memory(), None);
    }

    #[test]
    fn a_breach_warns_only_after_a_minute_without_a_break() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut breach = Breach::default();
        // Over at every 15 s check: silent until the minute is up.
        for s in [0, 15, 30, 45] {
            assert!(!breach.observe(at(s), Some(true)), "at {s}s");
            assert!(!breach.sustained());
        }
        assert!(breach.observe(at(60), Some(true)), "a minute over");
        assert!(breach.sustained());
        assert!(!breach.observe(at(75), Some(true)), "still on, no change");
        // One reading within budget clears it at once.
        assert!(breach.observe(at(90), Some(false)));
        assert!(!breach.sustained());
        // Spikes that dip back under never add up.
        for s in (105..400).step_by(15) {
            breach.observe(at(s), Some(s % 45 != 0));
            assert!(!breach.sustained(), "at {s}s");
        }
    }

    #[test]
    fn a_breach_restarts_after_a_gap_or_when_the_budget_does_not_apply() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut breach = Breach::default();
        breach.observe(at(0), Some(true));
        breach.observe(at(15), Some(true));
        // The Mac slept for an hour: the next reading over budget starts a
        // new minute instead of bridging the gap.
        assert!(!breach.observe(at(3600), Some(true)));
        assert!(!breach.observe(at(3615), Some(true)));
        assert!(breach.observe(at(3660), Some(true)));
        // The window came to the front (the idle CPU budget no longer
        // applies): the breach goes away.
        assert!(breach.observe(at(3675), None));
        assert!(!breach.sustained());
        // Live readings every 2 s count the same minute.
        let mut live = Breach::default();
        let flips: Vec<bool> = (0..=31)
            .map(|i| live.observe(at(i * 2), Some(true)))
            .collect();
        assert_eq!(flips.iter().filter(|f| **f).count(), 1);
        assert!(flips[30], "flips at 60 s");
    }

    #[test]
    fn figures_format_for_the_page() {
        assert_eq!(format_mib(312 * 1024 * 1024), "312");
        assert_eq!(format_mib(52_428_800 / 2), "25.0");
        assert_eq!(format_cpu(3.24), "3.2%");
        assert_eq!(format_cpu(42.4), "42%");
    }

    #[gpui::test]
    fn the_model_samples_itself_and_reports_through_the_engine(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (out, mut requests) = tokio::sync::mpsc::channel(16);
        let (_replies, inbound) = tokio::sync::mpsc::channel(16);
        let engine = crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
            out, inbound,
        ));
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, _| state.set_test_engine(engine));
        let performance = cx.new(|cx| {
            let mut performance = Performance::new(state.clone(), cx);
            performance.start_checks(cx);
            performance
        });
        cx.run_until_parked();
        assert!(requests.try_recv().is_err(), "nothing during startup");
        cx.executor().advance_clock(CHECK_INTERVAL);
        cx.run_until_parked();
        // A check, not a live reading: no process-table walk.
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["method"], methods::PROCESS_USAGE);
        assert_eq!(request["params"]["children"], false);
        // Open behind other apps: still the check rate.
        performance.update(cx, |p, cx| p.viewed(cx));
        cx.run_until_parked();
        assert!(
            requests.try_recv().is_err(),
            "no live reading in the background"
        );
        state.update(cx, |state, cx| state.set_viewport_focused(true, cx));
        performance.update(cx, |p, cx| p.viewed(cx));
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(
            request["params"]["children"], true,
            "the open page asks for children"
        );
    }
}
