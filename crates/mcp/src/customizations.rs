//! Customizations (docs/customizations.md): the agent's loop for changing
//! Halterio's window on this computer. Make one, edit its files with your
//! own tools (Halterio reloads each save), check how it runs.
//!
//! Nothing here can allow a capability: the engine refuses an agent's
//! `DecideCustomization`, and these tools never ask it. A customization
//! that runs programs or reaches the network waits for the person, in
//! Halterio's window.

use anyhow::Context;
use halterio_rpc::methods;
use serde_json::{Value, json};

use crate::halterio::Halterio;
use crate::tools::ToolDef;

pub(crate) const CREATE: &str = "create_customization";
pub(crate) const LIST: &str = "list_customizations";
pub(crate) const DESCRIBE: &str = "describe_elements";
pub(crate) const STATUS: &str = "customization_status";

const CREATE_DESCRIPTION: &str = "\
Use this when the person asks to change or add to Halterio's own window (a new item in the sidebar \
with a page of its own, a clock on the new-session canvas, a chip by the message box, a badge on \
sidebar rows, a title-bar item, a panel tab, their own sidebar rows, title or new-session heading in \
place of Halterio's, hiding a part of it), not show_visual, a page or a design.\n\
A request to change how Halterio looks or what it shows is a customization, never an edit to \
Halterio's source code, even when Halterio's own repository is the project you're working in. Edit \
Halterio's code only when the person says they're developing Halterio itself. When what they want \
isn't something describe_elements offers, say so plainly, name the closest thing it does offer, and \
ask before doing anything else.\n\
Start a customization of Halterio's window on this computer: a folder with \
halterio-customization.json and init.luau (Luau, the same ui.* nodes as show_visual), placed in \
the window's slots (describe_elements lists them). Then edit the files yourself; Halterio reloads \
each save. Check it with customization_status.\n\
init.luau: `halterio.place { at = \"#chat-composer\", after = function(ctx) return ui.text { … } end }` \
(ctx.session: id, title, status, harness, device, cwd, branch, project, updated; return nil to draw nothing). \
Where describe_elements says an element `replaces` something (.session-row, #session-header, #new-session), \
`replace = function(ctx) … end` draws in place of Halterio's own, which comes back whenever yours returns nil \
or fails. `halterio.hide { \"#new-session-mark\" }` hides one of the parts describe_elements lists under `hide`. \
Both wait for the person once: Halterio finds them in the code and asks. \
`ui.icon { \"branch\" }` draws a glyph (describe_elements lists them) and `ui.image { \"cat.png\", height = 48 }` \
a picture kept in the customization's folder. \
`halterio.panel { title, build }` adds a panel tab. `halterio.page { title, icon, build }` adds an item to the \
sidebar's navigation (under Pull requests) and the page it opens: Halterio draws the title, build draws the rest. \
`halterio.call(method, args, function(value, err) … end)` \
calls the service; `halterio.every(seconds, fn)` runs a timer (1 s at least); `halterio.refresh()` builds again; \
`halterio.now()` is seconds since 1970 and `halterio.date(seconds?, \"utc\"|\"local\")` gives year, month, day, \
hour, min, sec, ms, weekday (1 = Monday), offset (there's no os.date).\n\
The window code has no files, programs or network. For those, add a service (service.luau, run by \
the engine): `halterio.serve(\"name\", function(args) … end)`, `halterio.run(\"git\", { … }, { cwd = … })` \
(programs listed in `commands`; never a shell, an interpreter or a path), `halterio.fetch(url, { … })` \
(`network`; never this device or your network unless named in `hosts`), `halterio.get/set` (1 MB store).\n\
Every capability (service, commands, network, and window: replacing or hiding Halterio's own) waits for the person to allow it in Halterio \
(Settings → Customizations). You can't allow it, and shouldn't ask them to in chat beyond saying it's waiting.\n\
It keeps working as Halterio updates as long as it uses only what's documented here and in describe_elements \
(the customization API its manifest names, \"api\": 1): don't rely on anything else of Halterio's. Leave \"api\" in \
the manifest as create_customization wrote it, also when you edit or fix the customization later; \
describe_elements says when it changes.";

