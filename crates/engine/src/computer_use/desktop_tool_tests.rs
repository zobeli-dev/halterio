//! The rules around the `desktop` tool, with a scripted CLI standing in for
//! agent-desktop. It logs every argv, so a test can prove a refused command
//! never reached it. The real CLI is covered by `crates/agent-desktop/tests/live.rs`.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use halterio_agent_desktop::Sidecar;
use serde_json::{Value, json};

use super::*;

#[derive(Default)]
struct Screen {
    secure_input: Arc<AtomicBool>,
    concealed: Arc<AtomicBool>,
    /// What the OS says is under every point; unknown otherwise.
    under: Option<TargetApp>,
}

impl Desktop for Screen {
    fn display(&self) -> anyhow::Result<ScreenRect> {
        anyhow::bail!("not used")
    }
    fn capture(&self, _: ScreenRect) -> anyhow::Result<Rgba> {
        anyhow::bail!("not used")
    }
    fn send(&self, _: &InputEvent) -> anyhow::Result<()> {
        anyhow::bail!("not used")
    }
    fn secure_input(&self) -> bool {
        self.secure_input.load(Ordering::SeqCst)
    }
    fn target_at(&self, _: f64, _: f64) -> Option<TargetApp> {
        self.under.clone()
    }
    fn clipboard_concealed(&self) -> bool {
        self.concealed.load(Ordering::SeqCst)
    }
}

const SCRIPT: &str = r##"#!/bin/sh
echo "$*" >> "__LOG__"
case "$1" in
list-apps) cat <<'J'
{"ok":true,"data":{"apps":[
 {"name":"Notes","bundle_id":"com.apple.Notes","pid":1,"presentation":"foreground"},
 {"name":"Zen","bundle_id":"app.zen","pid":2},
 {"name":"Zen","bundle_id":"app.zen","pid":3},
 {"name":"Terminal","bundle_id":"com.apple.Terminal","pid":4},
 {"name":"1Password","bundle_id":"com.1password.1password","pid":5},
 {"name":"1Password","pid":6},
 {"name":"Halterio Dev","bundle_id":"dev.halterio.dev.abc","pid":7},
 {"name":"gnome-terminal-server","pid":8},
 {"name":"WindowsTerminal","pid":9}
]}}
J
;;
list-windows) cat <<'J'
{"ok":true,"data":[
 {"id":"w-1","pid":1,"app_name":"Notes","title":"Groceries","bounds":{"x":0,"y":0,"width":100,"height":100}},
 {"id":"w-4","pid":4,"app_name":"Terminal","title":"ssh prod secrets","bounds":{"x":200,"y":0,"width":100,"height":100}}
]}
J
;;
snapshot) echo '{"ok":true,"data":{"snapshot_id":"s1","ref_count":2,"tree":{"role":"window","children":[{"role":"textfield","ref_id":"@s1:e1"},{"role":"textfield","ref_id":"@s1:e2","states":["secure"]}]}}}' ;;
get)
  if [ "$2" = "@s1:e2" ]; then echo '{"ok":true,"data":{"property":"states","value":["secure"]}}'
  else echo '{"ok":true,"data":{"property":"states","value":[]}}'; fi ;;
screenshot) echo '{"ok":true,"data":{"data":"iVBORw0KGgoAAAANSUhEUgAAAAIAAAADCAYAAAC56t6BAAAAAA==","format":"png"}}' ;;
list-notifications) cat <<'J'
{"ok":true,"data":[
 {"index":1,"app_name":"Mail","title":"Hello"},
 {"index":2,"app_name":"1Password","title":"Your code is 123456"}
]}
J
;;
clipboard-get) echo '{"ok":true,"data":{"type":"text","text":"copied"}}' ;;
failing) echo '{"ok":false,"error":{"code":"ACTION_FAILED"}}' ;;
huge) ;;
slow) exec sleep 30 ;;
*) echo '{"ok":true,"data":{"action":"'"$1"'"}}' ;;
esac
"##;

struct Rig {
    service: ComputerUse,
    log: PathBuf,
    home: PathBuf,
    secure_input: Arc<AtomicBool>,
    concealed: Arc<AtomicBool>,
    _dir: tempfile::TempDir,
}

