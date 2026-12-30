//! Computer Use app tools (macOS, Windows): use one app in the background
//! through its accessibility tree, as Codex's Computer Use does. Names and
//! inputs follow Codex's tools. The engine
//! (`halterio_engine::computer_use::apps`) owns the work and every rule;
//! these tools carry requests and hand back the tree as text and the window
//! as an image.

use serde_json::{Value, json};

use crate::computer::{IMAGE_KEY, TEXT_KEY};
use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const LIST_APPS: &str = "list_apps";
pub(crate) const GET_APP_STATE: &str = "get_app_state";
const CLICK: &str = "click";
const SECONDARY: &str = "perform_secondary_action";
const SET_VALUE: &str = "set_value";
const TYPE_TEXT: &str = "type_text";
const PRESS_KEY: &str = "press_key";
const SCROLL: &str = "scroll";
/// Windows only: macOS has no background route for a drag.
const DRAG: &str = "drag";

const ACTIONS: [&str; 7] = [
    CLICK, SECONDARY, SET_VALUE, TYPE_TEXT, PRESS_KEY, SCROLL, DRAG,
];

/// The app tools exist here.
const OFFERED: bool = cfg!(any(windows, target_os = "macos"));

#[cfg(target_os = "macos")]
const LIST_APPS_DESCRIPTION: &str = "\
List the apps on this Mac you can use in the background with get_app_state and the app actions \
(click, type_text, press_key, set_value, scroll, perform_secondary_action). Apps marked off \
limits are refused. Works only after the user turns on Computer Use in Halterio.";

#[cfg(not(target_os = "macos"))]
const LIST_APPS_DESCRIPTION: &str = "\
List the apps on this PC you can use in the background with get_app_state and the app actions \
(click, drag, type_text, press_key, set_value, scroll, perform_secondary_action). Apps marked off \
limits are refused. Works only after the user turns on Computer Use in Halterio.";

/// The app-state description, with how this platform starts apps.
macro_rules! get_app_state_description {
    (computer: $computer:literal, starting: $starting:literal) => {
        concat!(
            "Look at one app on this ",
            $computer,
            " without bringing it forward: returns its window as a numbered accessibility tree \
(role, \"label\", = value, (state), [extra actions]) and an image of just that window, even when \
other windows cover it. ",
            $starting,
            " Look before acting on an app; every action then returns the app's new state, and \
element numbers refer to the latest state only. The user's pointer and keyboard focus are never \
moved, so they can keep working while you do. Prefer these app tools over the whole-screen \
screenshot/computer_action tools, which take over the user's pointer. Refused: Halterio itself, \
terminals, password managers and system prompts. Works only after the user turns on Computer \
Use in Halterio; if it is off, say so and stop."
        )
    };
}

#[cfg(target_os = "macos")]
const GET_APP_STATE_DESCRIPTION: &str = get_app_state_description!(
    computer: "Mac",
    starting: "An app that is not running is started in the background."
);

#[cfg(not(target_os = "macos"))]
const GET_APP_STATE_DESCRIPTION: &str = get_app_state_description!(
    computer: "PC",
    starting: "An app that is not running is started without being brought forward where Windows \
allows it (Store apps come to the front as they start)."
);

#[cfg(target_os = "macos")]
const CLICK_DESCRIPTION: &str = "\
Click an element of an app in the background: by element_index from its latest state \
(preferred), or by x, y pixels of its latest window image. Buttons, links, checkboxes, tabs and \
menu items are pressed, text fields are focused, rows are selected. Clicking a menuBarItem lists \
that menu's items in the next state without opening it on screen; click an item to choose it. \
button right opens the element's context menu; clicks 2 opens it (double-click). If the result \
says the step needs the app in front, use the whole-screen tools instead.";

#[cfg(not(target_os = "macos"))]
const CLICK_DESCRIPTION: &str = "\
Click in an app in the background: by element_index from its latest state (preferred), or by \
x, y pixels of its latest window image, which also reaches canvases and custom-drawn controls. \
Buttons, links, checkboxes, tabs and menu items are pressed, rows are selected, and a clicked \
text field becomes the one type_text writes to. button right opens a context menu; its items are \
listed at the end of the next state, under a popup, and so are open dropdowns: click one to \
choose it, or press escape to close the menu. Clicking a menuBarItem of a classic menu lists that \
menu's items without opening it on screen. clicks 2 is a double-click. modifiers holds keys \
during the click (ctrl or shift to select several). If a click reports success but nothing \
happened, try once more with pointer true, which sends the window a mouse click instead of the \
element's accessibility action, still in the background. Only if the result says the step needs \
the app in front, use the whole-screen tools.";

