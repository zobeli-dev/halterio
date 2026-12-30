//! The `desktop` tool: agent-desktop behind Computer Use, on every platform.
//! One tool with a `command` field rather than dozens of tools, since most of
//! the surface is a small variation on "act on this ref". The engine
//! (`halterio_engine::computer_use::desktop_tool`) owns the work and every
//! rule; this carries the request and hands back the result.

use serde_json::{Value, json};

use crate::computer_apps::into_result;
use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const DESKTOP: &str = "desktop";

const COMMANDS: [&str; 52] = [
    "status",
    "permissions",
    "version",
    "skills",
    "list-apps",
    "list-windows",
    "list-displays",
    "list-surfaces",
    "snapshot",
    "find",
    "get",
    "is",
    "screenshot",
    "wait",
    "click",
    "double-click",
    "triple-click",
    "right-click",
    "focus",
    "toggle",
    "check",
    "uncheck",
    "expand",
    "collapse",
    "scroll-to",
    "scroll",
    "clear",
    "type",
    "set-value",
    "select",
    "press",
    "hover",
    "drag",
    "mouse-move",
    "mouse-click",
    "mouse-wheel",
    "launch",
    "close-app",
    "focus-window",
    "minimize",
    "maximize",
    "restore",
    "move-window",
    "resize-window",
    "clipboard-get",
    "clipboard-set",
    "clipboard-clear",
    "list-notifications",
    "dismiss-notification",
    "dismiss-all-notifications",
    "notification-action",
    "batch",
];

macro_rules! description {
    ($lead:literal) => {
        concat!(
            $lead,
            "\n\nThe loop: snapshot an app, act on a ref from it, then look again to check. Refs \
such as @s8f3k2p9:e1 come from your snapshots and find results. After the UI changes, take a new \
snapshot. In a dense app, snapshot with skeleton true for a map, then snapshot with root set to \
one of its refs to drill into that region.\n\
\n\
Commands and their fields:\n\
- Look: status; permissions; version; skills (skill?, reference?: the CLI's own guide; use this \
tool's fields, not its flags); list-apps; list-windows (app?); list-displays; list-surfaces \
(app); snapshot (app or window_id or root; surface, skeleton, all, max_depth, include_bounds, \
timeout_ms); find (app or window_id or root; role, name, value, text, description, native_id, \
state, exact, surface, first, last, nth, limit, count_only, timeout_ms); get (ref, property: \
text, value, title, bounds, role, states); is (ref, property: visible, enabled, checked, \
focused, expanded, selected); screenshot (app or window_id or screen); wait (ms, or ref with \
predicate, value and action, or app with text and count, window_title, menu, menu_closed, or \
event; timeout_ms).\n\
- Act on a ref: click, right-click (physical?), focus, toggle, check, uncheck, expand, collapse, \
scroll-to, clear (ref); type (ref, text); set-value (ref, value); select (ref, value); scroll \
(ref, direction, amount). These take timeout_ms. They and snapshot take wait_for or \
wait_for_gone (role:text) with wait_timeout_ms, which hold the result until the UI shows it.\n\
- Other: press (app or window_id, key); launch (app, activate?); close-app (app); focus-window, \
minimize, maximize, restore (app or window_id); move-window (app or window_id, x, y); \
resize-window (app or window_id, width, height).\n\
- Real pointer: double-click, triple-click (ref); hover (ref, or x and y); drag (from or from_x \
and from_y; to or to_x and to_y; duration_ms, drop_delay_ms); mouse-move (x, y); mouse-click \
(x, y, button, count, modifiers); mouse-wheel (x, y, dx, dy, modifiers). These take over the \
user's pointer, and screen points are in list-windows coordinates. Use them only when a \
background command can't do the step.\n\
- Clipboard and notifications, only if the user turned that on: clipboard-get (format; a \
copied password also needs the user's Copied passwords switch, so ask them, and don't repeat it \
back to them or write it anywhere it wasn't asked for); \
clipboard-set (text); clipboard-clear; list-notifications (app, text, limit, physical); \
dismiss-notification (index, expected_app); dismiss-all-notifications (app?); \
notification-action (index, expected_app, action).\n\
- batch (steps: a list of these requests, keep_going): runs them in order and stops at the first \
failure unless keep_going. Each step meets every rule. It isn't a transaction. A step can't be \
a screenshot or another batch.\n\
\n\
Results are JSON with ok, then data or error. An action's disposition says whether it landed: \
retry only when retry is safe, otherwise read the state first, because a repeat can submit twice. \
Everything but the real pointer commands runs in the background: a step that would need the \
pointer fails rather than taking it. The user watches the app in Halterio's side pane. Refused: \
Halterio itself, terminals, password managers, system prompts and password fields. Works only \
after the user turns on Computer Use in Halterio; if it is off, say so and stop."
        )
    };
}

