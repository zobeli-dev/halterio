//! The `desktop` tool: agent-desktop, the CLI Halterio ships beside the engine
//! (`halterio_agent_desktop`), behind the rules of Computer Use.
//!
//! It runs on macOS, Windows and Linux, and is the only Computer Use on Linux.
//! It adds what app mode lacks: mapping a dense app with a shallow skeleton and
//! drilling into one region, searching for elements, waiting on UI state, and
//! moving windows.
//!
//! The rules are the same ones, enforced here on top of the CLI's own:
//!
//! - The user's switch, one call at a time and one agent holding Computer Use:
//!   [`ComputerUse::begin`]. Turning it off kills a running command and deletes
//!   the CLI's stored snapshots.
//! - No protected apps. An app is resolved through the inventory first, and if
//!   its name could mean a protected process the command never runs. Refs and
//!   window ids must be ones this agent was shown ([`agent_desktop::Session`]),
//!   and nothing from a protected app is ever shown, so neither can reach one.
//! - No password fields: an element's states are read before text moves.
//! - Physical input is asked for by name: `agent_desktop::plan` builds every
//!   argv, so nothing else can reach the user's pointer. A ref is checked like
//!   any other, and the CLI focuses its window and hit-tests it first. A bare
//!   point is checked here against what's under it.
//! - The clipboard and notifications need a second switch, off by default. A
//!   password on the clipboard needs a third, and protected apps' notifications
//!   are removed from results.
//!
//! The side pane follows along: [`super::desktop_preview`] keeps a picture of
//! the app in use, whether or not the agent asks for one.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use halterio_agent_desktop::{
    self as agent_desktop, App, Envelope, Kind, RunError, Sidecar, Target,
};
use serde_json::{Value, json};

#[cfg(target_os = "macos")]
use super::PermissionKind;
use super::action::Chord;
use super::apps::AppObservation;
use super::desktop_preview::Subject;
use super::protected::{self, TargetApp};
use super::{ComputerUse, ComputerUseError, system_chord};

/// The most text one result hands back; past this the agent narrows the query.
const MAX_TEXT_BYTES: usize = 256 * 1024;
const INVENTORY_LIMIT: Duration = Duration::from_secs(15);
const STATES_LIMIT: Duration = Duration::from_secs(10);
/// The longest one `batch` may run; later steps report that they didn't.
const BATCH_LIMIT: Duration = Duration::from_secs(120);

const MISSING: &str = "agent-desktop isn't installed with this copy of Halterio, so the desktop \
    tool can't run. Windows installs that updated themselves get it from the next installer; \
    development builds set HALTERIO_AGENT_DESKTOP. On macOS and Windows the app tools \
    (get_app_state and the others) still work.";

/// Where the CLI keeps its state: Halterio's data directory, not `~/.agent-desktop`,
/// so it goes with the app and shares nothing with a copy the user installed.
fn home() -> Option<PathBuf> {
    let var = |key: &str| std::env::var_os(key).filter(|value| !value.is_empty());
    let root = if let Some(dir) = var("HALTERIO_DATA_DIR") {
        PathBuf::from(dir)
    } else if cfg!(windows) {
        PathBuf::from(var("LOCALAPPDATA")?).join("Halterio")
    } else {
        PathBuf::from(var("HOME")?).join(".halterio")
    };
    Some(root.join("agent-desktop"))
}

/// The CLI this install ships, if it has one.
pub(super) fn locate() -> Option<Sidecar> {
    Sidecar::locate(home()?)
}

