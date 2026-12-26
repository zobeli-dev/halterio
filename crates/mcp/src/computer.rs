//! Computer Use tools: look at this machine's primary display and operate it,
//! one action at a time. The engine (`halterio_engine::computer_use`) owns
//! capture, input and every rule; these tools only carry requests and hand
//! the returned screenshot to the model as an image.

use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const SCREENSHOT: &str = "screenshot";
pub(crate) const COMPUTER_ACTION: &str = "computer_action";

/// The key a tool result uses to hand an image to the transport, which sends
/// it as an MCP image block instead of inline JSON.
pub(crate) const IMAGE_KEY: &str = "_mcpImage";
/// The key a tool result uses for text the model should read as is (an
/// app's tree) rather than as escaped JSON.
pub(crate) const TEXT_KEY: &str = "_mcpText";

#[cfg(any(target_os = "macos", windows))]
const SCREENSHOT_DESCRIPTION: &str = "\
Look at this computer's whole primary display. Prefer the app tools (get_app_state, click, \
type_text, ...), which work in one app in the background without moving the user's pointer; use \
this and computer_action only for steps an app tool cannot do (it says so), or that span apps. \
Returns an image of the whole screen and its id. Coordinates for computer_action are pixels of \
the latest image you received (this screenshot, the screenshot returned by your last action, or \
a zoom). Always look before your first action. Works only after the user turns on Computer Use \
in Halterio; if it is off, say so and stop.";

#[cfg(not(any(target_os = "macos", windows)))]
const SCREENSHOT_DESCRIPTION: &str = "\
Look at this computer's primary display. Returns an image of the whole screen and its id. \
Coordinates for computer_action are pixels of the latest image you received (this screenshot, \
the screenshot returned by your last action, or a zoom). Always look before your first action. \
Works only after the user turns on Computer Use in Halterio; if it is off, say so and stop.";

/// The action tool's description, with the platform's keys and landmarks.
macro_rules! computer_action_description {
    (keys: $keys:literal, small: $small:literal, os: $os:literal, refused: $refused:literal) => {
        concat!(
            "\
Do exactly one thing on this computer's primary display, then get a new screenshot back. Never \
combine steps: a click, a key press and typing are three separate calls, each decided after \
looking at the previous result.\n\
\n\
Actions (coordinates are pixels of the latest image):\n\
- click {x, y, button?: left|right|middle, clicks?: 1|2}\n\
- move {x, y}: hover without clicking\n\
- drag {x, y, to_x, to_y}: press at x,y, move, release at to_x,to_y\n\
- scroll {x, y, direction: up|down|left|right, amount?: wheel steps, default 3}\n\
- type {text}: into the focused control. A newline presses Enter, which usually submits. \
A file-name box in a Save dialog opens with the name selected, so typing replaces it.\n\
- key {keys}: one key or chord, e.g. ",
            $keys,
            "\n\
- wait {seconds?}: let the screen settle, then look\n\
- zoom {x, y, width, height}: magnify a region of the latest image. Use it before clicking a \
small target (",
            $small,
            "). Your next action's coordinates are pixels of the zoom image; after that action you \
get a full screenshot again.\n\
\n\
Reading results: a changed screen means something happened; it does not prove your action \
caused it. No visible change is not automatically a failure, because ",
            $os,
            " cannot confirm an injected event was delivered. If a launch, navigation or dialog \
should have opened and the screen barely changed, wait and look again before retrying or trying \
another route. If a click missed, zoom in and aim again; do not correct a miss by nudging the \
coordinates.",
            $refused
        )
    };
}

#[cfg(target_os = "macos")]
const COMPUTER_ACTION_DESCRIPTION: &str = computer_action_description!(
    keys: "enter, escape, tab, cmd+s, cmd+space (Spotlight), cmd+tab, cmd+shift+g. cmd is \
Command, alt is Option, ctrl is Control",
    small: "menu bar items, checkboxes, window buttons, Dock icons",
    os: "macOS",
    refused: "\n\
\n\
Refused: input to Halterio itself, terminals, password managers and system password or \
permission prompts, and typing while a password field is focused. Ask the user to do those \
steps. To leave Halterio, click another app's window or use cmd+space or cmd+tab."
);

#[cfg(not(target_os = "macos"))]
const COMPUTER_ACTION_DESCRIPTION: &str = computer_action_description!(
    keys: "enter, escape, tab, ctrl+s, alt+f4, shift+tab, win+r",
    small: "menu items, checkboxes, close buttons, taskbar icons",
    os: "Windows",
    refused: "\n\
\n\
Refused: input to Halterio itself, terminals, password managers and Windows sign-in, security \
or UAC prompts, and typing while a password field is focused. Ask the user to do those steps. \
To leave Halterio, click another app's window or use alt+tab or the win key."
);

pub(crate) fn catalog() -> Vec<ToolDef> {
    // The whole-screen and app tools need a platform backend. `desktop` works
    // wherever its CLI does, and on Linux it's the only one.
    let mut tools = Vec::new();
    if cfg!(any(windows, target_os = "macos")) {
        tools.extend(screen_catalog());
        tools.extend(crate::computer_apps::catalog());
    }
    tools.extend(crate::computer_desktop::catalog());
    tools
}