#[cfg(windows)]
const DESCRIPTION: &str = description!(
    "Work in desktop apps through stable refs, waits, window control and batches. For most steps \
in an app start with get_app_state and the app actions (click, drag, type_text, press_key, \
set_value, scroll), which also reach what has no accessibility action, in the background. Use \
this tool to search a dense app, wait for something to appear, arrange windows or run several \
steps in one call. You choose; the user doesn't have to."
);

#[cfg(target_os = "macos")]
const DESCRIPTION: &str = description!(
    "Use desktop apps through their accessibility trees, with stable refs. This is the main way \
to work in apps. If it says agent-desktop isn't installed, use the app tools (get_app_state and \
the others)."
);

#[cfg(not(any(target_os = "macos", windows)))]
const DESCRIPTION: &str = description!(
    "Use desktop apps on this computer through their accessibility tree, with stable refs. Works \
on X11 and Wayland."
);

pub(crate) fn catalog() -> Vec<ToolDef> {
    let string = |description: &str| json!({ "type": "string", "description": description });
    let flag = |description: &str| json!({ "type": "boolean", "description": description });
    let integer = |description: &str| json!({ "type": "integer", "description": description });
    let number = |description: &str| json!({ "type": "number", "description": description });
    // Two literals: one is past what `json!` can expand.
    let mut properties = json!({
                "command": { "type": "string", "enum": COMMANDS.as_slice() },
                "app": string("An app's exact name or bundle id, from list-apps."),
                "window_id": string("A window id from list-windows."),
                "ref": string("An element ref from a snapshot or find."),
                "root": string("A ref to search or snapshot inside, instead of app or window_id."),
                "surface": {
                    "type": "string",
                    "enum": ["window", "focused", "menu", "menubar", "sheet", "popover", "alert"],
                },
                "skeleton": flag("A shallow map of the app, with child counts on cut branches."),
                "all": flag("Include elements you can't act on, such as static text."),
                "max_depth": integer("How deep a snapshot goes, default 10."),
                "include_bounds": flag("Add each element's position and size."),
                "role": string("find: a role, such as button or textfield."),
                "name": string("find: an accessible name."),
                "description": string("find: an accessible description."),
                "native_id": string("find: a native automation id."),
                "state": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "find: state tokens, each optionally =true or =false.",
                },
                "exact": flag("find: match whole values."),
                "first": flag("find: only the first match."),
                "last": flag("find: only the last match."),
                "nth": integer("find: only this match, from 0."),
                "limit": integer("find and list-notifications: at most this many."),
                "count_only": flag("find: only how many match."),
                "text": string(
                    "type and clipboard-set: the text. find, wait, list-notifications: text to \
                     look for."
                ),
                "value": string("set-value and select: the value. find and wait: a value to match."),
                "property": string("What get reads or is checks."),
                "key": string("press: a key or shortcut, such as return or cmd+s."),
                "direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                "amount": integer("scroll: how far, default 3."),
                "ms": integer("wait: milliseconds to pause."),
                "predicate": {
                    "type": "string",
                    "enum": ["exists", "enabled", "visible", "actionable", "value"],
                },
                "window_title": string("wait: a window title to wait for."),
    });
    let pointer_and_more = json!({
                "menu": flag("wait: for a menu to open."),
                "menu_closed": flag("wait: for a menu to close."),
                "event": {
                    "type": "string",
                    "enum": [
                        "window-opened", "window-closed", "app-launched", "app-terminated",
                        "focus-changed", "surface-appeared", "surface-dismissed",
                    ],
                },
                "action": string(
                    "wait with predicate actionable: click, type, set-value or clear. \
                     notification-action: the button's name."
                ),
                "count": integer("wait: how many matches of text. mouse-click: clicks, 1 to 3."),
                "timeout_ms": integer("How long the command may wait, at most 30000."),
                "wait_for": string("Hold the result until role:text appears."),
                "wait_for_gone": string("Hold the result until role:text is gone."),
                "wait_timeout_ms": integer("How long wait_for may hold it, at most 30000."),
                "physical": flag(
                    "click, right-click: use the real pointer. list-notifications: open the list."
                ),
                "activate": flag("launch: bring the app forward and wait for a window."),
                "skill": string("skills: a guide's name, desktop or platform."),
                "reference": string("skills: one reference in that guide."),
                "screen": integer("screenshot: a display's index from list-displays."),
                "force_electron_a11y": flag("snapshot: assume Chromium accessibility is on."),
                "x": number("move-window: new x. Pointer commands: a screen point."),
                "y": number("move-window: new y. Pointer commands: a screen point."),
                "dx": number("mouse-wheel: lines right."),
                "dy": number("mouse-wheel: lines up; negative scrolls down."),
                "from": string("drag: the ref to start on."),
                "to": string("drag: the ref to end on."),
                "from_x": number("drag: start point."),
                "from_y": number("drag: start point."),
                "to_x": number("drag: end point."),
                "to_y": number("drag: end point."),
                "duration_ms": integer("drag: how long the movement takes."),
                "drop_delay_ms": integer("drag: how long to hold over the target."),
                "button": { "type": "string", "enum": ["left", "right", "middle"] },
                "modifiers": {
                    "type": "array",
                    "items": { "type": "string", "enum": ["shift", "meta", "cmd", "ctrl", "alt"] },
                },
                "format": { "type": "string", "enum": ["text", "file-urls"] },
                "index": integer("A notification's number from list-notifications."),
                "expected_app": string("The app that notification must still be from."),
                "steps": {
                    "type": "array",
                    "items": { "type": "object" },
                    "description": "batch: the requests to run, in order.",
                },
                "keep_going": flag("batch: carry on after a failed step."),
                "width": number("resize-window: new width."),
                "height": number("resize-window: new height."),
    });
    if let (Some(all), Value::Object(more)) = (properties.as_object_mut(), pointer_and_more) {
        all.extend(more);
    }
    vec![ToolDef {
        name: DESKTOP,
        description: DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": properties,
            "required": ["command"],
        }),
    }]
}

