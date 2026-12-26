//! One Luau VM that several views share (Halterio).
//!
//! An agent's visual owns its VM: one script, one view. A customization
//! (docs/customizations.md) is one script that places views in many spots
//! of the window: a chip in the composer, a badge on every sidebar row. Its
//! views share the script's state, so they share its VM: [`SharedVm`] is
//! the sandbox [`Visual::load`] builds, kept, and [`SharedVm::view`] makes a
//! [`Visual`] whose view is any function of it, rendered and called exactly
//! like an agent's visual (same node tree, same handlers, same renderer).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value, VmState};

use crate::{MAX_LOG_LINES, NumberFormat, Visual, VisualError, nice_ticks, node};

/// A sandboxed VM's pieces, as [`Visual::load`] and [`SharedVm`] build them.
pub(crate) struct Parts {
    pub lua: Lua,
    pub deadline: Rc<Cell<Option<Instant>>>,
    pub logs: Rc<RefCell<Vec<String>>>,
    pub randomseed: Function,
}

impl Parts {
    /// A Luau VM with the safe standard libraries, `ui` (the prelude),
    /// `print` into a bounded log, a memory cap, and an interrupt that ends
    /// any call past the deadline. `setup` adds globals of its own before
    /// the VM is sandboxed (globals read-only from then on).
    pub fn new(
        memory_limit: usize,
        setup: impl FnOnce(&Lua, &Table) -> mlua::Result<()>,
    ) -> Result<Self, VisualError> {
        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::BIT,
            LuaOptions::default(),
        )?;
        lua.set_memory_limit(memory_limit)?;

        let deadline: Rc<Cell<Option<Instant>>> = Rc::default();
        let ticks = Cell::new(0u32);
        let watched = deadline.clone();
        lua.set_interrupt(move |_| {
            // Reading the clock on every safepoint is measurable; every 256th
            // is plenty to stop a runaway loop within a few milliseconds.
            let tick = ticks.get().wrapping_add(1);
            ticks.set(tick);
            if tick.is_multiple_of(256)
                && let Some(deadline) = watched.get()
                && Instant::now() > deadline
            {
                return Err(mlua::Error::RuntimeError(
                    "the script ran past its time budget (an endless loop, or too much work \
                     per render; precompute data at the top level)"
                        .into(),
                ));
            }
            Ok(VmState::Continue)
        });

        let globals = lua.globals();
        let logs: Rc<RefCell<Vec<String>>> = Rc::default();
        let sink = logs.clone();
        globals.set(
            "print",
            lua.create_function(move |_, args: mlua::Variadic<Value>| {
                let mut logs = sink.borrow_mut();
                if logs.len() < MAX_LOG_LINES {
                    let line: Vec<String> = args.iter().map(node::value_text).collect();
                    logs.push(line.join("\t"));
                }
                Ok(())
            })?,
        )?;
        let ui: Table = lua
            .load(include_str!("prelude.luau"))
            .set_name("=ui")
            .eval()?;
        ui.set(
            "fmt",
            lua.create_function(|_, (value, options): (f64, Option<Table>)| {
                let mut format = NumberFormat::default();
                if let Some(o) = options {
                    format.prefix = o.get::<Option<String>>("prefix")?.unwrap_or_default();
                    format.unit = o.get::<Option<String>>("unit")?.unwrap_or_default();
                    format.decimals = o
                        .get::<Option<f64>>("decimals")?
                        .map(|d| d.clamp(0.0, 6.0) as u8);
                }
                Ok(format.format(value))
            })?,
        )?;
        ui.set(
            "ticks",
            lua.create_function(|_, (lo, hi, count): (f64, f64, Option<usize>)| {
                Ok(nice_ticks(lo, hi, count.unwrap_or(5)))
            })?,
        )?;
        globals.set("ui", ui)?;
        setup(&lua, &globals)?;
        let math: Table = globals.get("math")?;
        let randomseed: Function = math.get("randomseed")?;
        lua.sandbox(true)?;
        Ok(Self {
            lua,
            deadline,
            logs,
            randomseed,
        })
    }
}

/// A sandboxed VM kept for many views. Cheap to clone (it's a handle).
#[derive(Clone)]
pub struct SharedVm {
    lua: Lua,
    deadline: Rc<Cell<Option<Instant>>>,
    logs: Rc<RefCell<Vec<String>>>,
    randomseed: Function,
}

