//! Design canvas tools (docs/design/design-canvas.md §4): show, render and
//! inspect the HTML designs an agent writes under `designs/`. The engine's
//! `design` broker carries each call to the Halterio window hosting the
//! calling chat's Design surface; these tools only shape the requests and
//! hand a screenshot to the model as an image.

use anyhow::Context;
use serde_json::{Value, json};

use crate::computer::{IMAGE_KEY, TEXT_KEY};
use crate::halterio::Halterio;
use crate::tools::ToolDef;

const DESIGN_OPEN: &str = "design_open";
const DESIGN_SCREENSHOT: &str = "design_screenshot";
const DESIGN_CONSOLE: &str = "design_console";
const DESIGN_SELECTION: &str = "design_selection";

const OPEN_DESCRIPTION: &str = "\
Show a design in this chat's Design pane in Halterio, opening the pane if needed. `path` is the \
design's HTML file relative to the checkout, e.g. designs/onboarding.html. The pane reloads by \
itself when the file or anything under designs/ changes, so call this once per design, not after \
every edit. Then check it with design_screenshot and design_console. canvas: true shows the \
project canvas instead (every design side by side, arranged by designs/canvas.json); path is then \
optional.";

const SCREENSHOT_DESCRIPTION: &str = "\
Render a design and look at it: returns an image of the page at the given viewport (default: \
the design open in this chat's Design pane, at its current viewport). Use it after writing or \
changing a design to check layout, spacing, overflow and contrast before you reply, and with \
several viewports to check responsive layouts. fullPage captures the whole scroll height instead \
of the first screen.";

const CONSOLE_DESCRIPTION: &str = "\
Console messages and uncaught errors from the design open in this chat's Design pane, since it \
last loaded (newest last, at most 200). Check it after a change: a script error usually means \
part of the design did not render. clear: true empties the list after reading, so the next call \
shows only new messages.";

const SELECTION_DESCRIPTION: &str = "\
The element the user last picked in this chat's Design pane (Comment mode): its CSS selector, \
tag, text, an HTML snippet and its rect. Use it when the user says \"this\" or \"here\" about a \
design without saying which element.";

fn viewport_property() -> Value {
    json!({
        "type": "string",
        "description": "Layout width: fit (the pane's width), desktop (1440), tablet (834), mobile (390), or a width in CSS px such as \"1280\".",
    })
}

pub(crate) fn catalog() -> Vec<ToolDef> {
    let path = |description: &str| json!({ "type": "string", "description": description });
    vec![
        ToolDef {
            name: DESIGN_OPEN,
            description: OPEN_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": path("The design's HTML file, relative to the checkout, e.g. designs/home.html. Required unless canvas is true."),
                    "viewport": viewport_property(),
                    "canvas": { "type": "boolean", "description": "Show the project canvas (all designs side by side) instead of one page." },
                },
            }),
        },
        ToolDef {
            name: DESIGN_SCREENSHOT,
            description: SCREENSHOT_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": path("The design to render, relative to the checkout. Omit for the open design."),
                    "viewport": viewport_property(),
                    "fullPage": { "type": "boolean", "description": "Capture the whole page height, not just the first screen." },
                },
            }),
        },
        ToolDef {
            name: DESIGN_CONSOLE,
            description: CONSOLE_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "clear": { "type": "boolean", "description": "Empty the list after reading it." },
                },
            }),
        },
        ToolDef {
            name: DESIGN_SELECTION,
            description: SELECTION_DESCRIPTION,
            input_schema: json!({ "type": "object", "properties": {} }),
        },
    ]
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(
        name,
        DESIGN_OPEN | DESIGN_SCREENSHOT | DESIGN_CONSOLE | DESIGN_SELECTION
    )
}

/// Copy the optional arguments a request passes through as is.
fn pass(args: &Value, params: &mut Value, keys: &[&str]) {
    for key in keys {
        if let Some(value) = args.get(*key).filter(|value| !value.is_null()) {
            params[*key] = value.clone();
        }
    }
}

