//! A customization's service (`service.luau`): its headless half, run by
//! the engine in a VM of its own on a thread of its own. It's the only part
//! of a customization that may run programs (`commands`) or reach the
//! network (`network`), and it runs at all only once the person allowed it.
//!
//! ```lua
//! halterio.serve("status", function(args)
//!   local r = halterio.run("git", { "-C", args.cwd, "status", "--porcelain=v1", "-b" })
//!   if r.status ~= 0 then error(r.stderr, 0) end
//!   return { text = r.stdout }
//! end)
//! ```
//!
//! Limits: 64 MB, 2 s of Lua work per call (time waiting on a program or a
//! request doesn't count), and the engine stops it after 5 idle minutes.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value, VmState};
use serde_json::Value as Json;

use crate::luajson;

pub const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
/// Lua work per call (and for loading `service.luau`).
pub const CALL_BUDGET: Duration = Duration::from_secs(2);
/// A service with nothing to do this long stops (the engine's job).
pub const IDLE_STOP: Duration = Duration::from_secs(5 * 60);
/// The service's own store, in all.
pub const MAX_STORE_BYTES: usize = 1024 * 1024;
const MAX_LOG_LINES: usize = 200;
const MAX_METHODS: usize = 64;

/// What a service reaches through the engine. Each is held to the guard
/// and to what the person allowed; refusals come back as `Err`.
pub trait ServiceHost {
    /// `{ program, args, cwd?, stdin?, timeout?, env? }` → `{ status, stdout, stderr }`.
    fn run(&self, asked: Json) -> Result<Json, String>;
    /// `{ url, method?, headers?, body?, timeout? }` → `{ status, headers, body }`.
    fn fetch(&self, asked: Json) -> Result<Json, String>;
}

/// One service's live VM.
pub struct ServiceVm {
    lua: Lua,
    methods: Rc<RefCell<BTreeMap<String, Function>>>,
    deadline: Rc<Cell<Option<Instant>>>,
    logs: Rc<RefCell<Vec<String>>>,
    store: Rc<RefCell<Store>>,
}

/// The service's key-value store, kept by the engine between runs.
#[derive(Debug, Default)]
pub struct Store {
    values: serde_json::Map<String, Json>,
    dirty: bool,
}

impl Store {
    pub fn from_json(json: Json) -> Self {
        Self {
            values: match json {
                Json::Object(map) => map,
                _ => serde_json::Map::new(),
            },
            dirty: false,
        }
    }

    fn set(&mut self, key: String, value: Json) -> Result<(), String> {
        let mut next = self.values.clone();
        if value.is_null() {
            next.remove(&key);
        } else {
            next.insert(key, value);
        }
        let size = serde_json::to_vec(&next).map(|v| v.len()).unwrap_or(usize::MAX);
        if size > MAX_STORE_BYTES {
            return Err(format!("the store holds {} KB at most", MAX_STORE_BYTES / 1024));
        }
        self.values = next;
        self.dirty = true;
        Ok(())
    }
}

impl std::fmt::Debug for ServiceVm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServiceVm").field("methods", &self.methods()).finish()
    }
}

