//! What agents may ask of agent-desktop, as typed requests turned into argv.
//!
//! Every plan says what it reaches, so the engine can check it: its [`Target`],
//! `also` for a second ref, `points` for coordinates, `named_app` for an app
//! that isn't a target, `physical` for the user's real pointer and `personal`
//! for the clipboard and notifications.
//!
//! Left out on purpose:
//!
//! - Shell surfaces (`open-system-surface`, Spotlight, the Dock, the Start
//!   menu). They reach every app, so they're a way round the protected list.
//! - Anything taking a path or a process (`--screenshot`, `--trace`, `session`,
//!   `trace`, `launch --arg/--env/--cwd/--cdp`, `clipboard-get --out`,
//!   `clipboard-set --image/--file-url`, `permissions --request/--guide`).
//! - `--force`, which ends a process or sends shortcuts the CLI flags as
//!   dangerous.
//! - `key-down`, `key-up`, `mouse-down`, `mouse-up`: the CLI reserves them and
//!   fails closed.
//!
//! `batch` is not the CLI's: the engine runs each step through its own plan
//! ([`crate::steps`]), so every step meets every rule.
//!
//! A command with no target would act on the focused app, which may be a
//! terminal or a password manager, so every command names its target.

use std::time::Duration;

use serde_json::{Map, Value};

/// The longest a single command may wait on the UI.
pub const MAX_WAIT_MS: u64 = 30_000;
/// Time past a command's own timeout before the process is killed.
const GRACE: Duration = Duration::from_secs(10);
/// A command with no timeout of its own.
const DEFAULT_LIMIT: Duration = Duration::from_secs(45);

const SURFACES: [&str; 7] = [
    "window", "focused", "menu", "menubar", "sheet", "popover", "alert",
];
const GET_PROPERTIES: [&str; 6] = ["text", "value", "title", "bounds", "role", "states"];
const IS_PROPERTIES: [&str; 6] = [
    "visible", "enabled", "checked", "focused", "expanded", "selected",
];
const WAIT_PREDICATES: [&str; 5] = ["exists", "enabled", "visible", "actionable", "value"];
const DIRECTIONS: [&str; 4] = ["up", "down", "left", "right"];
const WAIT_ACTIONS: [&str; 4] = ["click", "type", "set-value", "clear"];
const WAIT_EVENTS: [&str; 7] = [
    "window-opened",
    "window-closed",
    "app-launched",
    "app-terminated",
    "focus-changed",
    "surface-appeared",
    "surface-dismissed",
];
const BUTTONS: [&str; 3] = ["left", "right", "middle"];
const MODIFIERS: [&str; 5] = ["shift", "meta", "cmd", "ctrl", "alt"];
const CLIPBOARD_FORMATS: [&str; 2] = ["text", "file-urls"];
const MAX_CLICKS: u64 = 3;
/// The most steps one `batch` may hold.
pub const MAX_STEPS: usize = 32;

/// What a command acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Nothing in any app: status, the inventories, a plain pause.
    Nothing,
    /// An app by name or bundle id.
    App(String),
    /// A window id from `list-windows`.
    Window(String),
    /// An element ref from a snapshot.
    Element(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Look,
    Act,
}

/// A checked request, ready for the engine's rules and then the CLI.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub command: String,
    pub argv: Vec<String>,
    pub target: Target,
    pub kind: Kind,
    /// Reads or writes an element's text, so never on a password field.
    pub touches_text: bool,
    /// The chord a `press` sends.
    pub key: Option<String>,
    /// How long the process may run.
    pub limit: Duration,
    /// A second ref the command touches: the far end of a drag.
    pub also: Option<String>,
    /// Screen points input lands on, in `list-windows` coordinates.
    pub points: Vec<(f64, f64)>,
    /// An app the command names without targeting it: a notification's sender.
    pub named_app: Option<String>,
    /// Uses the user's real pointer or brings a surface forward.
    pub physical: bool,
    /// Reads or changes the clipboard or notifications.
    pub personal: bool,
}

/// What one tool call asks for, built up as the command is read.
#[derive(Default)]
struct Reach {
    also: Option<String>,
    points: Vec<(f64, f64)>,
    named_app: Option<String>,
    physical: bool,
    personal: bool,
}

/// The tool's fields; anything not consumed is an error, so a mistyped or
/// misplaced field is reported instead of ignored.
struct Fields(Map<String, Value>);

impl Fields {
    fn string(&mut self, key: &str) -> Result<Option<String>, String> {
        match self.0.remove(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if text.trim().is_empty() => Err(format!("`{key}` is empty")),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(Value::Number(number)) => Ok(Some(number.to_string())),
            Some(Value::Bool(flag)) => Ok(Some(flag.to_string())),
            Some(other) => Err(format!("`{key}` is a string, not {other}")),
        }
    }

    fn required(&mut self, key: &str) -> Result<String, String> {
        self.string(key)?.ok_or_else(|| format!("needs `{key}`"))
    }

    /// Text typed or set verbatim: spaces and an empty string are meaningful.
    fn text(&mut self, key: &str) -> Result<String, String> {
        match self.0.remove(key) {
            Some(Value::String(text)) => Ok(text),
            Some(Value::Number(number)) => Ok(number.to_string()),
            Some(Value::Bool(flag)) => Ok(flag.to_string()),
            _ => Err(format!("needs `{key}`")),
        }
    }