impl SharedVm {
    /// A VM capped at `memory_limit` bytes. `setup` adds globals before the
    /// sandbox closes (a customization's `halterio` library).
    pub fn new(
        memory_limit: usize,
        setup: impl FnOnce(&Lua, &Table) -> mlua::Result<()>,
    ) -> Result<Self, VisualError> {
        let Parts {
            lua,
            deadline,
            logs,
            randomseed,
        } = Parts::new(memory_limit, setup)?;
        Ok(Self {
            lua,
            deadline,
            logs,
            randomseed,
        })
    }

    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Run `f` with the interrupt armed for `budget`.
    pub fn run<R>(
        &self,
        budget: Duration,
        f: impl FnOnce(&Lua) -> mlua::Result<R>,
    ) -> Result<R, VisualError> {
        let outer = self.deadline.get();
        self.deadline.set(Some(Instant::now() + budget));
        let result = f(&self.lua);
        self.deadline.set(outer);
        Ok(result?)
    }

    /// Lines the VM printed, oldest first (bounded).
    pub fn logs(&self) -> Vec<String> {
        self.logs.borrow().clone()
    }

    /// Forget the printed lines.
    pub fn clear_logs(&self) {
        self.logs.borrow_mut().clear();
    }

    /// A view rendered from `view` (a function of no arguments returning a
    /// node), with its handlers and draws budgeted as `budget`.
    pub fn view(&self, view: Function, seed: u64, budget: Duration) -> Visual {
        Visual {
            lua: self.lua.clone(),
            view,
            handlers: Vec::new(),
            randomseed: self.randomseed.clone(),
            seed: (seed & 0x7fff_ffff) as i64,
            deadline: self.deadline.clone(),
            logs: self.logs.clone(),
            assets: crate::Assets::default(),
            budget,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_share_the_scripts_state() {
        let vm = SharedVm::new(8 << 20, |_, _| Ok(())).unwrap();
        let module: Table = vm
            .run(Duration::from_millis(100), |lua| {
                lua.load(
                    "local s = { n = 0 }
                     return {
                       a = function() return ui.button { label = 'n ' .. s.n, on_click = function() s.n = s.n + 1 end } end,
                       b = function() return ui.text { 'b sees ' .. s.n } end,
                     }",
                )
                .eval()
            })
            .unwrap();
        let mut a = vm.view(module.get("a").unwrap(), 1, Duration::from_millis(50));
        let mut b = vm.view(module.get("b").unwrap(), 1, Duration::from_millis(50));
        let tree = a.render().unwrap();
        let crate::NodeKind::Button { on_click, .. } = tree.kind else {
            panic!("a button");
        };
        a.call(on_click, crate::HandlerArg::None).unwrap();
        let crate::NodeKind::Text(text) = b.render().unwrap().kind else {
            panic!("text");
        };
        assert_eq!(
            text.spans.iter().map(|s| s.text.as_str()).collect::<String>(),
            "b sees 1"
        );
    }

    #[test]
    fn a_runaway_view_fails_within_its_budget() {
        let vm = SharedVm::new(8 << 20, |_, _| Ok(())).unwrap();
        let view: Function = vm
            .run(Duration::from_millis(100), |lua| {
                lua.load("return function() while true do end end").eval()
            })
            .unwrap();
        let mut visual = vm.view(view, 1, Duration::from_millis(20));
        let started = Instant::now();
        let error = visual.render().unwrap_err();
        assert!(error.message.contains("time budget"), "{}", error.message);
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn setup_globals_are_read_only_to_scripts() {
        let vm = SharedVm::new(8 << 20, |lua, globals| {
            let lib = lua.create_table()?;
            lib.set("answer", 42)?;
            globals.set("host", lib)
        })
        .unwrap();
        let answer: i64 = vm
            .run(Duration::from_millis(100), |lua| lua.load("return host.answer").eval())
            .unwrap();
        assert_eq!(answer, 42);
        let tampered = vm.run(Duration::from_millis(100), |lua| {
            lua.load("host.answer = 1").exec()
        });
        assert!(tampered.is_err(), "the sandbox keeps setup globals read-only");
    }
}