/// `app` as the protected list sees it: its bundle id, and its process name
/// (Windows has no bundle id, and the list names executables).
fn identities(app: &App) -> Vec<TargetApp> {
    let lower = app.name.to_ascii_lowercase();
    let bundle = app.bundle_id.as_deref().map(str::to_ascii_lowercase);
    let own = lower.starts_with("halterio")
        || bundle
            .as_deref()
            .is_some_and(|id| id.starts_with("dev.halterio."));
    let target = |id: Option<String>| TargetApp {
        name: app.name.clone(),
        id,
        own,
    };
    let mut all = vec![
        target(app.bundle_id.clone()),
        target(Some(app.name.clone())),
    ];
    if !lower.ends_with(".exe") {
        all.push(target(Some(format!("{}.exe", app.name))));
    }
    all
}

fn refusal(app: &App) -> Option<&'static str> {
    identities(app).iter().find_map(protected::refusal)
}

fn refuse(app: &App) -> Result<(), ComputerUseError> {
    match refusal(app) {
        Some(reason) => Err(ComputerUseError::Protected {
            app: app.name.clone(),
            reason,
        }),
        None => Ok(()),
    }
}

/// What a command that names no app reports as its app. The pane keeps showing
/// the app in use rather than this.
pub(super) const NO_APP: &str = "Desktop";

/// The result an agent reads: `data` or `error`, without the envelope's framing.
fn result_text(seen: &Envelope, data: Value) -> String {
    let body = if seen.ok() {
        json!({ "ok": true, "data": data })
    } else {
        json!({ "ok": false, "error": seen.0.get("error") })
    };
    body.to_string()
}

/// A PNG's size from its header.
pub(super) fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if png.len() < 24 || !png.starts_with(SIGNATURE) {
        return None;
    }
    let number = |at: usize| Some(u32::from_be_bytes(png[at..at + 4].try_into().ok()?));
    Some((number(16)?, number(20)?))
}

/// The image in a `screenshot` result.
pub(super) fn png_in(seen: &Envelope) -> Option<Vec<u8>> {
    let encoded = seen.data().get("data")?.as_str()?;
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()
}

/// Whether a `list-windows` entry's bounds hold a point.
fn covers(window: &Value, x: f64, y: f64) -> bool {
    let Some(bounds) = window.get("bounds") else {
        return false;
    };
    let field = |key: &str| bounds.get(key).and_then(Value::as_f64);
    let (Some(left), Some(top), Some(width), Some(height)) =
        (field("x"), field("y"), field("width"), field("height"))
    else {
        return false;
    };
    (left..left + width).contains(&x) && (top..top + height).contains(&y)
}

/// Take protected apps' notifications out of a result, wherever they sit:
/// their bodies hold what those apps keep to themselves, such as sign-in codes.
fn drop_protected_senders(data: &mut Value) {
    let protected = |item: &Value| {
        item.get("app_name")
            .and_then(Value::as_str)
            .is_some_and(|name| {
                refusal(&App {
                    name: name.to_string(),
                    bundle_id: Some(name.to_string()),
                    pid: 0,
                })
                .is_some()
            })
    };
    match data {
        Value::Array(items) => {
            items.retain(|item| !protected(item));
            items.iter_mut().for_each(drop_protected_senders);
        }
        Value::Object(object) => object.values_mut().for_each(drop_protected_senders),
        _ => {}
    }
}

/// One entry per app in the inventory: names and ids, marked when off limits.
fn app_list(apps: &[App], data: &Value) -> Value {
    let presentation = |app: &App| {
        data.get("apps")?
            .as_array()?
            .iter()
            .find(|entry| entry.get("pid").and_then(Value::as_i64) == Some(app.pid))?
            .get("presentation")
            .cloned()
    };
    let mut seen = std::collections::HashSet::new();
    let listed: Vec<Value> = apps
        .iter()
        .filter(|app| seen.insert((app.name.clone(), app.bundle_id.clone())))
        .map(|app| {
            let mut entry = json!({ "name": app.name });
            if let Some(id) = &app.bundle_id {
                entry["bundle_id"] = json!(id);
            }
            if let Some(presentation) = presentation(app) {
                entry["presentation"] = presentation;
            }
            if let Some(reason) = refusal(app) {
                entry["off_limits"] = json!(reason);
            }
            entry
        })
        .collect();
    json!({ "apps": listed })
}

