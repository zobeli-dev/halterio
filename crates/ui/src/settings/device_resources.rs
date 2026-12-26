//! The resource line on each computer's row in Settings → Devices (plan item
//! T16): CPU, memory, free disk and what Halterio itself uses there, from the
//! engine on that computer (`MachineUsage`, `halterio_engine::machine_usage`).
//!
//! Nothing runs unless the page is on screen in a window that's in front: the
//! page's render calls [`DeviceResources::viewed`], which starts a loop that
//! asks every online computer every [`INTERVAL`] and stops by itself once the
//! page hasn't rendered for [`VIEWED_WITHIN`]. A computer whose engine
//! doesn't know the call (an older release) or refuses it shows no line, and
//! isn't asked again while the page lives.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use chrono::Utc;
use gpui::{Context, Entity, Task};
use halterio_engine::machine_usage::{self, DiskTotals, MachineReport, MemoryTotals};
use halterio_rpc::{RpcError, methods};

use crate::state::AppState;

/// Between readings while the page is open.
pub const INTERVAL: Duration = Duration::from_secs(5);
/// The second reading comes sooner, so CPU shows without a long wait.
const FIRST_RATE: Duration = Duration::from_secs(1);
/// The page counts as open while it rendered this recently.
const VIEWED_WITHIN: Duration = Duration::from_secs(10);

/// One computer's figures, ready to show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Figures {
    pub cores: Option<u32>,
    /// Busy share of all cores since the previous reading.
    pub cpu_percent: Option<f64>,
    /// One-minute load average, shown when there is no CPU share yet.
    pub load: Option<f64>,
    pub memory: Option<MemoryTotals>,
    pub disk: Option<DiskTotals>,
    /// This engine and everything it started.
    pub halterio_bytes: Option<u64>,
}

impl Figures {
    /// `now`, with CPU worked out against `before` when there is one.
    pub fn from_reports(before: Option<&MachineReport>, now: &MachineReport) -> Figures {
        Figures {
            cores: now.cores,
            cpu_percent: before.and_then(|before| machine_usage::cpu_percent(before, now)),
            load: now.load.map(|load| load[0]),
            memory: now.memory,
            disk: now.disk,
            halterio_bytes: (now.halterio.processes > 0).then_some(now.halterio.memory_bytes),
        }
    }

    /// The row's fragments, in order: CPU, memory, disk, Halterio.
    pub fn fragments(&self) -> Vec<String> {
        let mut parts = Vec::new();
        let cores = self
            .cores
            .map(|n| format!(" of {n} {}", if n == 1 { "core" } else { "cores" }))
            .unwrap_or_default();
        if let Some(cpu) = self.cpu_percent {
            parts.push(format!("CPU {}{cores}", format_percent(cpu)));
        } else if let Some(load) = self.load {
            parts.push(format!("Load {load:.2}{cores}"));
        }
        if let Some(memory) = self.memory.filter(|m| m.total_bytes > 0) {
            parts.push(format!(
                "Memory {} of {}",
                format_bytes(memory.used_bytes()),
                format_bytes(memory.total_bytes)
            ));
        }
        if let Some(disk) = self.disk.filter(|d| d.total_bytes > 0) {
            parts.push(format!("{} free", format_bytes(disk.free_bytes)));
        }
        if let Some(bytes) = self.halterio_bytes {
            // "uses": the row's other "Halterio …" is its version.
            parts.push(format!("Halterio uses {}", format_bytes(bytes)));
        }
        parts
    }
}

pub fn format_percent(percent: f64) -> String {
    if percent < 10.0 {
        format!("{percent:.1}%")
    } else {
        format!("{percent:.0}%")
    }
}

/// Decimal units, as the platforms' own disk and memory views show them.
pub fn format_bytes(bytes: u64) -> String {
    const GB: f64 = 1e9;
    const MB: f64 = 1e6;
    let bytes = bytes as f64;
    if bytes >= 10.0 * GB {
        format!("{:.0} GB", bytes / GB)
    } else if bytes >= GB {
        format!("{:.1} GB", bytes / GB)
    } else {
        format!("{:.0} MB", (bytes / MB).max(1.0))
    }
}

/// An engine that can't answer: it predates the call, or (over Direct Link)
/// its policy doesn't list it.
fn unsupported(error: &RpcError) -> bool {
    match error {
        RpcError::UnknownMethod(_) => true,
        other => {
            let text = other.to_string();
            text.contains("unknown method") || text.starts_with("forbidden:")
        }
    }
}

/// The last reading of one computer.
struct Reading {
    report: MachineReport,
    figures: Figures,
}

