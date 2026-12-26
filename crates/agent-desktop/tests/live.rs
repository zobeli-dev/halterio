//! Runs the pinned CLI against a real app, through the same planner agents use.
//! Ignored by default: it needs a graphical session and an app with a text field.
//!
//! ```bash
//! scripts/fetch-agent-desktop.sh "$(rustc -vV | sed -n 's/host: //p')" /tmp/agent-desktop
//! HALTERIO_AGENT_DESKTOP=/tmp/agent-desktop/agent-desktop LIVE_APP=TextEdit \
//!   cargo test -p halterio-agent-desktop --test live -- --ignored --nocapture
//! ```
//!
//! `LIVE_BUTTON` also clicks a button, and `LIVE_BUTTON_SHOWS` waits for the text
//! it reveals. On macOS the screen must be unlocked: while it's locked, windows
//! lose their window ids and every snapshot fails.

use std::path::PathBuf;
use std::time::Duration;

use halterio_agent_desktop::{Envelope, Plan, Sidecar, apps_in, matching, plan};
use serde_json::{Value, json};

struct Live {
    sidecar: Sidecar,
    app: String,
}

fn live() -> Live {
    let executable = std::env::var(halterio_agent_desktop::ENV_OVERRIDE)
        .expect("set HALTERIO_AGENT_DESKTOP to the CLI");
    let home = tempfile::tempdir().unwrap().keep();
    Live {
        sidecar: Sidecar::new(PathBuf::from(executable), home),
        app: std::env::var("LIVE_APP").expect("set LIVE_APP to a running app"),
    }
}

impl Live {
    fn run(&self, request: Value) -> Envelope {
        let plan: Plan = plan(request).unwrap();
        println!("$ agent-desktop {}", plan.argv.join(" "));
        let seen = self.sidecar.run(&plan.argv, plan.limit, &|| false).unwrap();
        println!(
            "  {}",
            seen.0.to_string().chars().take(300).collect::<String>()
        );
        seen
    }

    fn must(&self, request: Value) -> Value {
        let seen = self.run(request.clone());
        assert!(seen.ok(), "{request}: {}", seen.0);
        seen.data().clone()
    }

    fn fields(&self) -> Vec<Value> {
        self.must(json!({ "command": "find", "app": self.app, "role": "textfield" }))["matches"]
            .as_array()
            .unwrap()
            .clone()
    }
}

