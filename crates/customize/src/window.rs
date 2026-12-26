//! A customization's window code (`init.luau`): one sandboxed VM per
//! customization, in the app, with no files, programs or network. It
//! places views in the window's slots ([`crate::Slot`]); Halterio renders
//! them with the same `ui.*` nodes and renderer as an agent's visuals.
//!
//! ```lua
//! halterio.place { at = "#chat-composer", after = function(ctx)
//!   if not ctx.session then return nil end
//!   return ui.text { "on " .. (ctx.session.branch or "?"), size = "sm" }
//! end }
//! ```
//!
//! Where a slot offers it, `replace = function(ctx) … end` draws in place
//! of Halterio's own, which stays in the app and comes back whenever the
//! replacement returns nil or fails. `halterio.hide { "#new-session-mark" }`
//! hides one of the parts Halterio lets go ([`crate::slots::Element`]).
//!
//! Everything here is plain Rust over `mlua`, with no GPUI, so the app's
//! host (`crates/ui/src/customizations/`) stays thin and this is tested on
//! its own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use halterio_visual::shared::SharedVm;
use halterio_visual::{Node, NodeKind, Visual};
use mlua::{Function, Lua, Table, Value};
use serde_json::Value as Json;

use crate::luajson;
use crate::slots::{Element, Slot};

/// A window VM's memory.
pub const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
/// Running `init.luau` once.
pub const LOAD_BUDGET: Duration = Duration::from_millis(250);
/// One build of a view, one handler, one callback. A build that takes more
/// fails; the host flags far less (1 ms a node, 8 ms a frame).
pub const CALL_BUDGET: Duration = Duration::from_millis(50);
/// The shortest `halterio.every` interval: a clock's second hand.
pub const MIN_EVERY: Duration = Duration::from_secs(1);
/// Calls to the service waiting at once.
const MAX_PENDING: usize = 64;
const MAX_TIMERS: usize = 8;
const MAX_PLACEMENTS: usize = 32;
/// The glyph of a page's sidebar item, unless it names one.
pub const DEFAULT_PAGE_ICON: &str = "list";

/// Where a placement puts its node beside the slot's own content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Before,
    After,
    /// In place of Halterio's own, where the slot offers it.
    Replace,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Before => "before",
            Side::After => "after",
            Side::Replace => "replace",
        }
    }
}

/// What a customization loads with, besides its code.
#[derive(Clone)]
pub struct Options {
    /// The API its manifest names ([`crate::api`]): `halterio.api`.
    pub api: u32,
    /// The pictures in its folder ([`crate::pictures`]), for `ui.image`.
    pub assets: halterio_visual::Assets,
    /// Whether the person allowed it to replace or hide parts of Halterio's
    /// window ([`crate::Capability::Window`]).
    pub may_replace: bool,
}

/// Everything allowed, for fixtures and tests: the app passes what the
/// person allowed.
impl Default for Options {
    fn default() -> Self {
        Self {
            api: crate::api::API_VERSION,
            assets: halterio_visual::Assets::default(),
            may_replace: true,
        }
    }
}

const NOT_ALLOWED: &str = "replacing or hiding parts of Halterio's window waits for the person: write \
     `replace = function(ctx) … end` or `halterio.hide { … }` as such, so Halterio finds it in the code \
     and asks them";

/// One `halterio.place` (or `halterio.panel`).
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub slot: Slot,
    pub side: Side,
    /// A panel's tab title, or a page's title.
    pub title: Option<String>,
    /// The glyph of a page's item in the sidebar.
    pub icon: Option<String>,
}

/// A call the window made to its service, for the host to send.
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceCall {
    pub id: u64,
    pub method: String,
    pub args: Json,
}

#[derive(Default)]
struct Registry {
    loading: bool,
    placements: Vec<(Placement, Function)>,
    calls: Vec<ServiceCall>,
    callbacks: HashMap<u64, Function>,
    next_call: u64,
    timers: Vec<(Duration, Function)>,
    refresh: bool,
    hidden: Vec<Element>,
}

/// One customization's live window code.
pub struct WindowRuntime {
    id: String,
    vm: SharedVm,
    registry: Rc<RefCell<Registry>>,
    /// The sentinel a build returns for "nothing here".
    nothing: Function,
    assets: halterio_visual::Assets,
}

impl WindowRuntime {
    /// Run `source` (the entry) once: it registers its placements.
    pub fn load(id: &str, source: &str) -> Result<Self, String> {
        Self::load_with(id, source, Options::default())
    }