pub(crate) fn catalog() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: CREATE,
            description: CREATE_DESCRIPTION,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The folder's name: 2 to 40 lowercase letters, digits and dashes." },
                    "name": { "type": "string", "description": "What the person sees, such as 'Checkout status'." },
                    "description": { "type": "string" },
                    "capabilities": {
                        "type": "array",
                        "items": { "enum": ["service", "commands", "network"] },
                        "description": "Only what it needs. Each one waits for the person."
                    },
                    "commands": {
                        "type": "array", "items": { "type": "string" },
                        "description": "Programs the service runs, by name on the PATH (git, gh). Implies commands + service."
                    },
                    "hosts": {
                        "type": "array", "items": { "type": "string" },
                        "description": "The only hosts the service may reach (api.github.com, *.example.org, localhost:8080). Implies network + service."
                    }
                },
                "required": ["id", "name"]
            }),
        },
        ToolDef {
            name: LIST,
            description: "List this computer's customizations: each one's id, name, status (on, waiting for \
                          the person, declined, off, broken) and why, its capabilities and folder.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: DESCRIBE,
            description: "The customization API of this Halterio: the places in its window a customization can \
                          draw into (each selector, where it is, how much room a node gets there, what its build \
                          function's ctx holds, and what `replace` draws in place of, where it's offered), the \
                          parts of Halterio's own it can hide, and the glyphs ui.icon draws. These are the only \
                          places and parts.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: STATUS,
            description: "How a customization runs, without asking the person: its status and why, what the \
                          window made of it (each placement's selector, side (before, after, replace) and how many \
                          it drew, the parts it hides, errors, slow builds, print() lines, and brokeOnUpdate when a \
                          Halterio update broke it), and serviceStatus (running, methods, load error, last logs). With \
                          snapshot: true, also a PNG of Halterio's window (macOS), at the path returned: read it.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "snapshot": { "type": "boolean", "description": "Also take a picture of the window." }
                },
                "required": ["id"]
            }),
        },
    ]
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(name, CREATE | LIST | DESCRIBE | STATUS)
}