    fn flag(&mut self, key: &str) -> Result<bool, String> {
        match self.0.remove(key) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(flag)) => Ok(flag),
            Some(other) => Err(format!("`{key}` is true or false, not {other}")),
        }
    }

    fn integer(&mut self, key: &str, max: u64) -> Result<Option<u64>, String> {
        let parsed = match self.0.remove(key) {
            None | Some(Value::Null) => return Ok(None),
            Some(Value::Number(number)) => number.as_u64(),
            Some(Value::String(text)) => text.trim().parse().ok(),
            _ => None,
        };
        match parsed {
            Some(value) if value <= max => Ok(Some(value)),
            _ => Err(format!("`{key}` is a whole number up to {max}")),
        }
    }

    fn number(&mut self, key: &str) -> Result<f64, String> {
        let parsed = match self.0.remove(key) {
            Some(Value::Number(number)) => number.as_f64(),
            _ => None,
        };
        parsed
            .filter(|value| value.is_finite())
            .ok_or_else(|| format!("needs `{key}`, a number"))
    }

    fn optional_number(&mut self, key: &str) -> Result<Option<f64>, String> {
        if matches!(self.0.get(key), None | Some(Value::Null)) {
            self.0.remove(key);
            return Ok(None);
        }
        self.number(key).map(Some)
    }

    /// `key` as text, each entry one of `allowed` when that's given.
    fn list(&mut self, key: &str, allowed: Option<&[&str]>) -> Result<Vec<String>, String> {
        let items = match self.0.remove(key) {
            None | Some(Value::Null) => return Ok(Vec::new()),
            Some(Value::Array(items)) => items,
            Some(other) => vec![other],
        };
        items
            .into_iter()
            .map(|item| match item {
                Value::String(text) if allowed.is_none_or(|a| a.contains(&text.as_str())) => {
                    Ok(text)
                }
                _ => Err(match allowed {
                    Some(allowed) => format!("`{key}` holds {}", allowed.join(", ")),
                    None => format!("`{key}` is a list of strings"),
                }),
            })
            .collect()
    }

    fn point(&mut self, x: &str, y: &str) -> Result<(f64, f64), String> {
        Ok((self.number(x)?, self.number(y)?))
    }

    fn element(&mut self, key: &str) -> Result<Option<String>, String> {
        let Some(element) = self.string(key)? else {
            return Ok(None);
        };
        if is_ref(&element) {
            Ok(Some(element))
        } else {
            Err(format!(
                "`{key}` is an element ref from a snapshot, such as @s8f3k2p9:e1, not `{element}`"
            ))
        }
    }

    fn one_of(&mut self, key: &str, allowed: &[&str]) -> Result<Option<String>, String> {
        match self.string(key)? {
            Some(value) if !allowed.contains(&value.as_str()) => {
                Err(format!("`{key}` is one of {}", allowed.join(", ")))
            }
            value => Ok(value),
        }
    }

    fn done(self, command: &str) -> Result<(), String> {
        match self.0.keys().next() {
            Some(key) => Err(format!("`{command}` does not take `{key}`")),
            None => Ok(()),
        }
    }
}

/// `@<snapshot>:e<n>`. Refs are looked up in what the agent has seen, so this
/// only keeps a malformed value out of argv.
fn is_ref(value: &str) -> bool {
    value.strip_prefix('@').is_some_and(|rest| {
        rest.contains(':')
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_'))
    })
}

/// `--app`/`--window-id`, exactly one of them.
fn scope(fields: &mut Fields, argv: &mut Vec<String>, command: &str) -> Result<Target, String> {
    match (fields.string("app")?, fields.string("window_id")?) {
        (Some(app), None) => {
            argv.push(format!("--app={app}"));
            Ok(Target::App(app))
        }
        (None, Some(window)) => {
            argv.push(format!("--window-id={window}"));
            Ok(Target::Window(window))
        }
        (None, None) => Err(format!(
            "`{command}` needs `app` or `window_id`: it never falls back to whichever app is \
             focused"
        )),
        (Some(_), Some(_)) => Err(format!("`{command}` takes `app` or `window_id`, not both")),
    }
}

/// `--root` when given, otherwise the app or window scope.
fn root_or_scope(
    fields: &mut Fields,
    argv: &mut Vec<String>,
    command: &str,
) -> Result<Target, String> {
    match fields.element("root")? {
        Some(root) => {
            if fields.0.contains_key("app") || fields.0.contains_key("window_id") {
                return Err(format!(
                    "`{command}` with `root` takes no `app` or `window_id`: the ref says where"
                ));
            }
            argv.push(format!("--root={root}"));
            Ok(Target::Element(root))
        }
        None => scope(fields, argv, command),
    }
}

fn surface(fields: &mut Fields, argv: &mut Vec<String>) -> Result<(), String> {
    if let Some(surface) = fields.one_of("surface", &SURFACES)? {
        argv.push(format!("--surface={surface}"));
    }
    Ok(())
}

/// `--timeout-ms` for ref actions and observation, and the process limit.
fn timeout(fields: &mut Fields, argv: &mut Vec<String>, flag: &str) -> Result<Duration, String> {
    Ok(match fields.integer("timeout_ms", MAX_WAIT_MS)? {
        Some(ms) => {
            argv.push(format!("{flag}={ms}"));
            Duration::from_millis(ms) + GRACE
        }
        None => DEFAULT_LIMIT,
    })
}

/// `--wait-for`/`--wait-for-gone`: hold the result until the UI shows the
/// change, as `role:text`. The wait adds to the process's limit.
fn wait_for(
    fields: &mut Fields,
    argv: &mut Vec<String>,
    limit: &mut Duration,
) -> Result<(), String> {
    let appear = fields.string("wait_for")?;
    let gone = fields.string("wait_for_gone")?;
    let ms = fields.integer("wait_timeout_ms", MAX_WAIT_MS)?;
    if appear.is_none() && gone.is_none() {
        return match ms {
            Some(_) => Err("`wait_timeout_ms` needs `wait_for` or `wait_for_gone`".into()),
            None => Ok(()),
        };
    }
    let ms = ms.unwrap_or(10_000);
    if let Some(selector) = appear {
        argv.push(format!("--wait-for={selector}"));
    }
    if let Some(selector) = gone {
        argv.push(format!("--wait-for-gone={selector}"));
    }
    argv.push(format!("--wait-timeout={ms}"));
    *limit += Duration::from_millis(ms);
    Ok(())
}

fn at(x: f64, y: f64) -> String {
    format!("{x},{y}")
}