impl ServiceVm {
    /// Run `source` once: it registers its methods (`halterio.serve`).
    pub fn load(
        id: &str,
        source: &str,
        host: Rc<dyn ServiceHost>,
        store: Store,
    ) -> Result<Self, String> {
        if source.len() as u64 > crate::manifest::MAX_FILE_BYTES {
            return Err("service.luau is over 256 KB".into());
        }
        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::BIT,
            LuaOptions::default(),
        )
        .map_err(|e| e.to_string())?;
        lua.set_memory_limit(MEMORY_LIMIT).map_err(|e| e.to_string())?;
        let deadline: Rc<Cell<Option<Instant>>> = Rc::default();
        let watched = deadline.clone();
        let ticks = Cell::new(0u32);
        lua.set_interrupt(move |_| {
            let tick = ticks.get().wrapping_add(1);
            ticks.set(tick);
            if tick.is_multiple_of(256)
                && let Some(deadline) = watched.get()
                && Instant::now() > deadline
            {
                return Err(mlua::Error::RuntimeError(
                    "the service ran past its 2 s of work for one call".into(),
                ));
            }
            Ok(VmState::Continue)
        });
        let methods: Rc<RefCell<BTreeMap<String, Function>>> = Rc::default();
        let logs: Rc<RefCell<Vec<String>>> = Rc::default();
        let store = Rc::new(RefCell::new(store));
        let loading = Rc::new(Cell::new(true));
        let lib = library(
            &lua,
            id,
            host,
            methods.clone(),
            logs.clone(),
            store.clone(),
            deadline.clone(),
            loading.clone(),
        )
        .map_err(|e| e.to_string())?;
        lua.globals().set("halterio", lib).map_err(|e| e.to_string())?;
        lua.sandbox(true).map_err(|e| e.to_string())?;
        deadline.set(Some(Instant::now() + CALL_BUDGET));
        let loaded = lua.load(source).set_name("=service").exec();
        deadline.set(None);
        loading.set(false);
        loaded.map_err(|e| describe(&e))?;
        if methods.borrow().is_empty() {
            return Err("service.luau serves nothing: call halterio.serve(\"name\", function(args) … end)".into());
        }
        Ok(Self {
            lua,
            methods,
            deadline,
            logs,
            store,
        })
    }

    /// What it serves.
    pub fn methods(&self) -> Vec<String> {
        self.methods.borrow().keys().cloned().collect()
    }

    /// Answer `method` with `args`.
    pub fn call(&self, method: &str, args: &Json) -> Result<Json, String> {
        let handler = self
            .methods
            .borrow()
            .get(method)
            .cloned()
            .ok_or_else(|| format!("unknown_method: the service doesn't serve \"{method}\""))?;
        self.deadline.set(Some(Instant::now() + CALL_BUDGET));
        let result = luajson::to_lua(&self.lua, args, false)
            .and_then(|args| handler.call::<Value>(args));
        self.deadline.set(None);
        let value = result.map_err(|e| describe(&e))?;
        luajson::from_lua(&value)
    }

    pub fn logs(&self) -> Vec<String> {
        self.logs.borrow().clone()
    }

    /// The store, if a call changed it since the last take (to persist).
    pub fn take_store(&self) -> Option<Json> {
        let mut store = self.store.borrow_mut();
        if !store.dirty {
            return None;
        }
        store.dirty = false;
        Some(Json::Object(store.values.clone()))
    }
}