pub(crate) async fn call(halterio: &Halterio, name: &str, args: Value) -> anyhow::Result<Value> {
    let text = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let list = |key: &str| -> Vec<String> {
        args.get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default()
    };
    match name {
        CREATE => {
            let id = text("id").context("id is required")?;
            let made = halterio
                .call(
                    methods::NEW_CUSTOMIZATION,
                    json!({
                        "id": id,
                        "name": text("name").context("name is required")?,
                        "description": text("description"),
                        "capabilities": list("capabilities"),
                        "commands": list("commands"),
                        "hosts": list("hosts"),
                    }),
                )
                .await?;
            let waiting = made["item"]["status"] == "waiting";
            let mut made = made;
            made["next"] = json!(if waiting {
                "It asks for capabilities, so it waits for the person: Halterio shows them what it asks \
                 in Settings → Customizations. Write the files meanwhile; check with customization_status."
            } else {
                "It's on: edit init.luau and check with customization_status."
            });
            Ok(made)
        }
        LIST => {
            let list = halterio.call(methods::LIST_CUSTOMIZATIONS, json!({})).await?;
            let items: Vec<Value> = list["customizations"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    json!({
                        "id": c["id"], "name": c["name"], "status": c["status"], "error": c["error"],
                        "api": c["api"],
                        "capabilities": c["capabilities"], "commands": c["commands"], "hosts": c["hosts"],
                        "dir": c["dir"],
                    })
                })
                .collect();
            Ok(json!({ "dir": list["dir"], "customizations": items }))
        }
        DESCRIBE => {
            let mut described = halterio_customize::slots::describe();
            described["nodes"] = json!(
                "ui.column / ui.row { gap, align, justify, wrap, on_click, …children }, ui.text { \"…\", size = \
                 \"xs\"|\"sm\"|…, weight, color = \"muted\"|\"accent\"|\"success\"|…, mono, truncate }, ui.button { label, \
                 on_click, primary }, ui.icon { \"check\", size, color } (the names under `icons`), ui.image { \
                 \"cat.png\", height, fit = \"contain\"|\"cover\", radius } (a .png, .jpg, .gif, .webp or .svg in \
                 the customization's folder or one folder down, 2 MB at most), ui.toggle, ui.tabs, ui.slider, ui.link, \
                 ui.stat, ui.table, ui.chart, ui.canvas, ui.scene, ui.rule, ui.space: the show_visual vocabulary. \
                 Colors are theme tokens."
            );
            Ok(described)
        }
        STATUS => {
            let id = text("id").context("id is required")?;
            let snapshot = args.get("snapshot").and_then(Value::as_bool).unwrap_or(false);
            halterio
                .call(methods::CUSTOMIZATION_STATUS, json!({ "id": id, "snapshot": snapshot }))
                .await
        }
        other => anyhow::bail!("unknown tool {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_handled_and_none_can_allow() {
        for tool in catalog() {
            assert!(handles(tool.name), "{}", tool.name);
            let properties = tool.input_schema["properties"].as_object().unwrap();
            for key in ["allow", "approve", "digest", "review"] {
                assert!(!properties.contains_key(key), "{} takes {key}", tool.name);
            }
        }
    }

    #[tokio::test]
    async fn describe_lists_the_real_slots() {
        let rpc = halterio_rpc::memory_client(std::sync::Arc::new(Nothing));
        let halterio = Halterio::with_client(rpc, crate::Origin::default());
        let described = call(&halterio, DESCRIBE, json!({})).await.unwrap();
        let selectors: Vec<&str> = described["elements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["selector"].as_str().unwrap())
            .collect();
        let real: Vec<&str> = halterio_customize::Slot::ALL.iter().map(|s| s.selector()).collect();
        assert_eq!(selectors, real);
        assert_eq!(described["api"], halterio_customize::api::API_VERSION);
        // Where it can draw in place of Halterio's own, what it can hide,
        // and the glyphs: all read off the code, never a second list.
        let replaceable: Vec<&str> = described["elements"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["replaces"].is_string())
            .map(|e| e["selector"].as_str().unwrap())
            .collect();
        assert_eq!(replaceable, ["#session-header", ".session-row", "#new-session"]);
        assert_eq!(described["hide"].as_array().unwrap().len(), halterio_customize::Element::ALL.len());
        assert_eq!(described["icons"].as_array().unwrap().len(), halterio_customize::api::ICONS.len());
        assert!(described["nodes"].as_str().unwrap().contains("ui.icon"));
        // When the manifest's "api" changes: told where the agent looks.
        assert!(described["manifest"].as_str().unwrap().contains("Leave it as it is"));
        assert!(CREATE_DESCRIPTION.contains("Leave \"api\""));
        // A sidebar item is a customization, and a gap in the API is said,
        // not worked around by editing Halterio.
        assert!(CREATE_DESCRIPTION.contains("halterio.page"));
        assert!(CREATE_DESCRIPTION.contains("never an edit to Halterio's source code"));
        assert!(described["how"].as_str().unwrap().contains("rather than changing Halterio's own code"));
    }

    struct Nothing;

    #[async_trait::async_trait]
    impl halterio_rpc::RpcService for Nothing {
        async fn handle(
            &self,
            _: &str,
            _: Value,
        ) -> Result<halterio_rpc::RpcReply, halterio_rpc::RpcError> {
            Err(halterio_rpc::RpcError::Failed("no engine".into()))
        }
    }
}