/// One end of a drag: a ref or a point. Returns the ref.
fn endpoint(
    fields: &mut Fields,
    argv: &mut Vec<String>,
    reach: &mut Reach,
    end: &str,
) -> Result<Option<String>, String> {
    let (x, y) = (format!("{end}_x"), format!("{end}_y"));
    if let Some(element) = fields.element(end)? {
        argv.push(format!("--{end}={element}"));
        return Ok(Some(element));
    }
    let (px, py) = fields.point(&x, &y).map_err(|_| {
        format!("`drag` needs `{end}`, a ref, or `{x}` and `{y}`, a point on the screen")
    })?;
    argv.push(format!("--{end}-xy={}", at(px, py)));
    reach.points.push((px, py));
    Ok(None)
}

/// `--modifiers`, one flag per key.
fn modifiers(fields: &mut Fields, argv: &mut Vec<String>) -> Result<(), String> {
    for modifier in fields.list("modifiers", Some(&MODIFIERS))? {
        argv.push(format!("--modifiers={modifier}"));
    }
    Ok(())
}

/// A notification's 1-based position, and the sender it must still be: they
/// reorder, and the CLI presses nothing if the row no longer matches.
fn notification(
    fields: &mut Fields,
    argv: &mut Vec<String>,
    reach: &mut Reach,
) -> Result<(), String> {
    let index = fields
        .integer("index", 10_000)?
        .filter(|index| *index > 0)
        .ok_or("needs `index`, from list-notifications")?;
    let sender = fields.required("expected_app")?;
    argv.push(index.to_string());
    argv.push(format!("--expected-app={sender}"));
    reach.named_app = Some(sender);
    Ok(())
}