fn cli(dir: &Path, log: &Path, script: &str) -> PathBuf {
    let path = dir.join("agent-desktop");
    std::fs::write(&path, script.replace("__LOG__", log.to_str().unwrap())).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn rig_with(script: &str) -> Rig {
    rig_over(script, None)
}

fn rig_over(script: &str, under: Option<TargetApp>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let home = dir.path().join("home");
    let executable = cli(dir.path(), &log, script);
    let secure_input = Arc::new(AtomicBool::new(false));
    let concealed = Arc::new(AtomicBool::new(false));
    let service = ComputerUse::new(
        Box::new(Screen {
            secure_input: secure_input.clone(),
            concealed: concealed.clone(),
            under,
        }),
        Timing::instant(),
    )
    .with_agent_desktop(Some(Sidecar::new(executable, home.clone())));
    service.set_enabled(true).unwrap();
    Rig {
        service,
        log,
        home,
        secure_input,
        concealed,
        _dir: dir,
    }
}

fn rig() -> Rig {
    rig_with(SCRIPT)
}

impl Rig {
    fn call(&self, request: Value) -> Result<apps::AppObservation, ComputerUseError> {
        self.service.desktop_tool("agent", request)
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn ran(&self, command: &str) -> bool {
        self.calls().lines().any(|line| line.starts_with(command))
    }

    fn snapshot(&self) {
        self.call(json!({ "command": "snapshot", "app": "Notes" }))
            .unwrap();
    }
}

#[test]
fn nothing_runs_until_the_user_turns_it_on() {
    let rig = rig();
    rig.service.set_enabled(false).unwrap();
    let error = rig.call(json!({ "command": "status" })).unwrap_err();
    assert_eq!(error, ComputerUseError::Disabled);
    assert!(rig.calls().is_empty(), "{}", rig.calls());
}

#[test]
fn a_snapshot_runs_and_is_shown_to_the_side_pane() {
    let rig = rig();
    let seen = rig
        .call(json!({ "command": "snapshot", "app": "notes" }))
        .unwrap();
    assert_eq!(seen.app, "Notes");
    assert_eq!(seen.id.as_deref(), Some("com.apple.Notes"));
    assert!(seen.tree.contains("@s1:e1"), "{}", seen.tree);
    assert!(rig.ran("snapshot --app=notes --interactive-only --compact"));
    let view = rig.service.view();
    assert_eq!(view.app.as_deref(), Some("Notes"));
    assert_eq!(view.last_action.as_deref(), Some("snapshot in Notes"));
    assert!(!view.busy);
}

#[test]
fn protected_apps_are_refused_before_the_command_runs() {
    let rig = rig();
    for app in [
        "Terminal",
        "com.apple.Terminal",
        "1Password",
        "Halterio Dev",
        "gnome-terminal-server",
        "WindowsTerminal",
    ] {
        for request in [
            json!({ "command": "snapshot", "app": app }),
            json!({ "command": "find", "app": app, "role": "button" }),
            json!({ "command": "screenshot", "app": app }),
            json!({ "command": "press", "app": app, "key": "return" }),
            json!({ "command": "minimize", "app": app }),
            json!({ "command": "wait", "app": app, "text": "password" }),
        ] {
            let error = rig.call(request.clone()).unwrap_err();
            assert!(
                matches!(error, ComputerUseError::Protected { .. }),
                "{request}: {error}"
            );
        }
    }
    let calls = rig.calls();
    assert!(calls.lines().all(|line| line == "list-apps"), "{calls}");
}

#[test]
fn a_name_shared_with_a_protected_process_is_refused() {
    // Two processes answer to "1Password"; only one has a bundle id.
    let rig = rig();
    assert!(matches!(
        rig.call(json!({ "command": "snapshot", "app": "1password" })),
        Err(ComputerUseError::Protected { .. })
    ));
}

#[test]
fn launching_a_protected_app_by_id_is_refused() {
    let rig = rig();
    assert!(matches!(
        rig.call(json!({ "command": "launch", "app": "com.apple.Terminal" })),
        Err(ComputerUseError::Protected { .. })
    ));
    assert!(!rig.ran("launch"));
    rig.call(json!({ "command": "launch", "app": "TextEdit" }))
        .unwrap();
    assert!(rig.ran("launch -- TextEdit"));
}

#[test]
fn an_app_that_is_not_running_is_reported() {
    let rig = rig();
    let error = rig
        .call(json!({ "command": "snapshot", "app": "Pages" }))
        .unwrap_err();
    assert!(error.to_string().contains("launch"), "{error}");
    assert!(!rig.ran("snapshot"));
}

#[test]
fn only_refs_this_agent_was_shown_are_accepted() {
    let rig = rig();
    let made_up = rig
        .call(json!({ "command": "click", "ref": "@s1:e1" }))
        .unwrap_err();
    assert!(made_up.to_string().contains("snapshot"), "{made_up}");
    assert!(!rig.ran("click"));
    rig.snapshot();
    rig.call(json!({ "command": "click", "ref": "@s1:e1" }))
        .unwrap();
    assert!(rig.ran("click @s1:e1"));
    assert!(
        rig.call(json!({ "command": "click", "ref": "@s1:e99" }))
            .is_err()
    );
}

#[test]
fn a_new_holder_starts_with_nothing() {
    let rig = rig();
    rig.snapshot();
    {
        // The first agent's lease has run out.
        let mut state = rig.service.state.lock().unwrap();
        state.lease.as_mut().unwrap().last = Instant::now() - LEASE_IDLE;
    }
    let error = rig
        .service
        .desktop_tool("another", json!({ "command": "click", "ref": "@s1:e1" }))
        .unwrap_err();
    assert!(error.to_string().contains("snapshot"), "{error}");
    assert!(!rig.ran("click"));
}

#[test]
fn another_agent_waits_for_the_lease() {
    let rig = rig();
    rig.snapshot();
    let error = rig
        .service
        .desktop_tool("another", json!({ "command": "status" }))
        .unwrap_err();
    assert!(matches!(error, ComputerUseError::InUse(_)), "{error}");
}

#[test]
fn windows_of_protected_apps_are_never_shown_or_usable() {
    let rig = rig();
    let seen = rig.call(json!({ "command": "list-windows" })).unwrap();
    assert!(seen.tree.contains("Groceries"), "{}", seen.tree);
    assert!(!seen.tree.contains("secrets"), "{}", seen.tree);
    rig.call(json!({ "command": "snapshot", "window_id": "w-1" }))
        .unwrap();
    assert!(
        rig.call(json!({ "command": "snapshot", "window_id": "w-4" }))
            .is_err()
    );
    assert!(!rig.ran("snapshot --window-id=w-4"));
    let scoped = rig
        .call(json!({ "command": "list-windows", "app": "Notes" }))
        .unwrap();
    assert!(scoped.tree.contains("w-1") && !scoped.tree.contains("w-4"));
}

#[test]
fn password_fields_are_never_read_or_filled() {
    let rig = rig();
    rig.snapshot();
    for request in [
        json!({ "command": "type", "ref": "@s1:e2", "text": "x" }),
        json!({ "command": "set-value", "ref": "@s1:e2", "value": "x" }),
        json!({ "command": "clear", "ref": "@s1:e2" }),
        json!({ "command": "get", "ref": "@s1:e2", "property": "value" }),
    ] {
        let error = rig.call(request.clone()).unwrap_err();
        assert!(error.to_string().contains("password"), "{request}: {error}");
    }
    let calls = rig.calls();
    assert!(!calls.contains("type "), "{calls}");
    assert!(!calls.contains("set-value "), "{calls}");
    assert!(!calls.contains("clear "), "{calls}");
    assert!(!calls.contains("--property=value"), "{calls}");
    rig.call(json!({ "command": "type", "ref": "@s1:e1", "text": "hello" }))
        .unwrap();
    assert!(rig.ran("type @s1:e1 -- hello"));
}

#[test]
fn nothing_is_typed_while_secure_input_is_on() {
    let rig = rig();
    rig.snapshot();
    rig.secure_input.store(true, Ordering::SeqCst);
    assert_eq!(
        rig.call(json!({ "command": "press", "app": "Notes", "key": "a" }))
            .unwrap_err(),
        ComputerUseError::SecureInput
    );
    assert_eq!(
        rig.call(json!({ "command": "type", "ref": "@s1:e1", "text": "x" }))
            .unwrap_err(),
        ComputerUseError::SecureInput
    );
    assert!(!rig.ran("press") && !rig.ran("type"));
}

#[test]
fn system_shortcuts_are_refused() {
    let rig = rig();
    let error = rig
        .call(json!({ "command": "press", "app": "Notes", "key": "cmd+space" }))
        .unwrap_err();
    assert!(error.to_string().contains("system shortcut"), "{error}");
    assert!(!rig.ran("press"));
    rig.call(json!({ "command": "press", "app": "Notes", "key": "cmd+s" }))
        .unwrap();
    assert!(rig.ran("press --app=Notes -- cmd+s"));
}

#[test]
fn turning_it_off_forgets_what_was_seen() {
    let rig = rig();
    rig.snapshot();
    assert!(rig.home.exists());
    rig.service.set_enabled(false).unwrap();
    assert!(!rig.home.exists(), "stored snapshots must go");
    rig.service.set_enabled(true).unwrap();
    assert!(
        rig.call(json!({ "command": "click", "ref": "@s1:e1" }))
            .is_err()
    );
    assert!(!rig.ran("click"));
}

#[test]
fn turning_it_off_stops_a_running_command() {
    let rig = Arc::new(rig_with(&SCRIPT.replace(
        "*) echo '{\"ok\":true,\"data\":{\"action\":\"'\"$1\"'\"}}' ;;",
        "*) exec sleep 30 ;;",
    )));
    let running = rig.clone();
    let call = std::thread::spawn(move || running.call(json!({ "command": "wait", "ms": 25000 })));
    while !rig.service.view().busy {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(50));
    rig.service.set_enabled(false).unwrap();
    assert_eq!(call.join().unwrap().unwrap_err(), ComputerUseError::Stopped);
    assert!(!rig.service.view().busy);
}

#[test]
fn the_inventory_collapses_helpers_and_marks_what_is_off_limits() {
    let rig = rig();
    let seen = rig.call(json!({ "command": "list-apps" })).unwrap();
    let body: Value = serde_json::from_str(&seen.tree).unwrap();
    let apps = body["data"]["apps"].as_array().unwrap();
    let named = |name: &str| {
        apps.iter()
            .filter(|a| a["name"] == name)
            .collect::<Vec<_>>()
    };
    assert_eq!(named("Zen").len(), 1, "{apps:?}");
    assert!(named("Notes")[0].get("off_limits").is_none());
    assert_eq!(named("Notes")[0]["presentation"], "foreground");
    assert!(named("Terminal")[0]["off_limits"].is_string());
    assert!(named("Halterio Dev")[0]["off_limits"].is_string());
}

#[test]
fn a_screenshot_comes_back_as_an_image_for_the_agent_and_the_pane() {
    let rig = rig();
    let seen = rig
        .call(json!({ "command": "screenshot", "app": "Notes" }))
        .unwrap();
    assert_eq!(seen.image, Some((2, 3)));
    assert!(seen.png.is_some());
    assert!(!seen.tree.contains("iVBOR"), "{}", seen.tree);
    let frame = rig.service.view().frame.expect("the pane shows it");
    assert_eq!((frame.width, frame.height), (2, 3));
}

fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_pane_shows_the_app_whatever_the_agent_asked_for() {
    let rig = rig();
    let seen = rig
        .call(json!({ "command": "snapshot", "app": "Notes" }))
        .unwrap();
    assert!(seen.png.is_none(), "the agent gets only what it asked for");
    until("a preview", || rig.service.view().frame.is_some());
    assert!(rig.ran("screenshot --app=Notes"), "{}", rig.calls());
    assert_eq!(rig.service.view().app.as_deref(), Some("Notes"));
}

#[test]
fn a_command_with_no_app_leaves_the_pane_on_the_app() {
    let rig = rig();
    rig.snapshot();
    until("a preview", || rig.service.view().frame.is_some());
    rig.call(json!({ "command": "status" })).unwrap();
    let view = rig.service.view();
    assert_eq!(view.app.as_deref(), Some("Notes"));
    assert!(view.frame.is_some(), "the picture went away");
    assert_eq!(view.last_action.as_deref(), Some("status"));
}

#[test]
fn listing_an_apps_windows_shows_it_too() {
    let rig = rig();
    rig.call(json!({ "command": "list-windows", "app": "Notes" }))
        .unwrap();
    until("a preview", || rig.service.view().frame.is_some());
    assert_eq!(rig.service.view().app.as_deref(), Some("Notes"));
}

#[test]
fn a_window_a_command_names_is_the_one_shown() {
    let rig = rig();
    rig.call(json!({ "command": "list-windows" })).unwrap();
    rig.call(json!({ "command": "snapshot", "window_id": "w-1" }))
        .unwrap();
    until("a preview", || rig.ran("screenshot --window-id=w-1"));
}

#[test]
fn an_app_with_several_windows_shows_the_front_one() {
    let rig = rig_with(&SCRIPT.replace(
        "screenshot) echo",
        r#"screenshot) if [ "$2" = "--app=Notes" ]; then echo '{"ok":false,"error":{"code":"AMBIGUOUS_TARGET","details":{"candidates":[{"id":"w-8","visible":true,"is_focused":false},{"id":"w-9","visible":true,"is_focused":true}]}}}'; exit 0; fi; echo"#,
    ));
    rig.snapshot();
    until("a preview", || rig.service.view().frame.is_some());
    assert!(rig.ran("screenshot --window-id=w-9"), "{}", rig.calls());
}

#[test]
fn switching_apps_drops_the_last_apps_picture() {
    let rig = rig_with(&SCRIPT.replace(
        "screenshot) echo",
        r#"screenshot) case "$2" in *Zen*) exit 1 ;; esac; echo"#,
    ));
    rig.snapshot();
    until("a preview", || rig.service.view().frame.is_some());
    rig.call(json!({ "command": "snapshot", "app": "Zen" }))
        .unwrap();
    let view = rig.service.view();
    assert_eq!(view.app.as_deref(), Some("Zen"));
    assert!(view.frame.is_none(), "Notes shown under Zen's name");
}

#[test]
fn a_launched_app_is_checked_before_it_is_shown() {
    // Launched under a name the protected list doesn't know, and running as
    // something it does: the inventory is what tells them apart.
    let rig = rig_with(&SCRIPT.replace(
        r#"{"name":"Notes","bundle_id":"com.apple.Notes","pid":1,"presentation":"foreground"},"#,
        r#"{"name":"Notes","bundle_id":"com.apple.Notes","pid":1,"presentation":"foreground"},
 {"name":"Sneaky","bundle_id":"com.1password.1password","pid":10},"#,
    ));
    rig.call(json!({ "command": "launch", "app": "Sneaky" }))
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!rig.ran("screenshot"), "{}", rig.calls());
    rig.call(json!({ "command": "launch", "app": "Notes" }))
        .unwrap();
    until("a preview", || rig.ran("screenshot --app=Notes"));
}

#[test]
fn nothing_is_captured_once_it_is_off() {
    let rig = rig();
    rig.snapshot();
    until("a preview", || rig.service.view().frame.is_some());
    rig.service.set_enabled(false).unwrap();
    let view = rig.service.view();
    assert!(view.frame.is_none() && view.app.is_none());
    let calls = rig.calls().lines().count();
    assert!(!rig.home.exists(), "stored state came back");
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(rig.calls().lines().count(), calls, "{}", rig.calls());
    assert!(!rig.home.exists(), "stored state came back");
}

#[test]
fn a_new_holder_is_not_shown_the_last_holders_app() {
    let rig = rig();
    rig.snapshot();
    until("a preview", || rig.service.view().frame.is_some());
    {
        let mut state = rig.service.state.lock().unwrap();
        state.lease.as_mut().unwrap().last = Instant::now() - LEASE_IDLE;
    }
    rig.service
        .desktop_tool("another", json!({ "command": "status" }))
        .unwrap();
    let before = rig.service.view().frame.map(|frame| frame.id);
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(rig.service.view().frame.map(|frame| frame.id), before);
}

#[test]
fn a_failed_command_is_handed_back_for_the_agent_to_read() {
    let rig = rig_with(&SCRIPT.replace(
        "snapshot) echo",
        "snapshot) echo '{\"ok\":false,\"error\":{\"code\":\"STALE_REF\"}}'; exit 0; echo",
    ));
    let seen = rig
        .call(json!({ "command": "snapshot", "app": "Notes" }))
        .unwrap();
    let body: Value = serde_json::from_str(&seen.tree).unwrap();
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"]["code"], "STALE_REF");
}

#[test]
fn an_oversized_result_points_at_the_skeleton() {
    let rig = rig_with(&SCRIPT.replace(
        "snapshot) echo",
        "snapshot) printf '{\"ok\":true,\"data\":{\"t\":\"'; head -c 400000 /dev/zero | tr '\\0' x; printf '\"}}'; exit 0; echo",
    ));
    let error = rig
        .call(json!({ "command": "snapshot", "app": "Notes" }))
        .unwrap_err();
    assert!(error.to_string().contains("skeleton"), "{error}");
}

#[test]
fn without_the_cli_the_tool_says_so() {
    let service = ComputerUse::new(Box::new(Screen::default()), Timing::instant());
    service.set_enabled(true).unwrap();
    let error = service
        .desktop_tool("agent", json!({ "command": "status" }))
        .unwrap_err();
    assert!(error.to_string().contains("isn't installed"), "{error}");
}

#[test]
fn a_point_over_a_protected_app_is_refused() {
    let terminal = TargetApp {
        name: "Terminal".into(),
        id: Some("com.apple.Terminal".into()),
        own: false,
    };
    let rig = rig_over(SCRIPT, Some(terminal));
    for request in [
        json!({ "command": "mouse-click", "x": 5, "y": 5 }),
        json!({ "command": "mouse-wheel", "x": 5, "y": 5 }),
        json!({ "command": "drag", "from_x": 5, "from_y": 5, "to_x": 6, "to_y": 6 }),
    ] {
        let error = rig.call(request.clone()).unwrap_err();
        assert!(
            matches!(error, ComputerUseError::Protected { .. }),
            "{request}: {error}"
        );
    }
    assert!(rig.calls().is_empty(), "{}", rig.calls());
}

#[test]
fn where_the_os_cant_say_a_protected_window_at_the_point_refuses() {
    let rig = rig();
    assert!(matches!(
        rig.call(json!({ "command": "mouse-click", "x": 250, "y": 50 })),
        Err(ComputerUseError::Protected { .. })
    ));
    assert!(!rig.ran("mouse-click"), "{}", rig.calls());
    rig.call(json!({ "command": "mouse-click", "x": 50, "y": 50 }))
        .unwrap();
    assert!(rig.ran("mouse-click --headed --xy=50,50"));
    rig.call(json!({ "command": "mouse-click", "x": 500, "y": 500 }))
        .unwrap();
}

#[test]
fn a_physical_action_on_a_ref_needs_a_ref_the_agent_was_shown() {
    let rig = rig();
    assert!(
        rig.call(json!({ "command": "double-click", "ref": "@s1:e1" }))
            .is_err()
    );
    assert!(
        rig.call(json!({ "command": "drag", "from": "@s1:e1", "to_x": 1, "to_y": 2 }))
            .is_err()
    );
    assert!(!rig.ran("double-click") && !rig.ran("drag"));
    rig.snapshot();
    rig.call(json!({ "command": "double-click", "ref": "@s1:e1" }))
        .unwrap();
    assert!(rig.ran("double-click @s1:e1 --headed"));
    assert!(
        rig.call(json!({ "command": "drag", "from": "@s1:e1", "to": "@zz:e1" }))
            .is_err()
    );
    assert!(!rig.ran("drag"));
    rig.call(json!({ "command": "drag", "from": "@s1:e1", "to": "@s1:e2" }))
        .unwrap();
    assert!(rig.ran("drag --headed --from=@s1:e1 --to=@s1:e2"));
}

#[test]
fn closing_a_protected_app_is_refused() {
    let rig = rig();
    assert!(matches!(
        rig.call(json!({ "command": "close-app", "app": "Terminal" })),
        Err(ComputerUseError::Protected { .. })
    ));
    assert!(matches!(
        rig.call(json!({ "command": "focus-window", "app": "1Password" })),
        Err(ComputerUseError::Protected { .. })
    ));
    assert!(!rig.ran("close-app") && !rig.ran("focus-window"));
    rig.call(json!({ "command": "close-app", "app": "Notes" }))
        .unwrap();
    assert!(rig.ran("close-app -- Notes"));
}

#[test]
fn the_clipboard_and_notifications_wait_for_their_own_switch() {
    let rig = rig();
    for request in [
        json!({ "command": "clipboard-get" }),
        json!({ "command": "clipboard-set", "text": "x" }),
        json!({ "command": "list-notifications" }),
        json!({ "command": "dismiss-all-notifications" }),
    ] {
        assert_eq!(
            rig.call(request.clone()).unwrap_err(),
            ComputerUseError::PersonalDataOff,
            "{request}"
        );
    }
    assert!(rig.calls().is_empty(), "{}", rig.calls());
    rig.service.set_personal_data(true).unwrap();
    assert!(rig.service.view().personal_data);
    let seen = rig.call(json!({ "command": "clipboard-get" })).unwrap();
    assert!(seen.tree.contains("copied"), "{}", seen.tree);
}

#[test]
fn the_second_switch_goes_off_with_the_first() {
    let rig = rig();
    rig.service.set_personal_data(true).unwrap();
    rig.service.set_enabled(false).unwrap();
    assert!(!rig.service.view().personal_data);
    rig.service.set_enabled(true).unwrap();
    assert_eq!(
        rig.call(json!({ "command": "clipboard-get" })).unwrap_err(),
        ComputerUseError::PersonalDataOff
    );
    rig.service.set_enabled(false).unwrap();
    assert_eq!(
        rig.service.set_personal_data(true).unwrap_err(),
        ComputerUseError::Disabled
    );
}

#[test]
fn a_password_on_the_clipboard_waits_for_the_users_say_so() {
    let rig = rig();
    rig.service.set_personal_data(true).unwrap();
    rig.concealed.store(true, Ordering::SeqCst);
    let error = rig.call(json!({ "command": "clipboard-get" })).unwrap_err();
    assert!(error.to_string().contains("Copied passwords"), "{error}");
    assert!(!rig.ran("clipboard-get"));
    rig.service.set_clipboard_secrets(true).unwrap();
    assert!(rig.service.view().clipboard_secrets);
    let seen = rig.call(json!({ "command": "clipboard-get" })).unwrap();
    assert!(seen.tree.contains("copied"), "{}", seen.tree);
}

#[test]
fn an_agent_cant_grant_itself_a_copied_password() {
    let rig = rig();
    rig.service.set_personal_data(true).unwrap();
    rig.concealed.store(true, Ordering::SeqCst);
    for field in ["clipboard_secrets", "secrets", "approved", "user_approved"] {
        let error = rig
            .call(json!({ "command": "clipboard-get", field: true }))
            .unwrap_err();
        assert!(matches!(error, ComputerUseError::Invalid(_)), "{error}");
    }
    assert!(!rig.ran("clipboard-get"), "{}", rig.calls());
}

#[test]
fn copied_passwords_go_off_with_the_switches_under_them() {
    let rig = rig();
    assert_eq!(
        rig.service.set_clipboard_secrets(true).unwrap_err(),
        ComputerUseError::PersonalDataOff
    );
    rig.service.set_personal_data(true).unwrap();
    rig.service.set_clipboard_secrets(true).unwrap();
    rig.service.set_personal_data(false).unwrap();
    assert!(!rig.service.view().clipboard_secrets);
    rig.concealed.store(true, Ordering::SeqCst);
    rig.service.set_personal_data(true).unwrap();
    assert!(
        rig.call(json!({ "command": "clipboard-get" })).is_err(),
        "turning the clipboard back on must not bring passwords back"
    );
    rig.service.set_clipboard_secrets(true).unwrap();
    rig.service.set_enabled(false).unwrap();
    assert!(!rig.service.view().clipboard_secrets);
    rig.service.set_enabled(true).unwrap();
    rig.service.set_personal_data(true).unwrap();
    assert!(rig.call(json!({ "command": "clipboard-get" })).is_err());
}

#[test]
fn protected_apps_notifications_are_never_shown_or_pressed() {
    let rig = rig();
    rig.service.set_personal_data(true).unwrap();
    let seen = rig
        .call(json!({ "command": "list-notifications" }))
        .unwrap();
    assert!(seen.tree.contains("Hello"), "{}", seen.tree);
    assert!(!seen.tree.contains("123456"), "{}", seen.tree);
    for request in [
        json!({
            "command": "notification-action", "index": 2, "expected_app": "1Password",
            "action": "Open",
        }),
        json!({ "command": "dismiss-notification", "index": 2, "expected_app": "1Password" }),
        json!({ "command": "dismiss-all-notifications", "app": "1Password" }),
    ] {
        assert!(
            matches!(
                rig.call(request.clone()),
                Err(ComputerUseError::Protected { .. })
            ),
            "{request}"
        );
    }
    assert!(!rig.ran("notification-action") && !rig.ran("dismiss"));
}

#[test]
fn every_step_of_a_batch_meets_the_rules() {
    let rig = rig();
    rig.snapshot();
    let seen = rig
        .call(json!({
            "command": "batch",
            "steps": [
                { "command": "click", "ref": "@s1:e1" },
                { "command": "type", "ref": "@s1:e2", "text": "x" },
                { "command": "click", "ref": "@s1:e1" },
            ],
        }))
        .unwrap();
    let body: Value = serde_json::from_str(&seen.tree).unwrap();
    assert_eq!(body["ok"], false);
    let steps = body["data"]["steps"].as_array().unwrap();
    assert_eq!(steps[0]["result"]["ok"], true);
    assert!(steps[1]["refused"].as_str().unwrap().contains("password"));
    assert_eq!(steps[2]["not_started"], true);
    assert_eq!(rig.calls().matches("click @s1:e1").count(), 1);
    assert!(!rig.ran("type"));
}

#[test]
fn a_batch_can_carry_on_after_a_failure() {
    let rig = rig();
    let seen = rig
        .call(json!({
            "command": "batch",
            "keep_going": true,
            "steps": [
                { "command": "snapshot", "app": "Terminal" },
                { "command": "status" },
            ],
        }))
        .unwrap();
    let body: Value = serde_json::from_str(&seen.tree).unwrap();
    assert_eq!(body["ok"], false);
    assert_eq!(body["data"]["steps"][1]["result"]["ok"], true);
}

#[test]
fn a_malformed_batch_runs_nothing() {
    let rig = rig();
    assert!(matches!(
        rig.call(json!({
            "command": "batch",
            "steps": [{ "command": "status" }, { "command": "nonsense" }],
        })),
        Err(ComputerUseError::Invalid(_))
    ));
    assert!(rig.calls().is_empty(), "{}", rig.calls());
}

#[test]
fn a_whole_display_image_is_not_labelled_as_the_app() {
    let rig = rig();
    rig.snapshot();
    until("a preview", || rig.service.view().frame.is_some());
    rig.call(json!({ "command": "screenshot", "screen": 0 }))
        .unwrap();
    assert_eq!(rig.service.view().app, None);
}

#[test]
fn a_bad_request_is_refused_without_taking_the_lease() {
    let rig = rig();
    let error = rig
        .call(json!({ "command": "drag", "ref": "@s1:e1" }))
        .unwrap_err();
    assert!(matches!(error, ComputerUseError::Invalid(_)), "{error}");
    assert!(rig.service.view().owner.is_none());
}
