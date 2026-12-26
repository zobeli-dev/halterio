//! The Sandbox surface in a session's side pane (docs/design/cloud-sandboxes.md
//! §10.7): what the session's sandbox is, what it costs, its held changes,
//! its public ports, and its runs with their output.
//!
//! The record (`cloudSandboxes` on `WatchSidebarPreferences`) paints at
//! once; the runs and their output come from the session's host
//! (`CloudSandboxRuns`, `CloudSandboxOutput`, `WatchCloudSandboxRun`), re-read
//! when the record changes. Every call goes to the record's `hostDeviceId`.
//! When that computer is offline the pane shows the record's last word and
//! says so; nothing spins forever.
//!
//! A finished run's output opens at its end (`fromEnd`); a live one is
//! followed, and a watch that drops resumes from its last `nextOffset`.
//! Output lines join the window's text selection, so they drag-select
//! across lines and ⌘C copies them. Held changes say why (the run's
//! `heldReason`); held for safety, only Drop is offered. Public links show
//! only while the sandbox is awake. A deleted sandbox has nothing to stop
//! or delete; its runs stay listed while the host keeps them.
//!
//! A session whose agent added sandboxes by name gets a switcher at the
//! top (the first is "Sandbox", the others by name, each with its state
//! dot); the rest of the pane is the selected one, and every call carries
//! its `sandbox` name.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::{
    AnyElement, ClipboardItem, Context, Entity, EventEmitter, ScrollHandle, SharedString,
    Subscription, Task, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use halterio_proto::cloud_sandbox::{
    ChangedFile, FileChange, PatchOutcome, SandboxPort, SandboxRun, SessionSandbox,
    SessionSandboxState,
};
use halterio_rpc::methods;
use serde::Deserialize;

use super::model::{self, RunOutcome};
use super::output::{self, OutputBuffer};
use crate::settings::widgets::{self, ActionTone};
use crate::state::AppState;
use crate::theme::Theme;

/// The output box's height, and a line's.
const OUTPUT_HEIGHT: f32 = 300.0;
const OUTPUT_LINE_HEIGHT: f32 = 16.0;

/// What the pane asks of the window around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxPanelEvent {
    /// The record went away (deleted): the tab has nothing left to show.
    Gone,
}

impl EventEmitter<SandboxPanelEvent> for SandboxPanel {}

/// `CloudSandboxRuns`' answer.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunsReply {
    #[serde(default)]
    pub sandbox: Option<SessionSandbox>,
    #[serde(default)]
    pub hours_used: Option<f64>,
    #[serde(default)]
    pub runs: Vec<SandboxRun>,
}

/// `CloudSandboxOutput`'s answer.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OutputPage {
    #[serde(default)]
    pub data: String,
    /// Where `data` starts (with `fromEnd`, where the last bytes really
    /// start).
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub output_bytes: u64,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub live: bool,
}

impl OutputPage {
    /// The output's length as the host knows it.
    pub fn length(&self) -> u64 {
        self.output_bytes.max(self.total)
    }

    /// A `fromEnd` read an older host answered from the start instead (it
    /// doesn't know `fromEnd`): read the end again at an offset.
    pub fn missed_end(&self, limit: u64) -> bool {
        self.offset == 0 && self.length() > limit.max(self.data.len() as u64)
    }
}

/// One item of `WatchCloudSandboxRun`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
enum WatchItem {
    Output {
        #[serde(default)]
        data: String,
        /// Where the next item starts, in bytes (hosts after HC20): a
        /// dropped watch resumes there.
        #[serde(default, rename = "nextOffset")]
        next_offset: Option<u64>,
    },
    End {
        run: SandboxRun,
    },
}

/// How many times a dropped watch is resumed before the pane gives up
/// following (the run's output still reads from the host's copy).
const WATCH_RESUMES: u32 = 5;

#[derive(Debug, Clone, PartialEq)]
enum Load {
    Idle,
    Loading,
    Ready,
    /// The host answered with an error (an older engine, a refusal).
    Failed(SharedString),
}

/// Which part of a run's output to read.
#[derive(Debug, Clone, Copy)]
enum Read {
    /// Its last page (`fromEnd`).
    End,
    /// `[offset, offset + limit)`: the page before what is held.
    At { offset: u64, limit: u64 },
}

/// A run's output as the pane holds it.
struct RunOutput {
    buffer: OutputBuffer,
    /// Where the next earlier page ends (the start of what is held); `None`
    /// once the start is held.
    earlier: Option<u64>,
    live: bool,
    /// Keep the end in view as output arrives.
    follow: bool,
    loading: bool,
    failed: Option<SharedString>,
    /// Where a live watch reads on from (the last item's `nextOffset`).
    next_offset: Option<u64>,
    /// Resumes of a dropped watch in a row.
    resumes: u32,
    scroll: UniformListScrollHandle,
    task: Option<Task<()>>,
}

impl RunOutput {
    fn new(from: u64, live: bool) -> Self {
        Self {
            buffer: OutputBuffer::from_offset(from),
            earlier: (from > 0).then_some(from),
            live,
            follow: true,
            loading: true,
            failed: None,
            next_offset: None,
            resumes: 0,
            scroll: UniformListScrollHandle::new(),
            task: None,
        }
    }

    /// The buffer starts at `from` (known once a `fromEnd` read answers).
    fn start_at(&mut self, from: u64) {
        self.buffer = OutputBuffer::from_offset(from);
        self.earlier = (from > 0).then_some(from);
    }
}

pub struct SandboxPanel {
    state: Entity<AppState>,
    chat_id: String,
    /// The sandbox shown: its name, `None` for the session's first (or,
    /// when it has none, the record's top one).
    selected: Option<String>,
    runs: Vec<SandboxRun>,
    hours_used: Option<f64>,
    load: Load,
    /// The record's `updatedAt` the runs were read for.
    read_for: Option<i64>,
    expanded: HashSet<String>,
    outputs: HashMap<String, RunOutput>,
    /// The run a transcript card asked to show.
    focus: Option<String>,
    confirm_delete: bool,
    /// The action on its way: `stop`, `delete`, `apply`, `drop`, or a run id.
    busy: HashSet<String>,
    error: Option<SharedString>,
    /// Why a held patch didn't apply, as the host said.
    patch_error: Option<SharedString>,
    /// The one-line explanation shows the first time the pane opens.
    explain: bool,
    copied: Option<String>,
    scroll: ScrollHandle,
    /// Output lines join the window's text selection under this prefix;
    /// the pane takes focus on a click so ⌘C copies what is selected.
    selection_prefix: String,
    content_focus: gpui::FocusHandle,
    runs_task: Option<Task<()>>,
    action_task: Option<Task<()>>,
    copy_task: Option<Task<()>>,
    /// Fixtures: no host to ask.
    fixture: bool,
    _observe: Subscription,
}