/// The whole-screen tools.
fn screen_catalog() -> Vec<ToolDef> {
    let number = |description: &str| json!({ "type": "number", "description": description });
    vec![
        ToolDef {
            name: SCREENSHOT,
            description: SCREENSHOT_DESCRIPTION,
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: COMPUTER_ACTION,
            description: COMPUTER_ACTION_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["click", "move", "drag", "scroll", "type", "key", "wait", "zoom"],
                    },
                    "x": number("Image x: the point to act at, or a zoom region's left edge."),
                    "y": number("Image y: the point to act at, or a zoom region's top edge."),
                    "to_x": number("drag: image x to release at."),
                    "to_y": number("drag: image y to release at."),
                    "button": { "type": "string", "enum": ["left", "right", "middle"] },
                    "clicks": { "type": "integer", "enum": [1, 2], "description": "click: 2 for a double-click." },
                    "direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                    "amount": { "type": "integer", "minimum": 1, "maximum": 20, "description": "scroll: wheel steps." },
                    "text": { "type": "string", "description": "type: the text to enter." },
                    "keys": {
                        "type": "string",
                        "description": if cfg!(target_os = "macos") {
                            "key: a key or chord such as cmd+s."
                        } else {
                            "key: a key or chord such as ctrl+s."
                        },
                    },
                    "seconds": { "type": "number", "minimum": 0, "maximum": 10, "description": "wait: seconds, default 1." },
                    "width": number("zoom: region width in image pixels."),
                    "height": number("zoom: region height in image pixels."),
                    "frame": {
                        "type": "integer",
                        "description": "Optional: the id of the image your coordinates come from. A stale id is refused instead of clicking the wrong place.",
                    },
                },
                "required": ["action"],
            }),
        },
    ]
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(name, SCREENSHOT | COMPUTER_ACTION)
        || crate::computer_apps::handles(name)
        || crate::computer_desktop::handles(name)
}

pub(crate) async fn call(
    halterio: &Halterio,
    name: &str,
    mut args: Value,
) -> anyhow::Result<Value> {
    if crate::computer_desktop::handles(name) {
        return crate::computer_desktop::call(halterio, args).await;
    }
    if crate::computer_apps::handles(name) {
        return crate::computer_apps::call(halterio, name, args).await;
    }
    // The calling chat holds the display while it works.
    let caller = halterio
        .origin()
        .chat_id
        .clone()
        .unwrap_or_else(|| "an external agent".into());
    let observation = match name {
        SCREENSHOT => {
            halterio
                .call(
                    halterio_rpc::methods::COMPUTER_USE_SCREENSHOT,
                    json!({ "agentOrigin": halterio.agent_origin(), "caller": caller }),
                )
                .await?
        }
        _ => {
            let frame = args.as_object_mut().and_then(|a| a.remove("frame"));
            halterio
                .call(
                    halterio_rpc::methods::COMPUTER_USE_ACTION,
                    json!({ "agentOrigin": halterio.agent_origin(), "caller": caller, "frame": frame, "action": args }),
                )
                .await?
        }
    };
    Ok(into_result(observation))
}

/// Move the engine's base64 image to [`IMAGE_KEY`] for the transport.
fn into_result(mut observation: Value) -> Value {
    if let Some(object) = observation.as_object_mut()
        && let Some(image) = object.remove("image")
    {
        object.insert(IMAGE_KEY.into(), image);
    }
    observation
}

/// Take a tool result's text meant to be read as is, if it has one.
pub(crate) fn take_text(value: &mut Value) -> Option<String> {
    match value.as_object_mut()?.remove(TEXT_KEY)? {
        Value::String(text) => Some(text),
        _ => None,
    }
}

/// Split a tool result into its JSON part and an optional MCP image block.
pub(crate) fn take_image(value: &mut Value) -> Option<Value> {
    let image = value.as_object_mut()?.remove(IMAGE_KEY)?;
    Some(json!({
        "type": "image",
        "data": image.get("data")?.as_str()?,
        "mimeType": image.get("mimeType").and_then(Value::as_str).unwrap_or("image/png"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observations_become_an_image_block_and_compact_json() {
        let mut value = into_result(json!({
            "frame": { "id": 3, "kind": "screen", "width": 1280, "height": 720 },
            "note": "Screenshot 3",
            "image": { "mimeType": "image/png", "data": "iVBORw0KGgo=" },
        }));
        let image = take_image(&mut value).unwrap();
        assert_eq!(
            image,
            json!({ "type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png" })
        );
        assert!(value.get(IMAGE_KEY).is_none() && value.get("image").is_none());
        assert_eq!(value["frame"]["id"], 3);
        assert!(take_image(&mut json!({ "ok": true })).is_none());
    }

    #[test]
    fn the_action_description_names_this_platforms_keys() {
        let (ours, theirs) = if cfg!(target_os = "macos") {
            ("cmd+s", "alt+f4")
        } else {
            ("alt+f4", "cmd+s")
        };
        assert!(COMPUTER_ACTION_DESCRIPTION.contains(ours));
        assert!(!COMPUTER_ACTION_DESCRIPTION.contains(theirs));
    }

    #[test]
    fn the_action_schema_takes_one_action() {
        for tool in catalog() {
            if tool.name == COMPUTER_ACTION {
                assert_eq!(tool.input_schema["properties"]["action"]["type"], "string");
                assert_eq!(tool.input_schema["required"], json!(["action"]));
            }
        }
    }
}