impl ComputerUse {
    /// Add the `desktop` tool, where this install ships the CLI.
    pub fn with_agent_desktop(mut self, sidecar: Option<Sidecar>) -> Self {
        self.sidecar = sidecar.map(Arc::new);
        self
    }

    /// One `desktop` tool call. The result comes back in the shape of an app
    /// state, so the side pane, the RPC and the MCP layer treat both alike.
    pub fn desktop_tool(
        &self,
        caller: &str,
        request: Value,
    ) -> Result<AppObservation, ComputerUseError> {
        let batch = agent_desktop::steps(&request).map_err(ComputerUseError::Invalid)?;
        let plan = match batch {
            Some(_) => None,
            None => Some(agent_desktop::plan(request).map_err(ComputerUseError::Invalid)?),
        };
        let sidecar = self
            .sidecar
            .clone()
            .ok_or_else(|| ComputerUseError::Invalid(MISSING.into()))?;
        let _busy = self.begin(caller)?;
        let result = match (&plan, &batch) {
            (Some(plan), _) => self.run_desktop(caller, &sidecar, plan),
            (None, Some((steps, keep_going))) => {
                self.run_batch(caller, &sidecar, steps, *keep_going)
            }
            (None, None) => unreachable!("a request is a plan or a batch"),
        };
        let result = self.finish_app(result);
        self.preview.settle();
        result
    }

    /// Each step through every rule, in order. A refusal is a failed step.
    fn run_batch(
        &self,
        caller: &str,
        sidecar: &Arc<Sidecar>,
        steps: &[agent_desktop::Plan],
        keep_going: bool,
    ) -> Result<AppObservation, ComputerUseError> {
        let started = std::time::Instant::now();
        let mut results = Vec::with_capacity(steps.len());
        let mut last_app = None;
        let mut failed = false;
        for step in steps {
            if (failed && !keep_going) || started.elapsed() > BATCH_LIMIT {
                results.push(json!({ "command": step.command, "not_started": true }));
                continue;
            }
            let outcome = self.run_desktop(caller, sidecar, step);
            if matches!(outcome, Err(ComputerUseError::Stopped)) {
                return outcome;
            }
            results.push(match outcome {
                Ok(seen) => {
                    let body = serde_json::from_str(&seen.tree).unwrap_or(Value::Null);
                    failed |= body.get("ok").and_then(Value::as_bool) != Some(true);
                    if seen.app != NO_APP {
                        last_app = Some((seen.app, seen.id));
                    }
                    json!({ "command": step.command, "result": body })
                }
                Err(error) => {
                    failed = true;
                    json!({ "command": step.command, "refused": error.to_string() })
                }
            });
        }
        let tree = json!({ "ok": !failed, "data": { "steps": results } }).to_string();
        let (app, id) = last_app.unwrap_or((NO_APP.to_string(), None));
        Ok(AppObservation {
            action: Some(format!("batch of {}", steps.len())),
            id,
            image: None,
            png: None,
            app,
            window_title: None,
            tree,
            changed: None,
            note: String::new(),
        })
    }