pub(crate) fn handles(name: &str) -> bool {
    name == DESKTOP
}

pub(crate) async fn call(halterio: &Halterio, args: Value) -> anyhow::Result<Value> {
    let caller = halterio
        .origin()
        .chat_id
        .clone()
        .unwrap_or_else(|| "an external agent".into());
    let result = halterio
        .call(
            halterio_rpc::methods::COMPUTER_USE_DESKTOP,
            json!({ "agentOrigin": halterio.agent_origin(), "caller": caller, "request": args }),
        )
        .await?;
    Ok(into_result(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::computer::TEXT_KEY;

    #[test]
    fn the_tool_is_offered_with_every_command_the_engine_accepts() {
        let offered = crate::computer::catalog();
        assert_eq!(
            offered.iter().filter(|tool| tool.name == DESKTOP).count(),
            1
        );
        assert!(crate::computer::handles(DESKTOP));
        let tools = catalog();
        let enumerated = tools[0].input_schema["properties"]["command"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(enumerated.len(), COMMANDS.len());
    }

    #[test]
    fn the_engine_knows_every_command_the_tool_offers() {
        for command in COMMANDS.iter().filter(|command| **command != "batch") {
            let error = halterio_agent_desktop::plan(json!({ "command": command }));
            assert!(
                !error.is_err_and(|error| error.contains("not a desktop command")),
                "{command}"
            );
        }
    }

    #[test]
    fn the_description_names_what_it_is_for_on_this_platform() {
        assert_eq!(
            DESCRIPTION.contains("get_app_state"),
            cfg!(any(target_os = "macos", windows))
        );
        assert!(DESCRIPTION.contains("skeleton") && DESCRIPTION.contains("Refused"));
    }

    #[test]
    fn a_result_reads_as_text() {
        let result = into_result(json!({
            "app": "Slack",
            "action": "snapshot in Slack",
            "note": "",
            "tree": "{\"ok\":true}",
        }));
        let text = result[TEXT_KEY].as_str().unwrap();
        assert!(
            text.starts_with("App: Slack\nAction: snapshot in Slack"),
            "{text}"
        );
        assert!(text.ends_with("{\"ok\":true}"), "{text}");
    }
}