#[cfg(windows)]
const DRAG_DESCRIPTION: &str = "\
Drag inside one app's window in the background: from an element or point of its latest state to \
another (sliders, splitters, drawing, selecting, moving shapes). Dragging files or text from one \
place to another is a system drag-and-drop, which follows the real pointer: the result says so \
and nothing is dropped, so use cut and paste or a menu instead.";

#[cfg(target_os = "macos")]
const SECONDARY_DESCRIPTION: &str = "\
Perform one of the extra actions an element lists in [brackets] in the app's state, such as \
showMenu, increment, decrement, confirm or cancel.";

#[cfg(not(target_os = "macos"))]
const SECONDARY_DESCRIPTION: &str = "\
Perform one of the extra actions an element lists in [brackets] in the app's state, such as \
expand, collapse, toggle or select. defaultAction does the element's default action.";

const SET_VALUE_DESCRIPTION: &str = "\
Set an element's value directly: replace the text of a text field or text area, move a slider or \
stepper (a number), or check or uncheck a checkbox (true or false). Usually the most reliable \
way to fill in a field. Never for password fields.";

#[cfg(target_os = "macos")]
const TYPE_TEXT_DESCRIPTION: &str = "\
Type text into the app's focused field (click or set_value a field first). A newline presses \
Return, which usually submits. Never into password fields.";

#[cfg(not(target_os = "macos"))]
const TYPE_TEXT_DESCRIPTION: &str = "\
Type text into the field you last clicked in the app (else its focused field), in the \
background. It goes in at the caret; to replace what a field holds, use set_value, or press \
ctrl+a first. A newline presses Enter, which usually submits. Never into password fields.";

#[cfg(target_os = "macos")]
const PRESS_KEY_DESCRIPTION: &str = "\
Press one key or shortcut in the app: return, escape, tab, space, delete, up/down/left/right, \
pageup/pagedown, or shortcuts such as cmd+n, cmd+s, cmd+shift+t. macOS sends shortcuts only to \
the app in front, so a shortcut is carried out by choosing the app's menu item that owns it; \
the result says which.";

#[cfg(not(target_os = "macos"))]
const PRESS_KEY_DESCRIPTION: &str = "\
Press one key or shortcut in the app: enter, escape, tab, space, delete, up/down/left/right, \
pageup/pagedown, f1 to f12, or shortcuts such as ctrl+s, ctrl+shift+s or shift+down. They reach \
that app only: the user's own keyboard is not touched. alt+f4 closes the window. Shortcuts with \
the Windows key belong to the system and are refused.";

const SCROLL_DESCRIPTION: &str = "\
Scroll the scrollable area that contains an element (element_index) or a point (x, y of the \
latest image), by about `amount` pages (default 1).";

fn app_property() -> Value {
    json!({
        "type": "string",
        "description": if cfg!(target_os = "macos") {
            "The app's name or bundle id, e.g. \"Safari\" or \"com.apple.Notes\"."
        } else {
            "The app's name or executable, e.g. \"Notepad\" or \"msedge.exe\"."
        },
    })
}

fn element_property() -> Value {
    json!({
        "type": "integer",
        "description": "An element number from the app's latest state.",
    })
}

fn point(description: &str) -> Value {
    json!({ "type": "number", "description": description })
}