impl SandboxPanel {
    pub fn new(state: Entity<AppState>, chat_id: String, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |this: &mut Self, _, cx| this.on_state_changed(cx));
        let explain = !crate::settings::current(cx).cloud_sandbox_explained;
        let selection_prefix = format!("sandbox-pane-{}-", cx.entity_id().as_u64());
        cx.on_release(|panel: &mut Self, _| {
            crate::markdown::render::clear_selection_surface(&panel.selection_prefix);
        })
        .detach();
        let mut panel = Self {
            state,
            chat_id,
            selected: None,
            runs: Vec::new(),
            hours_used: None,
            load: Load::Idle,
            read_for: None,
            expanded: HashSet::new(),
            outputs: HashMap::new(),
            focus: None,
            confirm_delete: false,
            busy: HashSet::new(),
            error: None,
            patch_error: None,
            explain,
            copied: None,
            scroll: ScrollHandle::new(),
            selection_prefix,
            content_focus: cx.focus_handle(),
            runs_task: None,
            action_task: None,
            copy_task: None,
            fixture: false,
            _observe: observe,
        };
        panel.on_state_changed(cx);
        panel
    }

    pub fn chat_id(&self) -> &str {
        &self.chat_id
    }

    /// The tab's title.
    pub fn tab_title(&self) -> SharedString {
        "Sandbox".into()
    }

    /// Something is under way in any of the session's sandboxes (the
    /// tab's spinner).
    pub fn busy(&self, cx: &gpui::App) -> bool {
        self.record(cx)
            .is_some_and(|record| record.all().any(|s| model::is_transitional(s.state)))
    }

    /// The session's record, all of its sandboxes.
    fn record(&self, cx: &gpui::App) -> Option<SessionSandbox> {
        self.state.read(cx).cloud_sandbox(&self.chat_id).cloned()
    }

    /// The sandbox the pane shows (without `others`).
    fn shown(&self, cx: &gpui::App) -> Option<SessionSandbox> {
        let record = self.record(cx)?;
        let one = record
            .find(self.selected.as_deref())
            .cloned()
            .unwrap_or_else(|| record.clone());
        Some(SessionSandbox {
            others: Vec::new(),
            ..one
        })
    }

    /// The name of the sandbox shown (`None`: the session's first).
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Show another of the session's sandboxes: its runs are read again.
    pub fn select(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.selected == name {
            return;
        }
        self.selected = name;
        self.runs.clear();
        self.hours_used = None;
        self.outputs.clear();
        self.expanded.clear();
        self.focus = None;
        self.confirm_delete = false;
        self.error = None;
        self.patch_error = None;
        self.runs_task = None;
        self.load = Load::Idle;
        self.read_for = None;
        self.on_state_changed(cx);
    }

    /// The session's host, and whether it can be reached now.
    fn host(&self, cx: &gpui::App) -> Option<(String, bool)> {
        let record = self.record(cx)?;
        let state = self.state.read(cx);
        let host = record.host_device_id.clone();
        let online = host.is_empty() || state.device_online(&host, chrono::Utc::now());
        Some((host, online))
    }

    fn params(&self, mut extra: serde_json::Value, cx: &gpui::App) -> serde_json::Value {
        extra["chatId"] = self.chat_id.clone().into();
        if let Some(name) = self.shown(cx).and_then(|shown| shown.name) {
            extra["sandbox"] = name.into();
        }
        if let Some((host, _)) = self.host(cx) {
            let local = self.state.read(cx).local_device_id.as_deref() == Some(host.as_str());
            if !host.is_empty() && !local {
                extra["targetDeviceId"] = host.into();
            }
        }
        extra
    }

    fn on_state_changed(&mut self, cx: &mut Context<Self>) {
        match self.record(cx) {
            None => {
                if self.read_for.is_some() || !self.runs.is_empty() {
                    cx.emit(SandboxPanelEvent::Gone);
                }
            }
            Some(record) => {
                // The sandbox shown went away (forgotten by its host): the
                // session's first, or the top one.
                if self.selected.is_some() && record.find(self.selected.as_deref()).is_none() {
                    self.selected = None;
                }
                if self.read_for != Some(record.updated_at) && !self.fixture {
                    self.read_for = Some(record.updated_at);
                    self.load_runs(cx);
                }
            }
        }
        cx.notify();
    }

    /// Show `run` (a transcript card's click): open its output and bring it
    /// into view.
    pub fn focus_run(&mut self, run: Option<String>, cx: &mut Context<Self>) {
        if let Some(run) = run {
            // The run may be another sandbox's: show that one.
            let owner = self.record(cx).and_then(|record| {
                record
                    .all()
                    .find(|s| s.runs.iter().chain(s.run.as_ref()).any(|r| r.id == run))
                    .map(|s| s.name.clone())
            });
            if let Some(name) = owner
                && self.shown(cx).map(|s| s.name) != Some(name.clone())
            {
                self.select(name, cx);
            }
            self.expand(&run, cx);
            self.focus = Some(run);
        }
        cx.notify();
    }

    /// The person has seen the explanation: it doesn't show again.
    pub fn mark_explained(cx: &mut gpui::App) {
        if !crate::settings::current(cx).cloud_sandbox_explained {
            crate::settings::update(crate::settings::SavePolicy::Debounced, cx, |s| {
                s.cloud_sandbox_explained = true;
            });
        }
    }

    // ---- loads ----

    fn load_runs(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        if self.host(cx).is_some_and(|(_, online)| !online) {
            // Nothing to ask; the record says what is known.
            self.load = Load::Idle;
            return;
        }
        if self.load != Load::Ready {
            self.load = Load::Loading;
        }
        let params = self.params(serde_json::json!({}), cx);
        self.runs_task = Some(cx.spawn(async move |this, cx| {
            let result = crate::attachments::call_with_timeout(
                &engine,
                cx.background_executor(),
                methods::CLOUD_SANDBOX_RUNS,
                params,
                Duration::from_secs(20),
            )
            .await;
            this.update(cx, |panel, cx| {
                match result.and_then(|value| {
                    serde_json::from_value::<RunsReply>(value).map_err(|e| e.to_string())
                }) {
                    Ok(reply) => panel.apply_runs(reply, cx),
                    Err(error) => {
                        panel.load = Load::Failed(
                            crate::user_error::describe("read the sandbox’s runs", error).into(),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn apply_runs(&mut self, reply: RunsReply, cx: &mut Context<Self>) {
        self.hours_used = reply.hours_used;
        self.runs = reply.runs;
        self.load = Load::Ready;
        // A run that ended since its output was followed: its output is
        // final now.
        let ended: Vec<String> = self
            .outputs
            .iter()
            .filter(|(id, out)| {
                out.live && self.runs.iter().any(|run| &run.id == *id && !run.is_live())
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ended {
            if let Some(out) = self.outputs.get_mut(&id) {
                out.live = false;
            }
        }
        // Newly live runs that are open start following.
        let open: Vec<String> = self.expanded.iter().cloned().collect();
        for id in open {
            if !self.outputs.contains_key(&id) {
                self.load_output(&id, cx);
            }
        }
    }

    fn expand(&mut self, run_id: &str, cx: &mut Context<Self>) {
        self.expanded.insert(run_id.to_string());
        if !self.outputs.contains_key(run_id) {
            self.load_output(run_id, cx);
        }
    }

    fn toggle(&mut self, run_id: &str, cx: &mut Context<Self>) {
        if self.expanded.remove(run_id) {
            // A live follow stops with its box.
            if self.outputs.get(run_id).is_some_and(|out| out.live) {
                self.outputs.remove(run_id);
            }
        } else {
            self.expand(run_id, cx);
        }
        cx.notify();
    }

    /// A live run: watch it from a little before its end. An ended one: its
    /// last page, from the host's copy (never wakes the sandbox).
    fn load_output(&mut self, run_id: &str, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let run = self.runs.iter().find(|run| run.id == run_id).cloned();
        let live = run.as_ref().is_none_or(SandboxRun::is_live);
        let id = run_id.to_string();
        if live {
            let bytes = run.as_ref().map_or(0, |run| run.output_bytes);
            let from = bytes.saturating_sub(output::LIVE_BACKLOG_BYTES);
            self.outputs.insert(id.clone(), RunOutput::new(from, true));
            self.watch(id, from, engine, cx);
        } else {
            self.outputs.insert(id.clone(), RunOutput::new(0, false));
            self.read_page(id, Read::End, engine, cx);
        }
    }

    /// Follow a live run's output from byte `from`. A watch that drops
    /// before the run's end resumes from the last item's `nextOffset`.
    fn watch(
        &mut self,
        run_id: String,
        from: u64,
        engine: crate::state::EngineHandle,
        cx: &mut Context<Self>,
    ) {
        let params = self.params(serde_json::json!({ "runId": run_id, "offset": from }), cx);
        let task_id = run_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let stream = engine
                .client()
                .subscribe_checked(methods::WATCH_CLOUD_SANDBOX_RUN, params)
                .await;
            let mut stream = match stream {
                Ok(stream) => stream,
                Err(error) => {
                    this.update(cx, |panel, cx| {
                        if let Some(out) = panel.outputs.get_mut(&task_id) {
                            out.loading = false;
                            out.failed =
                                Some(crate::user_error::rpc("follow the run", &error).into());
                        }
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            while let Some(value) = stream.recv().await {
                let Ok(item) = serde_json::from_value::<WatchItem>(value) else {
                    continue;
                };
                let done = this
                    .update(cx, |panel, cx| panel.on_watch_item(&task_id, item, cx))
                    .unwrap_or(true);
                if done {
                    return;
                }
            }
            // The stream dropped before the run's end.
            this.update(cx, |panel, cx| panel.on_watch_dropped(&task_id, cx))
                .ok();
        });
        if let Some(out) = self.outputs.get_mut(&run_id) {
            out.task = Some(task);
        }
    }

    /// A watch dropped before its run ended: resume where it stopped, a
    /// few times, while the host can be reached. An older host says no
    /// `nextOffset`; its output then stays as it was.
    fn on_watch_dropped(&mut self, run_id: &str, cx: &mut Context<Self>) {
        let offline = self.host(cx).is_some_and(|(_, online)| !online);
        let engine = self.state.read(cx).engine().cloned();
        let Some(out) = self.outputs.get_mut(run_id) else {
            return;
        };
        out.loading = false;
        let resume = out
            .next_offset
            .filter(|_| out.live && !offline && out.resumes < WATCH_RESUMES);
        match (resume, engine) {
            (Some(from), Some(engine)) => {
                out.resumes += 1;
                let wait = Duration::from_secs(1 << out.resumes.min(4));
                let id = run_id.to_string();
                out.task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    this.update(cx, |panel, cx| {
                        let still = panel
                            .outputs
                            .get(&id)
                            .is_some_and(|out| out.live && out.next_offset == Some(from));
                        if still {
                            panel.watch(id.clone(), from, engine, cx);
                        }
                    })
                    .ok();
                }));
            }
            _ => out.live = false,
        }
        cx.notify();
    }

    /// Read a run's output: its last page (`fromEnd`), or the page before
    /// what is held.
    fn read_page(
        &mut self,
        run_id: String,
        read: Read,
        engine: crate::state::EngineHandle,
        cx: &mut Context<Self>,
    ) {
        let (params, earlier) = match read {
            Read::End => (
                serde_json::json!({
                    "runId": run_id, "fromEnd": true, "limit": output::PAGE_BYTES,
                }),
                false,
            ),
            Read::At { offset, limit } => (
                serde_json::json!({ "runId": run_id, "offset": offset, "limit": limit }),
                true,
            ),
        };
        let params = self.params(params, cx);
        let at = self.params(serde_json::json!({ "runId": run_id }), cx);
        let id = run_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let client = engine.client();
            let mut result = client
                .call_as::<OutputPage>(methods::CLOUD_SANDBOX_OUTPUT, params)
                .await;
            // An older host reads from the start: ask for the end by offset.
            if !earlier
                && let Ok(page) = &result
                && page.missed_end(output::PAGE_BYTES)
            {
                let mut params = at;
                params["offset"] = page.length().saturating_sub(output::PAGE_BYTES).into();
                params["limit"] = output::PAGE_BYTES.into();
                result = client
                    .call_as::<OutputPage>(methods::CLOUD_SANDBOX_OUTPUT, params)
                    .await;
            }
            this.update(cx, |panel, cx| {
                let Some(out) = panel.outputs.get_mut(&id) else {
                    return;
                };
                out.loading = false;
                match result {
                    Ok(page) if earlier => {
                        out.buffer.prepend(&page.data, page.offset == 0);
                        out.earlier = (page.offset > 0).then_some(page.offset);
                    }
                    Ok(page) => {
                        out.start_at(page.offset);
                        out.buffer.push(&page.data);
                        out.scroll.scroll_to_bottom();
                    }
                    Err(error) => {
                        out.failed = Some(crate::user_error::rpc("read the output", &error).into());
                    }
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(out) = self.outputs.get_mut(&run_id) {
            out.loading = true;
            out.task = Some(task);
        }
    }

    fn read_earlier(&mut self, run_id: &str, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let Some(end) = self.outputs.get(run_id).and_then(|out| out.earlier) else {
            return;
        };
        let start = end.saturating_sub(output::PAGE_BYTES);
        self.read_page(
            run_id.to_string(),
            Read::At {
                offset: start,
                limit: end - start,
            },
            engine,
            cx,
        );
        cx.notify();
    }

    /// One watch item; true once the run ended (the stream is done).
    fn on_watch_item(&mut self, run_id: &str, item: WatchItem, cx: &mut Context<Self>) -> bool {
        let Some(out) = self.outputs.get_mut(run_id) else {
            return true;
        };
        out.loading = false;
        let done = match item {
            WatchItem::Output { data, next_offset } => {
                out.buffer.push(&data);
                out.next_offset = next_offset;
                out.resumes = 0;
                false
            }
            WatchItem::End { run } => {
                out.live = false;
                if let Some(slot) = self.runs.iter_mut().find(|r| r.id == run.id) {
                    *slot = run;
                } else {
                    self.runs.insert(0, run);
                }
                true
            }
        };
        if let Some(out) = self.outputs.get(run_id)
            && out.follow
        {
            out.scroll.scroll_to_bottom();
        }
        cx.notify();
        done
    }

    // ---- actions ----

    fn call(
        &mut self,
        key: &str,
        method: &'static str,
        extra: serde_json::Value,
        what: &'static str,
        cx: &mut Context<Self>,
    ) {
        if !self.busy.insert(key.to_string()) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.busy.remove(key);
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = self.params(extra, cx);
        let key = key.to_string();
        self.error = None;
        if method == methods::CLOUD_SANDBOX_PATCH {
            self.patch_error = None;
        }
        cx.notify();
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            this.update(cx, |panel, cx| {
                panel.busy.remove(&key);
                panel.confirm_delete = false;
                match result {
                    Ok(value) => {
                        if method == methods::CLOUD_SANDBOX_STOP_RUN
                            && let Ok(run) = serde_json::from_value::<SandboxRun>(value)
                            && let Some(slot) = panel.runs.iter_mut().find(|r| r.id == run.id)
                        {
                            *slot = run;
                        }
                    }
                    Err(error) => {
                        let message: SharedString = crate::user_error::rpc(what, &error).into();
                        if method == methods::CLOUD_SANDBOX_PATCH {
                            panel.patch_error = Some(message);
                        } else {
                            panel.error = Some(message);
                        }
                    }
                }
                panel.load_runs(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn stop_run(&mut self, run_id: String, cx: &mut Context<Self>) {
        self.call(
            &run_id.clone(),
            methods::CLOUD_SANDBOX_STOP_RUN,
            serde_json::json!({ "runId": run_id }),
            "stop the run",
            cx,
        );
    }

    fn release(&mut self, delete: bool, cx: &mut Context<Self>) {
        self.call(
            if delete { "delete" } else { "stop" },
            methods::CLOUD_SANDBOX_RELEASE,
            serde_json::json!({ "delete": delete }),
            if delete {
                "delete the sandbox"
            } else {
                "stop the sandbox"
            },
            cx,
        );
    }

    fn patch(&mut self, apply: bool, cx: &mut Context<Self>) {
        self.call(
            if apply { "apply" } else { "drop" },
            methods::CLOUD_SANDBOX_PATCH,
            serde_json::json!({ "action": if apply { "apply" } else { "drop" } }),
            if apply {
                "apply the changes"
            } else {
                "drop the changes"
            },
            cx,
        );
    }

    fn copy(&mut self, key: String, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(key);
        self.copy_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |panel, cx| {
                panel.copied = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    // ---- fixtures ----

    /// Fixtures: the host's runs, as `CloudSandboxRuns` would answer.
    pub fn fixture_runs(&mut self, reply: RunsReply, cx: &mut Context<Self>) {
        self.fixture = true;
        self.runs_task = None;
        self.hours_used = reply.hours_used;
        self.runs = reply.runs;
        self.load = Load::Ready;
        cx.notify();
    }

    /// Fixtures: the host answered with an error.
    pub fn fixture_failed(&mut self, message: &str, cx: &mut Context<Self>) {
        self.fixture = true;
        self.runs_task = None;
        self.load = Load::Failed(message.to_string().into());
        cx.notify();
    }

    /// Fixtures: open a run's output with `text`, live or not, scrolled up
    /// (not following) when `scrolled_up`.
    pub fn fixture_output(
        &mut self,
        run_id: &str,
        text: &str,
        live: bool,
        earlier: Option<u64>,
        scrolled_up: bool,
        cx: &mut Context<Self>,
    ) {
        self.fixture = true;
        self.expanded.insert(run_id.to_string());
        let mut out = RunOutput::new(0, live);
        out.loading = false;
        out.earlier = earlier;
        out.buffer.push(text);
        out.follow = !scrolled_up;
        if !scrolled_up {
            out.scroll.scroll_to_bottom();
        }
        self.outputs.insert(run_id.to_string(), out);
        cx.notify();
    }

    /// Fixtures: the held patch failed to apply.
    pub fn fixture_patch_error(&mut self, message: &str, cx: &mut Context<Self>) {
        self.patch_error = Some(message.to_string().into());
        cx.notify();
    }

    /// Fixtures: show (or not) the first-time explanation, and Delete's
    /// confirmation.
    pub fn fixture_flags(&mut self, explain: bool, confirm_delete: bool, cx: &mut Context<Self>) {
        self.explain = explain;
        self.confirm_delete = confirm_delete;
        cx.notify();
    }
}

// ── Rendering ───────────────────────────────────────────────────────────────

fn small(theme: &Theme) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(12.0))
        .line_height(crate::typography::ui_rems(16.0))
        .text_color(theme.text_muted)
}

fn label(theme: &Theme, text: &str) -> gpui::Div {
    div()
        .mt(px(18.0))
        .mb(px(6.0))
        .text_size(crate::typography::ui_rems(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .child(SharedString::from(text.to_string()))
}

fn button(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    tone: ActionTone,
    text: impl Into<SharedString>,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let accent = theme.accent;
    widgets::text_action(theme, tone, text)
        .id(id)
        .flex_none()
        .tab_index(0)
        .role(gpui::Role::Button)
        .focus_visible(move |s| s.border_2().border_color(accent).opacity(1.0))
        .when(!enabled, |el| el.opacity(0.5).cursor_default())
}

fn outcome_element(outcome: RunOutcome, key: SharedString, theme: &Theme) -> AnyElement {
    match outcome.label() {
        None => crate::loaders::ring_spinner(key, 12.0, theme.accent).into_any_element(),
        Some(text) => div()
            .flex_none()
            .h(px(18.0))
            .px(px(5.0))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .bg(match outcome {
                RunOutcome::Passed => theme.success.opacity(0.12),
                RunOutcome::Failed(_) | RunOutcome::TimedOut => theme.danger.opacity(0.12),
                _ => theme.wash(0.06),
            })
            .font_family(theme.font_mono.clone())
            .text_size(crate::typography::ui_rems(11.0))
            .text_color(match outcome {
                RunOutcome::Passed => theme.success,
                RunOutcome::Failed(_) | RunOutcome::TimedOut => theme.danger,
                _ => theme.text_muted,
            })
            .child(SharedString::from(text))
            .into_any_element(),
    }
}

/// A sandbox's state as a dot: accent while at work, green when ready,
/// red when it failed, faint asleep or deleted.
fn state_dot(sandbox: &SessionSandbox, theme: &Theme) -> gpui::Hsla {
    use SessionSandboxState as S;
    if model::is_running(sandbox) || model::is_transitional(sandbox.state) {
        return theme.accent;
    }
    match sandbox.state {
        S::Idle => theme.success,
        S::Error => theme.danger,
        _ => theme.text_faint,
    }
}

fn change_word(change: FileChange) -> &'static str {
    match change {
        FileChange::Added => "Added",
        FileChange::Modified => "Changed",
        FileChange::Deleted => "Deleted",
        FileChange::Mode => "Mode",
    }
}

impl SandboxPanel {
    /// The session's sandboxes, one compact button each: the first is
    /// "Sandbox", the others by name, each with its state dot.
    fn render_switcher(
        &mut self,
        session: &SessionSandbox,
        shown: Option<&str>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut row = div()
            .debug_selector(|| "sandbox-switcher".into())
            .mb(px(14.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(4.0));
        let accent = theme.accent;
        let hover = theme.wash(0.05);
        for sandbox in session.all() {
            let name = sandbox.name.clone();
            let label = name.clone().unwrap_or_else(|| "Sandbox".into());
            let key = name.clone().unwrap_or_else(|| "first".into());
            let selected = sandbox.name.as_deref() == shown;
            let selector = format!("sandbox-switch-{key}");
            row = row.child(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .flex_none()
                    .h(px(24.0))
                    .px(px(8.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(6.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(format!(
                        "{label}, {}",
                        model::state_words(sandbox.state)
                    )))
                    .tab_index(0)
                    .focus_visible(move |s| s.border_1().border_color(accent))
                    .when(selected, |el| {
                        el.bg(theme.wash(0.09))
                            .text_color(theme.text)
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .when(!selected, |el| {
                        el.text_color(theme.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.select(name.clone(), cx)),
                            )
                    })
                    .child(
                        div()
                            .flex_none()
                            .size(px(6.0))
                            .rounded_full()
                            .bg(state_dot(sandbox, theme)),
                    )
                    .child(SharedString::from(label)),
            );
        }
        // The record lists what fits it.
        if session.more_sandboxes > 0 {
            row = row.child(
                div()
                    .debug_selector(|| "sandbox-switch-more".into())
                    .flex_none()
                    .h(px(24.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_faint)
                    .child(SharedString::from(format!(
                        "{} more",
                        session.more_sandboxes
                    ))),
            );
        }
        row.into_any_element()
    }

    fn render_header(
        &mut self,
        record: &SessionSandbox,
        offline: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = record.state;
        let mut meta: Vec<String> = Vec::new();
        if let Some(size) = model::size_label(record.cores, record.memory_gb) {
            meta.push(size);
        }
        let seconds = self
            .hours_used
            .map(|hours| hours * 3600.0)
            .unwrap_or(record.seconds)
            .max(record.seconds);
        meta.extend(model::awake_total(seconds));
        let busy = |key: &str| self.busy.contains(key);
        let awake = model::is_awake(state) || state == SessionSandboxState::Creating;
        let deleted = state == SessionSandboxState::Deleted;
        let can_act = !offline && !busy("stop") && !busy("delete");
        let mut actions: Vec<AnyElement> = Vec::new();
        if deleted {
            // Gone: nothing to stop or delete. Its runs stay readable below.
        } else if awake && state != SessionSandboxState::Stopping {
            actions.push(
                button(
                    theme,
                    "sandbox-stop",
                    ActionTone::Filled,
                    if busy("stop") {
                        "Stopping\u{2026}"
                    } else {
                        "Stop sandbox"
                    },
                    can_act,
                )
                .debug_selector(|| "sandbox-stop".into())
                .when(can_act, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| this.release(false, cx)))
                })
                .into_any_element(),
            );
        }
        if deleted {
        } else if self.confirm_delete {
            actions.push(
                button(
                    theme,
                    "sandbox-delete-cancel",
                    ActionTone::Quiet,
                    "Cancel",
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.confirm_delete = false;
                    cx.notify();
                }))
                .into_any_element(),
            );
            actions.push(
                button(
                    theme,
                    "sandbox-delete-confirm",
                    ActionTone::Danger,
                    if busy("delete") {
                        "Deleting\u{2026}"
                    } else {
                        "Delete sandbox"
                    },
                    can_act,
                )
                .debug_selector(|| "sandbox-delete-confirm".into())
                .when(can_act, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| this.release(true, cx)))
                })
                .into_any_element(),
            );
        } else {
            actions.push(
                button(
                    theme,
                    "sandbox-delete",
                    ActionTone::QuietDanger,
                    "Delete\u{2026}",
                    can_act,
                )
                .debug_selector(|| "sandbox-delete".into())
                .when(can_act, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_delete = true;
                        cx.notify();
                    }))
                })
                .into_any_element(),
            );
        }
        let spinner = model::is_transitional(state) && !offline;
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(if spinner && state == SessionSandboxState::Running {
                        crate::loaders::wing_spinner_mono(
                            "sandbox-pane-wings",
                            2.5,
                            theme.accent,
                            cx.entity_id(),
                            cx,
                        )
                        .into_any_element()
                    } else if spinner {
                        crate::loaders::wing_spinner(
                            "sandbox-pane-wings",
                            2.5,
                            theme.glyph,
                            cx.entity_id(),
                            cx,
                        )
                        .into_any_element()
                    } else {
                        crate::icons::icon(crate::icons::SANDBOX)
                            .size(px(15.0))
                            .text_color(if state == SessionSandboxState::Error {
                                theme.danger
                            } else {
                                theme.text_muted
                            })
                            .into_any_element()
                    })
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(15.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(SharedString::from({
                                let noun = model::sandbox_label(record.name.as_deref());
                                if deleted {
                                    format!("{noun} deleted")
                                } else {
                                    format!("{noun} \u{b7} {}", model::state_words(state))
                                }
                            })),
                    ),
            )
            .child(small(theme).child(SharedString::from(meta.join(" \u{b7} "))))
            .when_some(
                record
                    .message
                    .clone()
                    .filter(|m| !m.trim().is_empty()),
                |el, message| {
                    el.child(
                        small(theme)
                            .text_color(if state == SessionSandboxState::Error {
                                theme.danger
                            } else {
                                theme.text_muted
                            })
                            .child(SharedString::from(message)),
                    )
                },
            )
            .when(offline, |el| {
                el.child(
                    small(theme)
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            crate::icons::icon(crate::icons::WIFI_OFF)
                                .size(px(12.0))
                                .text_color(theme.text_faint),
                        )
                        .child(SharedString::from(
                            "The computer this session runs on is offline. This is what it said last.",
                        )),
                )
            })
            .when(self.explain, |el| {
                el.child(small(theme).mt(px(4.0)).text_color(theme.text_faint).child(
                    "A separate machine this session’s agent uses to build and test. It stops by itself when idle.",
                ))
            })
            .when(self.confirm_delete && !deleted, |el| {
                el.child(small(theme).mt(px(4.0)).text_color(theme.text).child(
                    "Delete this sandbox? Its build caches are lost. The session’s files aren’t affected.",
                ))
            })
            .when(!actions.is_empty(), |el| {
                el.child(
                    div()
                        .mt(px(8.0))
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(actions),
                )
            })
            .into_any_element()
    }

    fn render_held(
        &mut self,
        record: &SessionSandbox,
        offline: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let held = record.held_patch.as_ref().filter(|p| !p.files.is_empty())?;
        let busy = self.busy.contains("apply") || self.busy.contains("drop");
        let enabled = !busy && !offline;
        // Why, as the host says it: its full run, else the record's summary.
        let (reason, safety) = match self.runs.iter().find(|run| run.id == held.run_id) {
            Some(run) => (
                model::held_reason(run.held_reason.as_deref()).map(str::to_owned),
                run.held_for_safety,
            ),
            None => model::held_view(record)
                .map(|view| (view.reason, view.safety))
                .unwrap_or_default(),
        };
        // Hosts before HC20 say no reason: the folder changing was the only
        // one then.
        let reason = reason.unwrap_or_else(|| {
            "The session’s folder changed while this run ran, so its changes were kept aside."
                .to_string()
        });
        let files = held.files.iter().take(50).map(|file: &ChangedFile| {
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_none()
                        .w(px(56.0))
                        .text_color(theme.text_faint)
                        .child(change_word(file.change)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(theme.font_mono.clone())
                        .text_color(theme.text)
                        .child(SharedString::from(file.path.clone())),
                )
                .into_any_element()
        });
        let more = held.count().saturating_sub(50);
        Some(
            div()
                .child(label(theme, "Changes not applied"))
                .child(
                    div()
                        .rounded(px(10.0))
                        .bg(widgets::block_fill(theme))
                        .p(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            small(theme)
                                .debug_selector(|| "sandbox-held-reason".into())
                                .when(safety, |el| el.text_color(theme.warning))
                                .child(SharedString::from(reason)),
                        )
                        .child(
                            small(theme)
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .children(files)
                                .when(more > 0, |el| {
                                    el.child(
                                        div()
                                            .text_color(theme.text_faint)
                                            .child(SharedString::from(format!("{more} more"))),
                                    )
                                }),
                        )
                        .when_some(self.patch_error.clone(), |el, error| {
                            el.child(small(theme).text_color(theme.danger).child(error))
                        })
                        .child(
                            div()
                                .mt(px(4.0))
                                .flex()
                                .flex_row()
                                .gap(px(6.0))
                                // Held for safety: Apply would refuse, so
                                // only Drop is offered.
                                .when(!safety, |el| {
                                    el.child(
                                        button(
                                            theme,
                                            "sandbox-patch-apply",
                                            ActionTone::Filled,
                                            if self.busy.contains("apply") {
                                                "Applying\u{2026}"
                                            } else {
                                                "Apply"
                                            },
                                            enabled,
                                        )
                                        .when(
                                            enabled,
                                            |el| {
                                                el.on_click(cx.listener(|this, _, _, cx| {
                                                    this.patch(true, cx)
                                                }))
                                            },
                                        ),
                                    )
                                })
                                .child(
                                    button(
                                        theme,
                                        "sandbox-patch-drop",
                                        if safety {
                                            ActionTone::Danger
                                        } else {
                                            ActionTone::QuietDanger
                                        },
                                        if self.busy.contains("drop") {
                                            "Dropping\u{2026}"
                                        } else {
                                            "Drop"
                                        },
                                        enabled,
                                    )
                                    .when(enabled, |el| {
                                        el.on_click(
                                            cx.listener(|this, _, _, cx| this.patch(false, cx)),
                                        )
                                    }),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_ports(
        &mut self,
        ports: &[SandboxPort],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if ports.is_empty() {
            return None;
        }
        let rows = ports.iter().enumerate().map(|(ix, port)| {
            let url = port.url.clone();
            let copy_url = port.url.clone();
            let key = format!("port-{}", port.port);
            let copied = self.copied.as_deref() == Some(key.as_str());
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_none()
                        .font_family(theme.font_mono.clone())
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text)
                        .child(SharedString::from(port.port.to_string())),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(port.url.clone())),
                )
                .child(
                    button(
                        theme,
                        ("sandbox-port-open", ix),
                        ActionTone::Quiet,
                        "Open",
                        true,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                )
                .child(
                    button(
                        theme,
                        ("sandbox-port-copy", ix),
                        ActionTone::Quiet,
                        if copied { "Copied" } else { "Copy" },
                        true,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy(key.clone(), copy_url.clone(), cx)
                    })),
                )
                .into_any_element()
        });
        Some(
            div()
                .child(label(theme, "Public link"))
                .child(
                    div()
                        .rounded(px(10.0))
                        .bg(widgets::block_fill(theme))
                        .px(px(12.0))
                        .py(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(rows)
                        .child(
                            small(theme).text_color(theme.text_faint).child(
                                "Anyone with the link can open it while the sandbox is awake.",
                            ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_output(&mut self, run_id: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(out) = self.outputs.get(run_id) else {
            return div().into_any_element();
        };
        let mono = theme.font_mono.clone();
        let text_color = theme.text.opacity(0.88);
        let wash = theme.selection;
        let key_prefix = format!("{}{run_id}-", self.selection_prefix);
        let lines = out.buffer.len();
        let id = run_id.to_string();
        let list = if out.buffer.is_empty() {
            div()
                .h(px(48.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_faint)
                .child(if out.loading {
                    SharedString::from("Reading the output\u{2026}")
                } else if let Some(error) = &out.failed {
                    error.clone()
                } else {
                    SharedString::from("No output yet.")
                })
                .into_any_element()
        } else {
            let list_id = SharedString::from(format!("sandbox-output-{run_id}"));
            let view = cx.entity().downgrade();
            let run_key = id.clone();
            let height = (lines as f32 * OUTPUT_LINE_HEIGHT + 12.0).min(OUTPUT_HEIGHT);
            let mono_line = mono.clone();
            div()
                .id(SharedString::from(format!("sandbox-output-box-{run_id}")))
                .h(px(height))
                .on_scroll_wheel(
                    cx.listener(move |this, event: &gpui::ScrollWheelEvent, _, cx| {
                        let up = event.delta.pixel_delta(px(OUTPUT_LINE_HEIGHT)).y > px(0.0);
                        if let Some(out) = this.outputs.get_mut(&run_key) {
                            if up {
                                out.follow = false;
                            } else if out.scroll.is_scrolled_to_end() == Some(true) {
                                out.follow = true;
                            }
                        }
                        cx.notify();
                    }),
                )
                .child(
                    uniform_list(list_id, lines, move |range, _, cx| {
                        let Some(view) = view.upgrade() else {
                            return Vec::new();
                        };
                        let panel = view.read(cx);
                        let Some(out) = panel.outputs.get(&id) else {
                            return Vec::new();
                        };
                        // Each line joins the window's selection, so output
                        // drags across lines and ⌘C copies it, as in the
                        // transcript's output blocks.
                        range
                            .map(|ix| {
                                let text = out.buffer.line(ix).unwrap_or_default();
                                let runs = vec![gpui::TextRun {
                                    len: text.len(),
                                    font: gpui::font(mono_line.clone()),
                                    color: text_color,
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                }];
                                div()
                                    .h(px(OUTPUT_LINE_HEIGHT))
                                    .px(px(10.0))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .child(crate::markdown::render::selectable_text_element(
                                        format!("{key_prefix}{ix}").into(),
                                        text,
                                        runs,
                                        wash,
                                    ))
                                    .into_any_element()
                            })
                            .collect()
                    })
                    .size_full()
                    .py(px(6.0))
                    .font_family(mono)
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(text_color)
                    .track_scroll(&out.scroll),
                )
                .into_any_element()
        };
        let mut tools: Vec<AnyElement> = Vec::new();
        let run_key = run_id.to_string();
        if out.earlier.is_some() && !out.live {
            let key = run_key.clone();
            tools.push(
                button(
                    theme,
                    SharedString::from(format!("sandbox-output-earlier-{run_id}")),
                    ActionTone::Quiet,
                    if out.loading {
                        "Reading\u{2026}"
                    } else {
                        "Show earlier output"
                    },
                    !out.loading,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.read_earlier(&key, cx)))
                .into_any_element(),
            );
        }
        if out.buffer.dropped > 0 {
            tools.push(
                small(theme)
                    .text_color(theme.text_faint)
                    .child(SharedString::from(format!(
                        "{} earlier lines not shown",
                        crate::cloud::group_number(out.buffer.dropped as f64)
                    )))
                    .into_any_element(),
            );
        }
        tools.push(div().flex_1().into_any_element());
        if !out.follow && !out.buffer.is_empty() {
            let key = run_key.clone();
            tools.push(
                button(
                    theme,
                    SharedString::from(format!("sandbox-output-end-{run_id}")),
                    ActionTone::Quiet,
                    "Jump to end",
                    true,
                )
                .debug_selector(|| "sandbox-output-end".into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(out) = this.outputs.get_mut(&key) {
                        out.follow = true;
                        out.scroll.scroll_to_bottom();
                    }
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        if !out.buffer.is_empty() {
            let key = format!("output-{run_id}");
            let copied = self.copied.as_deref() == Some(key.as_str());
            let text = out.buffer.text();
            tools.push(
                button(
                    theme,
                    SharedString::from(format!("sandbox-output-copy-{run_id}")),
                    ActionTone::Quiet,
                    if copied { "Copied" } else { "Copy" },
                    true,
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.copy(key.clone(), text.clone(), cx)),
                )
                .into_any_element(),
            );
        }
        div()
            .mt(px(8.0))
            .rounded(px(8.0))
            .bg(theme.wash(0.05))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(list)
            .child(
                div()
                    .px(px(6.0))
                    .py(px(4.0))
                    .border_t_1()
                    .border_color(widgets::row_divider(theme))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .children(tools),
            )
            .into_any_element()
    }

    fn render_run(
        &mut self,
        ix: usize,
        run: &RunRow,
        cores_now: Option<u32>,
        offline: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let outcome = run.outcome();
        let open = self.expanded.contains(&run.id);
        let mut meta: Vec<String> = Vec::new();
        if run.background {
            meta.push("Background".into());
        }
        meta.extend(run.changes());
        let notes = run.notes();
        if let (Some(then), Some(now)) = (run.cores, cores_now)
            && then != now
        {
            meta.push(model::cores_label(then));
        }
        if let Some(cwd) = run.cwd.as_ref().filter(|c| !c.is_empty()) {
            meta.push(format!("in {cwd}"));
        }
        let id = run.id.clone();
        let stop_id = run.id.clone();
        let stopping = self.busy.contains(&run.id);
        let live = outcome == RunOutcome::Running;
        let focused = self.focus.as_deref() == Some(run.id.as_str());
        div()
            .id(SharedString::from(format!("sandbox-run-{}", run.id)))
            .px(px(12.0))
            .py(px(10.0))
            .when(ix > 0, |el| {
                el.border_t_1().border_color(widgets::row_divider(theme))
            })
            .when(focused, |el| el.bg(theme.accent_wash.opacity(0.35)))
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(format!("sandbox-run-head-{}", run.id)))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .tab_index(0)
                    .aria_label(SharedString::from(format!(
                        "{}: {}",
                        run.command,
                        outcome.describe()
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.focus = None;
                        this.toggle(&id, cx)
                    }))
                    .child(
                        crate::icons::icon(if open {
                            crate::icons::ALT_ARROW_DOWN
                        } else {
                            crate::icons::ALT_ARROW_RIGHT
                        })
                        .size(px(12.0))
                        .flex_none()
                        .text_color(theme.text_faint),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_family(theme.font_mono.clone())
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text)
                            .child(SharedString::from(run.command.clone())),
                    )
                    .child(outcome_element(
                        outcome,
                        SharedString::from(format!("sandbox-run-spin-{}", run.id)),
                        theme,
                    ))
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(model::format_duration(
                                run.duration(now_ms),
                            ))),
                    )
                    .when(live && !offline, |el| {
                        el.child(
                            button(
                                theme,
                                SharedString::from(format!("sandbox-run-stop-{}", run.id)),
                                ActionTone::Quiet,
                                if stopping { "Stopping\u{2026}" } else { "Stop" },
                                !stopping,
                            )
                            .when(!stopping, |el| {
                                el.on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.stop_run(stop_id.clone(), cx)
                                }))
                            }),
                        )
                    }),
            )
            .when(!meta.is_empty(), |el| {
                el.child(
                    small(theme)
                        .pl(px(20.0))
                        .text_color(theme.text_faint)
                        .child(SharedString::from(meta.join(" \u{b7} "))),
                )
            })
            .children(notes.into_iter().map(|note| {
                small(theme)
                    .pl(px(20.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(note))
            }))
            .when(open, |el| el.child(self.render_output(&run.id, theme, cx)))
            .into_any_element()
    }
}

/// A run as a row shows it: from the host's list, or from the record's
/// summaries while the host can't be asked.
#[derive(Debug, Clone)]
struct RunRow {
    id: String,
    command: String,
    cwd: Option<String>,
    background: bool,
    started_at: i64,
    ended_at: Option<i64>,
    exit_code: Option<i32>,
    timed_out: bool,
    stopped: bool,
    duration_ms: Option<u64>,
    changed_files: u32,
    patch: Option<PatchOutcome>,
    cores: Option<u32>,
    held_reason: Option<String>,
    /// Only a full run (the host's list) knows these.
    executables: Vec<String>,
    stopped_leftovers: bool,
}

impl RunRow {
    /// "2 files changed · applied", or "Changes not brought back".
    fn changes(&self) -> Option<String> {
        model::run_changes(self.changed_files, self.patch, self.held_reason.as_deref())
    }

    /// The lines under its meta: why its changes aren't in the folder,
    /// what it made executable, leftovers it had stopped.
    fn notes(&self) -> Vec<String> {
        let mut notes: Vec<String> = Vec::new();
        notes.extend(model::kept_back_note(
            self.patch,
            self.held_reason.as_deref(),
        ));
        notes.extend(model::executables_note(&self.executables, 8));
        if self.stopped_leftovers {
            notes.push(model::LEFTOVERS_NOTE.to_string());
        }
        notes
    }

    fn outcome(&self) -> RunOutcome {
        RunOutcome::of(self.ended_at, self.exit_code, self.timed_out, self.stopped)
    }

    fn duration(&self, now_ms: i64) -> u64 {
        self.duration_ms.unwrap_or_else(|| {
            self.ended_at
                .unwrap_or(now_ms)
                .saturating_sub(self.started_at)
                .max(0) as u64
        })
    }
}

impl From<&SandboxRun> for RunRow {
    fn from(run: &SandboxRun) -> Self {
        Self {
            id: run.id.clone(),
            command: run.command.clone(),
            cwd: Some(run.cwd.clone()),
            background: run.background,
            started_at: run.started_at,
            ended_at: run.ended_at,
            exit_code: run.exit_code,
            timed_out: run.timed_out,
            stopped: run.stopped,
            duration_ms: run.duration_ms,
            changed_files: run.changed_files.len() as u32,
            patch: run.patch,
            cores: run.cores,
            held_reason: run.held_reason.clone(),
            executables: run.executables.clone(),
            stopped_leftovers: run.stopped_leftovers,
        }
    }
}

impl From<&halterio_proto::cloud_sandbox::SandboxRunSummary> for RunRow {
    fn from(run: &halterio_proto::cloud_sandbox::SandboxRunSummary) -> Self {
        Self {
            id: run.id.clone(),
            command: run.command.clone(),
            cwd: None,
            background: run.background,
            started_at: run.started_at,
            ended_at: run.ended_at,
            exit_code: run.exit_code,
            timed_out: run.timed_out,
            stopped: run.stopped,
            duration_ms: run.duration_ms,
            changed_files: run.changed_files,
            patch: run.patch,
            cores: run.cores,
            held_reason: run.held_reason.clone(),
            executables: Vec::new(),
            stopped_leftovers: false,
        }
    }
}

/// Live runs first, then newest first.
fn ordered(mut rows: Vec<RunRow>) -> Vec<RunRow> {
    rows.sort_by(|a, b| {
        let live = |r: &RunRow| r.ended_at.is_none();
        live(b)
            .cmp(&live(a))
            .then_with(|| b.started_at.cmp(&a.started_at))
    });
    rows
}

impl gpui::Render for SandboxPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let session = self.record(cx);
        let Some(record) = self.shown(cx) else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text_muted)
                .child("This session has no sandbox.")
                .into_any_element();
        };
        let offline = self.host(cx).is_some_and(|(_, online)| !online);
        let switcher = session
            .as_ref()
            .filter(|session| session.count() > 1)
            .map(|session| self.render_switcher(session, record.name.as_deref(), &theme, cx));
        let header = self.render_header(&record, offline, &theme, cx);
        let held = self.render_held(&record, offline, &theme, cx);
        // A stopped sandbox serves nothing: its links go with it (a newer
        // host drops them from the record too).
        let ports = if model::is_awake(record.state) {
            self.render_ports(&record.ports, &theme, cx)
        } else {
            None
        };
        let rows: Vec<RunRow> = if self.load == Load::Ready {
            self.runs.iter().map(RunRow::from).collect()
        } else {
            record.runs.iter().map(RunRow::from).collect()
        };
        let rows = ordered(rows);
        let mut column = div()
            .id("sandbox-pane")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .track_focus(&self.content_focus)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|panel, _, window, cx| window.focus(&panel.content_focus, cx)),
            )
            .on_key_down(|event: &gpui::KeyDownEvent, _, cx| {
                let keystroke = &event.keystroke;
                if keystroke.key == "c"
                    && (keystroke.modifiers.platform || keystroke.modifiers.control)
                    && !keystroke.modifiers.shift
                    && !keystroke.modifiers.alt
                    && let Some(text) = crate::markdown::selection::selected_text()
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    cx.stop_propagation();
                }
            })
            .p(px(16.0))
            .flex()
            .flex_col()
            // Paints first, so this frame's output lines register in order.
            .child(crate::markdown::render::selection_frame_reset_for(
                cx.entity_id().as_u64(),
            ))
            .children(switcher)
            .child(header)
            .when_some(self.error.clone(), |el, error| {
                el.child(
                    widgets::error_strip(&theme, error)
                        .id("sandbox-error")
                        .mt(px(10.0))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.error = None;
                            cx.notify();
                        })),
                )
            })
            .children(held)
            .children(ports)
            .child(label(&theme, "Runs"));
        if rows.is_empty() {
            column = column.child(small(&theme).text_color(theme.text_faint).child(
                match &self.load {
                    Load::Loading => "Reading runs\u{2026}".to_string(),
                    _ => "Nothing has run here yet.".to_string(),
                },
            ));
        } else {
            let mut list = div()
                .rounded(px(10.0))
                .bg(widgets::block_fill(&theme))
                .overflow_hidden()
                .flex()
                .flex_col();
            for (ix, row) in rows.iter().enumerate() {
                list = list.child(self.render_run(ix, row, record.cores, offline, &theme, cx));
            }
            column = column.child(list);
        }
        if let Load::Failed(error) = &self.load
            && !offline
        {
            column = column.child(
                small(&theme)
                    .mt(px(8.0))
                    .text_color(theme.text_faint)
                    .child(SharedString::from(format!(
                        "{error} The list is the session’s last record."
                    ))),
            );
        }
        column.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_from_end_read_an_older_host_answered_from_the_start_is_read_again() {
        let page = |json: serde_json::Value| serde_json::from_value::<OutputPage>(json).unwrap();
        // A host that knows `fromEnd`: the last bytes, where they start.
        let end = page(serde_json::json!({
            "data": "tail", "offset": 48_207, "nextOffset": 48_211, "total": 48_211,
            "outputBytes": 48_211, "done": true, "live": false,
        }));
        assert!(!end.missed_end(4));
        // An older one read from the start.
        let start = page(serde_json::json!({
            "data": "head", "offset": 0, "outputBytes": 48_211, "live": false,
        }));
        assert!(start.missed_end(4));
        assert_eq!(start.length(), 48_211);
        // A short output fits: from the start is its end.
        let short = page(serde_json::json!({"data": "ok\n", "offset": 0, "outputBytes": 3}));
        assert!(!short.missed_end(65_536));
    }

    #[test]
    fn watch_items_say_where_to_resume_when_the_host_does() {
        let item = |json: serde_json::Value| serde_json::from_value::<WatchItem>(json).unwrap();
        let WatchItem::Output { data, next_offset } = item(serde_json::json!({
            "event": "output", "data": "04:01:45\n", "offset": 0, "nextOffset": 9,
        })) else {
            panic!("not output");
        };
        assert_eq!((data.as_str(), next_offset), ("04:01:45\n", Some(9)));
        // A host before HC20 says no `nextOffset`: nothing to resume from.
        let WatchItem::Output { next_offset, .. } = item(serde_json::json!({
            "event": "output", "data": "x", "offset": 0,
        })) else {
            panic!("not output");
        };
        assert_eq!(next_offset, None);
        assert!(matches!(
            item(serde_json::json!({"event": "end", "run": {
                "id": "r-1", "command": "make", "startedAt": 1, "endedAt": 2,
                "executables": ["run.sh"], "stoppedLeftovers": true,
            }})),
            WatchItem::End { run } if run.executables == ["run.sh"] && run.stopped_leftovers
        ));
    }

    #[test]
    fn a_runs_notes_name_why_what_and_leftovers() {
        let run = SandboxRun {
            id: "r-1".into(),
            command: "make".into(),
            patch: Some(PatchOutcome::Held),
            held_reason: Some("The folder changed while it ran.".into()),
            executables: vec!["scripts/release.sh".into()],
            stopped_leftovers: true,
            ..Default::default()
        };
        assert_eq!(
            RunRow::from(&run).notes(),
            vec![
                "The folder changed while it ran.",
                "Made executable: scripts/release.sh",
                "Processes it left running were stopped.",
            ]
        );
        // A summary (the record) knows only the reason.
        assert_eq!(
            RunRow::from(&run.summary()).notes(),
            vec!["The folder changed while it ran."]
        );
    }
}