/// The sampler behind the Devices page's resource lines.
pub struct DeviceResources {
    state: Entity<AppState>,
    readings: HashMap<String, Reading>,
    unsupported: HashSet<String>,
    viewed_at: Option<Instant>,
    task: Option<Task<()>>,
}

impl DeviceResources {
    pub fn new(state: Entity<AppState>) -> Self {
        Self {
            state,
            readings: HashMap::new(),
            unsupported: HashSet::new(),
            viewed_at: None,
            task: None,
        }
    }

    /// Fixtures: show `figures` for `device` without an engine.
    pub fn fixture(&mut self, device: &str, figures: Figures, cx: &mut Context<Self>) {
        let report = MachineReport {
            cores: figures.cores,
            cpu: None,
            load: None,
            memory: figures.memory,
            disk: figures.disk,
            memory_kind: halterio_engine::process_usage::MEMORY_KIND,
            halterio: Default::default(),
        };
        self.readings
            .insert(device.to_string(), Reading { report, figures });
        cx.notify();
    }

    pub fn figures(&self, device: &str) -> Option<&Figures> {
        self.readings.get(device).map(|r| &r.figures)
    }

    /// The page rendered: keep reading until it stops rendering.
    pub fn viewed(&mut self, cx: &mut Context<Self>) {
        // The executor's clock, which tests move by hand.
        self.viewed_at = Some(cx.background_executor().now());
        if self.task.is_none() && self.wants_readings(cx) {
            self.start(cx);
        }
    }

    /// Rendered lately, in a window that's in front: a page left open
    /// behind other apps reads nothing.
    fn wants_readings(&self, cx: &gpui::App) -> bool {
        let now = cx.background_executor().now();
        self.viewed_at
            .is_some_and(|at| now.saturating_duration_since(at) <= VIEWED_WITHIN)
            && self.state.read(cx).viewport_focused()
    }