pub(crate) fn catalog() -> Vec<ToolDef> {
    if !OFFERED {
        return Vec::new();
    }
    let schema = |properties: Value, required: &[&str]| json!({ "type": "object", "properties": properties, "required": required });
    let mut click = json!({
        "app": app_property(),
        "element_index": element_property(),
        "x": point("Image x, instead of element_index."),
        "y": point("Image y, instead of element_index."),
        "button": { "type": "string", "enum": ["left", "right"] },
        "clicks": { "type": "integer", "enum": [1, 2] },
    });
    if cfg!(windows) {
        click["modifiers"] = json!({
            "type": "array",
            "items": { "type": "string", "enum": ["ctrl", "shift", "alt"] },
            "description": "Keys to hold during the click.",
        });
        click["pointer"] = json!({
            "type": "boolean",
            "description": "Send a mouse click to the window instead of the element's own action.",
        });
    }
    let mut tools = vec![
        ToolDef {
            name: LIST_APPS,
            description: LIST_APPS_DESCRIPTION,
            input_schema: schema(json!({}), &[]),
        },
        ToolDef {
            name: GET_APP_STATE,
            description: GET_APP_STATE_DESCRIPTION,
            input_schema: schema(json!({ "app": app_property() }), &["app"]),
        },
        ToolDef {
            name: CLICK,
            description: CLICK_DESCRIPTION,
            input_schema: schema(click, &["app"]),
        },
        ToolDef {
            name: SECONDARY,
            description: SECONDARY_DESCRIPTION,
            input_schema: schema(
                json!({
                    "app": app_property(),
                    "element_index": element_property(),
                    "action": { "type": "string", "description": "An action the element lists, e.g. showMenu." },
                }),
                &["app", "element_index", "action"],
            ),
        },
        ToolDef {
            name: SET_VALUE,
            description: SET_VALUE_DESCRIPTION,
            input_schema: schema(
                json!({
                    "app": app_property(),
                    "element_index": element_property(),
                    "value": { "type": "string", "description": "The new text, number, or true/false." },
                }),
                &["app", "element_index", "value"],
            ),
        },
        ToolDef {
            name: TYPE_TEXT,
            description: TYPE_TEXT_DESCRIPTION,
            input_schema: schema(
                json!({ "app": app_property(), "text": { "type": "string" } }),
                &["app", "text"],
            ),
        },
        ToolDef {
            name: PRESS_KEY,
            description: PRESS_KEY_DESCRIPTION,
            input_schema: schema(
                json!({
                    "app": app_property(),
                    "key": { "type": "string", "description": "A key or shortcut, e.g. return or cmd+s." },
                }),
                &["app", "key"],
            ),
        },
        ToolDef {
            name: SCROLL,
            description: SCROLL_DESCRIPTION,
            input_schema: schema(
                json!({
                    "app": app_property(),
                    "element_index": element_property(),
                    "x": point("Image x, instead of element_index."),
                    "y": point("Image y, instead of element_index."),
                    "direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                    "amount": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Pages, default 1." },
                }),
                &["app", "direction"],
            ),
        },
    ];
    #[cfg(windows)]
    tools.push(ToolDef {
        name: DRAG,
        description: DRAG_DESCRIPTION,
        input_schema: schema(
            json!({
                "app": app_property(),
                "element_index": element_property(),
                "x": point("Image x to start at, instead of element_index."),
                "y": point("Image y to start at, instead of element_index."),
                "to_element_index": { "type": "integer", "description": "The element to end on." },
                "to_x": point("Image x to end at, instead of to_element_index."),
                "to_y": point("Image y to end at, instead of to_element_index."),
            }),
            &["app"],
        ),
    });
    #[cfg(not(windows))]
    let _ = &mut tools;
    tools
}

pub(crate) fn handles(name: &str) -> bool {
    OFFERED
        && (name == LIST_APPS || name == GET_APP_STATE || ACTIONS.contains(&name))
        && (cfg!(windows) || name != DRAG)
}

/// The engine's action fields for one tool call.
fn action(name: &str, mut args: serde_json::Map<String, Value>) -> Value {
    // The tool's `action` (perform_secondary_action) is the request's
    // `secondary_action`; the request's `action` is the tool name.
    if let Some(secondary) = args.remove("action") {
        args.insert("secondary_action".into(), secondary);
    }
    args.insert("action".into(), Value::String(name.into()));
    Value::Object(args)
}