/// Turn one tool call into a plan, or say why it can't run.
pub fn plan(request: Value) -> Result<Plan, String> {
    let Value::Object(fields) = request else {
        return Err("the request is an object with a `command`".into());
    };
    let mut fields = Fields(fields);
    let command = fields.required("command")?;
    let mut argv = vec![command.clone()];
    let mut key = None;
    let mut touches_text = false;
    let mut limit = DEFAULT_LIMIT;
    let mut reach = Reach::default();
    let (target, kind) = match command.as_str() {
        "status" | "list-apps" | "list-displays" | "version" | "permissions" => {
            (Target::Nothing, Kind::Look)
        }
        "skills" => {
            skills(&mut fields, &mut argv)?;
            (Target::Nothing, Kind::Look)
        }
        "list-windows" => {
            // The engine filters by app itself: this is the one inventory that
            // shows window titles, so it always sees every owner.
            let target = fields.string("app")?.map_or(Target::Nothing, Target::App);
            (target, Kind::Look)
        }
        "list-surfaces" => {
            let app = fields.required("app")?;
            argv.push(format!("--app={app}"));
            (Target::App(app), Kind::Look)
        }
        "snapshot" => {
            let target = root_or_scope(&mut fields, &mut argv, &command)?;
            surface(&mut fields, &mut argv)?;
            if !fields.flag("all")? {
                argv.push("--interactive-only".into());
            }
            argv.push("--compact".into());
            if fields.flag("skeleton")? {
                argv.push("--skeleton".into());
            }
            if fields.flag("include_bounds")? {
                argv.push("--include-bounds".into());
            }
            if fields.flag("force_electron_a11y")? {
                argv.push("--force-electron-a11y".into());
            }
            if let Some(depth) = fields.integer("max_depth", 50)? {
                argv.push(format!("--max-depth={depth}"));
            }
            limit = timeout(&mut fields, &mut argv, "--timeout-ms")?;
            wait_for(&mut fields, &mut argv, &mut limit)?;
            (target, Kind::Look)
        }
        "find" => {
            let target = root_or_scope(&mut fields, &mut argv, &command)?;
            surface(&mut fields, &mut argv)?;
            let mut criteria = 0;
            for (field, flag) in [
                ("role", "--role"),
                ("name", "--name"),
                ("value", "--value"),
                ("text", "--text"),
                ("description", "--description"),
                ("native_id", "--native-id"),
            ] {
                if let Some(value) = fields.string(field)? {
                    argv.push(format!("{flag}={value}"));
                    criteria += 1;
                }
            }
            for state in fields.list("state", None)? {
                argv.push(format!("--state={state}"));
                criteria += 1;
            }
            if criteria == 0 {
                return Err(
                    "`find` needs at least one of `role`, `name`, `value`, `text`, \
                     `description`, `native_id`, `state`"
                        .into(),
                );
            }
            if fields.flag("exact")? {
                argv.push("--exact".into());
            }
            for (field, flag) in [
                ("count_only", "--count"),
                ("first", "--first"),
                ("last", "--last"),
            ] {
                if fields.flag(field)? {
                    argv.push(flag.into());
                }
            }
            if let Some(nth) = fields.integer("nth", 10_000)? {
                argv.push(format!("--nth={nth}"));
            }
            if let Some(limit) = fields.integer("limit", 10_000)? {
                argv.push(format!("--limit={limit}"));
            }
            limit = timeout(&mut fields, &mut argv, "--timeout-ms")?;
            (target, Kind::Look)
        }
        "get" | "is" => {
            let element = fields
                .element("ref")?
                .ok_or_else(|| format!("`{command}` needs `ref`"))?;
            argv.push(element.clone());
            let allowed: &[&str] = if command == "get" {
                &GET_PROPERTIES
            } else {
                &IS_PROPERTIES
            };
            let property = fields.one_of("property", allowed)?;
            touches_text =
                command == "get" && matches!(property.as_deref(), None | Some("text" | "value"));
            if let Some(property) = property {
                argv.push(format!("--property={property}"));
            }
            (Target::Element(element), Kind::Look)
        }
        "screenshot" => match fields.integer("screen", 64)? {
            // The whole display, as the whole-screen tools see it.
            Some(screen) => {
                if fields.0.contains_key("app") || fields.0.contains_key("window_id") {
                    return Err("`screenshot` takes `screen`, or `app` or `window_id`".into());
                }
                argv.push(format!("--screen={screen}"));
                (Target::Nothing, Kind::Look)
            }
            None => (scope(&mut fields, &mut argv, &command)?, Kind::Look),
        },
        "wait" => (wait(&mut fields, &mut argv, &mut limit)?, Kind::Look),
        "click" | "right-click" | "focus" | "toggle" | "check" | "uncheck" | "expand"
        | "collapse" | "scroll-to" | "clear" => {
            let element = element_argument(&mut fields, &mut argv, &command)?;
            touches_text = command == "clear";
            if matches!(command.as_str(), "click" | "right-click") && fields.flag("physical")? {
                argv.push("--headed".into());
                reach.physical = true;
            }
            limit = timeout(&mut fields, &mut argv, "--timeout-ms")?;
            wait_for(&mut fields, &mut argv, &mut limit)?;
            (Target::Element(element), Kind::Act)
        }
        "double-click" | "triple-click" => {
            let element = element_argument(&mut fields, &mut argv, &command)?;
            argv.push("--headed".into());
            reach.physical = true;
            limit = timeout(&mut fields, &mut argv, "--timeout-ms")?;
            wait_for(&mut fields, &mut argv, &mut limit)?;
            (Target::Element(element), Kind::Act)
        }
        "hover" => {
            argv.push("--headed".into());
            reach.physical = true;
            limit = timeout(&mut fields, &mut argv, "--timeout-ms")?;
            match fields.element("ref")? {
                Some(element) => {
                    argv.push(element.clone());
                    (Target::Element(element), Kind::Act)
                }
                None => {
                    let (x, y) = fields
                        .point("x", "y")
                        .map_err(|_| "`hover` needs `ref`, or `x` and `y`".to_string())?;
                    argv.push(format!("--xy={}", at(x, y)));
                    (Target::Nothing, Kind::Act)
                }
            }
        }
        "drag" => {
            argv.push("--headed".into());
            reach.physical = true;
            let from = endpoint(&mut fields, &mut argv, &mut reach, "from")?;
            let to = endpoint(&mut fields, &mut argv, &mut reach, "to")?;
            if let Some(ms) = fields.integer("duration_ms", MAX_WAIT_MS)? {
                argv.push(format!("--duration={ms}"));
            }
            if let Some(ms) = fields.integer("drop_delay_ms", MAX_WAIT_MS)? {
                argv.push(format!("--drop-delay={ms}"));
            }
            limit = timeout(&mut fields, &mut argv, "--timeout-ms")?;
            wait_for(&mut fields, &mut argv, &mut limit)?;
            let target = match (from, to) {
                (Some(from), to) => {
                    reach.also = to;
                    Target::Element(from)
                }
                (None, Some(to)) => Target::Element(to),
                (None, None) => Target::Nothing,
            };
            (target, Kind::Act)
        }
        "mouse-move" => {
            let (x, y) = fields.point("x", "y")?;
            argv.push("--headed".into());
            argv.push(format!("--xy={}", at(x, y)));
            reach.physical = true;
            (Target::Nothing, Kind::Act)
        }
        "mouse-click" => {
            let (x, y) = fields.point("x", "y")?;
            argv.push("--headed".into());
            argv.push(format!("--xy={}", at(x, y)));
            if let Some(button) = fields.one_of("button", &BUTTONS)? {
                argv.push(format!("--button={button}"));
            }
            if let Some(clicks) = fields.integer("count", MAX_CLICKS)? {
                argv.push(format!("--count={clicks}"));
            }
            modifiers(&mut fields, &mut argv)?;
            reach.points.push((x, y));
            reach.physical = true;
            (Target::Nothing, Kind::Act)
        }
        "mouse-wheel" => {
            let (x, y) = fields.point("x", "y")?;
            argv.push("--headed".into());
            argv.push(format!("--x={x}"));
            argv.push(format!("--y={y}"));
            if let Some(dx) = fields.optional_number("dx")? {
                argv.push(format!("--dx={dx}"));
            }
            if let Some(dy) = fields.optional_number("dy")? {
                argv.push(format!("--dy={dy}"));
            }
            modifiers(&mut fields, &mut argv)?;
            reach.points.push((x, y));
            reach.physical = true;
            (Target::Nothing, Kind::Act)
        }
        "scroll" => {
            let element = element_argument(&mut fields, &mut argv, &command)?;
            if let Some(direction) = fields.one_of("direction", &DIRECTIONS)? {
                argv.push(format!("--direction={direction}"));
            }
            if let Some(amount) = fields.integer("amount", 100)? {
                argv.push(format!("--amount={amount}"));
            }
            limit = timeout(&mut fields, &mut argv, "--timeout-ms")?;
            wait_for(&mut fields, &mut argv, &mut limit)?;
            (Target::Element(element), Kind::Act)
        }
        "type" | "set-value" | "select" => {
            let element = element_argument(&mut fields, &mut argv, &command)?;
            let value = fields.text(if command == "type" { "text" } else { "value" })?;
            touches_text = command != "select";
            limit = timeout(&mut fields, &mut argv, "--timeout-ms")?;
            wait_for(&mut fields, &mut argv, &mut limit)?;
            // After `--` the value is only ever a value, whatever it starts with.
            argv.push("--".into());
            argv.push(value);
            (Target::Element(element), Kind::Act)
        }
        "press" => {
            let target = scope(&mut fields, &mut argv, &command)?;
            let combo = fields.required("key")?;
            key = Some(combo.clone());
            argv.push("--".into());
            argv.push(combo);
            (target, Kind::Act)
        }
        "launch" => {
            let app = fields.required("app")?;
            if app.contains(['/', '\\']) || app.starts_with(['.', '~', '-']) {
                return Err(format!(
                    "`launch` takes an app's name or bundle id, not a path: `{app}`"
                ));
            }
            if fields.flag("activate")? {
                argv.push("--activate".into());
                reach.physical = true;
            }
            if let Some(ms) = fields.integer("timeout_ms", MAX_WAIT_MS)? {
                argv.push(format!("--timeout={ms}"));
                limit = Duration::from_millis(ms) + GRACE;
            }
            argv.push("--".into());
            argv.push(app.clone());
            (Target::App(app), Kind::Act)
        }
        "close-app" => {
            let app = fields.required("app")?;
            argv.push("--".into());
            argv.push(app.clone());
            (Target::App(app), Kind::Act)
        }
        "focus-window" => {
            reach.physical = true;
            (scope(&mut fields, &mut argv, &command)?, Kind::Act)
        }
        "clipboard-get" => {
            if let Some(format) = fields.one_of("format", &CLIPBOARD_FORMATS)? {
                argv.push(format!("--format={format}"));
            }
            reach.personal = true;
            (Target::Nothing, Kind::Look)
        }
        "clipboard-set" => {
            let text = fields.text("text")?;
            argv.push("--".into());
            argv.push(text);
            reach.personal = true;
            (Target::Nothing, Kind::Act)
        }
        "clipboard-clear" => {
            reach.personal = true;
            (Target::Nothing, Kind::Act)
        }
        "list-notifications" => {
            for (field, flag) in [("app", "--app"), ("text", "--text")] {
                if let Some(value) = fields.string(field)? {
                    argv.push(format!("{flag}={value}"));
                }
            }
            if let Some(limit) = fields.integer("limit", 1_000)? {
                argv.push(format!("--limit={limit}"));
            }
            // Headless, this reads only a surface that's already open.
            if fields.flag("physical")? {
                argv.push("--headed".into());
                reach.physical = true;
            }
            reach.personal = true;
            (Target::Nothing, Kind::Look)
        }
        "dismiss-notification" => {
            argv.push("--headed".into());
            notification(&mut fields, &mut argv, &mut reach)?;
            reach.personal = true;
            reach.physical = true;
            (Target::Nothing, Kind::Act)
        }
        "notification-action" => {
            argv.push("--headed".into());
            notification(&mut fields, &mut argv, &mut reach)?;
            let action = fields.required("action")?;
            argv.push("--".into());
            argv.push(action);
            reach.personal = true;
            reach.physical = true;
            (Target::Nothing, Kind::Act)
        }
        "dismiss-all-notifications" => {
            argv.push("--headed".into());
            if let Some(app) = fields.string("app")? {
                argv.push(format!("--app={app}"));
                reach.named_app = Some(app);
            }
            reach.personal = true;
            reach.physical = true;
            (Target::Nothing, Kind::Act)
        }
        "minimize" | "maximize" | "restore" => {
            (scope(&mut fields, &mut argv, &command)?, Kind::Act)
        }
        "move-window" => {
            let target = scope(&mut fields, &mut argv, &command)?;
            argv.push(format!("--x={}", fields.number("x")?));
            argv.push(format!("--y={}", fields.number("y")?));
            (target, Kind::Act)
        }
        "resize-window" => {
            let target = scope(&mut fields, &mut argv, &command)?;
            argv.push(format!("--width={}", fields.number("width")?));
            argv.push(format!("--height={}", fields.number("height")?));
            (target, Kind::Act)
        }
        other => return Err(format!("`{other}` is not a desktop command")),
    };
    fields.done(&command)?;
    Ok(Plan {
        command,
        argv,
        target,
        kind,
        touches_text,
        key,
        limit,
        also: reach.also,
        points: reach.points,
        named_app: reach.named_app,
        physical: reach.physical,
        personal: reach.personal,
    })
}