    /// [`load`](Self::load), under the API and with the pictures `options`
    /// names.
    pub fn load_with(id: &str, source: &str, options: Options) -> Result<Self, String> {
        if source.len() as u64 > crate::manifest::MAX_FILE_BYTES {
            return Err("init.luau is over 256 KB".into());
        }
        let registry: Rc<RefCell<Registry>> = Rc::default();
        let vm = SharedVm::new(MEMORY_LIMIT, |lua, globals| {
            globals.set(
                "halterio",
                library(lua, id, options.api, options.may_replace, registry.clone())?,
            )
        })
        .map_err(|e| e.message)?;
        registry.borrow_mut().loading = true;
        let loaded = vm.run(LOAD_BUDGET, |lua| {
            lua.load(source).set_name("=init").exec()
        });
        registry.borrow_mut().loading = false;
        loaded.map_err(|e| e.message)?;
        // `build` may return nil: the view then returns this empty column,
        // which the host draws as nothing.
        let nothing: Function = vm
            .run(LOAD_BUDGET, |lua| {
                lua.load("return function(build, ctx) local n = build(ctx) if n == nil then return ui.column {} end return n end")
                    .set_name("=halterio")
                    .eval()
            })
            .map_err(|e| e.message)?;
        if registry.borrow().placements.is_empty() && registry.borrow().hidden.is_empty() {
            return Err(
                "init.luau placed nothing: call halterio.place { at = …, after = function(ctx) … end } \
                 (see describe_elements)"
                    .into(),
            );
        }
        Ok(Self {
            id: id.to_owned(),
            vm,
            registry,
            nothing,
            assets: options.assets,
        })
    }

    /// The parts of Halterio's own window it hides (`halterio.hide`).
    pub fn hidden(&self) -> Vec<Element> {
        self.registry.borrow().hidden.clone()
    }