pub(crate) async fn call(halterio: &Halterio, name: &str, args: Value) -> anyhow::Result<Value> {
    let caller = halterio
        .origin()
        .chat_id
        .clone()
        .unwrap_or_else(|| "an external agent".into());
    if name == LIST_APPS {
        let listed = halterio
            .call(
                halterio_rpc::methods::COMPUTER_USE_APPS,
                json!({ "agentOrigin": halterio.agent_origin(), "caller": caller }),
            )
            .await?;
        let text = listed
            .get("apps")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        return Ok(json!({ TEXT_KEY: text }));
    }
    let mut args = match args {
        Value::Object(map) => map,
        _ => anyhow::bail!("{name} takes an object of arguments"),
    };
    let app = args
        .remove("app")
        .and_then(|a| a.as_str().map(str::to_string))
        .filter(|a| !a.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("{name} needs `app`: the app's name"))?;
    let state = if name == GET_APP_STATE {
        halterio
            .call(
                halterio_rpc::methods::COMPUTER_USE_APP_STATE,
                json!({ "agentOrigin": halterio.agent_origin(), "caller": caller, "app": app }),
            )
            .await?
    } else {
        halterio
            .call(
                halterio_rpc::methods::COMPUTER_USE_APP_ACTION,
                json!({ "agentOrigin": halterio.agent_origin(), "caller": caller, "app": app, "action": action(name, args) }),
            )
            .await?
    };
    Ok(into_result(state))
}

/// The tree becomes the text block and the window image an image block.
pub(crate) fn into_result(mut state: Value) -> Value {
    if let Some(object) = state.as_object_mut() {
        if let Some(image) = object.remove("image") {
            object.insert(IMAGE_KEY.into(), image);
        }
        let tree = object
            .remove("tree")
            .and_then(|t| t.as_str().map(str::to_string))
            .unwrap_or_default();
        let header = [
            object
                .get("app")
                .and_then(Value::as_str)
                .map(|a| format!("App: {a}")),
            object
                .get("window")
                .and_then(Value::as_str)
                .map(|w| format!("Window: {w}")),
            object
                .get("action")
                .and_then(Value::as_str)
                .map(|a| format!("Action: {a}")),
            object
                .get("note")
                .and_then(Value::as_str)
                .map(str::to_string),
        ];
        let header: Vec<String> = header.into_iter().flatten().collect();
        object.insert(
            TEXT_KEY.into(),
            Value::String(format!("{}\n\n{tree}", header.join("\n"))),
        );
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_arguments_become_one_engine_action() {
        let args = json!({ "element_index": 4, "action": "showMenu" });
        assert_eq!(
            action(SECONDARY, args.as_object().unwrap().clone()),
            json!({ "action": "perform_secondary_action", "element_index": 4, "secondary_action": "showMenu" })
        );
        let args = json!({ "key": "cmd+s" });
        assert_eq!(
            action(PRESS_KEY, args.as_object().unwrap().clone()),
            json!({ "action": "press_key", "key": "cmd+s" })
        );
    }

    #[test]
    fn the_app_tools_describe_this_platform() {
        assert_eq!(!catalog().is_empty(), OFFERED);
        assert_eq!(handles(GET_APP_STATE), OFFERED);
        let (ours, theirs) = if cfg!(target_os = "macos") {
            ("cmd+s", "ctrl+s")
        } else {
            ("ctrl+s", "cmd+s")
        };
        assert!(PRESS_KEY_DESCRIPTION.contains(ours));
        assert!(!PRESS_KEY_DESCRIPTION.contains(theirs));
    }

    #[test]
    fn every_action_is_offered_where_it_works() {
        let names: Vec<_> = catalog().iter().map(|tool| tool.name).collect();
        assert_eq!(names.contains(&DRAG), cfg!(windows));
        assert_eq!(handles(DRAG), cfg!(windows));
        for name in names {
            assert!(handles(name), "{name}");
        }
    }

    #[test]
    fn the_tree_is_text_and_the_window_an_image() {
        let result = into_result(json!({
            "app": "Notes",
            "window": "Groceries",
            "note": "Pressed button \"New Note\". The window changed.",
            "tree": "0 window \"Groceries\"\n1   button \"New Note\"\n",
            "image": { "mimeType": "image/png", "data": "iVBORw0KGgo=" },
        }));
        let text = result[TEXT_KEY].as_str().unwrap();
        assert!(
            text.starts_with("App: Notes\nWindow: Groceries\nPressed"),
            "{text}"
        );
        assert!(text.ends_with("1   button \"New Note\"\n"));
        assert!(result.get("tree").is_none() && result.get("image").is_none());
        assert!(result.get(IMAGE_KEY).is_some());
    }
}