/// The engine's error as an agent should read it: the RPC client tags it
/// with the method (`DesignOpen: `) and the engine with `bad params: `; the
/// cause after those is what matters.
fn clean_error(method: &str, message: &str) -> String {
    let message = message
        .strip_prefix(method)
        .and_then(|rest| rest.strip_prefix(": "))
        .unwrap_or(message);
    let message = message.strip_prefix("bad params: ").unwrap_or(message);
    match message.strip_prefix("transport: ") {
        Some(cause) => format!("Couldn’t reach Halterio: {cause}"),
        None if message == "connection closed" => {
            "Lost the connection to Halterio; try again.".to_string()
        }
        None => message.to_string(),
    }
}

/// [`Halterio::call`] with [`clean_error`]s.
pub(crate) async fn design_call(halterio: &Halterio, method: &str, params: Value) -> anyhow::Result<Value> {
    halterio
        .call(method, params)
        .await
        .map_err(|error| anyhow::anyhow!(clean_error(method, &error.to_string())))
}

pub(crate) async fn call(halterio: &Halterio, name: &str, args: Value) -> anyhow::Result<Value> {
    use halterio_rpc::methods;
    let chat_id = halterio.origin().chat_id.clone().context(
        "The design tools work only for an agent Halterio launched in a chat (HALTERIO_CHAT_ID is \
         not set)",
    )?;
    let mut params = json!({ "chatId": chat_id });
    match name {
        DESIGN_OPEN if args.get("canvas").and_then(Value::as_bool) == Some(true) => {
            params["canvas"] = json!(true);
            pass(&args, &mut params, &["path", "viewport"]);
            design_call(halterio, methods::DESIGN_OPEN, params).await?;
            Ok(json!({
                TEXT_KEY: "Opened the project canvas in the Design pane. It shows every design under \
                           designs/, arranged by designs/canvas.json, and follows changes to both.",
            }))
        }
        DESIGN_OPEN => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .filter(|path| !path.trim().is_empty())
                .context("design_open needs a path, e.g. designs/home.html (or canvas: true)")?
                .to_string();
            params["path"] = json!(path);
            pass(&args, &mut params, &["viewport"]);
            design_call(halterio, methods::DESIGN_OPEN, params).await?;
            Ok(json!({
                TEXT_KEY: format!(
                    "Opened {path} in the Design pane. It reloads when the file changes; check it \
                     with design_screenshot and design_console."
                ),
                "path": path,
            }))
        }
        DESIGN_SCREENSHOT => {
            pass(&args, &mut params, &["path", "viewport", "fullPage"]);
            let shot = design_call(halterio, methods::DESIGN_SCREENSHOT, params).await?;
            Ok(screenshot_result(
                shot,
                args.get("path").and_then(Value::as_str),
            ))
        }
        DESIGN_CONSOLE => {
            pass(&args, &mut params, &["clear"]);
            let console = design_call(halterio, methods::DESIGN_CONSOLE, params).await?;
            Ok(console_result(console))
        }
        DESIGN_SELECTION => {
            let reply = design_call(halterio, methods::DESIGN_SELECTION, params).await?;
            Ok(match reply.get("selection").filter(|s| !s.is_null()) {
                Some(selection) => json!({ "selection": selection }),
                None => json!({
                    TEXT_KEY: "The user has not picked an element in this chat's design yet.",
                }),
            })
        }
        other => anyhow::bail!("unknown design tool: {other}"),
    }
}

/// The engine's `{mime, base64, width, height}` as an image block plus a
/// line of text.
fn screenshot_result(shot: Value, path: Option<&str>) -> Value {
    let width = shot.get("width").and_then(Value::as_u64).unwrap_or(0);
    let height = shot.get("height").and_then(Value::as_u64).unwrap_or(0);
    let what = path.unwrap_or("the open design");
    json!({
        TEXT_KEY: format!("Screenshot of {what}, {width}×{height} px."),
        IMAGE_KEY: {
            "mimeType": shot.get("mime").and_then(Value::as_str).unwrap_or("image/png"),
            "data": shot.get("base64").and_then(Value::as_str).unwrap_or_default(),
        },
        "path": path,
        "width": width,
        "height": height,
    })
}