    /// The computers to ask: this one (`None`) and every other online one
    /// that isn't Cloud. Cloud's row stands for the account, not a machine.
    fn targets(&self, cx: &gpui::App) -> Vec<(String, Option<String>)> {
        let state = self.state.read(cx);
        let now = Utc::now();
        let local = state
            .local_device_id
            .clone()
            .or_else(|| state.engine().map(|e| e.engine_info().device_id.clone()));
        let mut targets: Vec<(String, Option<String>)> =
            local.iter().map(|id| (id.clone(), None)).collect();
        for device in state.listed_devices() {
            if Some(&device.id) == local.as_ref()
                || crate::cloud::is_cloud(device)
                || !matches!(
                    state.device_presence(&device.id, now),
                    crate::cloud::Presence::Online
                )
            {
                continue;
            }
            targets.push((device.id.clone(), Some(device.id.clone())));
        }
        targets.retain(|(id, _)| !self.unsupported.contains(id));
        targets
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        // The page was away: a computer that couldn't answer before may have
        // been updated, or its Direct Link scopes changed, since.
        self.unsupported.clear();
        self.task = Some(cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                let Ok(Some((engine, targets))) = this.update(cx, |this, cx| {
                    if !this.wants_readings(cx) {
                        this.task = None;
                        return None;
                    }
                    let Some(engine) = this.state.read(cx).engine().cloned() else {
                        // Reconnecting, or not attached yet: the next render
                        // starts a new loop.
                        this.task = None;
                        return None;
                    };
                    Some((engine, this.targets(cx)))
                }) else {
                    return;
                };
                let calls = targets.into_iter().map(|(id, target)| {
                    let engine = engine.clone();
                    async move {
                        let client = engine.client();
                        let params = match &target {
                            Some(target) => serde_json::json!({ "targetDeviceId": target }),
                            None => serde_json::json!({}),
                        };
                        let result = client.call(methods::MACHINE_USAGE, params).await;
                        (id, result)
                    }
                });
                let results = futures::future::join_all(calls).await;
                if this
                    .update(cx, |this, cx| this.record(results, cx))
                    .is_err()
                {
                    return;
                }
                cx.background_executor()
                    .timer(if first { FIRST_RATE } else { INTERVAL })
                    .await;
                first = false;
            }
        }));
    }

    fn record(
        &mut self,
        results: Vec<(String, Result<serde_json::Value, RpcError>)>,
        cx: &mut Context<Self>,
    ) {
        // A computer this round didn't ask (gone offline, or Cloud) keeps no
        // figures: they would pass for current ones.
        let asked: HashSet<&str> = results.iter().map(|(id, _)| id.as_str()).collect();
        self.readings.retain(|id, _| asked.contains(id.as_str()));
        for (id, result) in results {
            match result {
                Ok(value) => match serde_json::from_value::<MachineReport>(value) {
                    Ok(report) => {
                        let before = self.readings.get(&id).map(|r| &r.report);
                        let figures = Figures::from_reports(before, &report);
                        self.readings.insert(id, Reading { report, figures });
                    }
                    Err(error) => {
                        tracing::debug!(device = %id, %error, "unreadable MachineUsage reply");
                        self.readings.remove(&id);
                    }
                },
                Err(error) => {
                    if unsupported(&error) {
                        self.unsupported.insert(id.clone());
                    } else {
                        tracing::debug!(device = %id, %error, "MachineUsage failed");
                    }
                    // Old figures would pass for current ones.
                    self.readings.remove(&id);
                }
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;
    use halterio_engine::machine_usage::{CpuTimes, HalterioTotals};

    fn report(busy_ns: u64, total_ns: u64) -> MachineReport {
        MachineReport {
            cores: Some(8),
            cpu: Some(CpuTimes { busy_ns, total_ns }),
            load: Some([1.5, 1.0, 0.5]),
            memory: Some(MemoryTotals {
                total_bytes: 16_000_000_000,
                available_bytes: 6_600_000_000,
            }),
            disk: Some(DiskTotals {
                total_bytes: 1_000_000_000_000,
                free_bytes: 212_400_000_000,
            }),
            memory_kind: halterio_engine::process_usage::MEMORY_KIND,
            halterio: HalterioTotals {
                processes: 3,
                memory_bytes: 640_000_000,
                cpu_ns: 1,
            },
        }
    }

    #[test]
    fn the_line_reads_cpu_memory_disk_and_halterio() {
        let first = Figures::from_reports(None, &report(0, 1_000));
        assert_eq!(
            first.fragments(),
            [
                "Load 1.50 of 8 cores",
                "Memory 9.4 GB of 16 GB",
                "212 GB free",
                "Halterio uses 640 MB"
            ]
        );
        let second = Figures::from_reports(Some(&report(0, 1_000)), &report(120, 2_000));
        assert_eq!(second.fragments()[0], "CPU 12% of 8 cores");
        let bare = Figures::from_reports(
            None,
            &MachineReport {
                cores: Some(1),
                cpu: None,
                load: None,
                memory: None,
                disk: None,
                memory_kind: halterio_engine::process_usage::MEMORY_KIND,
                halterio: HalterioTotals::default(),
            },
        );
        assert!(
            bare.fragments().is_empty(),
            "nothing to say without counters"
        );
        assert_eq!(format_bytes(3_000), "1 MB");
        assert_eq!(format_percent(3.25), "3.2%");
    }

    #[test]
    fn unknown_methods_and_refusals_mean_unsupported() {
        assert!(unsupported(&RpcError::UnknownMethod("MachineUsage".into())));
        assert!(unsupported(&RpcError::Failed(
            "forbidden: not available to paired devices".into()
        )));
        assert!(!unsupported(&RpcError::Failed(
            "remote routing unavailable".into()
        )));
    }

    struct Wire {
        runtime: tokio::runtime::Runtime,
        requests: tokio::sync::mpsc::Receiver<String>,
        replies: tokio::sync::mpsc::Sender<String>,
    }

    impl Wire {
        /// The MachineUsage requests sent so far (the app's other calls, such
        /// as focus reports, are skipped).
        fn usage_requests(&mut self, cx: &mut gpui::TestAppContext) -> Vec<serde_json::Value> {
            cx.run_until_parked();
            let mut found = Vec::new();
            while let Ok(text) = self.requests.try_recv() {
                let request: serde_json::Value = serde_json::from_str(&text).unwrap();
                if request["method"] == methods::MACHINE_USAGE {
                    found.push(request);
                }
            }
            found
        }

        fn reply(
            &self,
            request: &serde_json::Value,
            frame: serde_json::Value,
            cx: &mut gpui::TestAppContext,
        ) {
            let mut frame = frame;
            frame["id"] = request["id"].clone();
            let replies = self.replies.clone();
            self.runtime.block_on(async move {
                replies.send(frame.to_string()).await.unwrap();
                tokio::task::yield_now().await;
            });
            cx.run_until_parked();
        }
    }

    fn device(id: &str, platform: &str, seconds_ago: i64) -> halterio_proto::Device {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": id,
            "platform": platform,
            "lastSeenAt": Utc::now() - chrono::TimeDelta::seconds(seconds_ago),
        }))
        .unwrap()
    }

    #[gpui::test]
    fn reads_online_computers_only_while_the_page_is_in_front(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (out, requests) = tokio::sync::mpsc::channel(64);
        let (replies, inbound) = tokio::sync::mpsc::channel(64);
        let engine = {
            let _guard = runtime.enter();
            crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound))
        };
        let mut wire = Wire {
            runtime,
            requests,
            replies,
        };
        let _guard = wire.runtime.enter();
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.set_test_engine(engine);
            state.local_device_id = Some("here".into());
            state.devices = vec![
                device("here", "linux", 0),
                device("studio", "macos", 5),
                device("old", "macos", 5),
                device("asleep", "macos", 26 * 3600),
            ];
            state
        });
        let resources = cx.new(|_| DeviceResources::new(state.clone()));

        // On screen but behind other apps: nothing.
        resources.update(cx, |r, cx| r.viewed(cx));
        assert!(
            wire.usage_requests(cx).is_empty(),
            "no reading in the background"
        );

        state.update(cx, |state, cx| state.set_viewport_focused(true, cx));
        resources.update(cx, |r, cx| r.viewed(cx));
        let round = wire.usage_requests(cx);
        let targets: Vec<_> = round
            .iter()
            .map(|r| r["params"]["targetDeviceId"].as_str().map(str::to_string))
            .collect();
        assert_eq!(
            targets,
            [None, Some("studio".into()), Some("old".into())],
            "this computer and the online ones, never the offline one"
        );
        wire.reply(&round[0], serde_json::json!({ "ok": report(0, 1_000) }), cx);
        wire.reply(&round[1], serde_json::json!({ "ok": report(0, 1_000) }), cx);
        wire.reply(
            &round[2],
            serde_json::json!({ "err": "unknown method: MachineUsage" }),
            cx,
        );
        resources.read_with(cx, |r, _| {
            assert_eq!(r.figures("here").unwrap().load, Some(1.5));
            assert!(r.figures("studio").is_some());
            assert!(r.figures("old").is_none(), "an older engine shows nothing");
        });

        // The next round: CPU from the two readings, the old engine left out.
        cx.executor().advance_clock(FIRST_RATE);
        let round = wire.usage_requests(cx);
        assert_eq!(round.len(), 2, "{round:?}");
        assert!(round.iter().all(|r| r["params"]["targetDeviceId"] != "old"));
        wire.reply(
            &round[0],
            serde_json::json!({ "ok": report(250, 2_000) }),
            cx,
        );
        wire.reply(
            &round[1],
            serde_json::json!({ "err": "remote routing unavailable" }),
            cx,
        );
        resources.read_with(cx, |r, _| {
            assert_eq!(r.figures("here").unwrap().cpu_percent, Some(25.0));
            assert!(
                r.figures("studio").is_none(),
                "a failed read drops old figures"
            );
        });

        // The page stops rendering: one more round at most, then nothing.
        cx.executor().advance_clock(VIEWED_WITHIN + INTERVAL);
        for request in wire.usage_requests(cx) {
            wire.reply(
                &request,
                serde_json::json!({ "ok": report(300, 3_000) }),
                cx,
            );
        }
        cx.executor().advance_clock(INTERVAL * 4);
        assert!(
            wire.usage_requests(cx).is_empty(),
            "no polling once the page is gone"
        );
        resources.read_with(cx, |r, _| assert!(r.task.is_none()));

        // Back on the page later: Studio went to sleep meanwhile and the old
        // engine was updated. Studio's figures go, the old engine is asked
        // again.
        state.update(cx, |state, _| {
            state.devices = vec![
                device("here", "linux", 0),
                device("studio", "macos", 26 * 3600),
                device("old", "macos", 5),
            ];
        });
        resources.read_with(cx, |r, _| assert!(r.figures("studio").is_some()));
        resources.update(cx, |r, cx| r.viewed(cx));
        let round = wire.usage_requests(cx);
        let targets: Vec<_> = round
            .iter()
            .map(|r| r["params"]["targetDeviceId"].as_str().map(str::to_string))
            .collect();
        assert_eq!(
            targets,
            [None, Some("old".into())],
            "an engine that was too old is asked again once the page comes back"
        );
        for request in &round {
            wire.reply(request, serde_json::json!({ "ok": report(400, 4_000) }), cx);
        }
        resources.read_with(cx, |r, _| {
            assert!(
                r.figures("studio").is_none(),
                "a computer that went offline keeps no figures"
            );
            assert!(r.figures("old").is_some());
        });
    }

    #[gpui::test]
    fn without_an_engine_the_loop_ends_and_the_next_render_starts_over(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|cx| {
            let mut state = AppState::new();
            state.set_viewport_focused(true, cx);
            state
        });
        let resources = cx.new(|_| DeviceResources::new(state.clone()));
        resources.update(cx, |r, cx| r.viewed(cx));
        cx.run_until_parked();
        resources.read_with(cx, |r, _| {
            assert!(
                r.task.is_none(),
                "a finished loop must not block the next one"
            )
        });
    }
}