fn secure(field: &Value) -> bool {
    field["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|state| state == "secure"))
}

fn element(field: &Value) -> String {
    field["ref_id"].as_str().unwrap().to_string()
}

#[test]
#[ignore = "needs a graphical session and LIVE_APP"]
fn the_loop_works_on_a_real_app() {
    let live = live();
    assert!(live.must(json!({ "command": "status" }))["version"].is_string());

    let apps = apps_in(&live.must(json!({ "command": "list-apps" })));
    assert!(
        !matching(&apps, &live.app).is_empty(),
        "{} not running",
        live.app
    );

    let tree = live.must(json!({ "command": "snapshot", "app": live.app }));
    assert!(tree["ref_count"].as_u64().unwrap() > 0);
    let map = live.must(json!({ "command": "snapshot", "app": live.app, "skeleton": true }));
    assert!(map["snapshot_id"].is_string());

    // A value that looks like a flag stays a value: this is what keeps agents
    // from reaching --headed through a field's text.
    let field = element(
        live.fields()
            .iter()
            .find(|f| !secure(f))
            .expect("a text field"),
    );
    live.must(json!({ "command": "set-value", "ref": field, "value": "--headed" }));
    let field = element(live.fields().iter().find(|f| !secure(f)).unwrap());
    let read = live.must(json!({ "command": "get", "ref": field, "property": "value" }));
    assert!(read.to_string().contains("--headed"), "{read}");

    let field = element(live.fields().iter().find(|f| !secure(f)).unwrap());
    live.must(json!({ "command": "set-value", "ref": field, "value": "Ada" }));

    // The engine's password guard reads this.
    if let Some(field) = live.fields().iter().find(|f| secure(f)) {
        let states = live.must(json!({
            "command": "get", "ref": element(field), "property": "states",
        }));
        assert!(states.to_string().contains("\"secure\""), "{states}");
        assert!(
            field["value"].is_null(),
            "a password's value reached us: {field}"
        );
    }

    if let Ok(button) = std::env::var("LIVE_BUTTON") {
        let found = live.must(json!({
            "command": "find", "app": live.app, "role": "button", "name": button,
        }));
        let button = element(&found["matches"][0]);
        live.must(json!({ "command": "click", "ref": button }));
        if let Ok(text) = std::env::var("LIVE_BUTTON_SHOWS") {
            live.must(json!({
                "command": "wait", "app": live.app, "text": text, "timeout_ms": 5_000,
            }));
        }
    }
}

#[test]
#[ignore = "needs a graphical session and LIVE_APP"]
fn a_stale_ref_is_reported_not_silently_retargeted() {
    let live = live();
    let seen = live.run(json!({ "command": "click", "ref": "@sdoesnotexist:e1" }));
    assert!(!seen.ok());
    assert!(seen.error_code().is_some(), "{}", seen.0);
}

#[test]
#[ignore = "needs a graphical session and LIVE_APP"]
fn a_command_finishes_inside_its_limit() {
    let live = live();
    let started = std::time::Instant::now();
    live.must(json!({ "command": "list-apps" }));
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// Every flag the planner writes, parsed by the real CLI and acted on by nobody:
/// `--help` ends the command once the arguments before it are accepted, so this
/// is safe on any machine and needs no app. A flag renamed upstream fails here.
#[test]
#[ignore = "needs the agent-desktop CLI"]
fn the_cli_accepts_every_flag_the_planner_writes() {
    let executable = std::env::var(halterio_agent_desktop::ENV_OVERRIDE)
        .expect("set HALTERIO_AGENT_DESKTOP to the CLI");
    let element = "@s1:e1";
    let selected = json!({ "wait_for": "button:Save", "wait_for_gone": "sheet:Saving",
                           "wait_timeout_ms": 100 });
    let merge = |mut request: Value, extra: &Value| {
        for (key, value) in extra.as_object().unwrap() {
            request[key] = value.clone();
        }
        request
    };
    let requests = vec![
        json!({ "command": "status" }),
        json!({ "command": "permissions" }),
        json!({ "command": "version" }),
        json!({ "command": "list-apps" }),
        json!({ "command": "list-windows" }),
        json!({ "command": "list-displays" }),
        json!({ "command": "list-surfaces", "app": "X" }),
        merge(
            json!({
                "command": "snapshot", "app": "X", "surface": "sheet", "skeleton": true,
                "include_bounds": true, "force_electron_a11y": true, "max_depth": 2,
                "timeout_ms": 100,
            }),
            &selected,
        ),
        json!({ "command": "snapshot", "root": element }),
        json!({
            "command": "find", "app": "X", "surface": "menu", "role": "button", "name": "n",
            "value": "v", "text": "t", "description": "d", "native_id": "i",
            "state": ["enabled", "checked=false"], "exact": true, "first": true, "last": true,
            "count_only": true, "nth": 1, "limit": 2, "timeout_ms": 100,
        }),
        json!({ "command": "get", "ref": element, "property": "bounds" }),
        json!({ "command": "is", "ref": element, "property": "enabled" }),
        json!({ "command": "screenshot", "app": "X" }),
        json!({ "command": "screenshot", "window_id": "w-1" }),
        json!({ "command": "screenshot", "screen": 0 }),
        json!({ "command": "wait", "ms": 1 }),
        json!({
            "command": "wait", "ref": element, "predicate": "value", "value": "v",
            "action": "type", "timeout_ms": 1,
        }),
        json!({ "command": "wait", "app": "X", "text": "t", "count": 2 }),
        json!({ "command": "wait", "app": "X", "window_title": "t" }),
        json!({ "command": "wait", "app": "X", "menu": true }),
        json!({ "command": "wait", "app": "X", "menu_closed": true }),
        json!({
            "command": "wait", "app": "X", "event": "window-opened", "window_title": "t",
            "window_id": "w-1",
        }),
        merge(
            json!({ "command": "click", "ref": element, "physical": true, "timeout_ms": 1 }),
            &selected,
        ),
        json!({ "command": "right-click", "ref": element, "physical": true }),
        json!({ "command": "double-click", "ref": element, "timeout_ms": 1 }),
        json!({ "command": "triple-click", "ref": element, "timeout_ms": 1 }),
        json!({ "command": "focus", "ref": element }),
        json!({ "command": "toggle", "ref": element }),
        json!({ "command": "check", "ref": element }),
        json!({ "command": "uncheck", "ref": element }),
        json!({ "command": "expand", "ref": element }),
        json!({ "command": "collapse", "ref": element }),
        json!({ "command": "scroll-to", "ref": element }),
        json!({ "command": "clear", "ref": element }),
        json!({
            "command": "scroll", "ref": element, "direction": "up", "amount": 1,
            "timeout_ms": 1,
        }),
        merge(
            json!({ "command": "type", "ref": element, "text": "t" }),
            &selected,
        ),
        json!({ "command": "set-value", "ref": element, "value": "v", "timeout_ms": 1 }),
        json!({ "command": "select", "ref": element, "value": "v", "timeout_ms": 1 }),
        json!({ "command": "press", "app": "X", "key": "return" }),
        json!({ "command": "press", "window_id": "w-1", "key": "return" }),
        json!({ "command": "hover", "ref": element, "timeout_ms": 1 }),
        json!({ "command": "hover", "x": 1, "y": 2 }),
        json!({
            "command": "drag", "from": element, "to": element, "duration_ms": 1,
            "drop_delay_ms": 1, "timeout_ms": 10,
        }),
        json!({ "command": "drag", "from_x": -1, "from_y": 2, "to_x": 3, "to_y": 4 }),
        json!({ "command": "mouse-move", "x": 1, "y": 2 }),
        json!({
            "command": "mouse-click", "x": 1, "y": 2, "button": "right", "count": 2,
            "modifiers": ["shift", "cmd"],
        }),
        json!({
            "command": "mouse-wheel", "x": 1, "y": 2, "dx": 1, "dy": -3,
            "modifiers": ["alt"],
        }),
        json!({ "command": "launch", "app": "X", "activate": true, "timeout_ms": 1 }),
        json!({ "command": "close-app", "app": "X" }),
        json!({ "command": "focus-window", "app": "X" }),
        json!({ "command": "focus-window", "window_id": "w-1" }),
        json!({ "command": "minimize", "app": "X" }),
        json!({ "command": "maximize", "app": "X" }),
        json!({ "command": "restore", "app": "X" }),
        json!({ "command": "move-window", "app": "X", "x": 1, "y": 2 }),
        json!({ "command": "resize-window", "app": "X", "width": 1, "height": 2 }),
        json!({ "command": "clipboard-get", "format": "file-urls" }),
        json!({ "command": "clipboard-set", "text": "t" }),
        json!({ "command": "clipboard-clear" }),
        json!({ "command": "list-notifications", "app": "X", "text": "t", "limit": 1,
                "physical": true }),
        json!({ "command": "dismiss-notification", "index": 1, "expected_app": "X" }),
        json!({ "command": "dismiss-all-notifications", "app": "X" }),
        json!({ "command": "notification-action", "index": 1, "expected_app": "X",
                "action": "Open" }),
    ];
    let mut wrong = Vec::new();
    for request in requests {
        let plan = plan(request.clone()).unwrap();
        // Values after `--` aren't flags, and would hide the `--help`.
        let flags: Vec<&String> = plan.argv.iter().take_while(|arg| *arg != "--").collect();
        let output = std::process::Command::new(&executable)
            .args(flags)
            .arg("--help")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        if !output.status.success() || !text.contains("Usage:") {
            let reason = String::from_utf8_lossy(&output.stderr);
            wrong.push(format!("{}: {reason}", plan.argv.join(" ")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