    /// Build every placement once with its slot's sample `ctx`
    /// ([`crate::slots::sample_ctx`]), before any of them draws in the
    /// window. The first failure, as `<selector>: <why>`. Service calls a
    /// sample build makes go nowhere: the real build makes its own.
    pub fn self_check(&self) -> Result<(), String> {
        let (calls, last_call) = {
            let registry = self.registry.borrow();
            (registry.calls.len(), registry.next_call)
        };
        let mut result = Ok(());
        for (ix, placement) in self.placements().iter().enumerate() {
            let ctx = crate::slots::sample_ctx(placement.slot);
            let built = self
                .view(ix, &ctx)
                .and_then(|mut view| view.render().map(|_| ()).map_err(|e| e.message));
            if let Err(error) = built {
                // What failed and where in the code, without the VM's
                // traceback: the person and the agent both read this.
                let error = error.split("\nstack traceback:").next().unwrap_or(&error).trim();
                result = Err(format!("{}: {error}", placement.slot.selector()));
                break;
            }
        }
        let mut registry = self.registry.borrow_mut();
        registry.calls.truncate(calls);
        registry.callbacks.retain(|id, _| *id <= last_call);
        result
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Every placement, in the order the code made them.
    pub fn placements(&self) -> Vec<Placement> {
        self.registry
            .borrow()
            .placements
            .iter()
            .map(|(p, _)| p.clone())
            .collect()
    }

    /// The placements in `slot`, by index.
    pub fn placements_in(&self, slot: Slot) -> Vec<usize> {
        self.registry
            .borrow()
            .placements
            .iter()
            .enumerate()
            .filter(|(_, (p, _))| p.slot == slot)
            .map(|(ix, _)| ix)
            .collect()
    }

    /// A view of placement `ix` for `ctx` (read-only in the script). Render
    /// it with [`Visual::render`]; an empty tree means "draw nothing".
    pub fn view(&self, ix: usize, ctx: &Json) -> Result<Visual, String> {
        let build = self
            .registry
            .borrow()
            .placements
            .get(ix)
            .map(|(_, build)| build.clone())
            .ok_or("no such placement")?;
        let nothing = self.nothing.clone();
        let view = self
            .vm
            .run(CALL_BUDGET, |lua| {
                let ctx = luajson::to_lua(lua, ctx, true)?;
                lua.create_function(move |_, ()| nothing.call::<Value>((build.clone(), ctx.clone())))
            })
            .map_err(|e| e.message)?;
        let seed = halterio_visual::seed_for(&format!("{}#{ix}", self.id));
        Ok(self
            .vm
            .view(view, seed, CALL_BUDGET)
            .with_assets(self.assets.clone()))
    }

    /// Calls the code made to its service since the last take.
    pub fn take_calls(&self) -> Vec<ServiceCall> {
        std::mem::take(&mut self.registry.borrow_mut().calls)
    }

    /// The service's answer to call `id`: its callback runs (budgeted).
    pub fn answer(&self, id: u64, answer: Result<Json, String>) -> Result<(), String> {
        let Some(callback) = self.registry.borrow_mut().callbacks.remove(&id) else {
            return Ok(());
        };
        self.vm
            .run(CALL_BUDGET, |lua| match &answer {
                Ok(value) => callback.call::<()>((luajson::to_lua(lua, value, false)?, Value::Nil)),
                Err(error) => callback.call::<()>((Value::Nil, error.as_str())),
            })
            .map_err(|e| e.message)?;
        self.registry.borrow_mut().refresh = true;
        Ok(())
    }

    /// `halterio.every` timers: how often, by index.
    pub fn timers(&self) -> Vec<Duration> {
        self.registry.borrow().timers.iter().map(|(d, _)| *d).collect()
    }

    /// Run timer `ix` once.
    pub fn fire(&self, ix: usize) -> Result<(), String> {
        let Some(f) = self.registry.borrow().timers.get(ix).map(|(_, f)| f.clone()) else {
            return Ok(());
        };
        self.vm
            .run(CALL_BUDGET, |_| f.call::<()>(()))
            .map_err(|e| e.message)?;
        self.registry.borrow_mut().refresh = true;
        Ok(())
    }

    /// Whether the code changed state outside a view's handlers (a callback,
    /// a timer, `halterio.refresh()`): every view should build again.
    pub fn take_refresh(&self) -> bool {
        std::mem::take(&mut self.registry.borrow_mut().refresh)
    }

    pub fn logs(&self) -> Vec<String> {
        self.vm.logs()
    }
}

/// Whether a built tree is the "nothing here" a build returned nil for.
pub fn is_nothing(node: &Node) -> bool {
    matches!(&node.kind, NodeKind::Stack(stack) if stack.children.is_empty())
}

/// Nodes in a tree, for the host's per-node timing.
pub fn count_nodes(node: &Node) -> usize {
    1 + halterio_visual::children(node).map(count_nodes).sum::<usize>()
}

/// The `halterio` library a window's code sees.
fn library(
    lua: &Lua,
    id: &str,
    api: u32,
    may_replace: bool,
    registry: Rc<RefCell<Registry>>,
) -> mlua::Result<Table> {
    let lib = lua.create_table()?;
    lib.set("id", id)?;
    lib.set("api", api)?;

    let reg = registry.clone();
    lib.set(
        "place",
        lua.create_function(move |_, spec: Table| {
            let mut registry = reg.borrow_mut();
            if !registry.loading {
                return Err(rt("place views while init.luau runs, at its top level"));
            }
            if registry.placements.len() >= MAX_PLACEMENTS {
                return Err(rt(&format!("{MAX_PLACEMENTS} placements at most")));
            }
            let at: String = spec.get::<Option<String>>("at")?.ok_or_else(|| rt("place needs `at`, a selector"))?;
            let slot = Slot::parse(&at)
                .filter(|s| !matches!(s, Slot::Panel | Slot::Page))
                .ok_or_else(|| {
                    rt(&format!(
                        "\"{at}\" isn't a place Halterio offers (#chat-composer, #session-header, .session-row, \
                         #new-session; a panel is halterio.panel {{ … }}, a sidebar item and its page is \
                         halterio.page {{ … }})"
                    ))
                })?;
            let (side, build) = match (
                spec.get::<Option<Function>>("before")?,
                spec.get::<Option<Function>>("after")?,
                spec.get::<Option<Function>>("replace")?,
            ) {
                (Some(f), None, None) => (Side::Before, f),
                (None, Some(f), None) => (Side::After, f),
                (None, None, Some(f)) if slot.replaceable() => (Side::Replace, f),
                (None, None, Some(_)) => {
                    return Err(rt(&format!(
                        "\"{at}\" can't be replaced: place before = or after = there ({} can be replaced)",
                        replaceable_selectors()
                    )));
                }
                _ => {
                    return Err(rt(
                        "place takes one of before = function(ctx) … end, after = … or replace = …",
                    ));
                }
            };
            if side == Side::Replace && !may_replace {
                return Err(rt(NOT_ALLOWED));
            }
            if side == Side::Replace
                && registry.placements.iter().any(|(p, _)| p.slot == slot && p.side == Side::Replace)
            {
                return Err(rt(&format!("\"{at}\" is replaced once per customization")));
            }
            registry.placements.push((
                Placement {
                    slot,
                    side,
                    title: None,
                    icon: None,
                },
                build,
            ));
            Ok(())
        })?,
    )?;

    let reg = registry.clone();
    lib.set(
        "hide",
        lua.create_function(move |_, what: Value| {
            let mut registry = reg.borrow_mut();
            if !registry.loading {
                return Err(rt("hide parts while init.luau runs, at its top level"));
            }
            if !may_replace {
                return Err(rt(NOT_ALLOWED));
            }
            let selectors: Vec<String> = match what {
                Value::String(one) => vec![one.to_string_lossy()],
                Value::Table(many) => many
                    .sequence_values::<String>()
                    .collect::<mlua::Result<_>>()
                    .map_err(|_| rt("hide takes selectors: halterio.hide { \"#new-session-mark\" }"))?,
                _ => return Err(rt("hide takes selectors: halterio.hide { \"#new-session-mark\" }")),
            };
            if selectors.is_empty() {
                return Err(rt("hide takes selectors: halterio.hide { \"#new-session-mark\" }"));
            }
            for selector in selectors {
                let element = Element::parse(&selector).ok_or_else(|| {
                    rt(&format!(
                        "\"{selector}\" isn't a part Halterio hides ({})",
                        Element::ALL.map(Element::selector).join(", ")
                    ))
                })?;
                if !registry.hidden.contains(&element) {
                    registry.hidden.push(element);
                }
            }
            Ok(())
        })?,
    )?;

    let reg = registry.clone();
    lib.set(
        "panel",
        lua.create_function(move |_, spec: Table| {
            let mut registry = reg.borrow_mut();
            if !registry.loading {
                return Err(rt("add a panel while init.luau runs, at its top level"));
            }
            if registry.placements.iter().any(|(p, _)| p.slot == Slot::Panel) {
                return Err(rt("one panel per customization"));
            }
            let title: String = spec.get::<Option<String>>("title")?.ok_or_else(|| rt("panel needs a title"))?;
            let title: String = title.trim().chars().take(40).collect();
            if title.is_empty() {
                return Err(rt("panel needs a title"));
            }
            let build: Function = spec
                .get::<Option<Function>>("build")?
                .ok_or_else(|| rt("panel needs build = function(ctx) … end"))?;
            registry.placements.push((
                Placement {
                    slot: Slot::Panel,
                    side: Side::After,
                    title: Some(title),
                    icon: None,
                },
                build,
            ));
            Ok(())
        })?,
    )?;

    let reg = registry.clone();
    lib.set(
        "page",
        lua.create_function(move |_, spec: Table| {
            let mut registry = reg.borrow_mut();
            if !registry.loading {
                return Err(rt("add a page while init.luau runs, at its top level"));
            }
            if registry.placements.iter().any(|(p, _)| p.slot == Slot::Page) {
                return Err(rt("one page per customization"));
            }
            let title: String = spec.get::<Option<String>>("title")?.ok_or_else(|| rt("page needs a title"))?;
            let title: String = title.trim().chars().take(40).collect();
            if title.is_empty() {
                return Err(rt("page needs a title"));
            }
            let icon = spec.get::<Option<String>>("icon")?.unwrap_or_else(|| DEFAULT_PAGE_ICON.to_owned());
            if !crate::api::ICONS.contains(&icon.as_str()) {
                return Err(rt(&format!(
                    "\"{icon}\" isn't a glyph: a page's icon is one of {}",
                    crate::api::ICONS.join(", ")
                )));
            }
            let build: Function = spec
                .get::<Option<Function>>("build")?
                .ok_or_else(|| rt("page needs build = function(ctx) … end"))?;
            registry.placements.push((
                Placement {
                    slot: Slot::Page,
                    side: Side::After,
                    title: Some(title),
                    icon: Some(icon),
                },
                build,
            ));
            Ok(())
        })?,
    )?;

    let reg = registry.clone();
    lib.set(
        "call",
        lua.create_function(move |_, (method, args, callback): (String, Value, Option<Function>)| {
            let mut registry = reg.borrow_mut();
            if registry.calls.len() + registry.callbacks.len() >= MAX_PENDING {
                return Err(rt(&format!("{MAX_PENDING} service calls may wait at once")));
            }
            let args = luajson::from_lua(&args).map_err(|e| rt(&e))?;
            registry.next_call += 1;
            let id = registry.next_call;
            registry.calls.push(ServiceCall {
                id,
                method: method.chars().take(64).collect(),
                args,
            });
            if let Some(callback) = callback {
                registry.callbacks.insert(id, callback);
            }
            Ok(id)
        })?,
    )?;

    let reg = registry.clone();
    lib.set(
        "every",
        lua.create_function(move |_, (seconds, f): (f64, Function)| {
            let mut registry = reg.borrow_mut();
            if !registry.loading {
                return Err(rt("start timers while init.luau runs, at its top level"));
            }
            if registry.timers.len() >= MAX_TIMERS {
                return Err(rt(&format!("{MAX_TIMERS} timers at most")));
            }
            let every = Duration::from_secs_f64(seconds.max(0.0)).max(MIN_EVERY);
            registry.timers.push((every, f));
            Ok(())
        })?,
    )?;

    lib.set(
        "now",
        lua.create_function(|_, ()| Ok(chrono::Utc::now().timestamp_millis() as f64 / 1000.0))?,
    )?;
    lib.set(
        "date",
        lua.create_function(|lua, (seconds, zone): (Option<f64>, Option<String>)| {
            date(lua, seconds, zone.as_deref())
        })?,
    )?;

    let reg = registry;
    lib.set(
        "refresh",
        lua.create_function(move |_, ()| {
            reg.borrow_mut().refresh = true;
            Ok(())
        })?,
    )?;
    Ok(lib)
}

/// `halterio.date(seconds?, "utc" | "local")`: the calendar fields of a
/// moment (now by default) in UTC or this computer's time zone, which the
/// sandbox has no `os.date` for.
fn date(lua: &Lua, seconds: Option<f64>, zone: Option<&str>) -> mlua::Result<Table> {
    use chrono::{Datelike, TimeZone, Timelike};
    let millis = seconds.map_or_else(|| chrono::Utc::now().timestamp_millis(), |s| (s * 1000.0).floor() as i64);
    let utc = chrono::Utc
        .timestamp_millis_opt(millis)
        .single()
        .ok_or_else(|| rt("halterio.date: that moment is out of range"))?;
    let table = lua.create_table()?;
    let fill = |d: chrono::NaiveDateTime, offset: i32| -> mlua::Result<()> {
        table.set("year", d.year())?;
        table.set("month", d.month())?;
        table.set("day", d.day())?;
        table.set("hour", d.hour())?;
        table.set("min", d.minute())?;
        table.set("sec", d.second())?;
        table.set("ms", d.and_utc().timestamp_subsec_millis())?;
        // 1 is Monday, 7 is Sunday.
        table.set("weekday", d.weekday().number_from_monday())?;
        table.set("yday", d.ordinal())?;
        // Seconds east of UTC.
        table.set("offset", offset)?;
        Ok(())
    };
    match zone.unwrap_or("local") {
        "utc" | "UTC" => fill(utc.naive_utc(), 0)?,
        "local" => {
            let local = utc.with_timezone(&chrono::Local);
            fill(local.naive_local(), local.offset().local_minus_utc())?;
        }
        other => return Err(rt(&format!("halterio.date: the zone is \"utc\" or \"local\", not \"{other}\""))),
    }
    Ok(table)
}

fn rt(message: &str) -> mlua::Error {
    mlua::Error::RuntimeError(message.to_owned())
}

fn replaceable_selectors() -> String {
    Slot::ALL
        .into_iter()
        .filter(|slot| slot.replaceable())
        .map(Slot::selector)
        .collect::<Vec<_>>()
        .join(", ")
}

/// What `halterio` holds in a window's code, sorted (`json.encode` for a
/// nested name): the API as it really is, for [`crate::api::describe`].
pub fn library_names() -> Vec<String> {
    let mut names = Vec::new();
    let _ = SharedVm::new(MEMORY_LIMIT, |lua, _| {
        names = crate::api::names_in(&library(lua, "api", crate::api::API_VERSION, true, Rc::default())?);
        Ok(())
    });
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_visual::HandlerArg;

    const CHIP: &str = r###"
        local state = { branch = "?", clicks = 0 }
        halterio.place { at = "#chat-composer", after = function(ctx)
          if not ctx.session then return nil end
          return ui.button { label = state.branch .. " " .. state.clicks, on_click = function()
            state.clicks = state.clicks + 1
            halterio.call("status", { cwd = ctx.session.cwd }, function(r, err)
              state.branch = r and r.branch or ("error: " .. tostring(err))
            end)
          end }
        end }
        halterio.place { at = ".session-row", after = function(ctx) return ui.text { ctx.session.title } end }
        halterio.every(0.25, function() print("tick") end)
    "###;

    fn label(node: &Node) -> String {
        match &node.kind {
            NodeKind::Button { label, .. } => label.clone(),
            NodeKind::Text(t) => t.spans.iter().map(|s| s.text.as_str()).collect(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn a_clock_on_the_new_session_canvas() {
        let runtime = WindowRuntime::load(
            "clock",
            r###"
            halterio.place { at = "#new-session", after = function(ctx)
              local utc = halterio.date(halterio.now(), "utc")
              local here = halterio.date()
              return ui.text { string.format("%02d:%02d:%02d %d %d %d", utc.hour, utc.min, utc.sec,
                utc.weekday, here.offset, utc.year) }
            end }
            halterio.every(1, halterio.refresh)
            "###,
        )
        .unwrap();
        assert_eq!(runtime.placements_in(Slot::NewSession), vec![0]);
        assert_eq!(runtime.timers(), vec![Duration::from_secs(1)]);
        let built = runtime.view(0, &serde_json::json!({ "session": null })).unwrap().render().unwrap();
        let text = label(&built);
        let year: i32 = text.rsplit(' ').next().unwrap().parse().unwrap();
        assert!(year >= 2024, "{text}");
        assert_eq!(text.as_bytes()[2], b':', "{text}");

        let epoch = WindowRuntime::load(
            "epoch",
            r###"
            local d = halterio.date(0, "utc")
            print(d.year, d.month, d.day, d.hour, d.weekday, d.offset)
            local ok, err = pcall(halterio.date, 0, "mars")
            print(ok, tostring(err))
            halterio.place { at = "#new-session", after = function() return nil end }
            "###,
        )
        .unwrap();
        let logs = epoch.logs();
        assert_eq!(logs[0], "1970\t1\t1\t0\t4\t0");
        assert!(logs[1].starts_with("false") && logs[1].contains("\"utc\" or \"local\""), "{logs:?}");
    }

    #[test]
    fn places_builds_calls_and_answers() {
        let runtime = WindowRuntime::load("chip", CHIP).unwrap();
        assert_eq!(runtime.placements_in(Slot::Composer), vec![0]);
        assert_eq!(runtime.placements_in(Slot::SessionRow), vec![1]);
        assert_eq!(runtime.timers(), vec![MIN_EVERY]);

        let ctx = serde_json::json!({ "session": { "id": "c1", "title": "Fix login", "cwd": "/w" } });
        let mut view = runtime.view(0, &ctx).unwrap();
        let tree = view.render().unwrap();
        assert_eq!(label(&tree), "? 0");
        let NodeKind::Button { on_click, .. } = tree.kind else { panic!() };
        view.call(on_click, HandlerArg::None).unwrap();
        let calls = runtime.take_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, "status");
        assert_eq!(calls[0].args, serde_json::json!({ "cwd": "/w" }));
        runtime.answer(calls[0].id, Ok(serde_json::json!({ "branch": "main" }))).unwrap();
        assert!(runtime.take_refresh());
        assert_eq!(label(&view.render().unwrap()), "main 1");

        // Each row's copy reads its own row.
        let row = runtime.view(1, &serde_json::json!({ "session": { "title": "Row B" } })).unwrap();
        let mut row = row;
        assert_eq!(label(&row.render().unwrap()), "Row B");

        // nil draws nothing.
        let mut empty = runtime.view(0, &serde_json::json!({})).unwrap();
        assert!(is_nothing(&empty.render().unwrap()));
    }

    #[test]
    fn errors_answer_the_callback() {
        let runtime = WindowRuntime::load("chip", CHIP).unwrap();
        let ctx = serde_json::json!({ "session": { "cwd": "/w" } });
        let mut view = runtime.view(0, &ctx).unwrap();
        let NodeKind::Button { on_click, .. } = view.render().unwrap().kind else { panic!() };
        view.call(on_click, HandlerArg::None).unwrap();
        let id = runtime.take_calls()[0].id;
        runtime.answer(id, Err("not_approved".into())).unwrap();
        assert_eq!(label(&view.render().unwrap()), "error: not_approved 1");
    }

    #[test]
    fn the_context_is_read_only() {
        let runtime = WindowRuntime::load(
            "x1",
            r###"halterio.place { at = "#session-header", after = function(ctx) ctx.session.title = "x" return ui.text { "y" } end }"###,
        )
        .unwrap();
        let mut view = runtime.view(0, &serde_json::json!({ "session": { "title": "t" } })).unwrap();
        assert!(view.render().is_err());
    }

    #[test]
    fn bad_code_fails_to_load_with_a_reason() {
        for (source, says) in [
            ("halterio.place { at = '#sidebar', after = function() end }", "isn't a place"),
            ("halterio.place { at = '#chat-composer', replace = function() end }", "can't be replaced"),
            ("local x = ", "expected"),
            ("while true do end", "time budget"),
            ("print('hi')", "placed nothing"),
            ("local s = string.rep('x', 100 * 1024 * 1024)", "MB"),
            ("io.open('/etc/passwd')", "nil"),
            ("os.execute('ls')", "nil"),
            ("require('x')", ""),
            ("getfenv(1).x = 1 loadstring('return 1')()", ""),
            ("halterio.place = nil", "readonly"),
        ] {
            let error = WindowRuntime::load("x1", source).err().unwrap_or_default();
            assert!(error.to_lowercase().contains(&says.to_lowercase()), "{source}: {error}");
        }
    }

    #[test]
    fn placing_after_load_is_refused() {
        let runtime = WindowRuntime::load(
            "x1",
            r###"halterio.place { at = "#chat-composer", after = function(ctx)
                 halterio.place { at = "#chat-composer", after = function() end }
                 return ui.text { "x" } end }"###,
        )
        .unwrap();
        let mut view = runtime.view(0, &serde_json::json!({})).unwrap();
        assert!(view.render().unwrap_err().message.contains("top level"));
    }

    #[test]
    fn replaces_where_the_slot_offers_it_and_only_there() {
        let runtime = WindowRuntime::load(
            "rows",
            r###"
            halterio.place { at = ".session-row", replace = function(ctx)
              if ctx.row.compact then return nil end
              return ui.row { ui.icon { "branch" }, ui.text { ctx.session.title, truncate = true } }
            end }
            halterio.place { at = "#session-header", replace = function(ctx) return ui.text { ctx.session.title } end }
            halterio.place { at = "#new-session", replace = function(ctx) return ui.text { "Hello" } end }
            "###,
        )
        .unwrap();
        assert_eq!(
            runtime.placements().iter().map(|p| p.side).collect::<Vec<_>>(),
            vec![Side::Replace; 3]
        );
        runtime.self_check().unwrap();
        // nil hands the place back to Halterio's own.
        let compact = serde_json::json!({ "session": { "title": "t" }, "row": { "compact": true } });
        assert!(is_nothing(&runtime.view(0, &compact).unwrap().render().unwrap()));

        for (source, says) in [
            ("halterio.place { at = '#chat-composer', replace = function() end }", "can't be replaced"),
            (
                "halterio.place { at = '.session-row', replace = function() end }
                 halterio.place { at = '.session-row', replace = function() end }",
                "once per customization",
            ),
            ("halterio.place { at = '.session-row', after = function() end, replace = function() end }", "one of"),
        ] {
            let error = WindowRuntime::load("x1", source).err().unwrap_or_default();
            assert!(error.contains(says), "{source}: {error}");
        }
    }

    #[test]
    fn replaces_and_hides_only_when_allowed() {
        let load = |source: &str, may_replace: bool| {
            let options = Options { may_replace, ..Default::default() };
            WindowRuntime::load_with("rows", source, options).map(|_| ())
        };
        for source in [
            // Written so the manifest check doesn't see it.
            "halterio.place { at = \".session-row\", [\"re\" .. \"place\"] = function() end }",
            "halterio[\"hi\" .. \"de\"] { \"#new-session-mark\" }",
        ] {
            assert_eq!(load(source, true), Ok(()));
            assert!(load(source, false).unwrap_err().contains("waits for the person"), "{source}");
        }
        assert_eq!(
            load("halterio.place { at = \".session-row\", after = function() end }", false),
            Ok(())
        );
    }

    #[test]
    fn hides_only_the_parts_halterio_lets_go() {
        let runtime = WindowRuntime::load(
            "quiet",
            r###"halterio.hide { "#new-session-mark", "#new-session-summary", "#new-session-mark" }
                 halterio.hide(".session-row-agent")"###,
        )
        .unwrap();
        assert_eq!(
            runtime.hidden(),
            vec![Element::NewSessionMark, Element::NewSessionSummary, Element::SessionRowAgent]
        );
        assert!(runtime.placements().is_empty(), "hiding alone is a customization");
        runtime.self_check().unwrap();
        for (source, says) in [
            ("halterio.hide { '#sidebar' }", "isn't a part Halterio hides"),
            ("halterio.hide {}", "takes selectors"),
            ("halterio.hide(1)", "takes selectors"),
            (
                "halterio.place { at = '#new-session', after = function() halterio.hide('#new-session-mark') end }",
                "",
            ),
        ] {
            let loaded = WindowRuntime::load("x1", source);
            match loaded {
                Err(error) => assert!(error.contains(says), "{source}: {error}"),
                Ok(runtime) => assert!(runtime.self_check().unwrap_err().contains("top level"), "{source}"),
            }
        }
    }

    #[test]
    fn the_self_check_finds_a_build_that_fails_and_keeps_real_calls() {
        let broken = WindowRuntime::load(
            "x1",
            r###"halterio.place { at = "#chat-composer", after = function(ctx) return ui.text { "ok" } end }
                 halterio.place { at = ".session-row", after = function(ctx) return ui.nope { } end }"###,
        )
        .unwrap();
        let error = broken.self_check().unwrap_err();
        assert!(error.starts_with(".session-row: "), "{error}");
        assert!(!error.contains("traceback") && !error.contains('\n'), "{error}");

        let calling = WindowRuntime::load(
            "x2",
            r###"halterio.call("warm", {})
                 halterio.place { at = "#chat-composer", after = function(ctx)
                   halterio.call("status", { cwd = ctx.session.cwd }, function() end)
                   return ui.text { ctx.session.branch }
                 end }"###,
        )
        .unwrap();
        calling.self_check().unwrap();
        let calls = calling.take_calls();
        assert_eq!(calls.len(), 1, "the sample build's call is dropped");
        assert_eq!(calls[0].method, "warm");
    }

    #[test]
    fn the_code_reads_its_api_and_pictures() {
        let mut files = std::collections::HashMap::new();
        files.insert("cat.png".to_owned(), std::sync::Arc::<[u8]>::from(vec![1u8, 2, 3]));
        let runtime = WindowRuntime::load_with(
            "pic",
            r###"print(halterio.api)
                 halterio.place { at = "#new-session", after = function() return ui.image { "cat.png", height = 40 } end }"###,
            Options {
                api: 1,
                assets: halterio_visual::Assets::new(files),
                may_replace: false,
            },
        )
        .unwrap();
        assert_eq!(runtime.logs(), vec!["1"]);
        let view = runtime.view(0, &serde_json::json!({})).unwrap();
        assert!(view.assets().get("cat.png").is_some());
    }

    #[test]
    fn a_page_has_a_title_and_a_glyph_for_its_sidebar_item() {
        let runtime = WindowRuntime::load(
            "dash",
            r###"halterio.page { title = "  Dashboard ", icon = "home", build = function(ctx)
                   assert(ctx.session == nil)
                   return ui.text { "Coming soon… in " .. tostring(ctx.project) }
                 end }"###,
        )
        .unwrap();
        let placements = runtime.placements();
        assert_eq!(placements[0].slot, Slot::Page);
        assert_eq!(placements[0].title.as_deref(), Some("Dashboard"));
        assert_eq!(placements[0].icon.as_deref(), Some("home"));
        runtime.self_check().unwrap();
        let mut view = runtime.view(0, &serde_json::json!({ "session": null, "project": "app" })).unwrap();
        assert_eq!(label(&view.render().unwrap()), "Coming soon… in app");

        let plain = WindowRuntime::load(
            "dash",
            r###"halterio.page { title = "Notes", build = function() return ui.text { "n" } end }"###,
        )
        .unwrap();
        assert_eq!(plain.placements()[0].icon.as_deref(), Some(DEFAULT_PAGE_ICON));

        for (source, says) in [
            ("halterio.page { build = function() end }", "needs a title"),
            ("halterio.page { title = 'A' }", "needs build"),
            ("halterio.page { title = 'A', icon = 'sparkles', build = function() end }", "isn't a glyph"),
            (
                "halterio.page { title = 'A', build = function() end } halterio.page { title = 'B', build = function() end }",
                "one page per customization",
            ),
            ("halterio.place { at = '#page', after = function() end }", "halterio.page"),
        ] {
            let error = WindowRuntime::load("x1", source).err().unwrap_or_default();
            assert!(error.contains(says), "{source}: {error}");
        }
    }

    #[test]
    fn a_panel_has_a_title() {
        let runtime = WindowRuntime::load(
            "notes",
            r###"halterio.panel { title = "Notes", build = function(ctx) return ui.column { ui.text { "n" } } end }"###,
        )
        .unwrap();
        let placements = runtime.placements();
        assert_eq!(placements[0].slot, Slot::Panel);
        assert_eq!(placements[0].title.as_deref(), Some("Notes"));
    }
}