fn describe(error: &mlua::Error) -> String {
    match error {
        mlua::Error::CallbackError { cause, .. } => describe(cause),
        mlua::Error::RuntimeError(message) => message
            .split_once("\nstack traceback:")
            .map_or(message.as_str(), |(head, _)| head)
            .to_owned(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::MemoryError(_) => format!("the service used more than {} MB", MEMORY_LIMIT >> 20),
        mlua::Error::WithContext { context, cause } => format!("{context}: {}", describe(cause)),
        other => other.to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn library(
    lua: &Lua,
    id: &str,
    host: Rc<dyn ServiceHost>,
    methods: Rc<RefCell<BTreeMap<String, Function>>>,
    logs: Rc<RefCell<Vec<String>>>,
    store: Rc<RefCell<Store>>,
    deadline: Rc<Cell<Option<Instant>>>,
    loading: Rc<Cell<bool>>,
) -> mlua::Result<Table> {
    let lib = lua.create_table()?;
    lib.set("id", id)?;
    lib.set(
        "serve",
        lua.create_function(move |_, (name, f): (String, Function)| {
            if !loading.get() {
                return Err(rt("serve methods while service.luau runs, at its top level"));
            }
            let valid = (1..=64).contains(&name.len())
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.');
            if !valid {
                return Err(rt("a method's name is 1 to 64 letters, digits, _ - ."));
            }
            let mut methods = methods.borrow_mut();
            if methods.len() >= MAX_METHODS && !methods.contains_key(&name) {
                return Err(rt(&format!("{MAX_METHODS} methods at most")));
            }
            methods.insert(name, f);
            Ok(())
        })?,
    )?;

    // Time a host call takes is waiting, not work: the call's deadline
    // moves on by as much.
    let waited = |deadline: &Rc<Cell<Option<Instant>>>, started: Instant| {
        if let Some(at) = deadline.get() {
            deadline.set(Some(at + started.elapsed()));
        }
    };

    let (h, d) = (host.clone(), deadline.clone());
    lib.set(
        "run",
        lua.create_function(move |lua, (program, args, options): (String, Option<Value>, Option<Table>)| {
            let mut asked = serde_json::json!({ "program": program });
            if let Some(args) = args {
                asked["args"] = luajson::from_lua(&args).map_err(|e| rt(&e))?;
            }
            if let Some(options) = options {
                let options = luajson::from_lua(&Value::Table(options)).map_err(|e| rt(&e))?;
                for key in ["cwd", "stdin", "timeout", "env"] {
                    if let Some(v) = options.get(key) {
                        asked[key] = v.clone();
                    }
                }
            }
            let started = Instant::now();
            let ran = h.run(asked);
            waited(&d, started);
            luajson::to_lua(lua, &ran.map_err(|e| rt(&e))?, false)
        })?,
    )?;

    let (h, d) = (host, deadline);
    lib.set(
        "fetch",
        lua.create_function(move |lua, (url, options): (String, Option<Table>)| {
            let mut asked = serde_json::json!({ "url": url });
            if let Some(options) = options {
                let options = luajson::from_lua(&Value::Table(options)).map_err(|e| rt(&e))?;
                for key in ["method", "headers", "body", "timeout"] {
                    if let Some(v) = options.get(key) {
                        asked[key] = v.clone();
                    }
                }
            }
            let started = Instant::now();
            let fetched = h.fetch(asked);
            waited(&d, started);
            luajson::to_lua(lua, &fetched.map_err(|e| rt(&e))?, false)
        })?,
    )?;

    let s = store.clone();
    lib.set(
        "get",
        lua.create_function(move |lua, key: String| {
            let value = s.borrow().values.get(&key).cloned().unwrap_or(Json::Null);
            luajson::to_lua(lua, &value, false)
        })?,
    )?;
    let s = store;
    lib.set(
        "set",
        lua.create_function(move |_, (key, value): (String, Value)| {
            let value = luajson::from_lua(&value).map_err(|e| rt(&e))?;
            s.borrow_mut().set(key, value).map_err(|e| rt(&e))
        })?,
    )?;

    let json = lua.create_table()?;
    json.set(
        "encode",
        lua.create_function(|_, value: Value| {
            let value = luajson::from_lua(&value).map_err(|e| rt(&e))?;
            Ok(value.to_string())
        })?,
    )?;
    json.set(
        "decode",
        lua.create_function(|lua, text: String| {
            let value: Json = serde_json::from_str(&text).map_err(|e| rt(&format!("not JSON: {e}")))?;
            luajson::to_lua(lua, &value, false)
        })?,
    )?;
    lib.set("json", json)?;

    lua.globals().set(
        "print",
        lua.create_function(move |_, args: mlua::Variadic<Value>| {
            let mut logs = logs.borrow_mut();
            if logs.len() >= MAX_LOG_LINES {
                logs.remove(0);
            }
            let line: Vec<String> = args
                .iter()
                .map(|v| match v {
                    Value::String(s) => s.to_string_lossy().to_string(),
                    other => luajson::from_lua(other)
                        .map(|j| j.to_string())
                        .unwrap_or_else(|_| other.type_name().to_owned()),
                })
                .collect();
            logs.push(line.join("\t"));
            Ok(())
        })?,
    )?;
    Ok(lib)
}

fn rt(message: &str) -> mlua::Error {
    mlua::Error::RuntimeError(message.to_owned())
}

/// What `halterio` holds in a service's code, sorted: the API as it really
/// is, for [`crate::api::describe`].
pub fn library_names() -> Vec<String> {
    struct Nowhere;
    impl ServiceHost for Nowhere {
        fn run(&self, _: Json) -> Result<Json, String> {
            Err("no host".into())
        }
        fn fetch(&self, _: Json) -> Result<Json, String> {
            Err("no host".into())
        }
    }
    let lua = Lua::new();
    library(
        &lua,
        "api",
        Rc::new(Nowhere),
        Rc::default(),
        Rc::default(),
        Rc::default(),
        Rc::default(),
        Rc::default(),
    )
    .map(|lib| crate::api::names_in(&lib))
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        delay: Duration,
    }

    impl ServiceHost for Fake {
        fn run(&self, asked: Json) -> Result<Json, String> {
            std::thread::sleep(self.delay);
            if asked["program"] == "git" {
                Ok(serde_json::json!({ "status": 0, "stdout": "## main\n M a.rs\n", "stderr": "" }))
            } else {
                Err(format!("This customization doesn't run {}", asked["program"]))
            }
        }
        fn fetch(&self, _: Json) -> Result<Json, String> {
            Err("network isn't allowed".into())
        }
    }

    fn load(source: &str, delay: Duration) -> Result<ServiceVm, String> {
        ServiceVm::load("t1", source, Rc::new(Fake { delay }), Store::default())
    }

    #[test]
    fn serves_runs_and_stores() {
        let vm = load(
            r###"
            halterio.serve("status", function(args)
              local r = halterio.run("git", { "-C", args.cwd, "status" })
              local n = (halterio.get("n") or 0) + 1
              halterio.set("n", n)
              print("asked", n)
              return { branch = string.match(r.stdout, "## (%S+)"), n = n }
            end)"###,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(vm.methods(), vec!["status"]);
        let answer = vm.call("status", &serde_json::json!({ "cwd": "/w" })).unwrap();
        assert_eq!(answer, serde_json::json!({ "branch": "main", "n": 1 }));
        assert_eq!(vm.take_store(), Some(serde_json::json!({ "n": 1 })));
        assert_eq!(vm.take_store(), None);
        assert_eq!(vm.logs(), vec!["asked\t1"]);
        assert!(vm.call("nope", &Json::Null).unwrap_err().starts_with("unknown_method"));
    }

    #[test]
    fn refusals_and_errors_reach_the_caller() {
        let vm = load(
            r###"halterio.serve("sh", function() return halterio.run("sh", { "-c", "id" }) end)
               halterio.serve("boom", function() error("bad input", 0) end)"###,
            Duration::ZERO,
        )
        .unwrap();
        assert!(vm.call("sh", &Json::Null).unwrap_err().contains("doesn't run"));
        assert_eq!(vm.call("boom", &Json::Null).unwrap_err(), "bad input");
    }

    #[test]
    fn work_is_budgeted_but_waiting_is_not() {
        let vm = load(
            r###"halterio.serve("spin", function() while true do end end)
               halterio.serve("wait", function() halterio.run("git", {}) return "done" end)"###,
            Duration::from_millis(2300),
        )
        .unwrap();
        let started = Instant::now();
        assert!(vm.call("spin", &Json::Null).unwrap_err().contains("2 s"));
        assert!(started.elapsed() < Duration::from_secs(4));
        // 2.3 s inside a program is waiting, not work.
        assert_eq!(vm.call("wait", &Json::Null).unwrap(), "done");
    }

    #[test]
    fn the_store_is_bounded() {
        let vm = load(
            r###"halterio.serve("fill", function() halterio.set("x", string.rep("y", 2 * 1024 * 1024)) end)"###,
            Duration::ZERO,
        )
        .unwrap();
        assert!(vm.call("fill", &Json::Null).unwrap_err().contains("KB"));
    }

    #[test]
    fn serving_later_or_nothing_fails() {
        assert!(load("print('x')", Duration::ZERO).unwrap_err().contains("serves nothing"));
        let vm = load(
            r###"halterio.serve("late", function() halterio.serve("x", function() end) end)"###,
            Duration::ZERO,
        )
        .unwrap();
        assert!(vm.call("late", &Json::Null).unwrap_err().contains("top level"));
    }
}