/// The steps of a `batch`, each planned on its own, so a malformed batch runs
/// nothing. The second value says whether to carry on after a failed step.
pub fn steps(request: &Value) -> Result<Option<(Vec<Plan>, bool)>, String> {
    if request.get("command").and_then(Value::as_str) != Some("batch") {
        return Ok(None);
    }
    let Value::Object(fields) = request else {
        return Ok(None);
    };
    let mut fields = Fields(fields.clone());
    fields.0.remove("command");
    let keep_going = fields.flag("keep_going")?;
    let steps = match fields.0.remove("steps") {
        Some(Value::Array(steps)) if !steps.is_empty() => steps,
        _ => return Err("`batch` needs `steps`, a list of commands".into()),
    };
    fields.done("batch")?;
    if steps.len() > MAX_STEPS {
        return Err(format!("`batch` takes at most {MAX_STEPS} steps"));
    }
    let plans = steps
        .into_iter()
        .enumerate()
        .map(|(index, step)| {
            let plan = plan(step).map_err(|error| format!("step {}: {error}", index + 1))?;
            if matches!(plan.command.as_str(), "screenshot") {
                return Err(format!(
                    "step {}: `screenshot` returns an image, so it runs on its own",
                    index + 1
                ));
            }
            Ok(plan)
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Some((plans, keep_going)))
}

/// `skills`: the bundled guide, or the list of guides.
fn skills(fields: &mut Fields, argv: &mut Vec<String>) -> Result<(), String> {
    let name = |value: &str| {
        !value.is_empty()
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    };
    let Some(skill) = fields.string("skill")? else {
        argv.push("list".into());
        return Ok(());
    };
    argv.push("get".into());
    if !name(&skill) {
        return Err(format!("`skill` is a guide's name, not `{skill}`"));
    }
    argv.push(skill);
    if let Some(reference) = fields.string("reference")? {
        if !name(&reference) {
            return Err(format!("`reference` is a guide's name, not `{reference}`"));
        }
        argv.push(reference);
    }
    Ok(())
}

fn element_argument(
    fields: &mut Fields,
    argv: &mut Vec<String>,
    command: &str,
) -> Result<String, String> {
    let element = fields
        .element("ref")?
        .ok_or_else(|| format!("`{command}` needs `ref`"))?;
    argv.push(element.clone());
    Ok(element)
}

/// `wait`: a pause, an element's state, or something in one app: text, a
/// window, a menu or a lifecycle event.
fn wait(
    fields: &mut Fields,
    argv: &mut Vec<String>,
    limit: &mut Duration,
) -> Result<Target, String> {
    if let Some(ms) = fields.integer("ms", MAX_WAIT_MS)? {
        argv.push(ms.to_string());
        *limit = Duration::from_millis(ms) + GRACE;
        return Ok(Target::Nothing);
    }
    let target = if let Some(element) = fields.element("ref")? {
        argv.push(format!("--element={element}"));
        if let Some(predicate) = fields.one_of("predicate", &WAIT_PREDICATES)? {
            argv.push(format!("--predicate={predicate}"));
        }
        if let Some(value) = fields.string("value")? {
            argv.push(format!("--value={value}"));
        }
        if let Some(action) = fields.one_of("action", &WAIT_ACTIONS)? {
            argv.push(format!("--action={action}"));
        }
        Target::Element(element)
    } else {
        let app = fields.string("app")?.ok_or(
            "`wait` needs `ms`, `ref`, or `app` with `text`, `window_title`, `menu`, \
             `menu_closed` or `event`",
        )?;
        let text = fields.string("text")?;
        let title = fields.string("window_title")?;
        let event = fields.one_of("event", &WAIT_EVENTS)?;
        let menu = fields.flag("menu")?;
        let menu_closed = fields.flag("menu_closed")?;
        match (text, title, event, menu, menu_closed) {
            (Some(text), None, None, false, false) => {
                argv.push(format!("--text={text}"));
                if let Some(count) = fields.integer("count", 10_000)? {
                    argv.push(format!("--count={count}"));
                }
            }
            (None, Some(title), None, false, false) => argv.push(format!("--window={title}")),
            (None, title, Some(event), false, false) => {
                argv.push(format!("--event={event}"));
                if let Some(title) = title {
                    argv.push(format!("--window={title}"));
                }
                if let Some(window) = fields.string("window_id")? {
                    argv.push(format!("--window-id={window}"));
                }
            }
            (None, None, None, true, false) => argv.push("--menu".into()),
            (None, None, None, false, true) => argv.push("--menu-closed".into()),
            _ => {
                return Err(
                    "`wait` on an app needs one of `text`, `window_title`, `menu`, \
                     `menu_closed`, `event`"
                        .into(),
                );
            }
        }
        argv.push(format!("--app={app}"));
        Target::App(app)
    };
    let ms = fields.integer("timeout_ms", MAX_WAIT_MS)?.unwrap_or(10_000);
    argv.push(format!("--timeout={ms}"));
    *limit = Duration::from_millis(ms) + GRACE;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn argv(request: Value) -> Vec<String> {
        plan(request).unwrap().argv
    }

    #[test]
    fn a_snapshot_is_compact_and_interactive_unless_asked() {
        assert_eq!(
            argv(json!({ "command": "snapshot", "app": "Slack", "skeleton": true })),
            [
                "snapshot",
                "--app=Slack",
                "--interactive-only",
                "--compact",
                "--skeleton"
            ]
        );
        assert_eq!(
            argv(json!({ "command": "snapshot", "window_id": "w-7", "all": true })),
            ["snapshot", "--window-id=w-7", "--compact"]
        );
    }

    #[test]
    fn a_drill_down_is_targeted_by_its_ref() {
        let plan = plan(json!({ "command": "snapshot", "root": "@s1:e3" })).unwrap();
        assert_eq!(plan.target, Target::Element("@s1:e3".into()));
        assert_eq!(plan.argv[1], "--root=@s1:e3");
        assert!(
            super::plan(json!({ "command": "snapshot", "root": "@s1:e3", "app": "Slack" }))
                .is_err()
        );
    }

    #[test]
    fn nothing_falls_back_to_the_focused_app() {
        for command in ["snapshot", "find", "screenshot", "minimize", "move-window"] {
            let error =
                plan(json!({ "command": command, "role": "button", "x": 1, "y": 2 })).unwrap_err();
            assert!(error.contains("`app` or `window_id`"), "{command}: {error}");
        }
        assert!(plan(json!({ "command": "press", "key": "cmd+s" })).is_err());
        assert!(plan(json!({ "command": "wait", "text": "Done" })).is_err());
    }

    #[test]
    fn a_value_never_becomes_a_flag() {
        for (command, field) in [
            ("type", "text"),
            ("set-value", "value"),
            ("select", "value"),
        ] {
            let argv = argv(json!({ "command": command, "ref": "@s1:e1", field: "--headed" }));
            assert_eq!(argv[argv.len() - 2..], ["--", "--headed"], "{command}");
        }
        assert_eq!(
            argv(json!({ "command": "snapshot", "app": "--headed" }))[1],
            "--app=--headed"
        );
        let press = argv(json!({ "command": "press", "app": "Notes", "key": "--force" }));
        assert_eq!(press[press.len() - 2..], ["--", "--force"]);
    }

    #[test]
    fn typed_text_keeps_its_exact_shape() {
        let typed = argv(json!({ "command": "type", "ref": "@s1:e1", "text": "  two  " }));
        assert_eq!(typed.last().unwrap(), "  two  ");
        let cleared = argv(json!({ "command": "set-value", "ref": "@s1:e1", "value": "" }));
        assert_eq!(cleared.last().unwrap(), "");
    }

    #[test]
    fn a_ref_must_look_like_one() {
        for bad in ["e1", "@e1", "--headed", "@s1:e1 --headed", "@s1:e1;rm"] {
            assert!(
                plan(json!({ "command": "click", "ref": bad })).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn commands_outside_the_list_are_refused() {
        for command in [
            "cursor-overlay",
            "key-down",
            "key-up",
            "mouse-down",
            "mouse-up",
            "open-system-surface",
            "session",
            "trace",
        ] {
            let error = plan(json!({ "command": command })).unwrap_err();
            assert!(
                error.contains("not a desktop command"),
                "{command}: {error}"
            );
        }
    }

    #[test]
    fn unknown_fields_and_system_surfaces_are_refused() {
        let error =
            plan(json!({ "command": "click", "ref": "@s1:e1", "headed": true })).unwrap_err();
        assert!(error.contains("does not take `headed`"), "{error}");
        for surface in [
            "dock",
            "spotlight",
            "notification_center",
            "taskbar",
            "desktop",
        ] {
            assert!(
                plan(json!({ "command": "snapshot", "app": "Finder", "surface": surface }))
                    .is_err(),
                "{surface}"
            );
        }
    }

    #[test]
    fn launch_takes_names_only() {
        assert_eq!(
            argv(json!({ "command": "launch", "app": "TextEdit" })),
            ["launch", "--", "TextEdit"]
        );
        for path in ["/tmp/x", "..\\x.exe", "./x", "~/x", "--force"] {
            assert!(
                plan(json!({ "command": "launch", "app": path })).is_err(),
                "{path}"
            );
        }
        assert!(plan(json!({ "command": "launch", "app": "Notes", "arg": "--evil" })).is_err());
    }

    #[test]
    fn password_fields_are_guarded_where_text_moves() {
        for request in [
            json!({ "command": "type", "ref": "@s1:e1", "text": "x" }),
            json!({ "command": "set-value", "ref": "@s1:e1", "value": "x" }),
            json!({ "command": "clear", "ref": "@s1:e1" }),
            json!({ "command": "get", "ref": "@s1:e1" }),
            json!({ "command": "get", "ref": "@s1:e1", "property": "value" }),
        ] {
            assert!(plan(request.clone()).unwrap().touches_text, "{request}");
        }
        for request in [
            json!({ "command": "get", "ref": "@s1:e1", "property": "role" }),
            json!({ "command": "click", "ref": "@s1:e1" }),
        ] {
            assert!(!plan(request.clone()).unwrap().touches_text, "{request}");
        }
    }

    #[test]
    fn waits_are_bounded() {
        assert!(plan(json!({ "command": "wait", "ms": MAX_WAIT_MS + 1 })).is_err());
        assert!(
            plan(json!({ "command": "click", "ref": "@s1:e1", "timeout_ms": 600_000 })).is_err()
        );
        let wait = plan(json!({ "command": "wait", "app": "Notes", "text": "Saved" })).unwrap();
        assert_eq!(wait.limit, Duration::from_secs(20));
        assert_eq!(wait.target, Target::App("Notes".into()));
        assert_eq!(
            wait.argv,
            ["wait", "--text=Saved", "--app=Notes", "--timeout=10000"]
        );
    }

    #[test]
    fn physical_input_is_marked_and_says_so_to_the_cli() {
        for request in [
            json!({ "command": "double-click", "ref": "@s1:e1" }),
            json!({ "command": "triple-click", "ref": "@s1:e1" }),
            json!({ "command": "click", "ref": "@s1:e1", "physical": true }),
            json!({ "command": "hover", "ref": "@s1:e1" }),
            json!({ "command": "hover", "x": 1, "y": 2 }),
            json!({ "command": "mouse-move", "x": 1, "y": 2 }),
            json!({ "command": "mouse-click", "x": 1, "y": 2 }),
            json!({ "command": "mouse-wheel", "x": 1, "y": 2 }),
            json!({ "command": "drag", "from": "@s1:e1", "to": "@s1:e2" }),
        ] {
            let plan = plan(request.clone()).unwrap();
            assert!(plan.physical, "{request}");
            assert!(plan.argv.iter().any(|a| a == "--headed"), "{request}");
        }
        let background = plan(json!({ "command": "click", "ref": "@s1:e1" })).unwrap();
        assert!(!background.physical);
        assert!(!background.argv.iter().any(|a| a == "--headed"));
    }

    #[test]
    fn only_clicks_can_ask_for_the_real_pointer() {
        // Typing physically goes to whatever has focus, not to the ref.
        for command in ["type", "set-value", "clear", "focus", "scroll"] {
            let error = plan(json!({
                "command": command, "ref": "@s1:e1", "text": "x", "value": "x", "physical": true,
            }));
            assert!(error.is_err(), "{command}");
        }
    }

    #[test]
    fn coordinates_are_reported_for_checking() {
        let click = plan(json!({ "command": "mouse-click", "x": -100, "y": 20.5, "count": 2 }));
        let click = click.unwrap();
        assert_eq!(click.points, [(-100.0, 20.5)]);
        assert_eq!(click.argv[2..], ["--xy=-100,20.5", "--count=2"]);
        let wheel = plan(json!({ "command": "mouse-wheel", "x": 1, "y": 2, "dy": -3 })).unwrap();
        assert_eq!(wheel.points, [(1.0, 2.0)]);
        assert!(wheel.argv.iter().any(|a| a == "--dy=-3"));
        // Moving the pointer lands on nothing, as in the whole-screen tools.
        let moved = plan(json!({ "command": "mouse-move", "x": 1, "y": 2 })).unwrap();
        assert!(moved.points.is_empty());
        assert!(plan(json!({ "command": "mouse-click", "x": 1, "y": 2, "count": 9 })).is_err());
    }

    #[test]
    fn a_drag_reports_both_ends() {
        let both = plan(json!({ "command": "drag", "from": "@s1:e1", "to": "@s2:e2" })).unwrap();
        assert_eq!(both.target, Target::Element("@s1:e1".into()));
        assert_eq!(both.also.as_deref(), Some("@s2:e2"));
        assert!(both.points.is_empty());
        let mixed = plan(json!({ "command": "drag", "from_x": 1, "from_y": 2, "to": "@s1:e1" }));
        let mixed = mixed.unwrap();
        assert_eq!(mixed.target, Target::Element("@s1:e1".into()));
        assert_eq!(mixed.points, [(1.0, 2.0)]);
        let points = plan(json!({
            "command": "drag", "from_x": 1, "from_y": 2, "to_x": 3, "to_y": 4,
        }))
        .unwrap();
        assert_eq!(points.target, Target::Nothing);
        assert_eq!(points.points, [(1.0, 2.0), (3.0, 4.0)]);
        assert!(plan(json!({ "command": "drag", "from": "@s1:e1" })).is_err());
    }

    #[test]
    fn the_clipboard_and_notifications_are_marked_personal() {
        for request in [
            json!({ "command": "clipboard-get" }),
            json!({ "command": "clipboard-set", "text": "x" }),
            json!({ "command": "clipboard-clear" }),
            json!({ "command": "list-notifications" }),
            json!({ "command": "dismiss-all-notifications" }),
            json!({ "command": "dismiss-notification", "index": 1, "expected_app": "Mail" }),
            json!({
                "command": "notification-action", "index": 1, "expected_app": "Mail",
                "action": "Reply",
            }),
        ] {
            assert!(plan(request.clone()).unwrap().personal, "{request}");
        }
        assert!(!plan(json!({ "command": "status" })).unwrap().personal);
    }

    #[test]
    fn a_notification_is_pressed_only_with_its_sender_named() {
        assert!(plan(json!({ "command": "dismiss-notification", "index": 1 })).is_err());
        assert!(
            plan(json!({ "command": "dismiss-notification", "index": 0, "expected_app": "M" }))
                .is_err()
        );
        let press = plan(json!({
            "command": "notification-action", "index": 2, "expected_app": "Mail",
            "action": "--force",
        }))
        .unwrap();
        assert_eq!(press.named_app.as_deref(), Some("Mail"));
        assert_eq!(press.argv[press.argv.len() - 2..], ["--", "--force"]);
    }

    #[test]
    fn the_clipboard_takes_no_paths() {
        assert_eq!(
            argv(json!({ "command": "clipboard-set", "text": "--image=/etc/passwd" }))[1..],
            ["--", "--image=/etc/passwd"]
        );
        for request in [
            json!({ "command": "clipboard-set", "text": "x", "image": "/tmp/a.png" }),
            json!({ "command": "clipboard-get", "format": "image" }),
            json!({ "command": "clipboard-get", "format": "auto" }),
            json!({ "command": "clipboard-get", "out": "/tmp/a.png" }),
        ] {
            assert!(plan(request.clone()).is_err(), "{request}");
        }
    }

    #[test]
    fn close_app_never_forces() {
        assert_eq!(
            argv(json!({ "command": "close-app", "app": "Notes" })),
            ["close-app", "--", "Notes"]
        );
        assert!(plan(json!({ "command": "close-app", "app": "Notes", "force": true })).is_err());
        assert!(plan(json!({ "command": "permissions", "request": true })).is_err());
    }

    #[test]
    fn a_result_can_wait_for_the_ui_to_show_it() {
        let plan = plan(json!({
            "command": "click", "ref": "@s1:e1", "wait_for": "sheet:Saved",
            "wait_timeout_ms": 5000,
        }))
        .unwrap();
        assert_eq!(
            plan.argv,
            [
                "click",
                "@s1:e1",
                "--wait-for=sheet:Saved",
                "--wait-timeout=5000"
            ]
        );
        assert_eq!(plan.limit, Duration::from_secs(50));
        assert!(
            super::plan(json!({ "command": "click", "ref": "@s1:e1", "wait_timeout_ms": 5 }))
                .is_err()
        );
    }

    #[test]
    fn the_other_waits_name_their_app() {
        assert_eq!(
            argv(json!({ "command": "wait", "app": "Notes", "event": "window-opened" }))[1..],
            ["--event=window-opened", "--app=Notes", "--timeout=10000"]
        );
        assert_eq!(
            argv(json!({ "command": "wait", "app": "Notes", "menu": true }))[1..],
            ["--menu", "--app=Notes", "--timeout=10000"]
        );
        assert!(plan(json!({ "command": "wait", "event": "window-opened" })).is_err());
        assert!(
            plan(json!({ "command": "wait", "app": "Notes", "event": "x" })).is_err(),
            "unknown event"
        );
        assert!(plan(json!({ "command": "wait", "app": "N", "text": "a", "menu": true })).is_err());
    }

    #[test]
    fn a_guides_name_never_becomes_a_flag() {
        assert_eq!(argv(json!({ "command": "skills" })), ["skills", "list"]);
        assert_eq!(
            argv(json!({ "command": "skills", "skill": "desktop", "reference": "workflows" })),
            ["skills", "get", "desktop", "workflows"]
        );
        assert!(plan(json!({ "command": "skills", "skill": "desktop --x" })).is_err());
        assert!(plan(json!({ "command": "skills", "skill": "../x" })).is_err());
    }

    #[test]
    fn a_batch_is_planned_whole_before_anything_runs() {
        assert!(steps(&json!({ "command": "status" })).unwrap().is_none());
        let (plans, keep_going) = steps(&json!({
            "command": "batch",
            "steps": [
                { "command": "click", "ref": "@s1:e1" },
                { "command": "wait", "ms": 200 },
            ],
        }))
        .unwrap()
        .unwrap();
        assert_eq!(plans.len(), 2);
        assert!(!keep_going);
        let error = steps(&json!({
            "command": "batch",
            "steps": [{ "command": "status" }, { "command": "nonsense" }],
        }))
        .unwrap_err();
        assert!(error.contains("step 2"), "{error}");
        for bad in [
            json!({ "command": "batch" }),
            json!({ "command": "batch", "steps": [] }),
            json!({ "command": "batch", "steps": [{ "command": "batch", "steps": [] }] }),
            json!({ "command": "batch", "steps": [{ "command": "screenshot", "app": "N" }] }),
            json!({
                "command": "batch", "headed": true, "steps": [{ "command": "status" }],
            }),
            json!({ "command": "batch", "steps": vec![json!({ "command": "status" }); 33] }),
        ] {
            assert!(steps(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn negative_positions_stay_attached_to_their_flag() {
        assert_eq!(
            argv(json!({ "command": "move-window", "app": "Notes", "x": -100, "y": 20.5 }))[2..],
            ["--x=-100", "--y=20.5"]
        );
    }
}
