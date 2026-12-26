//! Simulator tools: list this machine's iOS Simulators and Android
//! Emulators, open one (it shows in the chat's side pane), look at it and
//! power it off. Deliberately four, as t3code's device tools: driving the
//! app goes through `xcrun simctl` and `adb`, which agents already know.
//! The engine (`halterio_engine::simulators`) refuses every call until the
//! user allows agent access in the Simulators side pane.

use serde_json::{Value, json};

use crate::computer::IMAGE_KEY;
use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const LIST: &str = "simulator_list";
pub(crate) const OPEN: &str = "simulator_open";
pub(crate) const SCREENSHOT: &str = "simulator_screenshot";
pub(crate) const CLOSE: &str = "simulator_close";

/// The sentence every description ends with (`concat!` needs literals).
#[cfg(test)]
const ACCESS: &str = "Works only after the user allows agent access in Halterio's Simulators \
side pane; if it is off, say so and stop.";

pub(crate) fn catalog() -> Vec<ToolDef> {
    let target = || {
        json!({
            "type": "object",
            "properties": {
                "platform": { "type": "string", "enum": ["ios", "android"] },
                "id": {
                    "type": "string",
                    "description": "The simulator's id from simulator_list (UDID, emulator serial or AVD name), or its exact name.",
                },
            },
            "required": ["platform", "id"],
        })
    };
    vec![
        ToolDef {
            name: LIST,
            description: concat!(
                "List the iOS Simulators and Android Emulators on this machine, with whether each \
is running. ",
                "Works only after the user allows agent access in Halterio's Simulators side pane; \
if it is off, say so and stop."
            ),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: OPEN,
            description: concat!(
                "Start a simulator or emulator if it is off and show it live in this chat's side \
pane, where the user can watch and tap it. Booting can take a minute. Then drive the app with \
`xcrun simctl` (iOS: install, launch, openurl, ui appearance) or `adb` (Android: install, shell \
am start, shell input tap/text/keyevent), and check the result with simulator_screenshot. ",
                "Works only after the user allows agent access in Halterio's Simulators side pane; \
if it is off, say so and stop."
            ),
            input_schema: target(),
        },
        ToolDef {
            name: SCREENSHOT,
            description: concat!(
                "Look at a running simulator or emulator's screen. Returns an image in the \
device's own pixels (for `adb shell input tap x y`, Android's coordinates are these pixels). ",
                "Works only after the user allows agent access in Halterio's Simulators side pane; \
if it is off, say so and stop."
            ),
            input_schema: target(),
        },
        ToolDef {
            name: CLOSE,
            description: concat!(
                "Power a simulator or emulator off. Only when the user asked, or you started it \
for this task and are done with it. ",
                "Works only after the user allows agent access in Halterio's Simulators side pane; \
if it is off, say so and stop."
            ),
            input_schema: target(),
        },
    ]
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(name, LIST | OPEN | SCREENSHOT | CLOSE)
}

pub(crate) async fn call(halterio: &Halterio, name: &str, args: Value) -> anyhow::Result<Value> {
    use halterio_rpc::methods;
    let target = |args: &Value| -> anyhow::Result<Value> {
        let platform = args
            .get("platform")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("platform is required: ios or android"))?;
        let id = args
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("id is required: an id or name from simulator_list"))?;
        Ok(json!({ "platform": platform, "id": id, "agent": true }))
    };
    match name {
        LIST => {
            halterio
                .call(methods::REFRESH_SIMULATORS, json!({ "agent": true }))
                .await
        }
        OPEN => {
            let mut params = target(&args)?;
            params["caller"] = json!(halterio.origin().chat_id.clone());
            halterio.call(methods::OPEN_SIMULATOR, params).await
        }
        SCREENSHOT => {
            let mut seen = halterio
                .call(methods::SIMULATOR_SCREENSHOT, target(&args)?)
                .await?;
            if let Some(object) = seen.as_object_mut()
                && let Some(image) = object.remove("image")
            {
                object.insert(IMAGE_KEY.into(), image);
            }
            Ok(seen)
        }
        _ => {
            halterio
                .call(methods::SHUTDOWN_SIMULATOR, target(&args)?)
                .await?;
            Ok(json!({ "closed": true }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_says_it_needs_agent_access() {
        for tool in catalog() {
            assert!(handles(tool.name));
            assert!(
                tool.description.ends_with(ACCESS),
                "{} must say when it works",
                tool.name
            );
        }
    }
}