/// Console entries as one line each, newest last.
fn console_result(console: Value) -> Value {
    let entries = console
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let page = console
        .get("page")
        .and_then(|page| page.get("path"))
        .and_then(Value::as_str);
    let mut text = match page {
        Some(path) => format!("Console of {path} since it loaded"),
        None => "Console since the design loaded".to_string(),
    };
    if entries.is_empty() {
        text.push_str(": no messages or errors.");
    } else {
        text.push_str(&format!(" ({} entries):", entries.len()));
        for entry in &entries {
            let field = |key: &str| entry.get(key).and_then(Value::as_str);
            let level = if entry.get("uncaught").and_then(Value::as_bool) == Some(true) {
                "uncaught error"
            } else {
                field("level").unwrap_or("log")
            };
            text.push_str(&format!(
                "\n[{level}] {}",
                field("message").unwrap_or_default()
            ));
            match (field("source"), entry.get("line").and_then(Value::as_u64)) {
                (Some(source), Some(line)) => text.push_str(&format!(" ({source}:{line})")),
                (Some(source), None) => text.push_str(&format!(" ({source})")),
                (None, Some(line)) => text.push_str(&format!(" (line {line})")),
                (None, None) => {}
            }
            if let Some(stack) = field("stack") {
                for line in stack.lines().take(8) {
                    text.push_str(&format!("\n    {}", line.trim()));
                }
            }
        }
    }
    json!({ TEXT_KEY: text, "entries": entries })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshots_become_an_image_block_and_a_line() {
        let mut result = screenshot_result(
            json!({ "mime": "image/png", "base64": "iVBORw0KGgo=", "width": 390, "height": 844 }),
            Some("designs/a.html"),
        );
        let image = crate::computer::take_image(&mut result).unwrap();
        assert_eq!(
            image,
            json!({ "type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png" })
        );
        assert_eq!(
            crate::computer::take_text(&mut result).unwrap(),
            "Screenshot of designs/a.html, 390×844 px."
        );
        assert_eq!(result["width"], 390);
    }

    #[test]
    fn console_entries_read_as_lines() {
        let mut result = console_result(json!({
            "entries": [
                { "level": "warn", "message": "slow", "at": 1 },
                { "level": "error", "message": "x is not defined", "source": "app.js", "line": 4,
                  "stack": "at f (app.js:4)\nat g (app.js:9)", "uncaught": true, "at": 2 },
            ],
            "page": { "path": "designs/a.html" },
        }));
        let text = crate::computer::take_text(&mut result).unwrap();
        assert_eq!(
            text,
            "Console of designs/a.html since it loaded (2 entries):\n[warn] slow\n\
             [uncaught error] x is not defined (app.js:4)\n    at f (app.js:4)\n    at g (app.js:9)"
        );
        let mut empty = console_result(json!({ "entries": [] }));
        assert_eq!(
            crate::computer::take_text(&mut empty).unwrap(),
            "Console since the design loaded: no messages or errors."
        );
    }

    #[test]
    fn errors_read_without_the_rpc_plumbing() {
        assert_eq!(
            clean_error(
                "DesignOpen",
                "DesignOpen: bad params: designs/x.html does not exist in the checkout"
            ),
            "designs/x.html does not exist in the checkout"
        );
        assert_eq!(
            clean_error(
                "DesignScreenshot",
                "DesignScreenshot: Open Halterio to render designs"
            ),
            "Open Halterio to render designs"
        );
        assert_eq!(
            clean_error("DesignOpen", "DesignOpen: transport: broken pipe"),
            "Couldn’t reach Halterio: broken pipe"
        );
        assert_eq!(
            clean_error("DesignConsole", "DesignConsole: connection closed"),
            "Lost the connection to Halterio; try again."
        );
        // Anything else passes through whole.
        assert_eq!(clean_error("DesignOpen", "no engine"), "no engine");
    }

    #[test]
    fn every_tool_is_handled() {
        for tool in catalog() {
            assert!(handles(tool.name), "{}", tool.name);
        }
    }
}