    /// Whether input at a screen point would reach a protected app.
    fn check_point(&self, sidecar: &Sidecar, x: f64, y: f64) -> Result<(), ComputerUseError> {
        if let Some(app) = self.desktop.target_at(x, y) {
            return match protected::refusal(&app) {
                Some(reason) => Err(ComputerUseError::Protected {
                    app: app.name,
                    reason,
                }),
                None => Ok(()),
            };
        }
        // No stacking order here, so any protected window at the point counts.
        let (apps, _) = self.inventory(sidecar)?;
        let seen = self.sidecar_run(sidecar, &["list-windows".to_string()], INVENTORY_LIMIT)?;
        if !seen.ok() {
            return Err(ComputerUseError::Platform(format!(
                "agent-desktop could not list windows to check that point: {}",
                seen.0
            )));
        }
        let owners: std::collections::HashMap<String, App> =
            agent_desktop::windows_in(seen.data(), &apps)
                .into_iter()
                .collect();
        for window in seen.data().as_array().into_iter().flatten() {
            let owner = window
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| owners.get(id));
            if let Some(owner) = owner
                && covers(window, x, y)
            {
                refuse(owner)?;
            }
        }
        Ok(())
    }

    fn sidecar_run(
        &self,
        sidecar: &Sidecar,
        argv: &[String],
        limit: Duration,
    ) -> Result<Envelope, ComputerUseError> {
        sidecar
            .run(argv, limit, &|| !self.enabled())
            .map_err(|error| match error {
                RunError::Stopped => ComputerUseError::Stopped,
                other => ComputerUseError::Platform(other.to_string()),
            })
    }

    fn inventory(&self, sidecar: &Sidecar) -> Result<(Vec<App>, Envelope), ComputerUseError> {
        let seen = self.sidecar_run(sidecar, &["list-apps".to_string()], INVENTORY_LIMIT)?;
        if !seen.ok() {
            return Err(ComputerUseError::Platform(format!(
                "agent-desktop could not list apps: {}",
                seen.0
            )));
        }
        Ok((agent_desktop::apps_in(seen.data()), seen))
    }

    /// The app `query` means, once nothing it could mean is protected.
    fn resolve(&self, sidecar: &Sidecar, query: &str) -> Result<App, ComputerUseError> {
        let (apps, _) = self.inventory(sidecar)?;
        let matches = agent_desktop::matching(&apps, query);
        for app in &matches {
            refuse(app)?;
        }
        matches.first().map(|app| (*app).clone()).ok_or_else(|| {
            ComputerUseError::Invalid(format!(
                "{query} isn't running. See `list-apps`, or `launch` it first."
            ))
        })
    }

    fn run_desktop(
        &self,
        caller: &str,
        sidecar: &Arc<Sidecar>,
        plan: &agent_desktop::Plan,
    ) -> Result<AppObservation, ComputerUseError> {
        if plan.personal && !self.personal_data.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ComputerUseError::PersonalDataOff);
        }
        if let Some(name) = &plan.named_app {
            refuse(&App {
                name: name.clone(),
                bundle_id: Some(name.clone()),
                pid: 0,
            })?;
        }
        if plan.command == "clipboard-get"
            && !self
                .clipboard_secrets
                .load(std::sync::atomic::Ordering::SeqCst)
            && self.desktop.clipboard_concealed()
        {
            return Err(ComputerUseError::Invalid(
                "The clipboard holds a password. Agents can read it only if the user turns on \
                 Copied passwords in Settings → Computer Use. Ask them to, or to copy something \
                 else. Nothing was read."
                    .into(),
            ));
        }
        if plan.command == "list-apps" {
            let (apps, seen) = self.inventory(sidecar)?;
            let tree = result_text(&seen, app_list(&apps, seen.data()));
            return Ok(observation(plan, None, tree, None));
        }
        if plan.command == "list-windows" {
            let seen = self.list_windows(sidecar, plan)?;
            if let Target::App(query) = &plan.target
                && let Ok(app) = self.resolve(sidecar, query)
            {
                self.preview.follow(
                    sidecar,
                    Subject {
                        caller: caller.to_string(),
                        app,
                        window: None,
                    },
                    Duration::ZERO,
                );
            }
            return Ok(seen);
        }
        let app = match &plan.target {
            Target::Nothing => None,
            Target::App(query) if plan.command == "launch" => {
                // Not running yet, so only its id can be checked here; once it
                // is, every other command refuses a protected app as usual.
                let named = App {
                    name: query.clone(),
                    bundle_id: Some(query.clone()),
                    pid: 0,
                };
                refuse(&named)?;
                if self
                    .hidden_desktop
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    // This tool only knows the user's desktop.
                    return Err(ComputerUseError::Invalid(format!(
                        "The user wants the apps you open on your hidden desktop, and `launch` \
                         would open {query} in front of them. Open it with get_app_state, and \
                         use the app tools for it. Nothing was started."
                    )));
                }
                Some(named)
            }
            Target::App(query) => Some(self.resolve(sidecar, query)?),
            Target::Window(id) => {
                let state = self.state.lock().unwrap();
                Some(state.desktop.window(id).cloned().ok_or_else(|| {
                    ComputerUseError::Invalid(format!(
                        "{id} isn't a window `list-windows` showed you. List windows again."
                    ))
                })?)
            }
            Target::Element(element) => {
                let state = self.state.lock().unwrap();
                Some(state.desktop.element(element).cloned().ok_or_else(|| {
                    ComputerUseError::Invalid(format!(
                        "{element} isn't from a snapshot you took, or it has expired. Take a \
                         new snapshot and use its refs."
                    ))
                })?)
            }
        };
        if let Some(element) = &plan.also {
            let state = self.state.lock().unwrap();
            if state.desktop.element(element).is_none() {
                return Err(ComputerUseError::Invalid(format!(
                    "{element} isn't from a snapshot you took, or it has expired. Take a new \
                     snapshot and use its refs."
                )));
            }
        }
        for (x, y) in &plan.points {
            self.check_point(sidecar, *x, *y)?;
        }
        if let Some(key) = &plan.key {
            let chord = Chord::parse(key).map_err(ComputerUseError::Invalid)?;
            if system_chord(&chord) {
                return Err(ComputerUseError::Invalid(format!(
                    "{} is a system shortcut, which leaves the app. Nothing was sent.",
                    chord.label
                )));
            }
        }
        let moves_text = plan.key.is_some() || (plan.touches_text && plan.kind == Kind::Act);
        if moves_text && self.desktop.secure_input() {
            return Err(ComputerUseError::SecureInput);
        }
        if plan.touches_text
            && let Target::Element(element) = &plan.target
        {
            let argv = [
                "get".to_string(),
                element.clone(),
                "--property=states".into(),
            ];
            let states = self.sidecar_run(sidecar, &argv, STATES_LIMIT)?;
            if !states.ok() {
                // A stale ref, usually: the agent recovers from this result.
                let tree = result_text(&states, Value::Null);
                return Ok(observation(plan, app.as_ref(), tree, None));
            }
            if states.data().to_string().contains("\"secure\"") {
                return Err(ComputerUseError::Invalid(format!(
                    "{element} is a password field. Agents never read or fill those: ask the \
                     user to enter it."
                )));
            }
        }
        let launching = plan.command == "launch";
        let follow = |app: &App, limit: Duration| {
            let window = match &plan.target {
                Target::Window(id) => Some(id.clone()),
                _ => None,
            };
            let subject = Subject {
                caller: caller.to_string(),
                app: app.clone(),
                window,
            };
            self.preview.follow(sidecar, subject, limit);
        };
        if let Some(app) = app.as_ref().filter(|_| !launching) {
            follow(app, plan.limit);
        }
        let seen = self.sidecar_run(sidecar, &plan.argv, plan.limit)?;
        // A launch names something that wasn't running, so it hasn't been
        // through the inventory; the pane waits until it has.
        if let (true, Target::App(query)) = (launching && seen.ok(), &plan.target)
            && let Ok(launched) = self.resolve(sidecar, query)
        {
            follow(&launched, Duration::ZERO);
        }
        #[cfg(target_os = "macos")]
        if seen.error_code() == Some("PERM_DENIED") {
            return Err(ComputerUseError::Permission(
                if plan.command == "screenshot" {
                    PermissionKind::ScreenRecording
                } else {
                    PermissionKind::Accessibility
                },
            ));
        }
        if let Some(app) = &app {
            self.state
                .lock()
                .unwrap()
                .desktop
                .record_refs(app, seen.data());
        }
        if plan.command == "screenshot" {
            return screenshot(plan, app.as_ref(), &seen);
        }
        let mut data = seen.data().clone();
        if plan.personal {
            drop_protected_senders(&mut data);
        }
        let tree = result_text(&seen, data);
        if tree.len() > MAX_TEXT_BYTES {
            return Err(ComputerUseError::Invalid(format!(
                "That result is {} KB. Map the app with `skeleton: true`, then pass one of its \
                 refs as `root`.",
                tree.len() / 1024
            )));
        }
        Ok(observation(plan, app.as_ref(), tree, None))
    }

    /// Windows, titles included, of the apps an agent may use.
    fn list_windows(
        &self,
        sidecar: &Sidecar,
        plan: &agent_desktop::Plan,
    ) -> Result<AppObservation, ComputerUseError> {
        let query = match &plan.target {
            Target::App(query) => Some(query.as_str()),
            _ => None,
        };
        let (apps, _) = self.inventory(sidecar)?;
        if let Some(query) = query {
            for app in agent_desktop::matching(&apps, query) {
                refuse(app)?;
            }
        }
        let seen = self.sidecar_run(sidecar, &plan.argv, plan.limit)?;
        if !seen.ok() {
            return Ok(observation(
                plan,
                None,
                result_text(&seen, Value::Null),
                None,
            ));
        }
        let owners: std::collections::HashMap<String, App> =
            agent_desktop::windows_in(seen.data(), &apps)
                .into_iter()
                .collect();
        let visible = |window: &Value| {
            let owner = window
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| owners.get(id));
            owner.is_some_and(|owner| {
                refusal(owner).is_none()
                    && query.is_none_or(|query| {
                        owner.name.eq_ignore_ascii_case(query)
                            || owner
                                .bundle_id
                                .as_deref()
                                .is_some_and(|id| id.eq_ignore_ascii_case(query))
                    })
            })
        };
        let windows: Vec<Value> = seen
            .data()
            .as_array()
            .map(|all| {
                all.iter()
                    .filter(|window| visible(window))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        {
            let mut state = self.state.lock().unwrap();
            for window in &windows {
                if let Some((id, owner)) = window
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| Some((id.to_string(), owners.get(id)?.clone())))
                {
                    state.desktop.record_window(id, owner);
                }
            }
        }
        let tree = result_text(&seen, Value::Array(windows));
        Ok(observation(plan, None, tree, None))
    }
}

fn screenshot(
    plan: &agent_desktop::Plan,
    app: Option<&App>,
    seen: &Envelope,
) -> Result<AppObservation, ComputerUseError> {
    if !seen.ok() {
        return Ok(observation(plan, app, result_text(seen, Value::Null), None));
    }
    let png = png_in(seen)
        .ok_or_else(|| ComputerUseError::Platform("the screenshot had no image".into()))?;
    let mut data = seen.data().clone();
    if let Some(object) = data.as_object_mut() {
        object.remove("data");
    }
    let tree = result_text(seen, data);
    Ok(observation(plan, app, tree, Some(png)))
}

fn observation(
    plan: &agent_desktop::Plan,
    app: Option<&App>,
    tree: String,
    png: Option<Vec<u8>>,
) -> AppObservation {
    let name = app.map_or(NO_APP, |app| app.name.as_str()).to_string();
    AppObservation {
        action: Some(match app {
            Some(app) => format!("{} in {}", plan.command, app.name),
            None => plan.command.clone(),
        }),
        id: app.and_then(|app| app.bundle_id.clone()),
        image: png.as_deref().and_then(png_size),
        png,
        app: name,
        window_title: None,
        tree,
        changed: None,
        note: String::new(),
    }
}
