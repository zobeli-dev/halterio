//! The tool catalog and its dispatch.
//!
//! Every tool is a thin composition of engine reads/writes from
//! [`Halterio`]; the only logic that lives here is argument resolution (chat
//! by prefix, project by path), sender attribution, and the "how do I
//! deliver a message to a chat in this state" choice the composer makes
//! for humans.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use halterio_doc::SessionCommandPayload;
use halterio_proto::{
    Chat, ChatConfig, HarnessId, ReasoningLevel, RunRequest, SandboxLevel, Session, SessionStatus,
    Space, UserInputAnswer,
};

use crate::transcript::{RenderOptions, RenderedMessage, render_entries};

mod delegation;
mod handback;
mod hive;
mod hive_crew;
// Every lead of a bug briefs its whole crew (H13).
mod hive_leads;
// A bug proposes another bug (docs/design/hive.md §7).
mod hive_propose;
mod orchestration;
use crate::halterio::{HarnessInfo, TurnOutcome, Halterio, session_for, short};

/// Default and ceiling for the blocking waits.
const MAX_BATCH: usize = 32;
/// Cloud runs these agents (Codex and Claude Code): a Cloud chat's harness.
const DEFAULT_WAIT: Duration = Duration::from_secs(600);
const MAX_WAIT: Duration = Duration::from_secs(3600);

/// The first line of the instructions, ahead of everything else. In code
/// mode Codex shows the model only a server's name and the first 250
/// characters of its instructions until it looks a tool up in `ALL_TOOLS`,
/// and a tool result reaches it only as the script prints it.
pub(crate) const LEAD: &str = "Halterio runs coding agents in chats. Tools: chats (create_chat, \
send_message), Computer Use (desktop, get_app_state, screenshot), designs, request_secret. From \
code, call tools.mcp__halterio__<name>; pass image blocks to image(), never print them.\n\n";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

pub struct Tools {
    halterio: Arc<Halterio>,
    // Remember successful sends on this MCP connection so wait_for_turn after
    // wait:false also waits for a newly created chat with no session row yet.
    pending_turns: tokio::sync::Mutex<HashMap<String, Arc<PendingTurn>>>,
    /// O1: the worktree each chat's first Run asked for, resent until the
    /// host has made it (`orchestration::unmade_worktree`). Kept apart from
    /// the pending turns, so a first Run the host rejected still hands its
    /// spec to the next send instead of running it in the project checkout.
    worktrees: std::sync::Mutex<HashMap<String, halterio_proto::WorktreeSpec>>,
    /// O7: side chats this connection created that haven't started yet, so
    /// they count against their tree's budget (`delegation`).
    starting: delegation::Starting,
    /// An automation run's own MCP servers (`crate::proxy`).
    proxy: Option<Arc<crate::proxy::Proxy>>,
    /// O5: the parent of the chat this server speaks for, when it is a side
    /// chat (`HALTERIO_PARENT_CHAT_ID`); it offers the side chat's
    /// `report_result`.
    parent: Option<String>,
    /// The Hive: the home of the bug this server speaks for
    /// (`HALTERIO_HIVE_HOME`). Its briefs carry the crew rules kept there.
    hive_home: Option<std::path::PathBuf>,
    /// H13: the bug's id (`HALTERIO_HIVE_BUG`). When it isn't this chat's
    /// own, the server speaks for one of the bug's other conversations.
    hive_bug: Option<String>,
}

fn chat_key_schema(extra: Value) -> Value {
    let mut properties = json!({
        "chat": {
            "type": "string",
            "description": "Chat id, unique id prefix, or exact title."
        }
    });
    if let (Some(base), Some(more)) = (properties.as_object_mut(), extra.as_object()) {
        for (k, v) in more {
            base.insert(k.clone(), v.clone());
        }
    }
    json!({ "type": "object", "properties": properties, "required": ["chat"] })
}

fn device_schema() -> Value {
    json!({ "type": "string", "description": "Host device: id, unique id prefix, or exact name (see `mesh`). Omit for the local engine." })
}

fn catalog() -> Vec<ToolDef> {
    let mut tools = vec![
        ToolDef {
            name: "whoami",
            description: "Which chat and device this server speaks for, plus the engine's workspace mode. Call this first when you need to know your own chat id.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: "list_devices",
            description: "Devices in this workspace (the local engine's device is flagged; `online` = heartbeat within 70 s). Chats and projects are hosted on a device. `mesh` adds what each online device can run.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: "list_projects",
            description: "Projects: folders on specific devices. Filter by device (id or name); omit for all projects. Use ids when names or paths repeat.",
            input_schema: json!({ "type": "object", "properties": { "device": device_schema() } }),
        },
        ToolDef {
            name: "list_harnesses",
            description: "Agent harnesses (claude-code, codex, cursor, …) on the chosen device (local when omitted). `connected` = installed, enabled and not known to be signed out: those are the providers you can delegate to, whichever provider you are. `signedIn` is null when the login state is unknown.",
            input_schema: json!({ "type": "object", "properties": { "device": device_schema() } }),
        },
        ToolDef {
            name: "list_models",
            description: "Models a harness offers on the chosen device (local engine when omitted). Model ids are harness-specific strings; pass one to create_chat.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "harness": { "type": "string", "description": "Harness id, e.g. claude-code or codex." },
                    "device": device_schema()
                },
                "required": ["harness"]
            }),
        },
        ToolDef {
            name: "list_chats",
            description: "Chats with project, device, harness/model, sidebar status, and last activity. Status is working, awaitingInput (needs input), completed (unseen result), errored, or idle. statusStale marks expired live reports; terminalActivity explains OSC 7501 reports. sessionStatus is native execution state. Newest activity first.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Only chats in this project (id, path, or name)." },
                    "device": { "type": "string", "description": "Only chats hosted on this device (id or name)." },
                    "include_archived": { "type": "boolean", "default": false },
                    "parent": { "type": "string", "description": "Only chats created by this chat (id, prefix, or title) — e.g. your own id to list the chats you spawned." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 50 }
                }
            }),
        },
        ToolDef {
            name: "get_chat",
            description: "One chat's metadata, live status, any question its agent is currently blocked on, its report_result, and its checkout: kind (project, worktree or cloud), path, branch, and for a worktree the base it is measured against, commits ahead, unmerged (commits on no other branch), dirty (uncommitted changes) and diffStat. Use it to review a child's work before you merge its branch or archive it.",
            input_schema: chat_key_schema(json!({})),
        },
        ToolDef {
            name: "create_chat",
            description: "Create a chat and optionally send its first prompt: a side chat (kind side), a child that works on a task for you (or for parent), or a standalone session for the person (kind chat). Omitted kind is side when you speak from a chat or pass parent, standalone otherwise. Any connected provider works (see list_harnesses), whichever provider you run on. Select a project and/or device; catalogs are validated on that host. With cloud, the chat runs on the person's Cloud computer (never a new machine), with the agents signed in there; a project's GitHub repository is cloned there once. For several independent tasks use create_chats, so they start together. Children that may write files in the same project at the same time each need worktree: true. wait: true blocks until the first turn ends and returns the reply; with wait false (the default), collect it with wait_for_chats, or end your turn and the side chat reports back to you. Limits: side chats go orchestration.maxDepth levels deep (1 by default, so a chat that has a parent can't create chats; up to 3), and one chat tree runs at most orchestration.maxLiveChildren side chats at once (8 by default). Past either this refuses and says why; past the budget it names the running side chats: wait for one with wait_for_chats (or interrupt_chat one), then create this chat again.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["chat", "side"], "description": "chat: standalone, no parent allowed. side: requires parent or origin. Omit for legacy defaults." },
                    "project": { "type": "string", "description": "Project id, path, or name. Belongs to a specific device; when device is supplied, search only there. Optional." },
                    "device": { "type": "string", "description": "Host device (id, unique id prefix or name; see `mesh`). Another online device runs the chat there, on its own files. With project, it must own that project. Without either, use the local engine." },
                    "parent": { "type": "string", "description": "Parent chat to record (id, prefix, or title). Defaults to the chat you are speaking from." },
                    "harness": { "type": "string", "description": "Harness id (see list_harnesses with the chosen device). Prefers a connected provider, claude-code first." },
                    "model": { "type": "string", "description": "Model id from list_models on the chosen device. Omit for the harness default." },
                    "reasoning": { "type": "string", "description": "Reasoning level the model supports (e.g. low, medium, high, max)." },
                    "sandbox": { "type": "string", "enum": ["read-only", "workspace-write", "danger-full-access"], "default": "workspace-write", "description": "read-only holds only on Claude Code or Codex, and not on Windows. Elsewhere a side chat of yours still runs, with Full access and told to only read, when you run with Full access yourself; otherwise the person picks the level on its card (or their settings run it with Full access): never start the work again at another level yourself." },
                    "title": { "type": "string", "description": "Sidebar title. Otherwise the engine titles it from the first exchange." },
                    "branch": { "type": "string", "description": "Branch label to record on the chat." },
                    "cwd": { "type": "string", "description": "Working directory override (an existing worktree path). Defaults to the project folder." },
                    "worktree": orchestration::worktree_schema(),
                    "report": orchestration::report_schema(),
                    "cloud": { "type": "boolean", "default": false, "description": "Run on the person's Cloud computer: the one named by device, else the least busy (woken if asleep). With a project, its GitHub repository is cloned there once and fetched; pair with worktree for parallel chats. Refused when there is no Cloud computer or the harness isn't signed in there." },
                    "prompt": { "type": "string", "description": "First message to send right away." },
                    "wait": { "type": "boolean", "default": false, "description": "With prompt: block until the first turn finishes and return the reply." },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "default": 600 }
                }
            }),
        },
        ToolDef {
            name: "read_chat",
            description: "Read a chat's transcript as plain messages (newest window by default). Tool calls are summarized one per line.",
            input_schema: chat_key_schema(json!({
                "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 40, "description": "How many messages, counted from the newest." },
                "offset": { "type": "integer", "minimum": 0, "default": 0, "description": "Skip this many newest messages (paging backwards)." },
                "include_reasoning": { "type": "boolean", "default": false },
                "include_tools": { "type": "boolean", "default": true }
            })),
        },
        ToolDef {
            name: "send_message",
            description: "Send a message to a chat. Messages are attributed to your chat. mode 'auto' starts a turn when the chat is idle, steers a running turn through its live mailbox (at the next supported input boundary without interrupting the agent). Use mode 'queue' only to explicitly hold a message for later. With wait=true, blocks until the turn finishes and returns the assistant's reply. For parallel work use send_messages, or send to all chats with wait=false, then collect them with wait_for_chats.",
            input_schema: chat_key_schema(json!({
                "text": { "type": "string" },
                "mode": { "type": "string", "enum": ["auto", "run", "steer", "queue"], "default": "auto" },
                "wait": { "type": "boolean", "default": false },
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "default": 600 }
            })),
        },
        ToolDef {
            name: "wait_for_turn",
            description: "Wait for one chat's turn to settle: completed, awaitingInput (pendingInput holds the question; answer it with respond_to_input), interrupted, errored, rejected (the chat's device refused the message before a turn started; reason says why), or timedOut. terminalActivity input must be handled in its terminal. Stale/offline activity is not completion. Returns the assistant's replies when available, a side chat's result when it called report_result, and handBack for a side chat that finished in a worktree of its own: how to take its work back. For several chats use wait_for_chats.",
            input_schema: chat_key_schema(json!({
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "default": 600 }
            })),
        },
        ToolDef {
            name: "interrupt_chat",
            description: "Stop the chat's running turn.",
            input_schema: chat_key_schema(json!({})),
        },
        ToolDef {
            name: "respond_to_input",
            description: "Answer a question the chat's agent is blocked on (see get_chat / wait_for_turn pendingInput). Labels are the option strings, or free text for open questions.",
            input_schema: chat_key_schema(json!({
                "request_id": { "type": "string", "description": "The pending request id. Defaults to the chat's current pending question." },
                "answers": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "question_id": { "type": "string" },
                            "labels": { "type": "array", "items": { "type": "string" } }
                        },
                        "required": ["question_id", "labels"]
                    }
                }
            })),
        },
        ToolDef {
            name: "archive_chat",
            description: handback::ARCHIVE_DESCRIPTION,
            input_schema: handback::archive_schema(),
        },
    ];
    for (name, single, description) in [
        (
            "create_chats",
            "create_chat",
            "Create several standalone or side chats concurrently (kind per request), each with its own first prompt, so all the work starts together. Prefer this for parallel delegation, including harnesses that execute tool calls sequentially. When two or more of the chats may write files in the same git project, set worktree: true on each of those requests, so each works on its own halterio/<name> branch instead of all editing one checkout; then tell the person which branch holds what (get_chat shows each cwd and branch), or merge the branches yourself if asked and archive_chat each with remove_worktree: true. Each request has create_chat arguments; wait defaults to false: collect the results with wait_for_chats, or end your turn and let the side chats report back. Results preserve request order and include per-request errors; successful requests are not rolled back. Requests past orchestration.maxLiveChildren are refused one by one, naming the running chats: wait for one (wait_for_chats, until any) and create the refused ones again.",
        ),
        (
            "send_messages",
            "send_message",
            "Send messages to multiple independent chats concurrently. Prefer this to delegate parallel work to existing chats. Each request has send_message arguments; wait defaults to false. If wait=true, requests still run concurrently. Results preserve request order and include per-request errors; successful sends are not rolled back. Do not include dependent messages to the same chat.",
        ),
    ] {
        let item_schema = tools
            .iter()
            .find(|tool| tool.name == single)
            .unwrap()
            .input_schema
            .clone();
        tools.push(ToolDef {
            name, description,
            input_schema: json!({
                "type": "object",
                "properties": {"requests": {"type": "array", "minItems": 1, "maxItems": MAX_BATCH, "items": item_schema}},
                "required": ["requests"],
            }),
        });
    }
    tools.push(ToolDef {
        name: SHOW_VISUAL,
        description: SHOW_VISUAL_DESCRIPTION,
        input_schema: json!({
            "type": "object",
            "properties": {
                "script": {
                    "type": "string",
                    "description": "The Luau visual script: setup at the top level, ending with `return function() return ui.column { ... } end`."
                },
                "title": { "type": "string", "description": "Short name for the visual." },
                "assets": {
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": "Files the script uses, by the name it uses them: { \"prism.glb\": \"models/prism.glb\", \"sky.hdr\": \"/tmp/sky.hdr\" }. Paths are on this machine, relative to your working directory. glTF models (.glb, or .gltf with everything embedded), PNG, JPEG, WebP, and Radiance .hdr images; at most 16 files, 8 MB each, 10 MB together."
                }
            },
            "required": ["script", "title"]
        }),
    });
    tools.extend(crate::computer::catalog());
    tools.extend(crate::design::catalog());
    tools.extend(crate::html::catalog());
    tools.extend(crate::images::catalog());
    tools.extend(crate::dialogs::catalog());
    tools.extend(crate::simulators::catalog());
    tools.extend(crate::automations::catalog());
    tools.extend(crate::mesh::catalog());
    tools.extend(crate::pull_requests::catalog());
    tools.extend(crate::run_pull_requests::catalog());
    tools.extend(crate::secrets::catalog());
    tools.extend(crate::waiting::catalog());
    tools.extend(crate::customizations::catalog());
    tools.extend(orchestration::catalog());
    tools
}

/// Shows a page in the CALLING chat, so it is offered only to an agent that
/// Halterio launched (`HALTERIO_CHAT_ID` set).
const SHOW_VISUAL: &str = "show_visual";

const SHOW_VISUAL_DESCRIPTION: &str = "\
Show an interactive visual (chart, table, dashboard, diagram, simulation, 3D view) inline in this \
chat, above your final text reply; call it before writing that reply. Use it when a visual says more \
than prose. The reader already sees it, so the reply should not announce, locate, or restate it: add \
only what the visual doesn't say.\n\
\n\
A visual is a Luau script (Lua 5.1 plus `+=`, `continue`, and `if` expressions). Halterio runs it in a \
sandbox (no I/O or network; math.random is seeded, so data is the same on every render) and renders \
what it returns with Halterio's own native interface. Build data and state at the top level, then return \
a view function. Halterio calls the view again after every handler, so handlers just assign to state:\n\
\n\
local s = ui.state { metric = \"p95\" }\n\
local data = { { region = \"us-east\", p95 = 182, p99 = 240 }, { region = \"eu-west\", p95 = 140, p99 = 210 } }\n\
return function()\n\
  return ui.column { gap = 16,\n\
    ui.text { \"Latency by region\", size = \"lg\", weight = 600 },\n\
    ui.tabs { options = { \"p95\", \"p99\" }, value = s.metric, on_change = function(v) s.metric = v end },\n\
    ui.chart { type = \"bar\", height = 220, unit = \"ms\",\n\
      x = ui.map(data, function(d) return d.region end),\n\
      series = { { name = s.metric, values = ui.map(data, function(d) return d[s.metric] end) } } },\n\
  }\n\
end\n\
\n\
Halterio runs the script before showing it (setup, render, every draw, and each tab, toggle, slider, and \
button once) and returns the first error with its line; fix it and call again.\n\
\n\
Nodes are props tables: children are the array part, strings are plain text, nil and false children \
are skipped, and lists of nodes flatten (so ui.map results can be children). Unknown props are errors.\n\
- ui.column { gap = 8, align = \"start|center|end\", ... }, ui.row { gap = 12, align, justify = \
\"start|center|end|between\", wrap = true, ... }, ui.grid { columns = 3, gap = 16, ... }. Any node \
takes width = px or grow = true inside a row (sliders, charts, tables, canvases, and scenes fill a \
row's spare width by default), and key = \"name\" to keep its hover or camera when the tree changes \
shape. A row or column with on_click = function() end is clickable; hover = true gives \
it the hover wash.\n\
- ui.text { \"plain \", ui.span { \"bold\", weight = 600, color = \"accent\", mono = true }, size = \
\"xs|sm|body|lg|xl|2xl\", weight = 400-700, color, mono, italic, align, truncate }, or ui.text \"string\".\n\
- ui.stat { value = \"182 ms\", label = \"p95 latency\", delta = \"-12%\", tone = \"success\" }: a headline \
figure over a muted label; tone colors the delta.\n\
- ui.table { columns = { \"Region\", { label = \"p95\", align = \"end\" } }, rows = { { \"us-east\", 182 }, \
... } }: laid out like a markdown table (bold header, hairline row rules), numbers right-aligned; cells \
are strings, numbers, or nodes.\n\
- ui.chart { type = \"bar|line|area|scatter\", height = 220, x = { labels }, series = { { name, values = \
{ ... }, color } }, stacked, horizontal (bar), min, max, unit = \"ms\", prefix = \"$\", decimals, legend }. \
Scatter series take points = { { x, y }, ... } (x_unit, x_decimals). Axes, gridlines, the legend, and a \
hover readout are built in.\n\
- ui.rule {} is a hairline divider; ui.space { size = 16 }; ui.link { label, url = \"https://...\" } \
opens like a chat link.\n\
- ui.icon { \"check\", size = 14, color } is one of Halterio's glyphs (check, close, plus, branch, \
pull-request, folder, file, clock, warning, error, info, star, play, stop, arrow-right, …); \
ui.image { \"shot.png\", height = 160, fit = \"contain|cover\", radius } shows one of the \
visual's own asset files.\n\
- Controls: ui.tabs { options = { ... }, value, on_change = function(option) end }, ui.toggle { label, \
value = bool, on_change = function(on) end }, ui.slider { label, value, min, max, step, unit, on_change \
= function(n) end }, ui.button { label, on_click = function() end, primary = bool }.\n\
- ui.canvas { height = 240, draw = function(g, w, h, t) ... end, animate = bool, on_click = \
function(x, y) end }: 2D drawing in pixels, origin top-left, w = the reply column's width. \
g:line(x1, y1, x2, y2, { color, width, dash }), g:polyline(pts, { color, width }), g:polygon(pts, \
{ fill, stroke, width }), g:rect(x, y, w, h, { fill, stroke, radius }), g:circle(x, y, r, { fill, \
stroke }), g:arc(x, y, r, a0, a1, { color } or { fill, inner = radius } for pie and donut sectors; \
radians clockwise from 3 o'clock), g:text(x, y, str, { size, color, weight, align = \
\"start|center|end\", baseline = \"top|middle|bottom\", mono }). pts are { x1, y1, x2, y2, ... } or \
{ { x, y }, ... }. g.pointer is { x, y, down } while the pointer is over the canvas (draw hover \
effects with it); t is seconds, and animate = true redraws every frame while visible.\n\
- ui.scene { height = 320, draw = function(s, t) ... end, orbit = true, spin = 0.3 (turntable \
radians per second), camera = { yaw = 0.6, pitch = 0.45, zoom = 1 }, animate = bool }: real 3D, y up, \
rendered on the GPU with depth, soft shadows from a key light, and bloom. Halterio frames the camera on \
your geometry and the reader drags to orbit. Solids (box, sphere, cylinder, surface, mesh) take \
material props: roughness (0 mirror to 1 matte), metal (0-1), glow (emits its color and blooms; \
use for lamps, beams, highlights), glass = true (refracts what's behind it; ior = 1.5, dispersion \
= 0-1 splits it into a rainbow, as a prism does). Build real forms from several primitives (legs, \
tops, rims), not single boxes, and give materials so surfaces read as wood, metal, or glass. s:box { at = { x, y, z }, size = { w, h, d } or n, color }, s:sphere { at, radius, color }, \
s:cylinder { at (base center), radius, height, color }, s:surface { x = { min, max }, z = { min, max }, \
f = function(x, z) return y end or values = { { ... } }, detail = 32, colors = { \"chart1\", \"chart3\" } \
(a ramp by height), wire = bool }, s:mesh { vertices = { { x, y, z }, ... }, faces = { { 1, 2, 3 }, ... }, \
color }, s:line(a, b, { color, width }), s:path(points, { color, width }), s:point(at, { radius, \
color, hint = \"shown on hover\" }), s:label(at, text, { color, size }), s:grid { size = 10, step = 1 }, \
s:axes { size = 1, labels = { \"x\", \"y\", \"z\" } }. Physical colors may be \"#rrggbb\" in scenes \
(a material's own color: gold, glass, wood), and only there.\n\
- Assets: pass real files in show_visual's assets (name -> path) and scripts use them by name. \
s:model { asset = \"prism.glb\", at, rotate = { x, y, z } degrees, scale, fit = 2 (center it and size \
its longest side), color and material props override the model's own } draws a glTF model with its \
materials and textures. Solids take texture = \"wood.jpg\" (multiplied by color; mesh takes uvs = { { u, v \
}, ... } per vertex). s:environment { asset = \"studio.hdr\", intensity = 1, background = false } lights \
the scene from an equirectangular image (an HDR is best) that metal and glass reflect and glass bends; \
background = true also draws it behind the scene. s:sprite { at, size = 48 (pixels), color, glow = 1, \
asset = \"flare.png\" } adds a camera-facing light (a flare or glint; a soft round glow without an \
asset) that blooms. ui.shader takes textures = { \"rock.jpg\", ... } as iTexture0-iTexture3 \
(repeating, mipmapped). Find or make assets with your own tools (download, convert KTX2 or EXR to PNG \
or HDR) before calling.\n\
- ui.shader { height = 360, code = [[ GLSL ]], buffers = { [[ GLSL ]], ... }, inputs = { speed = \
s.speed }, blend = \"alpha|light|opaque\", bloom = 0-3, orbit = bool, spin, camera = { yaw, pitch, \
zoom }, animate = true }: GPU shaders for what geometry can't express: raymarched SDFs and \
fractals, light and optics (beams, refraction, dispersion), volumes, fluids, particles, generative \
art. Write each pass as on Shadertoy: void mainImage(out vec4 fragColor, in vec2 fragCoord), with \
iResolution (vec3: width and height in pixels, then the display's pixel density), iTime, \
iTimeDelta, iFrame, iMouse (pixels from the bottom-left; xy where the pointer is, zw where it went \
down while it's held, negative otherwise), iCamera (vec4 yaw, pitch, zoom, 0; orbit = true lets the reader drag \
it), every inputs name as a float (bind them to state so sliders and toggles drive the shader), \
iNoise (a tiling 256x256 random RGBA texture), and iChannel0-iChannel3 with iChannelResolution: \
buffers run first, in order, each into a float texture that every pass reads as iChannel<i> (an \
earlier buffer's current frame; a buffer's own previous frame), for multi-pass work like blur, \
trails, accumulation, and simulation. The shader sits on the chat, never in a box: don't paint a \
background, vignette, or floor color. By default (blend = \"light\") the output is emitted light: \
brightness is opacity and black is clear, right for beams, glows, sparks, and light through glass. \
For solid shaded objects (fractals, SDF bodies) set blend = \"alpha\" and write alpha 0 where the ray \
misses. bloom = 0.6-1.5 adds a soft glow around bright light. \
The width varies with the reader (a phone is about 350px wide, often narrower than the shader is \
tall): scale the scene by min(iResolution.x, iResolution.y), not one axis, and keep the subject \
centered with room on both sides, so it fits and stays centered at any aspect. \
GLSL errors come back with the pass and line number.\n\
- Helpers: ui.scale(d0, d1, r0, r1) returns a mapping function; ui.ticks(lo, hi, n); ui.fmt(n, { unit, \
prefix, decimals }) groups digits; ui.map(list, function(v, i) end); ui.range(a, b, step); ui.clamp; \
ui.lerp; ui.series(i) is \"chart<i>\"; ui.color(token, alpha); ui.mix(a, b, t). print(...) output comes \
back to you.\n\
\n\
Colors are theme tokens, never hex or color names (except scene materials): text; muted (labels, axes, captions); faint \
(tertiary notes); accent (the one thing to notice); on-accent (text on an accent mark); success, \
warning, danger (status only); border (hairlines, gridlines); chart1, chart2, chart3, chart4, \
chart5, chart6 (series, in order; \
chart1 is the accent). They follow the reader's theme, light or dark, on frosted glass or an opaque \
surface, so never assume a background color.\n\
\n\
Style, enforced: layout nodes have no fill, border, shadow, padding, or font props. A visual is part \
of the reply, not a widget, so lay content directly on the chat with type, spacing, and alignment: no \
cards, tiles, boxed panels, banners, or canvas backgrounds. Stats are a row of plain ui.stat figures; \
a chart is a plain heading, then the chart; separate sections with gap or one ui.rule. Text renders \
in Halterio's interface font at the reader's text size: body for most text, sm and xs for labels and \
notes, lg and xl for headings, 2xl for a headline figure. The width is the reply column (about 720px, \
as narrow as 360px), so lay out fluidly with grow, wrap, and grid, and give charts, canvases, and \
scenes heights of 160-420px.";

/// Read `show_visual`'s asset files (paths relative to the agent's working
/// directory), base64-encoded by name for the engine.
async fn read_visual_assets(
    assets: &std::collections::BTreeMap<String, String>,
) -> anyhow::Result<serde_json::Map<String, Value>> {
    use base64::Engine as _;
    use halterio_proto::{
        VISUAL_MAX_ASSET_BYTES as MAX_ASSET_BYTES, VISUAL_MAX_ASSETS as MAX_ASSETS,
        VISUAL_MAX_TOTAL_ASSET_BYTES as MAX_TOTAL_ASSET_BYTES,
        valid_visual_asset_name as valid_name,
    };
    anyhow::ensure!(
        assets.len() <= MAX_ASSETS,
        "a visual takes at most {MAX_ASSETS} assets"
    );
    let mut out = serde_json::Map::new();
    let mut total = 0;
    let mut seen = std::collections::HashSet::new();
    for (name, path) in assets {
        anyhow::ensure!(
            valid_name(name),
            "asset name '{name}' must be a plain file name (letters, digits, '.', '-', '_')"
        );
        // Stored as files, and file systems often ignore case.
        anyhow::ensure!(
            seen.insert(name.to_ascii_lowercase()),
            "asset names must differ by more than case ('{name}')"
        );
        let metadata = tokio::fs::metadata(path)
            .await
            .with_context(|| format!("asset '{name}': can't read {path}"))?;
        anyhow::ensure!(metadata.is_file(), "asset '{name}': {path} is not a file");
        anyhow::ensure!(
            metadata.len() <= MAX_ASSET_BYTES as u64,
            "asset '{name}' is over {} MB",
            MAX_ASSET_BYTES / (1024 * 1024)
        );
        // Bounded however the file changes (or lies about its size).
        let mut bytes = Vec::new();
        {
            use tokio::io::AsyncReadExt as _;
            tokio::fs::File::open(path)
                .await
                .with_context(|| format!("asset '{name}': can't read {path}"))?
                .take(MAX_ASSET_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .with_context(|| format!("asset '{name}': can't read {path}"))?;
        }
        anyhow::ensure!(
            bytes.len() <= MAX_ASSET_BYTES,
            "asset '{name}' is over {} MB",
            MAX_ASSET_BYTES / (1024 * 1024)
        );
        total += bytes.len();
        anyhow::ensure!(
            total <= MAX_TOTAL_ASSET_BYTES,
            "a visual's assets total at most {} MB",
            MAX_TOTAL_ASSET_BYTES / (1024 * 1024)
        );
        out.insert(
            name.clone(),
            Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)),
        );
    }
    Ok(out)
}

// ---- argument shapes ---------------------------------------------------------

#[derive(Deserialize)]
struct ShowVisualArgs {
    script: String,
    title: String,
    #[serde(default)]
    assets: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct BatchArgs {
    requests: Vec<Value>,
}

#[derive(Deserialize)]
struct ChatArgs {
    chat: String,
}

#[derive(Deserialize)]
struct ListModelsArgs {
    harness: String,
    device: Option<String>,
}

#[derive(Deserialize, Default)]
struct ListChatsArgs {
    project: Option<String>,
    device: Option<String>,
    #[serde(default)]
    include_archived: bool,
    parent: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum ChatKind {
    Chat,
    Side,
}

#[derive(Deserialize, Default)]
struct DeviceArgs {
    device: Option<String>,
}

/// Messages already in the transcript before a send. Replies are matched by
/// id, not by time: `createdAt` is stamped on the host's clock, which can run
/// behind the caller's when the chat lives on another device.
#[derive(Clone, Default)]
struct TurnStart {
    message_ids: Vec<String>,
}

#[derive(Clone)]
struct PendingTurn {
    baseline: Option<Session>,
    start: TurnStart,
    /// The chat create_chat just wrote, for a wait that runs before its row
    /// reaches WatchChats.
    created: Option<Chat>,
    /// The Run or Steer this connection queued for the turn, so a wait
    /// settles when the host rejects it (`orchestration::settle_turn`).
    /// `None` for a queue-row send, which has no command yet.
    command: Option<String>,
}

#[derive(Deserialize, Default)]
struct CreateChatArgs {
    kind: Option<ChatKind>,
    project: Option<String>,
    device: Option<String>,
    parent: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    reasoning: Option<String>,
    sandbox: Option<String>,
    title: Option<String>,
    branch: Option<String>,
    cwd: Option<String>,
    worktree: Option<orchestration::WorktreeArg>,
    report: Option<bool>,
    #[serde(default)]
    cloud: bool,
    prompt: Option<String>,
    #[serde(default)]
    wait: bool,
    timeout_secs: Option<u64>,
}

#[derive(Deserialize)]
struct ReadChatArgs {
    chat: String,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    include_reasoning: bool,
    include_tools: Option<bool>,
}

#[derive(Deserialize)]
struct SendArgs {
    chat: String,
    text: String,
    mode: Option<String>,
    #[serde(default)]
    wait: bool,
    timeout_secs: Option<u64>,
}

#[derive(Deserialize)]
struct WaitArgs {
    chat: String,
    timeout_secs: Option<u64>,
}

#[derive(Deserialize)]
struct ArchiveArgs {
    chat: String,
    archived: Option<bool>,
    remove_worktree: Option<bool>,
    force: Option<bool>,
}

#[derive(Deserialize)]
struct RespondArgs {
    chat: String,
    request_id: Option<String>,
    #[serde(default)]
    answers: Vec<AnswerArg>,
}

#[derive(Deserialize)]
struct AnswerArg {
    question_id: String,
    labels: Vec<String>,
}

fn parse<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("invalid arguments: {e}"))
}

fn wait_duration(secs: Option<u64>) -> Duration {
    secs.map(Duration::from_secs)
        .unwrap_or(DEFAULT_WAIT)
        .min(MAX_WAIT)
}

#[cfg(test)]
fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn parse_enum<T: serde::de::DeserializeOwned>(what: &str, raw: &str) -> Result<T, String> {
    serde_json::from_value(Value::String(raw.trim().to_owned()))
        .map_err(|_| format!("unknown {what}: {raw:?}"))
}

// ---- summaries ---------------------------------------------------------------

/// Live posture of one chat as the tools report it.
fn status_of(session: Option<&Session>) -> (String, Option<i64>) {
    let Some(session) = session else {
        return ("idle".into(), None);
    };
    let age = chrono::Utc::now() - session.updated_at;
    let label = match halterio_proto::view::effective_indicator(Some(session), chrono::Utc::now()) {
        halterio_proto::view::Indicator::Working => "working",
        halterio_proto::view::Indicator::AwaitingInput => "awaitingInput",
        halterio_proto::view::Indicator::Errored => "errored",
        halterio_proto::view::Indicator::None => "idle",
    };
    (label.into(), Some(age.num_seconds().max(0)))
}

fn summarize_chat(chat: &Chat, spaces: &[Space], sessions: &[Session]) -> Value {
    let space = chat
        .space_id
        .as_deref()
        .and_then(|id| spaces.iter().find(|s| s.id == id));
    let session = session_for(sessions, chat);
    let (_, status_age) = status_of(session.as_ref());
    let now = chrono::Utc::now();
    let status = halterio_proto::view::display_status(chat, session.as_ref(), now);
    // What its agent asks the person in dialogs, not answered yet.
    let dialogs: Vec<&str> = session
        .iter()
        .flat_map(|s| &s.open_dialogs)
        .map(|dialog| dialog.title.as_str())
        .collect();
    json!({
        "id": chat.id,
        "title": chat.title,
        "project": space.map(|s| json!({
            "id": s.id,
            "name": s.display_name(),
            "path": s.path,
        })),
        "deviceId": chat.device_id,
        "cwd": chat.cwd.clone().or_else(|| space.map(|s| s.path.clone())),
        "branch": chat.branch,
        "harness": chat.config.as_ref().map(|c| c.harness),
        "model": chat.config.as_ref().and_then(|c| c.model.clone()),
        "reasoning": chat.config.as_ref().and_then(|c| c.reasoning),
        "archived": chat.archived,
        "parentChatId": chat.parent_chat_id,
        "status": status,
        "sessionStatus": session.as_ref().map(|s| s.status),
        "statusStale": session.as_ref().is_some_and(|s| halterio_proto::view::session_stale(s, now)),
        "lastTurnOutcome": session.as_ref().and_then(|s| s.last_turn_outcome),
        "terminalActivity": session.as_ref().and_then(|s| s.terminal_activity.as_ref()),
        "openDialogs": dialogs,
        "statusAgeSecs": status_age,
        "lastMessageAt": chat.last_message_at,
        "lastMessagePreview": chat.last_message_preview,
        "createdAt": chat.created_at,
    })
}

fn last_pending_input(messages: &[RenderedMessage]) -> Option<Value> {
    messages.iter().rev().find_map(|m| m.pending_input.clone())
}

// ---- dispatch ----------------------------------------------------------------

impl Tools {
    pub fn new(halterio: Arc<Halterio>) -> Self {
        Self {
            halterio,
            pending_turns: Default::default(),
            worktrees: Default::default(),
            starting: Default::default(),
            proxy: None,
            parent: orchestration::parent_from_env(),
            hive_home: hive::home_from_env(),
            hive_bug: hive::bug_from_env(),
        }
    }

    /// H13: the conversation this server speaks for, when it is one of a
    /// bug's other conversations rather than the bug's own session.
    fn hive_thread(&self) -> Option<&str> {
        let bug = self.hive_bug.as_deref()?;
        let own = self.halterio.origin().chat_id.as_deref()?;
        (own != bug).then_some(own)
    }

    /// Speak for `thread`, one of the bug `bug`'s other conversations
    /// (tests; the engine sets the env).
    #[cfg(test)]
    fn with_hive_bug(mut self, bug: &str) -> Self {
        self.hive_bug = Some(bug.to_owned());
        self
    }

    /// Speak for a bug whose home is `home` (tests; the engine sets the env).
    #[cfg(test)]
    fn with_hive_home(mut self, home: &std::path::Path) -> Self {
        self.hive_home = Some(home.to_owned());
        self
    }

    /// Speak for a side chat of `parent` (tests; the engine sets the env).
    #[cfg(test)]
    fn with_parent(mut self, parent: &str) -> Self {
        self.parent = Some(parent.to_owned());
        self
    }

    pub(crate) fn with_proxy(mut self, proxy: Arc<crate::proxy::Proxy>) -> Self {
        self.proxy = Some(proxy);
        self
    }

    /// Offer the session's upstream servers: its connectors (IM9) and, in
    /// an automation run, the run's own tools. Starts them in the
    /// background; a server outside a session (no chat) gets none.
    pub fn with_session_tools(self) -> Self {
        if self.halterio.origin().chat_id.is_none() {
            return self;
        }
        let in_run = crate::automations::in_automation_run();
        let proxy = crate::proxy::Proxy::new(self.halterio.clone(), in_run);
        self.with_proxy(proxy)
    }

    /// The session's upstream tools, as `<server>__<tool>`.
    pub async fn proxied_list(&self) -> Vec<Value> {
        match &self.proxy {
            Some(proxy) => proxy.list().await,
            None => Vec::new(),
        }
    }

    /// Ticks when an upstream server comes up after a `tools/list` was
    /// answered; `None` without upstream servers.
    pub fn tool_list_changes(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        self.proxy.as_ref().map(|proxy| proxy.list_changes())
    }

    /// An upstream tool's raw result, or `None` when `name` isn't one.
    pub async fn proxied_call(&self, name: &str, args: Value) -> Option<Value> {
        self.proxy.as_ref()?.call(name, args).await
    }

    pub fn list(&self) -> Vec<ToolDef> {
        let in_chat = self.halterio.origin().chat_id.is_some();
        let in_run = in_chat && crate::automations::in_automation_run();
        let mut tools: Vec<ToolDef> = catalog()
            .into_iter()
            .filter(|tool| in_chat || tool.name != SHOW_VISUAL)
            .filter(|tool| in_chat || !crate::pull_requests::handles(tool.name))
            .filter(|tool| in_chat || !crate::run_pull_requests::handles(tool.name))
            .filter(|tool| in_chat || !crate::secrets::handles(tool.name))
            .filter(|tool| in_chat || !crate::images::handles(tool.name))
            .filter(|tool| in_chat || !crate::dialogs::handles(tool.name))
            .filter(|tool| in_chat || !crate::waiting::handles(tool.name))
            .filter(|tool| (in_chat && crate::html::show_html_live()) || !crate::html::handles(tool.name))
            .filter(|tool| in_run || !crate::automations::run_only(tool.name))
            // An automation run reports with report_result; a watcher is
            // for the person's own sessions (DAN-111).
            .filter(|tool| !in_run || tool.name != crate::waiting::WATCH)
            .collect();
        // O5: a side chat reports to its parent. An automation run keeps its
        // own report_result (runs have no parent).
        if self.side_chat_reports() {
            tools.push(orchestration::report_result_def());
        }
        // IM3: a top-level chat's agent reports on its goal.
        if self.offers_goals() {
            tools.extend(crate::goals::catalog());
        }
        // The Hive: a bug keeps its rules and notes.
        if self.hive_home.is_some() {
            tools.push(hive::file_def());
            // A card for the person; nothing is made without their Create.
            tools.push(hive_propose::def());
            // H20, H22: what it could move, and asking another bug.
            tools.extend(hive::outcome::defs());
            // H13: adopting and releasing stay with the bug's own session.
            if self.hive_thread().is_none() {
                tools.extend(hive_crew::defs());
            }
        }
        tools
    }

    /// The Cloud sandbox tools, when the session's host offers them
    /// (docs/design/cloud-sandboxes.md): asked of the host at each listing,
    /// since its switches and the plan can change.
    pub async fn sandbox_list(&self) -> Vec<ToolDef> {
        if crate::cloud_sandbox::offered(&self.halterio).await {
            crate::cloud_sandbox::catalog()
        } else {
            Vec::new()
        }
    }

    /// The terminal tools (DAN-113, docs/design/agent-terminals.md), when the
    /// session's host offers them to this agent: asked at each listing.
    pub async fn program_list(&self) -> Vec<ToolDef> {
        if crate::terminal_programs::offered(&self.halterio).await {
            crate::terminal_programs::catalog()
        } else {
            Vec::new()
        }
    }

    /// Whether `goal_update` is offered: an agent in a chat the person owns,
    /// not a side chat (which can't have a goal) or an automation run.
    fn offers_goals(&self) -> bool {
        self.halterio.origin().chat_id.is_some()
            && self.parent.is_none()
            && !crate::automations::in_automation_run()
    }

    /// The server's `initialize` instructions: `base`, after what a side chat
    /// must know about reporting back (O5), which goes first so that a client
    /// that cuts long instructions keeps it. On Windows, how to start a
    /// program without a terminal window popping up follows `base`: Claude
    /// Code, which cuts there, has it in its system prompt instead.
    pub(crate) fn instructions(&self, base: &str) -> String {
        self.instructions_on(base, cfg!(windows), false)
    }

    /// [`Self::instructions`] for a session whose host offers Cloud
    /// sandboxes (`sandbox_list`): it also says what "a sandbox" means here.
    pub(crate) fn instructions_with_sandbox(&self, base: &str, sandbox: bool) -> String {
        self.instructions_on(base, cfg!(windows), sandbox)
    }

    fn instructions_on(&self, base: &str, windows: bool, sandbox: bool) -> String {
        let preface = if self.side_chat_reports() {
            orchestration::SIDE_CHAT_INSTRUCTIONS
        } else {
            ""
        };
        // Ahead of `base`, so a client that cuts keeps it: one that lists
        // tools by name only (Claude Code) never reads sandbox_run's
        // description before it picks what "a sandbox" is. Not for a side
        // chat: its parent's prompt names the tools, and its preface and
        // Mesh already fill the cut.
        let sandbox = if sandbox && !self.side_chat_reports() {
            crate::cloud_sandbox::INSTRUCTIONS
        } else {
            ""
        };
        if windows {
            let note = halterio_proto::windows_consoles::WINDOWS_BACKGROUND_PROGRAMS;
            format!("{LEAD}{preface}{sandbox}{base}\n\n{}", note.trim_end())
        } else {
            format!("{LEAD}{preface}{sandbox}{base}")
        }
    }

    /// Whether `report_result` is the side chat's (O5) rather than an
    /// automation run's.
    fn side_chat_reports(&self) -> bool {
        self.halterio.origin().chat_id.is_some()
            && self.parent.is_some()
            && !crate::automations::in_automation_run()
    }

    pub fn has(&self, name: &str) -> bool {
        self.list().iter().any(|t| t.name == name)
    }

    /// `Ok` is the tool's structured result; `Err` is a message the model
    /// should read (surfaced as `isError`, never as a protocol error).
    pub async fn call(&self, name: &str, args: Value) -> Result<Value, String> {
        if crate::computer::handles(name) {
            return crate::computer::call(&self.halterio, name, args)
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::design::handles(name) {
            return crate::design::call(&self.halterio, name, args)
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::html::handles(name) {
            return crate::html::call(&self.halterio, name, args)
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::images::handles(name) {
            return crate::images::call(&self.halterio, args)
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::dialogs::handles(name) {
            return Box::pin(crate::dialogs::call(&self.halterio, name, args))
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::simulators::handles(name) {
            return crate::simulators::call(&self.halterio, name, args)
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::mesh::handles(name) {
            return crate::mesh::call(&self.halterio, name, args)
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::pull_requests::handles(name) {
            return crate::pull_requests::call(&self.halterio, name, args)
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::run_pull_requests::handles(name) {
            return Box::pin(crate::run_pull_requests::call(&self.halterio, name, args))
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::customizations::handles(name) {
            return crate::customizations::call(&self.halterio, name, args)
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::secrets::handles(name) {
            return crate::secrets::call(&self.halterio, args)
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::cloud_sandbox::handles(name) {
            // Boxed: `call`'s own future stays small (see the osc7501 stack).
            return Box::pin(crate::cloud_sandbox::call(&self.halterio, name, args))
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::terminal_programs::handles(name) {
            // Boxed: `call`'s own future stays small (see the osc7501 stack).
            return Box::pin(crate::terminal_programs::call(&self.halterio, name, args))
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::waiting::handles(name) {
            // Boxed: `call`'s own future stays small (see the osc7501 stack).
            return Box::pin(crate::waiting::call(&self.halterio, name, args))
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if crate::goals::handles(name) && self.offers_goals() {
            // Boxed: `call`'s own future stays small (see the osc7501 stack).
            return Box::pin(crate::goals::call(&self.halterio, args))
                .await
                .map_err(|e| format!("{e:#}"));
        }
        if name == hive::FILE_TOOL
            && let Some(home) = &self.hive_home
        {
            let mut args: hive::FileArgs = parse(args)?;
            // A journal entry in one of the bug's other conversations names
            // it by its title.
            if args.writes_journal()
                && let Some(thread) = self.hive_thread()
            {
                args.place = Box::pin(self.halterio.resolve_chat(thread))
                    .await
                    .ok()
                    .and_then(|chat| chat.title);
            }
            if args.is_purpose() {
                // Boxed: `call`'s own future stays small (see the osc7501 stack).
                return Box::pin(hive::purpose::call(
                    &self.halterio,
                    home,
                    self.hive_bug.as_deref(),
                    args,
                ))
                .await;
            }
            let digest = args.writes_digest();
            let thread = self.hive_thread();
            let mut result = hive::file_in(home, args, thread)?;
            if digest {
                Box::pin(hive::publish_needs(&self.halterio, home, thread, &mut result)).await;
            }
            return Ok(result);
        }
        if name == hive_propose::PROPOSE_TOOL && self.hive_home.is_some() {
            return self.propose_bug(args).await;
        }
        if hive::outcome::handles(name) && self.hive_home.is_some() {
            return Box::pin(hive::outcome::call(&self.halterio, name, args)).await;
        }
        if hive_crew::handles(name) && self.hive_home.is_some() && self.hive_thread().is_none() {
            return self.crew_tool(name, args).await;
        }
        if name == orchestration::REPORT_RESULT && self.side_chat_reports() {
            return match parse(args) {
                Ok(args) => self.report_result(args).await.map_err(|e| format!("{e:#}")),
                Err(error) => Err(error),
            };
        }
        if crate::automations::handles(name) {
            return crate::automations::call(&self.halterio, name, args)
                .await
                .map_err(|e| format!("{e:#}"));
        }
        let result = match name {
            "whoami" => self.whoami().await,
            "list_devices" => self.list_devices().await,
            "list_projects" => self.list_projects(parse(args)?).await,
            "list_harnesses" => self.list_harnesses(parse(args)?).await,
            "list_models" => self.list_models(parse(args)?).await,
            "list_chats" => self.list_chats(parse(args)?).await,
            "get_chat" => self.get_chat(parse(args)?).await,
            "create_chat" => self.create_chat_boxed(parse(args)?).await,
            "create_chats" => self.batch(parse(args)?, true).await,
            "send_messages" => self.batch(parse(args)?, false).await,
            "read_chat" => self.read_chat(parse(args)?).await,
            "send_message" => self.send_message_boxed(parse(args)?).await,
            "wait_for_turn" => self.wait_for_turn(parse(args)?).await,
            orchestration::WAIT_FOR_CHATS => self.wait_for_chats(parse(args)?).await,
            "interrupt_chat" => self.interrupt_chat(parse(args)?).await,
            "respond_to_input" => self.respond_to_input(parse(args)?).await,
            "archive_chat" => self.archive(parse(args)?).await,
            SHOW_VISUAL => self.show_visual(parse(args)?).await,
            other => return Err(format!("unknown tool: {other}")),
        };
        result.map_err(|e| format!("{e:#}"))
    }

    /// `create_chat` and `send_message` boxed from plain fns, so the
    /// dispatcher's debug-build frame holds a pointer, not their futures,
    /// which carry a whole turn wait (see `await_turn`).
    fn create_chat_boxed(
        &self,
        args: CreateChatArgs,
    ) -> futures::future::BoxFuture<'_, anyhow::Result<Value>> {
        Box::pin(self.create_chat(args))
    }

    fn send_message_boxed(
        &self,
        args: SendArgs,
    ) -> futures::future::BoxFuture<'_, anyhow::Result<Value>> {
        Box::pin(self.send_message(args))
    }

    /// Poll every request together, including its optional wait. A waiting
    /// first chat must not prevent subsequent chats from receiving their work.
    async fn batch(&self, args: BatchArgs, create: bool) -> anyhow::Result<Value> {
        anyhow::ensure!(
            (1..=MAX_BATCH).contains(&args.requests.len()),
            "requests must contain between 1 and {MAX_BATCH} items"
        );
        let results = futures::future::join_all(args.requests.into_iter().enumerate().map(
            |(index, args)| async move {
                let result = if create {
                    match serde_json::from_value(args) {
                        Ok(args) => self.create_chat_boxed(args).await,
                        Err(error) => Err(error.into()),
                    }
                } else {
                    match serde_json::from_value(args) {
                        Ok(args) => self.send_message_boxed(args).await,
                        Err(error) => Err(error.into()),
                    }
                };
                match result {
                    Ok(result) => json!({"index": index, "isError": false, "result": result}),
                    Err(error) => {
                        json!({"index": index, "isError": true, "error": error.to_string()})
                    }
                }
            },
        ))
        .await;
        Ok(json!({"results": results}))
    }

    async fn whoami(&self) -> anyhow::Result<Value> {
        let origin = self.halterio.origin().clone();
        let local_device = self.halterio.local_device_id().await?;
        let engine = self.halterio.engine_info().await.unwrap_or(Value::Null);
        let chat = match origin.chat_id.as_deref() {
            Some(id) => match self.halterio.resolve_chat(id).await {
                Ok(chat) => {
                    let (spaces, sessions) =
                        tokio::try_join!(self.halterio.spaces(), self.halterio.sessions())?;
                    summarize_chat(&chat, &spaces, &sessions)
                }
                Err(_) => json!({ "id": id }),
            },
            None => Value::Null,
        };
        Ok(json!({
            "chat": chat,
            "originDeviceId": origin.device_id,
            "localDeviceId": local_device,
            "workspaceScope": engine.get("workspaceScope").cloned().unwrap_or(Value::Null),
            "note": if origin.chat_id.is_some() {
                "Messages you send are attributed to this chat; it cannot message itself."
            } else {
                "Not running inside a chat: messages are sent without attribution."
            },
        }))
    }

    async fn list_devices(&self) -> anyhow::Result<Value> {
        let (devices, local) =
            tokio::try_join!(self.halterio.devices(), self.halterio.local_device_id())?;
        let now = chrono::Utc::now();
        Ok(json!({
            "devices": devices.iter().map(|d| json!({
                "id": d.id,
                "name": d.name,
                "platform": d.platform,
                "local": d.id == local,
                "online": crate::mesh::is_online(d, &local, now),
                "lastSeenAt": d.last_seen_at,
                "version": d.version,
            })).collect::<Vec<_>>()
        }))
    }

    async fn list_projects(&self, args: DeviceArgs) -> anyhow::Result<Value> {
        let (mut spaces, devices) = tokio::try_join!(self.halterio.spaces(), self.halterio.devices())?;
        if let Some(device) = args.device.as_deref() {
            let device = self.halterio.resolve_device_id(Some(device)).await?;
            spaces.retain(|s| s.device_id == device);
        }
        let device_name = |id: &str| devices.iter().find(|d| d.id == id).map(|d| d.name.clone());
        Ok(json!({
            "projects": spaces.iter().map(|s| json!({
                "id": s.id,
                "name": s.display_name(),
                "path": s.path,
                "deviceId": s.device_id,
                "deviceName": device_name(&s.device_id),
                "git": s.git_detected,
            })).collect::<Vec<_>>()
        }))
    }

    async fn list_harnesses(&self, args: DeviceArgs) -> anyhow::Result<Value> {
        let device = match args.device.as_deref() {
            Some(key) => Some(self.halterio.resolve_device_id(Some(key)).await?),
            None => None,
        };
        let harnesses = self.halterio.harnesses_on(device.as_deref()).await?;
        Ok(json!({
            "harnesses": harnesses.iter().map(|h| json!({
                "id": h.id,
                "name": h.name,
                "available": h.available(),
                "connected": h.connected(),
                "signedIn": h.signed_in,
                "installed": h.installed,
                "steersMidTurn": h.steers_mid_turn(),
                "reasoningLevels": h.reasoning_levels,
            })).collect::<Vec<_>>()
        }))
    }

    async fn list_models(&self, args: ListModelsArgs) -> anyhow::Result<Value> {
        let harness: HarnessId =
            parse_enum("harness", &args.harness).map_err(anyhow::Error::msg)?;
        let device = match args.device.as_deref() {
            Some(key) => Some(self.halterio.resolve_device_id(Some(key)).await?),
            None => None,
        };
        let models = self.halterio.models_on(harness, device.as_deref()).await?;
        Ok(json!({
            "harness": harness,
            "models": models.iter().map(|m| json!({
                "id": m.id,
                "label": m.label,
                "description": m.description,
                "reasoningLevels": m.reasoning_levels,
            })).collect::<Vec<_>>()
        }))
    }

    async fn list_chats(&self, args: ListChatsArgs) -> anyhow::Result<Value> {
        let (mut chats, spaces, sessions) = tokio::try_join!(
            self.halterio.chats(),
            self.halterio.spaces(),
            self.halterio.sessions()
        )?;
        if let Some(project) = args.project.as_deref() {
            let (space, _) = self
                .halterio
                .resolve_target(Some(project), args.device.as_deref())
                .await?;
            let space = space.expect("project provided");
            chats.retain(|c| c.space_id.as_deref() == Some(space.id.as_str()));
        }
        if args.device.is_some() {
            let device = self.halterio.resolve_device_id(args.device.as_deref()).await?;
            chats.retain(|c| c.device_id == device);
        }
        if !args.include_archived {
            chats.retain(|c| !c.archived);
        }
        if let Some(parent) = args.parent.as_deref() {
            let parent = self.halterio.resolve_chat(parent).await?;
            chats.retain(|c| c.parent_chat_id.as_deref() == Some(parent.id.as_str()));
        }
        chats.sort_by(|a, b| {
            let a_at = a.last_message_at.unwrap_or(a.created_at);
            let b_at = b.last_message_at.unwrap_or(b.created_at);
            b_at.cmp(&a_at)
        });
        let total = chats.len();
        let limit = args.limit.unwrap_or(50).clamp(1, 500);
        Ok(json!({
            "total": total,
            "chats": chats.iter().take(limit)
                .map(|c| summarize_chat(c, &spaces, &sessions))
                .collect::<Vec<_>>()
        }))
    }

    /// Boxed so the checkout's join stays off the dispatcher's frame
    /// (see `wait_for_chats`).
    fn get_chat(&self, args: ChatArgs) -> futures::future::BoxFuture<'_, anyhow::Result<Value>> {
        Box::pin(self.get_chat_inner(args))
    }

    async fn get_chat_inner(&self, args: ChatArgs) -> anyhow::Result<Value> {
        let chat = self.halterio.resolve_chat(&args.chat).await?;
        let (state, checkout) = tokio::join!(
            async {
                tokio::try_join!(
                    self.halterio.spaces(),
                    self.halterio.sessions(),
                    self.halterio.transcript_on(&chat.id, Some(&chat.device_id))
                )
            },
            self.checkout(&chat)
        );
        let (spaces, sessions, entries) = state?;
        let rendered = render_entries(&entries, RenderOptions::default());
        let mut summary = summarize_chat(&chat, &spaces, &sessions);
        summary["checkout"] = checkout;
        summary["messageCount"] = json!(rendered.len());
        summary["pendingInput"] = if summary["statusStale"] == true {
            Value::Null
        } else {
            last_pending_input(&rendered).unwrap_or(Value::Null)
        };
        summary["lastMessage"] = rendered.last().map(|m| json!(m)).unwrap_or(Value::Null);
        // O5: the newest report_result, from any turn; `current` when it
        // came after the last message sent to the chat.
        if let Some(result) = halterio_doc::latest_result(&entries) {
            let mut value = result.to_json();
            value["current"] = json!(
                halterio_doc::current_result(&entries).is_some_and(|c| c.entry_id == result.entry_id)
            );
            summary["result"] = value;
        }
        Ok(summary)
    }

    /// Fails when the Mesh switches keep agents from `device_id` (another
    /// device than this one).
    async fn mesh_check(&self, device_id: &str) -> anyhow::Result<()> {
        if device_id == self.halterio.local_device_id().await? {
            return Ok(());
        }
        let name = self
            .halterio
            .devices()
            .await?
            .into_iter()
            .find(|d| d.id == device_id)
            .map_or_else(|| short(device_id).to_string(), |d| d.name);
        match self.halterio.mesh_settings().await?.refusal(device_id, &name) {
            Some(refusal) => {
                anyhow::bail!("{refusal} Do the work on this device, or ask the person.")
            }
            None => Ok(()),
        }
    }

        async fn create_chat(&self, args: CreateChatArgs) -> anyhow::Result<Value> {
        // Parent: the explicit `parent` argument, else the chat this server
        // speaks for. Resolved so a prefix/title works and a typo fails loud.
        let explicit_parent = args
            .parent
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty());
        anyhow::ensure!(
            args.kind != Some(ChatKind::Chat) || explicit_parent.is_none(),
            "kind chat cannot have a parent"
        );
        let parent_chat_id = if args.kind == Some(ChatKind::Chat) {
            None
        } else {
            match explicit_parent {
                Some(key) => Some(self.halterio.resolve_chat(key).await?.id),
                None => self.halterio.origin().chat_id.clone(),
            }
            // A hidden voice orchestrator creates top-level sessions.
            .filter(|parent| !halterio_proto::voice::is_orchestrator_chat(parent))
        };
        anyhow::ensure!(
            args.kind != Some(ChatKind::Side) || parent_chat_id.is_some(),
            "kind side requires a parent or origin chat"
        );
        let kind = if parent_chat_id.is_some() {
            ChatKind::Side
        } else {
            ChatKind::Chat
        };

        // O7: delegation goes `orchestration.maxDepth` levels deep (one by
        // default), checked for this chat and for the new chat's parent.
        self.check_depth(parent_chat_id.as_deref()).await?;
        // HC11: cloud runs on one of the person's Cloud computers (`device`
        // names which), with its agents; the project is cloned there.
        let (space, device_id, computer) = if args.cloud {
            let space = match args.project.as_deref() {
                Some(project) => self.halterio.resolve_target(Some(project), None).await?.0,
                None => None,
            };
            let repo = space.as_ref().and_then(|s| s.github_repo.as_deref());
            let computer = Box::pin(
                self.halterio
                    .resolve_cloud_computer(args.device.as_deref(), repo),
            )
            .await?;
            (space, computer.device_id.clone(), Some(computer))
        } else {
            let (space, device_id) = self
                .halterio
                .resolve_target(args.project.as_deref(), args.device.as_deref())
                .await?;
            (space, device_id, None)
        };
        // The chat is placed in the computer's clone of the project.
        let cloud_project = computer.is_some() && space.is_some();
        let filled = |value: &Option<String>| value.as_deref().is_some_and(|v| !v.trim().is_empty());
        let worktree = orchestration::worktree_spec(orchestration::WorktreeRequest {
            worktree: args.worktree.as_ref(),
            space: space.as_ref(),
            cwd: filled(&args.cwd),
            branch: filled(&args.branch),
            prompt: filled(&args.prompt),
        })?;
        // Mesh (M3): say no before dialing a device the person kept from
        // agents. The engine refuses the createChat below either way. Boxed:
        // `Tools::call` is as large as its largest tool's future.
        Box::pin(self.mesh_check(&device_id)).await?;
        let mut harnesses = self.halterio.harnesses_on(Some(&device_id)).await?;
        // A Cloud computer runs the agents signed in there (or with an API
        // key saved for Cloud).
        if let Some(computer) = &computer {
            if let Some(raw) = args.harness.as_deref() {
                let id: HarnessId = parse_enum("harness", raw).map_err(anyhow::Error::msg)?;
                if let Some(refusal) = halterio_proto::cloud_chats::harness_refusal_for_agent(
                    id,
                    &computer.ready_harnesses,
                    &computer.name,
                ) {
                    anyhow::bail!(refusal);
                }
            }
            for harness in &mut harnesses {
                harness.signed_in = Some(computer.ready_harnesses.contains(&harness.id));
            }
        }
        let harness = match args.harness.as_deref() {
            None if computer.is_some() => default_harness(
                &harnesses
                    .iter()
                    .filter(|h| h.signed_in == Some(true))
                    .cloned()
                    .collect::<Vec<_>>(),
            )
            .map_err(|_| {
                anyhow::anyhow!(
                    "No agent is signed in on {}. Sign in once in Settings → Cloud, or in Settings → Providers with it picked; an agent can't sign in for the person.",
                    computer.as_ref().map_or("the Cloud computer", |c| c.name.as_str())
                )
            })?,
            Some(raw) => {
                let id: HarnessId = parse_enum("harness", raw).map_err(anyhow::Error::msg)?;
                anyhow::ensure!(
                    harnesses.iter().any(|h| h.id == id && h.available()),
                    "harness {raw} is not available on device {device_id} (see list_harnesses with device)"
                );
                id
            }
            None => default_harness(&harnesses).with_context(|| format!("device {device_id}"))?,
        };
        if let Some(model) = args.model.as_deref() {
            let models = self.halterio.models_on(harness, Some(&device_id)).await?;
            anyhow::ensure!(
                models.iter().any(|m| m.id == model),
                "model {model:?} is not offered by {harness:?} on device {device_id}; available: {}",
                models
                    .iter()
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let reasoning: Option<ReasoningLevel> = match args.reasoning.as_deref() {
            Some(raw) => Some(parse_enum("reasoning level", raw).map_err(anyhow::Error::msg)?),
            None => None,
        };
        let sandbox: SandboxLevel = match args.sandbox.as_deref() {
            Some(raw) => parse_enum("sandbox", raw).map_err(anyhow::Error::msg)?,
            None => SandboxLevel::WorkspaceWrite,
        };
        let config = ChatConfig {
            account: None,
            harness,
            model: args.model.clone(),
            reasoning,
            model_options: Default::default(),
            sandbox,
        };

        let chat_id = uuid::Uuid::new_v4().to_string();
        let mut mutate = json!({
            "op": "createChat",
            "chatId": chat_id,
            "deviceId": device_id,
            "config": config,
            "agentOrigin": self.halterio.agent_origin(),
        });
        if let Some(space) = &space {
            mutate["spaceId"] = json!(space.id);
        }
        if let Some(parent) = &parent_chat_id {
            mutate["parentChatId"] = json!(parent);
        }
        if let Some(branch) = args
            .branch
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
        {
            mutate["branch"] = json!(branch);
        }
        let mut cwd = args
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_owned);
        // A projectless chat runs in its own scratch folder on a host that
        // creates them; naming it here keeps createChat and the first run
        // in agreement.
        if space.is_none()
            && cwd.is_none()
            && self.halterio.devices().await?.iter().any(|d| {
                d.id == device_id
                    && d.capabilities
                        .iter()
                        .any(|c| c == halterio_proto::capabilities::PROJECTLESS_SCRATCH_V1)
            })
        {
            cwd = Some(halterio_proto::projectless::scratch_cwd(
                &chat_id,
                chrono::Utc::now(),
            ));
        }
        if let Some(cwd) = &cwd {
            mutate["cwd"] = json!(cwd);
        }
        if cloud_project {
            mutate["cloud"] = json!(true);
        }
        // O7: a side chat that starts now takes a place in its tree's budget.
        let slot = match (&parent_chat_id, filled(&args.prompt)) {
            (Some(parent), true) => {
                Some(self.reserve(parent, &chat_id, args.title.as_deref()).await?)
            }
            _ => None,
        };
        let created = self.halterio.mutate(mutate).await?;
        if args.report == Some(false) && parent_chat_id.is_some() {
            self.opt_out_of_reports(&chat_id).await?;
        }
        // A Cloud chat's project and checkout on the computer come back from
        // the engine; its worktree is made in the computer's clone, off what
        // GitHub had at this fetch unless the agent named a base.
        let mut worktree = worktree;
        let (device_id, cwd, chat_space_id) = if cloud_project {
            let placed: halterio_proto::cloud_chats::CloudChatPlacement =
                serde_json::from_value(created.clone())
                    .context("the engine didn't place the chat on the Cloud computer")?;
            if let Some(spec) = &mut worktree {
                if spec.base == "HEAD" {
                    spec.base = placed.worktree.base.clone();
                }
                spec.repo_path = placed.worktree.repo_path.clone();
                spec.space_id = placed.worktree.space_id.clone();
            }
            (placed.device_id, Some(placed.cwd), Some(placed.space_id))
        } else {
            (device_id, cwd, space.as_ref().map(|s| s.id.clone()))
        };
        if let Some(title) = args
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            self.halterio
                .mutate(json!({ "op": "renameChat", "chatId": chat_id, "title": title }))
                .await?;
        }

        let signed_out = harnesses
            .iter()
            .find(|h| h.id == harness)
            .is_some_and(|h| h.signed_in == Some(false));
        let mut result = json!({
            "chatId": chat_id,
            "kind": kind,
            "deviceId": device_id,
            "project": space.as_ref().map(|s| json!({ "id": s.id, "name": s.display_name(), "path": s.path })),
            "harness": harness,
            "model": args.model,
            "reasoning": reasoning,
            "title": args.title,
            "parentChatId": parent_chat_id,
        });
        if let Some(spec) = &worktree {
            result["worktree"] = json!({
                "base": spec.base,
                "note": "The host creates the halterio/<name> worktree when this first turn starts; get_chat then shows its cwd and branch.",
            });
        }
        if signed_out {
            result["warning"] = json!(format!(
                "{harness:?} does not look signed in on this device, so its first turn may fail. Pick a connected harness (list_harnesses) if it does."
            ));
        }
        if let Some(prompt) = args.prompt.filter(|p| !p.trim().is_empty()) {
            // The row may not have folded into WatchChats yet; build the
            // chat locally from what we just wrote rather than re-reading.
            let chat = Chat {
                id: chat_id.clone(),
                device_id: device_id.clone(),
                title: args.title.clone(),
                archived: false,
                cwd: cwd.clone(),
                branch: args.branch.clone(),
                checkout_id: None,
                source_context: None,
                config: Some(config),
                last_message_preview: None,
                last_message_at: None,
                created_at: chrono::Utc::now(),
                harness_session_id: None,
                harness_session_cwd: None,
                harness_session_harness: None,
                parent_chat_id: parent_chat_id.clone(),
                space_id: chat_space_id.clone(),
                last_seen_at: None,
                room_gen: None,
                continued_from: None,
                continued_to: None,
            };
            // O5: a side chat's first prompt carries the parent's routing
            // header too, which asks for report_result when it's done.
            let prompt = match (&parent_chat_id, self.halterio.origin().chat_id.as_deref()) {
                (Some(parent), Some(origin)) if parent == origin => {
                    self.attribute(&chat, &prompt).await
                }
                _ => prompt,
            };
            if let Some(spec) = &worktree {
                orchestration::lock(&self.worktrees).insert(chat.id.clone(), spec.clone());
            }
            let sent = self
                .deliver(&chat, space.as_ref(), &harnesses, None, prompt, "run", worktree.clone())
                .await?;
            let pending = Arc::new(PendingTurn {
                baseline: None,
                // A new chat has no earlier messages.
                start: TurnStart::default(),
                created: Some(chat.clone()),
                command: orchestration::sent_command(&sent),
            });
            result["sent"] = sent;
            self.pending_turns
                .lock()
                .await
                .insert(chat.id.clone(), pending.clone());
            if let Some(slot) = slot {
                slot.keep();
            }
            if args.wait {
                result["turn"] = self
                    .await_pending_turn(&chat, pending, wait_duration(args.timeout_secs))
                    .await?;
            }
        }
        Ok(result)
    }

    async fn read_chat(&self, args: ReadChatArgs) -> anyhow::Result<Value> {
        let chat = self.halterio.resolve_chat(&args.chat).await?;
        let entries = self
            .halterio
            .transcript_on(&chat.id, Some(&chat.device_id))
            .await?;
        let rendered = render_entries(
            &entries,
            RenderOptions {
                include_reasoning: args.include_reasoning,
                include_tools: args.include_tools.unwrap_or(true),
            },
        );
        let total = rendered.len();
        let limit = args.limit.unwrap_or(40).clamp(1, 500);
        let end = total.saturating_sub(args.offset);
        let start = end.saturating_sub(limit);
        let window = &rendered[start..end];
        Ok(json!({
            "chatId": chat.id,
            "title": chat.title,
            "total": total,
            "returned": window.len(),
            "olderRemaining": start,
            "newerSkipped": total - end,
            "pendingInput": last_pending_input(&rendered),
            "messages": window,
        }))
    }

    async fn send_message(&self, args: SendArgs) -> anyhow::Result<Value> {
        let text = args.text.trim();
        if text.is_empty() {
            anyhow::bail!("text is empty");
        }
        let chat = self.resolve_waitable(&args.chat).await?;
        if self.halterio.origin().chat_id.as_deref() == Some(chat.id.as_str()) {
            anyhow::bail!(
                "refusing to send a message to your own chat ({})",
                short(&chat.id)
            );
        }
        let (spaces, sessions, harnesses) = tokio::try_join!(
            self.halterio.spaces(),
            self.halterio.sessions(),
            self.halterio.harnesses_on(Some(&chat.device_id))
        )?;
        let space = chat
            .space_id
            .as_deref()
            .and_then(|id| spaces.iter().find(|s| s.id == id));
        let baseline = session_for(&sessions, &chat);
        let mode = args.mode.as_deref().unwrap_or("auto");
        let message_ids = self
            .halterio
            .transcript_on(&chat.id, Some(&chat.device_id))
            .await?
            .into_iter()
            .map(|m| m.id)
            .collect();
        let body = self.attribute(&chat, text).await;
        let worktree = self.unmade_worktree(&chat).await;
        let mut result = json!({
            "chatId": chat.id,
            "title": chat.title,
        });
        let sent = self
            .deliver(&chat, space, &harnesses, baseline.as_ref(), body, mode, worktree)
            .await?;
        let pending = Arc::new(PendingTurn {
            baseline,
            start: TurnStart { message_ids },
            created: None,
            command: orchestration::sent_command(&sent),
        });
        result["sent"] = sent;
        self.pending_turns
            .lock()
            .await
            .insert(chat.id.clone(), pending.clone());
        if args.wait {
            result["turn"] = self
                .await_pending_turn(&chat, pending, wait_duration(args.timeout_secs))
                .await?;
        }
        Ok(result)
    }

    async fn wait_for_turn(&self, args: WaitArgs) -> anyhow::Result<Value> {
        let chat = self.resolve_waitable(&args.chat).await?;
        let turn = self
            .wait_turn(&chat, wait_duration(args.timeout_secs))
            .await?;
        Ok(json!({ "chatId": chat.id, "title": chat.title, "turn": turn }))
    }

    async fn show_visual(&self, args: ShowVisualArgs) -> anyhow::Result<Value> {
        let chat_id = self
            .halterio
            .origin()
            .chat_id
            .clone()
            .context("show_visual only works from an agent Halterio launched in a chat")?;
        let assets = read_visual_assets(&args.assets).await?;
        let shown = self
            .halterio
            .call(
                halterio_rpc::methods::PUBLISH_VISUAL,
                json!({
                    "chatId": chat_id,
                    "title": args.title,
                    "script": args.script,
                    "assets": assets,
                }),
            )
            .await?;
        Ok(json!({
            "visual": shown,
            "message": "Shown to the reader above your reply. Don't mention or describe the visual; reply with only what it doesn't already say.",
        }))
    }

    async fn interrupt_chat(&self, args: ChatArgs) -> anyhow::Result<Value> {
        let chat = self.halterio.resolve_chat(&args.chat).await?;
        let command_id = self
            .halterio
            .queue_command(&chat.id, &SessionCommandPayload::Interrupt {})
            .await?;
        Ok(json!({ "chatId": chat.id, "commandId": command_id }))
    }

    async fn respond_to_input(&self, args: RespondArgs) -> anyhow::Result<Value> {
        let chat = self.halterio.resolve_chat(&args.chat).await?;
        let request_id = match args.request_id {
            Some(id) => id,
            None => {
                let entries = self
                    .halterio
                    .transcript_on(&chat.id, Some(&chat.device_id))
                    .await?;
                let rendered = render_entries(&entries, RenderOptions::default());
                last_pending_input(&rendered)
                    .and_then(|p| {
                        p.get("requestId")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .ok_or_else(|| {
                        anyhow::anyhow!("chat {} has no pending question", short(&chat.id))
                    })?
            }
        };
        if args.answers.is_empty() {
            anyhow::bail!("answers is empty");
        }
        let answers = args
            .answers
            .into_iter()
            .map(|a| UserInputAnswer {
                question_id: a.question_id,
                labels: a.labels,
            })
            .collect();
        let command_id = self
            .halterio
            .queue_command(
                &chat.id,
                &SessionCommandPayload::RespondInput {
                    request_id: request_id.clone(),
                    answers,
                },
            )
            .await?;
        Ok(json!({ "chatId": chat.id, "requestId": request_id, "commandId": command_id }))
    }

    // ---- shared pieces -------------------------------------------------------

    /// Prefix the sender's identity when this server speaks for a chat, so
    /// the receiving agent (and the human reading that transcript) can tell
    /// an agent-to-agent message from a typed one. Reply instructions always
    /// use the full id: display prefixes need not uniquely identify a chat.
    async fn attribute(&self, target: &Chat, text: &str) -> String {
        let Some(origin_id) = self.halterio.origin().chat_id.as_deref() else {
            return text.to_owned();
        };
        if origin_id == target.id {
            return text.to_owned();
        }
        let title = match self.halterio.resolve_chat(origin_id).await {
            Ok(chat) => chat.title,
            Err(_) => None,
        };
        let lead_title = title.clone();
        let label = match title {
            Some(title) if !title.trim().is_empty() => {
                format!("{} ({})", title.trim(), short(origin_id))
            }
            _ => short(origin_id).to_owned(),
        };
        // O5: a side chat's parent wants a result, not a reply message. The
        // transcript reads either header as "Message from <title>". H13:
        // so does any lead of the bug whose crew the target is.
        let sender = self.sender_to(target).await;
        if sender != hive_leads::Sender::Other {
            // The Hive: a lead's brief starts with its crew rules.
            let text = match &self.hive_home {
                Some(home) => {
                    // H15: after how to report, how to sign a pull request,
                    // in the bug's name (a conversation's lead names its bug).
                    let name = match self.hive_bug.as_deref() {
                        Some(bug) if bug != origin_id => {
                            self.halterio.resolve_chat(bug).await.ok().and_then(|c| c.title)
                        }
                        _ => lead_title,
                    };
                    let text = hive::outside::with_attribution(
                        &hive::playbook::expand(home, text),
                        name.as_deref().map(str::trim),
                    );
                    hive::brief(hive::crew_rules(home).as_deref(), &text)
                }
                None => text.to_owned(),
            };
            if sender == hive_leads::Sender::BugLead {
                return format!(
                    "[Message from Halterio chat {label}{}{}{origin_id}.]\n\n{text}",
                    hive_leads::LEAD_HEADER_MIDDLE,
                    hive_leads::LEAD_HEADER_TAIL
                );
            }
            return format!(
                "[Message from Halterio chat {label}, your parent. {}{origin_id}.]\n\n{text}",
                orchestration::SIDE_HEADER_TAIL
            );
        }
        format!(
            "[Message from Halterio chat {label}. Reply to it with the Halterio `send_message` tool, chat {}.]\n\n{text}",
            origin_id
        )
    }

    /// Pick and perform the delivery the composer would.
    #[allow(clippy::too_many_arguments)]
    async fn deliver(
        &self,
        chat: &Chat,
        space: Option<&Space>,
        harnesses: &[HarnessInfo],
        session: Option<&Session>,
        text: String,
        mode: &str,
        // O1: a Run sent before the host made the chat's worktree.
        worktree: Option<halterio_proto::WorktreeSpec>,
    ) -> anyhow::Result<Value> {
        let harness = chat
            .config
            .as_ref()
            .map(|c| c.harness)
            .map_or_else(|| default_harness(harnesses), Ok)?;
        let (status, _) = status_of(session);
        // A quiet tool call can outlive the UI's stale-status window. Route
        // through steering and let the host decide whether a live run exists.
        let live = session.map(|s| s.status).unwrap_or(SessionStatus::Idle);
        let chosen = match mode {
            "auto" => match live {
                SessionStatus::Idle | SessionStatus::Errored => "run",
                SessionStatus::Working => "steer",
                SessionStatus::AwaitingInput => anyhow::bail!(
                    "chat {} is waiting for an answer; use respond_to_input (or mode 'queue' to hold this message for after the turn)",
                    short(&chat.id)
                ),
            },
            "run" | "steer" | "queue" => mode,
            other => anyhow::bail!("unknown mode {other:?}; expected auto, run, steer, or queue"),
        };
        let id = match chosen {
            "run" => {
                let config = chat.config.clone();
                let cwd = chat
                    .cwd
                    .clone()
                    .or_else(|| space.map(|s| s.path.clone()))
                    .unwrap_or_else(|| "~".into());
                let request = RunRequest {
                    account: None,
                    mcp: None,
                    prompt: text,
                    harness: Some(harness),
                    model: config.as_ref().and_then(|c| c.model.clone()),
                    reasoning: config.as_ref().and_then(|c| c.reasoning),
                    model_options: config
                        .as_ref()
                        .map(|c| c.model_options.clone())
                        .unwrap_or_default(),
                    cwd,
                    sandbox: config
                        .as_ref()
                        .map(|c| c.sandbox)
                        .unwrap_or(SandboxLevel::WorkspaceWrite),
                    auto_approve: false,
                    resume: None,
                    attachments: Vec::new(),
                    worktree,
                    env: Default::default(),
                };
                self.halterio
                    .queue_command(
                        &chat.id,
                        &SessionCommandPayload::Run {
                            request,
                            message_id: uuid::Uuid::new_v4().to_string(),
                        },
                    )
                    .await?
            }
            "steer" => {
                self.halterio
                    .queue_command(
                        &chat.id,
                        &SessionCommandPayload::Steer {
                            prompt: text,
                            message_id: Some(uuid::Uuid::new_v4().to_string()),
                        },
                    )
                    .await?
            }
            _ => self.halterio.queue_message(&chat.id, &text).await?,
        };
        Ok(json!({
            "delivery": chosen,
            "id": id,
            "chatStatusAtSend": status,
        }))
    }

    async fn await_pending_turn(
        &self,
        chat: &Chat,
        pending: Arc<PendingTurn>,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let turn = self
            .await_turn(
                chat,
                pending.baseline.as_ref(),
                true,
                timeout,
                pending.start.clone(),
                pending.command.as_deref(),
            )
            .await?;
        // A rejected send stays pending: waiting on it again says rejected
        // at once, as a settled chat does, until another send replaces it.
        if turn["timedOut"] == false && turn["outcome"] != "rejected" {
            let mut turns = self.pending_turns.lock().await;
            // A concurrent send may already have installed a newer baseline.
            if turns
                .get(&chat.id)
                .is_some_and(|p| Arc::ptr_eq(p, &pending))
            {
                turns.remove(&chat.id);
            }
        }
        Ok(turn)
    }

    /// Wait, then report the outcome with the assistant messages that
    /// are not in `start`'s baseline. `command` is the send the turn waits
    /// on, when this connection queued one: its rejection settles the wait.
    /// Boxed from a plain fn, so the tools that wait (create_chat with
    /// wait, send_message, wait_for_turn, wait_for_chats) hold a pointer
    /// rather than build this future in their own debug-build frames: the
    /// create_chat { wait: true } path overflowed a 2 MiB test stack on Linux.
    fn await_turn<'a>(
        &'a self,
        chat: &'a Chat,
        baseline: Option<&'a Session>,
        expect_turn: bool,
        timeout: Duration,
        start: TurnStart,
        command: Option<&'a str>,
    ) -> futures::future::BoxFuture<'a, anyhow::Result<Value>> {
        Box::pin(self.await_turn_inner(chat, baseline, expect_turn, timeout, start, command))
    }

    async fn await_turn_inner(
        &self,
        chat: &Chat,
        baseline: Option<&Session>,
        expect_turn: bool,
        timeout: Duration,
        start: TurnStart,
        command: Option<&str>,
    ) -> anyhow::Result<Value> {
        let deadline = Instant::now() + timeout;
        // Only a send's wait races its command; the others keep the plain
        // session wait (and its smaller stack: see `settle_turn`).
        let (mut outcome, session, reason) = match command.filter(|_| expect_turn) {
            Some(command) => self.settle_turn(chat, baseline, timeout, command).await?,
            None => {
                let (outcome, session) = self
                    .halterio
                    .wait_for_turn(chat, baseline, expect_turn, timeout)
                    .await?;
                (outcome, session, None)
            }
        };
        // Registry session updates can arrive before the separate transcript doc.
        // Keep the same deadline while waiting for a response to this send.
        let mut rendered = Vec::new();
        let mut replies = Vec::new();
        // O5: the side chat's report_result for this task, if it sent one.
        let mut result = Value::Null;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if outcome == TurnOutcome::Completed && expect_turn {
                    outcome = TurnOutcome::TimedOut;
                }
                break;
            }
            let entries = match tokio::time::timeout(
                remaining,
                self.halterio.transcript_on(&chat.id, Some(&chat.device_id)),
            )
            .await
            {
                Ok(entries) => entries?,
                Err(_) => {
                    outcome = TurnOutcome::TimedOut;
                    break;
                }
            };
            result = halterio_doc::current_result(&entries)
                .map(|r| r.to_json())
                .unwrap_or(Value::Null);
            rendered = render_entries(&entries, RenderOptions::default());
            replies = rendered
                .iter()
                .filter(|m| m.role == halterio_doc::MessageRole::Assistant)
                .filter(|m| !start.message_ids.contains(&m.id))
                .cloned()
                .collect();
            if !expect_turn
                || outcome != TurnOutcome::Completed
                || replies
                    .iter()
                    .any(|m| m.status != Some(halterio_doc::MessageStatus::Streaming))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100).min(remaining)).await;
        }
        let mut hand_back = Value::Null;
        if outcome != TurnOutcome::TimedOut {
            // O3: the parent saw this, so its report would be news to nobody.
            let rejected = command.filter(|_| outcome == TurnOutcome::Rejected);
            self.mark_seen(chat, session.as_ref(), rejected).await;
        }
        if outcome == TurnOutcome::Completed {
            hand_back = self.hand_back(chat).await;
        }
        let now = chrono::Utc::now();
        let status = halterio_proto::view::display_status(chat, session.as_ref(), now);
        let stale = session
            .as_ref()
            .is_some_and(|s| halterio_proto::view::session_stale(s, now));
        Ok(json!({
            "outcome": outcome,
            "status": status,
            "sessionStatus": session.as_ref().map(|s| s.status),
            "lastTurnOutcome": session.as_ref().and_then(|s| s.last_turn_outcome),
            "statusStale": stale,
            "terminalActivity": session.as_ref().and_then(|s| s.terminal_activity.as_ref()),
            "timedOut": outcome == TurnOutcome::TimedOut,
            "pendingInput": if stale { None } else { last_pending_input(&rendered) },
            "reason": reason,
            "result": result,
            "replies": replies,
            "handBack": hand_back,
        }))
    }
}

/// claude-code when it is ready here, else the first ready harness — a
/// provider that is installed but signed out only when nothing else is.
fn default_harness(harnesses: &[HarnessInfo]) -> anyhow::Result<HarnessId> {
    let real = |h: &&HarnessInfo| h.id != HarnessId::Mock;
    harnesses
        .iter()
        .find(|h| h.id == HarnessId::ClaudeCode && h.connected())
        .or_else(|| harnesses.iter().filter(real).find(|h| h.connected()))
        .or_else(|| {
            harnesses
                .iter()
                .find(|h| h.id == HarnessId::ClaudeCode && h.available())
        })
        .or_else(|| {
            harnesses
                .iter()
                .find(|h| h.available() && h.id != HarnessId::Mock)
        })
        .map(|h| h.id)
        .ok_or_else(|| {
            anyhow::anyhow!("no harness is available on this device (see list_harnesses)")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::halterio::Origin;
    use async_trait::async_trait;
    use futures::StreamExt;
    use std::sync::Mutex;
    use halterio_rpc::{RpcError, RpcReply, RpcService, memory_client, methods};

    /// Two devices with distinct catalogs and repeated project paths, plus
    /// two chats with a two-message transcript. Writes are recorded for assertions.
    #[derive(Default)]
    struct World {
        writes: Mutex<Vec<(String, Value)>>,
        dispatch_barrier: Option<tokio::sync::Barrier>,
        beta_parent: Option<String>,
        /// Adds two more chats below Beta: Beta → Gamma → Delta.
        deep: bool,
        /// `ListAgentAccounts` reply; absent = the method is unknown.
        accounts: Option<Value>,
        remote_accounts: Option<Value>,
        beta_remote: bool,
        extra_chats: Vec<Value>,
        extra_spaces: Vec<Value>,
        catalog_error: Option<&'static str>,
        reads: Mutex<Vec<(String, Value)>>,
        /// O5: the transcript ends with a `report_result` after the reply.
        reported: bool,
        /// O6: `GetChatCheckout`'s reply; absent = the method fails.
        checkout: Option<Value>,
        /// O6: `RemoveChatWorktree` refuses with this.
        keep_worktree: Option<&'static str>,
        sessions: Vec<Value>,
        /// `GetCommandStatus` answers rejected with this resolution; absent
        /// = the method is unknown (an engine from before it).
        command_rejected: Option<&'static str>,
        /// O7: `GetOrchestrationSettings`' reply; absent = the method is
        /// unknown (the defaults).
        orchestration: Option<Value>,
        /// The sidebar preferences' `hive` and `hiveThreads` (H13).
        hive: Vec<Value>,
        hive_threads: Vec<Value>,
    }

    fn stream(item: Value) -> RpcReply {
        RpcReply::Stream(futures::stream::iter(vec![item]).boxed())
    }

    #[async_trait]
    impl RpcService for World {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            if matches!(
                method,
                methods::LIST_HARNESSES | methods::LIST_MODELS | methods::LIST_AGENT_ACCOUNTS
            ) {
                self.reads
                    .lock()
                    .unwrap()
                    .push((method.into(), params.clone()));
                if self.catalog_error == Some(method) {
                    return Err(RpcError::Failed("catalog unavailable".into()));
                }
            }
            let remote = params["targetDeviceId"] == "dev-remote";
            Ok(match method {
                methods::LOCAL_DEVICE => RpcReply::Value(json!({ "deviceId": "dev-local" })),
                methods::ENGINE_INFO => RpcReply::Value(json!({
                    "deviceId": "dev-local", "workspaceScope": "local"
                })),
                methods::WATCH_DEVICES => stream(json!([{
                    "id": "dev-local", "name": "Laptop", "platform": "linux",
                    "lastSeenAt": null
                }, {"id": "dev-remote", "name": "Worker", "platform": "linux", "lastSeenAt": null}])),
                methods::WATCH_SPACES => {
                    let mut spaces = json!([{
                        "id": "space-1", "deviceId": "dev-local", "path": "/repo/coral",
                        "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z"
                    }, {
                        "id": "space-remote", "deviceId": "dev-remote", "path": "/repo/coral",
                        "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z"
                    }, {
                        "id": "space-unique", "deviceId": "dev-remote", "path": "/repo/unique",
                        "gitDetected": true, "createdAt": "2026-09-01T00:00:00Z"
                    }]);
                    spaces.as_array_mut().unwrap().extend(self.extra_spaces.clone());
                    stream(spaces)
                }
                methods::WATCH_CHATS => {
                    let mut chats = json!([
                    {
                        "id": "chat-alpha-1", "deviceId": "dev-local", "title": "Alpha",
                        "archived": false, "spaceId": "space-1",
                        "config": { "harness": "claude-code", "model": "opus", "reasoning": null, "sandbox": "workspace-write" },
                        "createdAt": "2026-09-01T00:00:00Z"
                    },
                    {
                        "id": "chat-beta-2", "deviceId": if self.beta_remote { "dev-remote" } else { "dev-local" }, "title": "Beta",
                        "parentChatId": self.beta_parent,
                        "archived": false, "spaceId": "space-1",
                        "createdAt": "2026-09-02T00:00:00Z"
                    }
                    ]);
                    if self.deep {
                        for (id, title, parent) in [
                            ("chat-gamma-3", "Gamma", "chat-beta-2"),
                            ("chat-delta-4", "Delta", "chat-gamma-3"),
                        ] {
                            chats.as_array_mut().unwrap().push(json!({
                                "id": id, "deviceId": "dev-local", "title": title,
                                "parentChatId": parent, "archived": false, "spaceId": "space-1",
                                "createdAt": "2026-09-03T00:00:00Z"
                            }));
                        }
                    }
                    chats
                        .as_array_mut()
                        .unwrap()
                        .extend(self.extra_chats.clone());
                    stream(chats)
                }
                methods::LIST_AGENT_ACCOUNTS if remote && self.remote_accounts.is_some() => {
                    RpcReply::Value(self.remote_accounts.clone().unwrap())
                }
                methods::LIST_AGENT_ACCOUNTS if self.accounts.is_some() && !remote => {
                    RpcReply::Value(self.accounts.clone().unwrap())
                }
                methods::WATCH_SESSIONS => stream(json!(self.sessions)),
                methods::GET_CHAT_CHECKOUT => {
                    self.reads
                        .lock()
                        .unwrap()
                        .push((method.into(), params.clone()));
                    match &self.checkout {
                        Some(checkout) => RpcReply::Value(checkout.clone()),
                        None => return Err(RpcError::Failed("not a git checkout".into())),
                    }
                }
                methods::REMOVE_CHAT_WORKTREE => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params));
                    if let Some(why) = self.keep_worktree {
                        return Err(RpcError::Failed(why.into()));
                    }
                    RpcReply::Value(json!({
                        "path": "/wt/otter", "branch": "halterio/otter", "branchDeleted": true
                    }))
                }
                methods::WATCH_SIDEBAR_PREFERENCES => stream(json!({
                    "synced": true,
                    "initialized": true,
                    "pullRequests": [
                        {"sessionId": "chat-alpha-1", "url": "https://github.com/acme/app/pull/1",
                         "source": "created", "linkedAtMs": 1},
                        {"sessionId": "chat-alpha-1", "url": "https://github.com/acme/app/pull/2",
                         "source": "dismissed", "linkedAtMs": 2},
                        {"sessionId": "chat-beta-2", "url": "https://github.com/acme/app/pull/3",
                         "source": "created", "linkedAtMs": 3},
                    ],
                    "hive": self.hive,
                    "hiveThreads": self.hive_threads,
                })),
                methods::LIST_HARNESSES if remote => RpcReply::Value(json!([
                    {"id":"codex", "name":"Remote Codex", "installed":true},
                    {"id":"cursor", "name":"Disabled Cursor", "installed":true, "enabled":false}
                ])),
                methods::LIST_HARNESSES => RpcReply::Value(json!([
                    { "id": "claude-code", "name": "Claude Code", "supportsSteering": true,
                      "steeringMode": "step-boundary", "reasoningLevels": [], "installed": true, "enabled": true },
                    { "id": "codex", "name": "Codex", "supportsSteering": true,
                      "steeringMode": "turn-boundary", "reasoningLevels": [], "installed": false, "enabled": true }
                ])),
                methods::LIST_MODELS if remote => RpcReply::Value(json!([
                    {"id":"remote-model", "label":"Remote model"}
                ])),
                methods::LIST_MODELS => RpcReply::Value(json!([
                    { "id": "opus", "label": "Opus" }, { "id": "sonnet", "label": "Sonnet" }
                ])),
                methods::WATCH_DOC_MESSAGES => {
                    let mut reset = json!([
                        { "id": "u1", "role": "user", "createdAt": 1, "deviceId": "dev-local",
                          "parts": [{ "kind": "text", "id": "t", "text": "hi" }] },
                        { "id": "a1", "role": "assistant", "createdAt": 2, "deviceId": "dev-local",
                          "status": "complete",
                          "parts": [{ "kind": "text", "id": "t", "text": "hello back" }] }
                    ]);
                    if self.reported {
                        reset.as_array_mut().unwrap().push(json!(
                            { "id": "result:1", "role": "system", "createdAt": 3, "deviceId": "dev-local",
                              "status": "complete",
                              "parts": [{ "kind": "result", "id": "result:1", "status": "done",
                                          "summary": "Wrote notes.txt.",
                                          "artifacts": { "branch": "halterio/beta", "files": ["notes.txt"] } }] }
                        ));
                    }
                    stream(json!({ "reset": reset }))
                }
                methods::GOAL => {
                    let status = match params["action"]["status"].as_str() {
                        Some("achieved") => "achieved",
                        _ => "paused",
                    };
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params));
                    RpcReply::Value(json!({ "goal": { "status": status } }))
                }
                methods::REPORT_SIDE_CHAT_RESULT => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params));
                    RpcReply::Value(json!({ "entryId": "result:1", "parentChatId": "chat-alpha-1" }))
                }
                methods::PROPOSE_HIVE_BUG => {
                    // The bug's host refuses a name a bug already has.
                    if params["name"] == "Checkout" {
                        return Err(RpcError::Failed(
                            "There is already a bug named Checkout in the Hive.".into(),
                        ));
                    }
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params));
                    RpcReply::Value(json!({ "entryId": "hive-proposal:1" }))
                }
                methods::HIVE_OUTCOME => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params));
                    RpcReply::Value(json!({ "outcome": { "id": "o1", "status": "proposed" } }))
                }
                methods::ASK_HIVE_BUG => {
                    if params["bug"] == "Nobody" {
                        return Err(RpcError::Failed(
                            "No bug in the Hive is called “Nobody”.".into(),
                        ));
                    }
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params));
                    RpcReply::Value(json!({ "bug": "API", "chatId": "chat-api" }))
                }
                methods::DESIGN_OPEN | methods::DESIGN_SCREENSHOT => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params));
                    RpcReply::Value(if method == methods::DESIGN_OPEN {
                        json!({})
                    } else {
                        json!({ "mime": "image/png", "base64": "iVBORw0KGgo=", "width": 1440, "height": 900 })
                    })
                }
                methods::GET_ORCHESTRATION_SETTINGS if self.orchestration.is_some() => {
                    RpcReply::Value(self.orchestration.clone().unwrap())
                }
                methods::GET_COMMAND_STATUS if self.command_rejected.is_some() => {
                    RpcReply::Value(json!({
                        "status": "rejected", "resolution": self.command_rejected,
                    }))
                }
                methods::PUBLISH_VISUAL => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params.clone()));
                    RpcReply::Value(json!({ "id": "v:1", "title": params["title"] }))
                }
                // HC11: the person's one Cloud computer, Claude signed in.
                methods::RESOLVE_CLOUD_COMPUTER => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params));
                    RpcReply::Value(json!({
                        "deviceId": "dev-cc", "name": "Cloud computer",
                        "readyHarnesses": ["claude-code"],
                    }))
                }
                methods::MUTATE
                | methods::QUEUE_COMMAND
                | methods::QUEUE_MESSAGE
                | methods::PARENT_WAKE => {
                    // A Cloud chat is placed in the computer's clone.
                    let cloud_create = method == methods::MUTATE
                        && params["op"] == "createChat"
                        && params["cloud"] == true;
                    self.writes
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), params));
                    if cloud_create {
                        return Ok(RpcReply::Value(json!({
                            "ok": true, "deviceId": "dev-cc", "cwd": "/home/user/.halterio/repos/coral",
                            "spaceId": "space-cc",
                            "worktree": {
                                "repoPath": "/home/user/.halterio/repos/coral",
                                "base": "origin/HEAD", "spaceId": "space-cc",
                            },
                        })));
                    }
                    if method == methods::QUEUE_COMMAND
                        && let Some(barrier) = &self.dispatch_barrier
                    {
                        // No dispatch can finish until both chats have work.
                        // A sequential batch deadlocks here, before any waits.
                        barrier.wait().await;
                    }
                    RpcReply::Value(json!({ "commandId": "cmd-1", "id": "q-1" }))
                }
                other => return Err(RpcError::UnknownMethod(other.into())),
            })
        }
    }

    fn tools(world: Arc<World>, origin: Origin) -> Tools {
        let client = memory_client(world);
        Tools::new(Arc::new(Halterio::with_client(client, origin)))
    }

    #[tokio::test]
    async fn catalog_is_well_formed() {
        let defs = catalog();
        let mut names: Vec<&str> = defs.iter().map(|d| d.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), defs.len(), "tool names must be unique");
        for def in &defs {
            assert_eq!(def.input_schema["type"], "object", "{}", def.name);
            assert!(!def.description.is_empty());
        }
    }

    /// Codex shows the model a field without a `type` as `unknown`, its
    /// description dropped, so every field says what it is.
    #[test]
    fn every_field_has_a_type() {
        fn check(tool: &str, path: &str, schema: &Value, missing: &mut Vec<String>) {
            let Some(object) = schema.as_object() else {
                return;
            };
            let typed = ["type", "anyOf", "oneOf", "allOf", "const", "enum", "$ref"]
                .iter()
                .any(|key| object.contains_key(*key));
            if !typed {
                missing.push(format!("{tool}: {path}"));
            }
            if let Some(properties) = object.get("properties").and_then(Value::as_object) {
                for (name, field) in properties {
                    check(tool, &format!("{path}.{name}"), field, missing);
                }
            }
            if let Some(items) = object.get("items") {
                check(tool, &format!("{path}[]"), items, missing);
            }
            for key in ["anyOf", "oneOf", "allOf"] {
                for (i, branch) in object
                    .get(key)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    check(tool, &format!("{path}.{key}[{i}]"), branch, missing);
                }
            }
        }
        let mut missing = Vec::new();
        for def in catalog() {
            check(def.name, "", &def.input_schema, &mut missing);
        }
        assert!(missing.is_empty(), "fields without a type: {missing:#?}");
    }

    #[test]
    fn the_show_visual_example_passes_its_own_check() {
        let start = SHOW_VISUAL_DESCRIPTION.find("local s = ui.state").unwrap();
        let end = start
            + SHOW_VISUAL_DESCRIPTION[start..]
                .find("\n\nHalterio runs the script")
                .unwrap();
        let report = halterio_visual::check(&SHOW_VISUAL_DESCRIPTION[start..end], 1).unwrap();
        assert_eq!(report.interactions, 2, "both tabs");
    }

    #[tokio::test]
    async fn design_tools_speak_for_the_calling_chat() {
        let world = Arc::new(World::default());
        let outside = tools(world.clone(), Origin::default());
        assert!(outside.has("design_open"), "always listed");
        let error = outside
            .call("design_open", json!({ "path": "designs/a.html" }))
            .await
            .unwrap_err();
        assert!(error.contains("HALTERIO_CHAT_ID"), "{error}");

        let inside = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
            },
        );
        inside
            .call(
                "design_open",
                json!({ "path": "designs/a.html", "viewport": "mobile" }),
            )
            .await
            .unwrap();
        let mut shot = inside
            .call("design_screenshot", json!({ "fullPage": true }))
            .await
            .unwrap();
        assert!(crate::computer::take_image(&mut shot).is_some());
        let writes = world.writes.lock().unwrap();
        assert_eq!(writes[0].0, methods::DESIGN_OPEN);
        assert_eq!(
            writes[0].1,
            json!({ "chatId": "chat-alpha-1", "path": "designs/a.html", "viewport": "mobile" })
        );
        assert_eq!(writes[1].0, methods::DESIGN_SCREENSHOT);
        assert_eq!(
            writes[1].1,
            json!({ "chatId": "chat-alpha-1", "fullPage": true })
        );
    }

    #[tokio::test]
    async fn pages_are_listed_only_inside_a_chat() {
        let world = Arc::new(World::default());
        let listed = |tools: &Tools, name: &str| tools.list().iter().any(|tool| tool.name == name);
        let outside = tools(world.clone(), Origin::default());
        let inside = tools(
            world,
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
            },
        );
        for name in ["show_html", "html_preview"] {
            assert!(!listed(&outside, name), "{name}");
            assert!(listed(&inside, name), "{name}");
        }
    }

    #[tokio::test]
    async fn show_visual_is_offered_only_inside_a_chat() {
        let world = Arc::new(World::default());
        let outside = tools(world.clone(), Origin::default());
        assert!(!outside.has("show_visual"));
        assert!(
            outside
                .call(
                    "show_visual",
                    json!({ "script": "return ui.text 'x'", "title": "x" })
                )
                .await
                .is_err()
        );

        let inside = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
            },
        );
        assert!(inside.has("show_visual"));
        // The guidance names every color the runtime accepts.
        for name in halterio_visual::TOKEN_NAMES {
            assert!(SHOW_VISUAL_DESCRIPTION.contains(name), "{name}");
        }
        let shown = inside
            .call(
                "show_visual",
                json!({ "script": "return ui.text 'chart'", "title": "Chart" }),
            )
            .await
            .unwrap();
        assert_eq!(shown["visual"]["title"], "Chart");
        let writes = world.writes.lock().unwrap();
        let (method, params) = writes.last().unwrap();
        assert_eq!(method, methods::PUBLISH_VISUAL);
        assert_eq!(params["chatId"], "chat-alpha-1");
        assert_eq!(params["script"], "return ui.text 'chart'");
    }

    #[tokio::test]
    async fn list_and_read_chats() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let listed = tools.call("list_chats", json!({})).await.unwrap();
        assert_eq!(listed["total"], 2);
        // Newest activity first: Beta was created later.
        assert_eq!(listed["chats"][0]["title"], "Beta");
        assert_eq!(listed["chats"][1]["project"]["name"], "coral");
        assert_eq!(listed["chats"][1]["status"], "idle");

        let read = tools
            .call("read_chat", json!({ "chat": "alpha" }))
            .await
            .unwrap();
        assert_eq!(read["total"], 2);
        assert_eq!(read["messages"][1]["text"], "hello back");

        let read = tools
            .call("read_chat", json!({ "chat": "chat-alpha", "limit": 1 }))
            .await
            .unwrap();
        assert_eq!(read["returned"], 1);
        assert_eq!(read["olderRemaining"], 1);
        assert_eq!(read["messages"][0]["id"], "a1");
    }

    #[tokio::test]
    async fn send_attributes_and_refuses_self() {
        let world = Arc::new(World::default());
        let tools = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-beta-2".into()),
                device_id: Some("dev-local".into()),
            },
        );
        let err = tools
            .call("send_message", json!({ "chat": "beta", "text": "loop" }))
            .await
            .unwrap_err();
        assert!(err.contains("own chat"), "{err}");

        let sent = tools
            .call(
                "send_message",
                json!({ "chat": "alpha", "text": "please review" }),
            )
            .await
            .unwrap();
        assert_eq!(sent["sent"]["delivery"], "run");
        let writes = world.writes.lock().unwrap();
        let (method, params) = writes.last().expect("a queued command");
        assert_eq!(method, methods::QUEUE_COMMAND);
        assert_eq!(params["chatId"], "chat-alpha-1");
        assert_eq!(params["command"]["kind"], "run");
        let prompt = params["command"]["request"]["prompt"].as_str().unwrap();
        assert!(
            prompt.starts_with("[Message from Halterio chat Beta (chat-bet)"),
            "{prompt}"
        );
        assert!(prompt.ends_with("please review"));
        assert!(prompt.contains("tool, chat chat-beta-2.]"), "{prompt}");
        assert_eq!(params["command"]["request"]["cwd"], "/repo/coral");
        assert_eq!(params["command"]["request"]["harness"], "claude-code");
        assert_eq!(params["command"]["request"]["model"], "opus");
    }

    #[tokio::test]
    async fn replies_use_the_full_id_with_multiple_voice_orchestrators() {
        let first = "voice-orchestrator-11111111-1111-4111-8111-111111111111";
        let second = "voice-orchestrator-22222222-2222-4222-8222-222222222222";
        let world = Arc::new(World {
            extra_chats: [first, second]
                .into_iter()
                .map(|id| {
                    json!({
                        "id": id, "deviceId": "dev-local", "title": "Voice session",
                        "archived": false, "createdAt": "2026-10-01T00:00:00Z"
                    })
                })
                .collect(),
            ..Default::default()
        });
        let orchestrator = tools(
            world.clone(),
            Origin {
                chat_id: Some(second.into()),
                device_id: None,
            },
        );
        let error = orchestrator
            .halterio
            .resolve_chat("voice-or")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("2 chats start with"), "{error}");
        orchestrator
            .call(
                "send_message",
                json!({
                    "chat": "alpha", "text": "please review"
                }),
            )
            .await
            .unwrap();
        let reply_id = {
            let writes = world.writes.lock().unwrap();
            let prompt = writes.last().unwrap().1["command"]["request"]["prompt"]
                .as_str()
                .unwrap();
            prompt
                .split_once("tool, chat ")
                .unwrap()
                .1
                .split_once(".]\n\n")
                .unwrap()
                .0
                .to_owned()
        };
        assert_eq!(reply_id, second);
        let worker = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: None,
            },
        );
        worker
            .call(
                "send_message",
                json!({
                    "chat": reply_id, "text": "review complete"
                }),
            )
            .await
            .unwrap();
        let writes = world.writes.lock().unwrap();
        assert_eq!(writes.last().unwrap().1["chatId"], second);
    }

    #[tokio::test]
    async fn auto_steers_busy_chats_even_at_turn_boundaries_or_after_long_quiet_tools() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        let chats = tools.halterio.chats().await.unwrap();
        let session = Session {
            chat_id: chats[0].id.clone(),
            device_id: "dev-local".into(),
            status: SessionStatus::Working,
            started_at: None,
            updated_at: chrono::Utc::now() - chrono::Duration::minutes(10),
            last_completed_turn: None,
            last_turn_outcome: None,
            terminal_activity: None,
            running_subagents: 0,
            open_dialogs: Vec::new(),
        };
        // No mid-turn capability is required for a live mailbox delivery.
        let sent = tools
            .deliver(
                &chats[0],
                None,
                &[],
                Some(&session),
                "follow up".into(),
                "auto",
                None,
            )
            .await
            .unwrap();
        assert_eq!(sent["delivery"], "steer");
        let writes = world.writes.lock().unwrap();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, methods::QUEUE_COMMAND);
        assert_eq!(writes[0].1["command"]["kind"], "steer");
    }

    #[tokio::test]
    async fn create_chat_writes_the_row_and_validates_model() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        let err = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "model": "nope" }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("not offered"), "{err}");

        let created = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "model": "sonnet", "title": "Review", "prompt": "go" }),
            )
            .await
            .unwrap();
        let chat_id = created["chatId"].as_str().unwrap().to_owned();
        let writes = world.writes.lock().unwrap();
        assert_eq!(writes.len(), 3, "createChat, renameChat, run");
        assert_eq!(writes[0].1["op"], "createChat");
        assert_eq!(writes[0].1["chatId"], chat_id);
        assert_eq!(writes[0].1["spaceId"], "space-1");
        assert!(
            writes[0].1.get("parentChatId").is_none(),
            "no origin, no parent"
        );
        assert_eq!(writes[0].1["config"]["harness"], "claude-code");
        assert_eq!(writes[0].1["config"]["model"], "sonnet");
        assert_eq!(writes[1].1["op"], "renameChat");
        assert_eq!(writes[2].0, methods::QUEUE_COMMAND);
        assert_eq!(writes[2].1["command"]["request"]["prompt"], "go");
        // Mesh (M3): the engine knows an agent asked for the chat and its run.
        assert!(writes[0].1["agentOrigin"].is_object());
        assert!(writes[2].1["agentOrigin"].is_object());
    }

    #[tokio::test]
    async fn create_chat_records_the_origin_as_parent() {
        let world = Arc::new(World::default());
        let tools = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-beta-2".into()),
                device_id: None,
            },
        );
        let created = tools
            .call("create_chat", json!({ "project": "space-1" }))
            .await
            .unwrap();
        assert_eq!(created["parentChatId"], "chat-beta-2");
        assert_eq!(
            world.writes.lock().unwrap()[0].1["parentChatId"],
            "chat-beta-2"
        );

        // An explicit parent (by title) overrides the origin.
        let created = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "parent": "Alpha" }),
            )
            .await
            .unwrap();
        assert_eq!(created["parentChatId"], "chat-alpha-1");
        let err = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "parent": "nope" }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("no chat matches"), "{err}");
    }

    #[tokio::test]
    async fn wait_on_an_idle_chat_returns_immediately() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let waited = tools
            .call(
                "wait_for_turn",
                json!({ "chat": "alpha", "timeout_secs": 5 }),
            )
            .await
            .unwrap();
        assert_eq!(waited["turn"]["outcome"], "completed");
        assert_eq!(waited["turn"]["replies"][0]["text"], "hello back");
    }

    #[tokio::test]
    async fn send_with_wait_keeps_waiting_until_a_turn_lands() {
        // The stub never grows a session row, so a send-then-wait must run
        // to its deadline rather than declaring the (unstarted) run done.
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let started = std::time::Instant::now();
        let sent = tools
            .call(
                "send_message",
                json!({ "chat": "alpha", "text": "hi", "wait": true, "timeout_secs": 1 }),
            )
            .await
            .unwrap();
        assert_eq!(sent["turn"]["outcome"], "timedOut");
        assert!(started.elapsed() >= Duration::from_millis(900));
    }

    #[tokio::test]
    async fn batches_dispatch_all_chats_before_waiting_and_keep_partial_results() {
        for (name, requests) in [
            (
                "create_chats",
                json!([
                    {"prompt": "first", "wait": true, "timeout_secs": 1},
                    {"harness": "not-a-harness"},
                    {"prompt": "second", "wait": true, "timeout_secs": 1},
                ]),
            ),
            (
                "send_messages",
                json!([
                    {"chat": "alpha", "text": "first", "wait": true, "timeout_secs": 1},
                    {"chat": "missing", "text": "invalid"},
                    {"chat": "beta", "text": "second", "wait": true, "timeout_secs": 1},
                ]),
            ),
        ] {
            let world = Arc::new(World {
                dispatch_barrier: Some(tokio::sync::Barrier::new(2)),
                ..Default::default()
            });
            let tools = tools(world.clone(), Origin::default());
            let reply = tokio::time::timeout(
                Duration::from_secs(3),
                crate::jsonrpc::handle_request(
                    &tools,
                    json!(42),
                    "tools/call",
                    json!({"name": name, "arguments": {"requests": requests}}),
                ),
            )
            .await
            .expect("both dispatches must proceed while other requests are waiting");
            assert_eq!(reply["result"]["isError"], false, "{reply}");
            let results = &reply["result"]["structuredContent"]["results"];
            for i in [0, 2] {
                assert_eq!(results[i]["index"], i);
                assert_eq!(results[i]["isError"], false, "{reply}");
                assert_eq!(results[i]["result"]["turn"]["outcome"], "timedOut");
            }
            assert_eq!(results[1]["index"], 1);
            assert_eq!(results[1]["isError"], true);
            let writes = world.writes.lock().unwrap();
            let dispatched: Vec<_> = writes
                .iter()
                .filter(|(method, _)| method == methods::QUEUE_COMMAND)
                .collect();
            assert_eq!(dispatched.len(), 2);
            assert_ne!(dispatched[0].1["chatId"], dispatched[1].1["chatId"]);
        }
    }

    #[tokio::test]
    async fn invalid_batch_sizes_have_no_side_effects() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        for name in ["create_chats", "send_messages"] {
            for requests in [vec![], vec![json!({"prompt": "hello"}); MAX_BATCH + 1]] {
                assert!(
                    tools
                        .call(name, json!({"requests": requests}))
                        .await
                        .is_err()
                );
            }
        }
        assert!(world.writes.lock().unwrap().is_empty());
    }

    fn origin(chat: &str) -> Origin {
        Origin {
            chat_id: Some(chat.into()),
            device_id: None,
        }
    }

    #[tokio::test]
    async fn a_session_manages_only_its_own_pull_requests() {
        let url = "https://github.com/acme/app/pull/1";
        let world = Arc::new(World::default());
        let session = tools(world.clone(), origin("chat-alpha-1"));
        let listed = session.call("list_pull_requests", json!({})).await.unwrap();
        assert_eq!(
            listed["pullRequests"],
            json!([{ "url": url, "source": "created", "state": null, "title": null }])
        );

        session.call("link_pull_request", json!({ "url": url })).await.unwrap();
        session.call("unlink_pull_request", json!({ "url": url })).await.unwrap();
        let writes: Vec<Value> = world.writes.lock().unwrap().iter().map(|w| w.1.clone()).collect();
        assert_eq!(
            writes,
            [
                json!({"op": "linkChatPullRequest", "chatId": "chat-alpha-1", "url": url, "byAgent": true}),
                json!({"op": "unlinkChatPullRequest", "chatId": "chat-alpha-1", "url": url}),
            ]
        );
        let refused = session.call("link_pull_request", json!({})).await.unwrap_err();
        assert!(refused.contains("url is required"), "{refused}");

        // An agent nobody launched in a chat has no session to attach them to.
        let outside = tools(world, Origin { chat_id: None, device_id: None });
        assert!(!outside.has("link_pull_request"));
        let refused = outside.call("list_pull_requests", json!({})).await.unwrap_err();
        assert!(refused.contains("launched in a chat"), "{refused}");
    }

    #[tokio::test]
    async fn delegation_is_one_level_deep() {
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            deep: true,
            ..Default::default()
        });
        // A top-level chat delegates.
        let created = tools(world.clone(), origin("chat-alpha-1"))
            .call("create_chat", json!({}))
            .await
            .unwrap();
        assert_eq!(created["parentChatId"], "chat-alpha-1");
        // A chat that has a parent creates nothing: no side chat, no
        // standalone chat, no child of another chat.
        for (from, args) in [
            ("chat-beta-2", json!({})),
            ("chat-beta-2", json!({"kind":"chat"})),
            ("chat-beta-2", json!({"parent":"Alpha"})),
            ("chat-delta-4", json!({})),
        ] {
            let refused = tools(world.clone(), origin(from))
                .call("create_chat", args)
                .await
                .unwrap_err();
            assert!(
                refused.contains("can't create chats of its own"),
                "{refused}"
            );
        }

        // Naming a delegate as the parent is refused too, and the batch form
        // reports it per item.
        let root = tools(world.clone(), Origin::default());
        let refused = root
            .call("create_chat", json!({"parent":"Beta"}))
            .await
            .unwrap_err();
        assert!(refused.contains("\"Beta\" is 1 level deep"), "{refused}");
        assert!(refused.contains("at most 1 level deep"), "{refused}");
        let batch = root
            .call(
                "create_chats",
                json!({"requests":[{"parent":"Beta"}, {"parent":"Alpha"}]}),
            )
            .await
            .unwrap();
        let results = batch["results"].as_array().unwrap();
        assert_eq!(results[0]["isError"], true);
        assert_ne!(results[1]["isError"], true);
        assert!(
            world
                .writes
                .lock()
                .unwrap()
                .iter()
                .all(|(_, w)| w["parentChatId"] != "chat-beta-2")
        );
    }

    #[tokio::test]
    async fn max_depth_two_lets_a_side_chat_start_its_own_and_no_deeper() {
        // Alpha → Beta → Gamma → Delta.
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            deep: true,
            orchestration: Some(json!({ "maxDepth": 2, "maxLiveChildren": 8 })),
            ..Default::default()
        });
        let created = tools(world.clone(), origin("chat-beta-2"))
            .call("create_chat", json!({ "prompt": "go" }))
            .await
            .unwrap();
        assert_eq!(created["parentChatId"], "chat-beta-2");
        assert_eq!(created["kind"], "side");
        // The grandchild's first prompt is attributed to Beta, its parent,
        // so it reports to Beta and not to Alpha.
        let run = world
            .writes
            .lock()
            .unwrap()
            .iter()
            .find(|(m, w)| m == methods::QUEUE_COMMAND && w["chatId"] == created["chatId"])
            .map(|(_, w)| w.clone())
            .unwrap();
        let prompt = run["command"]["request"]["prompt"].as_str().unwrap();
        assert!(prompt.contains("Beta (chat-bet), your parent"), "{prompt}");
        // Gamma is two levels down: neither it nor a chat under it may start chats.
        let refused = tools(world.clone(), origin("chat-gamma-3"))
            .call("create_chat", json!({}))
            .await
            .unwrap_err();
        assert!(refused.contains("2 levels deep"), "{refused}");
        let refused = tools(world.clone(), Origin::default())
            .call("create_chat", json!({ "parent": "Gamma" }))
            .await
            .unwrap_err();
        assert!(refused.contains("\"Gamma\" is 2 levels deep"), "{refused}");
    }

    #[tokio::test]
    async fn a_tree_past_its_live_children_budget_is_refused_with_the_running_names() {
        let side = |id: &str, title: &str, parent: &str| {
            json!({
                "id": id, "deviceId": "dev-local", "title": title, "parentChatId": parent,
                "archived": false, "spaceId": "space-1", "createdAt": "2026-09-04T00:00:00Z"
            })
        };
        let working = |id: &str, status: &str| {
            json!({ "chatId": id, "deviceId": "dev-local", "status": status, "updatedAt": chrono::Utc::now() })
        };
        // Alpha's tree: Beta (idle) with a grandchild Gamma that works, and
        // Otter, archived but still working. Archiving doesn't stop a turn.
        let mut otter = side("chat-otter-9", "Otter", "chat-alpha-1");
        otter["archived"] = json!(true);
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            extra_chats: vec![side("chat-gamma-3", "Gamma", "chat-beta-2"), otter],
            sessions: vec![
                working("chat-gamma-3", "working"),
                working("chat-otter-9", "awaitingInput"),
                working("chat-beta-2", "idle"),
            ],
            orchestration: Some(json!({ "maxDepth": 2, "maxLiveChildren": 3 })),
            ..Default::default()
        });
        let alpha = tools(world.clone(), origin("chat-alpha-1"));
        // Three asked for, one place left: one starts, and the other two are
        // refused with what's running, the new one included.
        let batch = alpha
            .call(
                "create_chats",
                json!({ "requests": [
                    { "prompt": "one", "title": "One" },
                    { "prompt": "two", "title": "Two" },
                    { "prompt": "three", "title": "Three" },
                ] }),
            )
            .await
            .unwrap();
        let results = batch["results"].as_array().unwrap();
        let started: Vec<&Value> = results.iter().filter(|r| r["isError"] == false).collect();
        assert_eq!(started.len(), 1, "{batch:#}");
        for refused in results.iter().filter(|r| r["isError"] == true) {
            let text = refused["error"].as_str().unwrap();
            assert!(text.contains("at most 3 at once"), "{text}");
            assert!(text.contains("\"Gamma\" (chat chat-gamma-3, working)"), "{text}");
            assert!(text.contains("\"Otter\" (chat chat-otter-9, waiting for an answer)"), "{text}");
            assert!(text.contains("starting"), "{text}");
            assert!(text.contains("wait_for_chats"), "{text}");
        }
        // Beta's children share the root's budget: at two, Beta is refused
        // for Otter, which is Alpha's side chat, not its own.
        let tight = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            extra_chats: world.extra_chats.clone(),
            sessions: world.sessions.clone(),
            orchestration: Some(json!({ "maxDepth": 2, "maxLiveChildren": 2 })),
            ..Default::default()
        });
        let refused = tools(tight, origin("chat-beta-2"))
            .call("create_chat", json!({ "prompt": "go" }))
            .await
            .unwrap_err();
        assert!(refused.contains("chat-otter-9"), "{refused}");
        // A chat with no first prompt doesn't run, so it isn't counted.
        alpha.call("create_chat", json!({})).await.unwrap();
        let creates = world
            .writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, w)| m == methods::MUTATE && w["op"] == "createChat")
            .count();
        assert_eq!(creates, 2, "refused requests write nothing");
    }

    #[tokio::test]
    async fn a_cloud_child_runs_on_the_cloud_computer_with_its_agents() {
        let world = Arc::new(World::default());
        let alpha = tools(world.clone(), origin("chat-alpha-1"));
        let creates = || {
            world
                .writes
                .lock()
                .unwrap()
                .iter()
                .filter(|(method, w)| method == methods::MUTATE && w["op"] == "createChat")
                .map(|(_, w)| w.clone())
                .collect::<Vec<_>>()
        };
        // No project: the computer is the device; nothing to clone.
        let created = alpha
            .call(
                "create_chat",
                json!({"cloud": true, "device": "Cloud computer"}),
            )
            .await
            .unwrap();
        assert_eq!(created["deviceId"], "dev-cc");
        assert_eq!(created["harness"], "claude-code", "signed in there");
        let sent = creates().pop().unwrap();
        assert_eq!(sent["deviceId"], "dev-cc");
        assert!(sent.get("cloud").is_none(), "{sent}");
        assert_eq!(sent["parentChatId"], "chat-alpha-1");
        let resolved = world
            .writes
            .lock()
            .unwrap()
            .iter()
            .find(|(method, _)| method == methods::RESOLVE_CLOUD_COMPUTER)
            .map(|(_, w)| w.clone())
            .unwrap();
        assert_eq!(resolved["deviceId"], "Cloud computer");

        // A project: placed in the computer's clone, in a worktree off what
        // GitHub has.
        let created = alpha
            .call(
                "create_chat",
                json!({"cloud": true, "project": "space-1", "worktree": true, "prompt": "go"}),
            )
            .await
            .unwrap();
        assert_eq!(created["deviceId"], "dev-cc");
        let sent = creates().pop().unwrap();
        assert_eq!(sent["cloud"], true);
        assert_eq!(sent["deviceId"], "dev-cc");
        let run = world
            .writes
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(method, _)| method == methods::QUEUE_COMMAND)
            .map(|(_, w)| w.clone())
            .unwrap();
        let request = &run["command"]["request"];
        assert_eq!(request["cwd"], "/home/user/.halterio/repos/coral");
        assert_eq!(
            request["worktree"],
            json!({ "repoPath": "/home/user/.halterio/repos/coral", "base": "origin/HEAD", "spaceId": "space-cc" })
        );

        // An agent that isn't signed in there: refused, saying what to do.
        let refused = alpha
            .call("create_chat", json!({"cloud": true, "harness": "codex"}))
            .await
            .unwrap_err();
        assert!(
            refused.contains("Codex isn't signed in on Cloud computer"),
            "{refused}"
        );
    }

    #[tokio::test]
    async fn connected_means_installed_enabled_and_not_known_signed_out() {
        let accounts = |active: bool| {
            json!({ "accounts": [{
                "id": "a1", "harness": "claude-code", "active": active,
                "email": null, "planLabel": null
            }], "warnings": [] })
        };
        // No accounts endpoint: login state unknown, nothing held against it.
        let unknown = tools(Arc::new(World::default()), Origin::default());
        let listed = unknown.call("list_harnesses", json!({})).await.unwrap();
        let claude = &listed["harnesses"][0];
        assert_eq!(claude["signedIn"], Value::Null);
        assert_eq!(claude["connected"], true);
        // Codex is not installed here: never connected.
        assert_eq!(listed["harnesses"][1]["connected"], false);

        let signed_out = Arc::new(World {
            accounts: Some(accounts(false)),
            ..Default::default()
        });
        let tools_out = tools(signed_out.clone(), Origin::default());
        let listed = tools_out.call("list_harnesses", json!({})).await.unwrap();
        assert_eq!(listed["harnesses"][0]["signedIn"], false);
        assert_eq!(listed["harnesses"][0]["connected"], false);
        assert_eq!(listed["harnesses"][0]["available"], true);
        let created = tools_out
            .call("create_chat", json!({"harness": "claude-code"}))
            .await
            .unwrap();
        assert!(
            created["warning"]
                .as_str()
                .unwrap()
                .contains("not look signed in"),
            "{created}"
        );

        let signed_in = Arc::new(World {
            accounts: Some(accounts(true)),
            ..Default::default()
        });
        let tools_in = tools(signed_in, Origin::default());
        let listed = tools_in.call("list_harnesses", json!({})).await.unwrap();
        assert_eq!(listed["harnesses"][0]["signedIn"], true);
        assert_eq!(listed["harnesses"][0]["connected"], true);
        let created = tools_in.call("create_chat", json!({})).await.unwrap();
        assert!(created.get("warning").is_none());
    }

    #[tokio::test]
    async fn remote_login_state_and_nested_kinds_use_the_selected_host() {
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            deep: true,
            accounts: Some(json!({"accounts": [], "warnings": []})),
            remote_accounts: Some(json!({"accounts": [{
                "id": "remote-account", "harness": "codex", "active": true,
                "email": null, "planLabel": null
            }], "warnings": []})),
            ..Default::default()
        });
        let top = tools(world.clone(), origin("chat-alpha-1"));
        let listed = top
            .call("list_harnesses", json!({"device":"Worker"}))
            .await
            .unwrap();
        assert_eq!(listed["harnesses"][0]["signedIn"], true);
        assert_eq!(listed["harnesses"][0]["connected"], true);
        assert_eq!(listed["harnesses"][1]["connected"], false);
        let created = top
            .call("create_chat", json!({"kind":"side", "device":"Worker"}))
            .await
            .unwrap();
        assert_eq!(created["kind"], "side");
        assert_eq!(created["parentChatId"], "chat-alpha-1");
        assert_eq!(created["deviceId"], "dev-remote");
        assert_eq!(created["harness"], "codex");
        assert!(created.get("warning").is_none(), "{created}");
        // Delegates create nothing, whatever the kind or host; the batch
        // form reports it per item.
        for from in ["chat-beta-2", "chat-delta-4"] {
            let batch = tools(world.clone(), origin(from))
                .call(
                    "create_chats",
                    json!({"requests":[
                        {"kind":"side", "device":"Worker"},
                        {"kind":"chat", "device":"Worker"},
                        {"parent":"Alpha", "device":"Worker"}
                    ]}),
                )
                .await
                .unwrap();
            for result in batch["results"].as_array().unwrap() {
                assert_eq!(result["isError"], true);
                assert!(
                    result["error"]
                        .as_str()
                        .unwrap()
                        .contains("can't create chats of its own"),
                    "{result}"
                );
            }
        }
        let reads = world.reads.lock().unwrap();
        assert!(
            reads
                .iter()
                .any(|(method, params)| method == methods::LIST_AGENT_ACCOUNTS
                    && params["targetDeviceId"] == "dev-remote")
        );
        assert!(
            reads
                .iter()
                .all(|(_, params)| params["targetDeviceId"] == "dev-remote")
        );
    }

    #[tokio::test]
    async fn kinds_preserve_defaults_and_reject_invalid_arguments_before_writing() {
        let world = Arc::new(World::default());
        let root = tools(world.clone(), Origin::default());
        for args in [
            json!({"kind":"side"}),
            json!({"kind":"unknown"}),
            json!({"kind":"chat", "parent":"Alpha", "title":"must not write"}),
        ] {
            assert!(root.call("create_chat", args).await.is_err());
        }
        assert!(world.writes.lock().unwrap().is_empty());
        let from_chat = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: None,
            },
        );
        for (args, kind, parent) in [
            (json!({"kind":"chat"}), "chat", Value::Null),
            (json!({"kind":"chat", "parent":"  "}), "chat", Value::Null),
            (json!({"kind":"side"}), "side", json!("chat-alpha-1")),
            (json!({}), "side", json!("chat-alpha-1")),
            (json!({"parent":"Beta"}), "side", json!("chat-beta-2")),
        ] {
            let created = from_chat.call("create_chat", args).await.unwrap();
            assert_eq!(created["kind"], kind);
            assert_eq!(created["parentChatId"], parent);
            let writes = world.writes.lock().unwrap();
            let row = &writes.last().unwrap().1;
            if kind == "chat" {
                assert!(row.get("parentChatId").is_none());
            } else {
                assert_eq!(row["parentChatId"], parent);
            }
        }
        assert_eq!(
            root.call("create_chat", json!({})).await.unwrap()["kind"],
            "chat"
        );
        assert_eq!(
            root.call("create_chat", json!({"kind":"side", "parent":"Alpha"}))
                .await
                .unwrap()["kind"],
            "side"
        );
    }

    #[tokio::test]
    async fn project_and_device_resolution_scopes_names_and_exact_paths() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        for args in [
            json!({"project":"coral"}),
            json!({"project":"/repo/coral"}),
            json!({"project":"space-1", "device":"Worker"}),
            json!({"project":"missing", "device":"Worker"}),
            json!({"device":"missing"}),
        ] {
            let error = tools.call("create_chat", args).await.unwrap_err();
            assert!(world.writes.lock().unwrap().is_empty(), "{error}");
        }
        let error = tools
            .call("create_chat", json!({"project":"/repo/coral"}))
            .await
            .unwrap_err();
        for candidate in ["space-1", "space-remote", "dev-local", "dev-remote"] {
            assert!(error.contains(candidate), "{error}");
        }
        for project in ["coral", "/repo/coral", "space-remote"] {
            let created = tools
                .call("create_chat", json!({"project":project,"device":"Worker"}))
                .await
                .unwrap();
            assert_eq!(created["deviceId"], "dev-remote");
            assert_eq!(created["project"]["id"], "space-remote");
            assert_eq!(created["harness"], "codex");
        }
        let created = tools
            .call("create_chat", json!({"project":"unique"}))
            .await
            .unwrap();
        assert_eq!(created["deviceId"], "dev-remote");
        let created = tools
            .call("create_chat", json!({"device":"dev-remote"}))
            .await
            .unwrap();
        assert!(created["project"].is_null());
        assert_eq!(created["deviceId"], "dev-remote");
        let created = tools.call("create_chat", json!({})).await.unwrap();
        assert_eq!(created["deviceId"], "dev-local");
    }

    #[tokio::test]
    async fn discovery_and_creation_use_the_selected_hosts_catalogs() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        assert_eq!(
            tools.call("list_projects", json!({})).await.unwrap()["projects"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let projects = tools
            .call("list_projects", json!({"device":"Worker"}))
            .await
            .unwrap();
        assert_eq!(projects["projects"].as_array().unwrap().len(), 2);
        assert!(
            projects["projects"]
                .as_array()
                .unwrap()
                .iter()
                .all(|p| p["deviceId"] == "dev-remote")
        );
        assert_eq!(
            tools.call("list_harnesses", json!({})).await.unwrap()["harnesses"][0]["id"],
            "claude-code"
        );
        assert_eq!(
            tools
                .call("list_harnesses", json!({"device":"Worker"}))
                .await
                .unwrap()["harnesses"][0]["id"],
            "codex"
        );
        assert_eq!(
            tools
                .call("list_models", json!({"harness":"codex", "device":"Worker"}))
                .await
                .unwrap()["models"][0]["id"],
            "remote-model"
        );
        assert_eq!(
            tools
                .call("list_models", json!({"harness":"claude-code"}))
                .await
                .unwrap()["models"][0]["id"],
            "opus"
        );
        for args in [
            json!({"device":"Worker", "harness":"claude-code"}),
            json!({"device":"Worker", "harness":"cursor"}),
            json!({"device":"Laptop", "harness":"codex"}),
            json!({"device":"Laptop", "harness":"mock"}),
            json!({"device":"Worker", "harness":"codex", "model":"opus"}),
        ] {
            assert!(tools.call("create_chat", args).await.is_err());
            assert!(world.writes.lock().unwrap().is_empty());
        }
        let created = tools
            .call(
                "create_chat",
                json!({"device":"Worker", "harness":"codex", "model":"remote-model"}),
            )
            .await
            .unwrap();
        assert_eq!(created["harness"], "codex");
        assert_eq!(created["model"], "remote-model");
        for method in [methods::LIST_HARNESSES, methods::LIST_MODELS] {
            let broken = Arc::new(World {
                catalog_error: Some(method),
                ..Default::default()
            });
            let tools = self::tools(broken.clone(), Origin::default());
            let error = tools
                .call(
                    "create_chat",
                    json!({"device":"Worker", "model":"remote-model"}),
                )
                .await
                .unwrap_err();
            assert!(
                error.contains("dev-remote") && error.contains("catalog unavailable"),
                "{error}"
            );
            assert!(broken.writes.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn remote_send_selects_the_remote_default_harness() {
        let world = Arc::new(World {
            beta_remote: true,
            ..Default::default()
        });
        let tools = tools(world.clone(), Origin::default());
        tools
            .call("send_message", json!({"chat":"Beta", "text":"go"}))
            .await
            .unwrap();
        assert_eq!(
            world.reads.lock().unwrap().last().unwrap().1["targetDeviceId"],
            "dev-remote"
        );
        assert_eq!(
            world.writes.lock().unwrap().last().unwrap().1["command"]["request"]["harness"],
            "codex"
        );
    }

    #[tokio::test]
    async fn mixed_batch_preserves_order_and_errors_per_request() {
        let world = Arc::new(World::default());
        let tools = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: None,
            },
        );
        let result = tools
            .call(
                "create_chats",
                json!({"requests":[
                    {"kind":"chat", "device":"Worker", "project":"coral"},
                    {"kind":"chat", "parent":"Alpha"},
                    {"kind":"side", "project":"space-1"},
                    {"kind":"bogus"}
                ]}),
            )
            .await
            .unwrap();
        let results = &result["results"];
        assert_eq!(results[0]["result"]["kind"], "chat");
        assert_eq!(results[0]["result"]["deviceId"], "dev-remote");
        assert_eq!(results[1]["isError"], true);
        assert_eq!(results[2]["result"]["kind"], "side");
        assert_eq!(results[2]["result"]["parentChatId"], "chat-alpha-1");
        assert_eq!(results[3]["isError"], true);
        for i in 0..4 {
            assert_eq!(results[i]["index"], i);
        }
        assert_eq!(world.writes.lock().unwrap().len(), 2);
    }

    /// Sessions and transcripts are independently delivered. The command reply
    /// is deliberately slow, so the assistant starts before QueueCommand returns.
    struct DelayedTurn {
        world: World,
        sent: Mutex<Option<(i64, Instant, String)>>,
        reply_delay: Duration,
        never_reply: bool,
        /// Host clock offset: a remote engine stamps createdAt on its own clock.
        host_skew_millis: i64,
    }

    #[async_trait]
    impl RpcService for DelayedTurn {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::WATCH_CHATS => {
                    let reply = self.world.handle(method, params).await?;
                    let RpcReply::Stream(mut rows) = reply else {
                        unreachable!()
                    };
                    let mut rows = rows.next().await.unwrap();
                    if let Some((_, _, chat)) = self.sent.lock().unwrap().as_ref()
                        && chat != "chat-beta-2"
                    {
                        rows.as_array_mut().unwrap().push(json!({
                            "id": chat, "deviceId":"dev-remote", "archived":false,
                            "createdAt":chrono::Utc::now(), "config":{"harness":"codex", "sandbox":"workspace-write"}
                        }));
                    }
                    Ok(stream(rows))
                }
                methods::QUEUE_COMMAND => {
                    let reply = self.world.handle(method, params.clone()).await?;
                    *self.sent.lock().unwrap() = Some((
                        now_millis(),
                        Instant::now(),
                        params["chatId"].as_str().unwrap().into(),
                    ));
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    Ok(reply)
                }
                methods::WATCH_SESSIONS => {
                    let sent = self.sent.lock().unwrap().clone();
                    let Some((_, _, chat)) = sent else {
                        return Ok(stream(json!([])));
                    };
                    Ok(RpcReply::Stream(
                        futures::stream::once(async { json!([]) })
                            .chain(futures::stream::once(async move {
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                json!([{"chatId":chat, "deviceId":"dev-remote", "status":"idle",
                                "updatedAt":chrono::Utc::now(), "lastCompletedTurn":"new-turn"}])
                            }))
                            .boxed(),
                    ))
                }
                methods::WATCH_DOC_MESSAGES => {
                    let sent = self.sent.lock().unwrap().clone();
                    // Only the existing chat has history. Its previous reply
                    // shares the send's timestamp, so only its id tells them apart.
                    let mut messages = json!([]);
                    if params["chatId"] == "chat-beta-2" {
                        let created_at = sent.as_ref().map_or_else(now_millis, |(t, _, _)| *t);
                        messages.as_array_mut().unwrap().push(json!({
                            "id":"previous-reply", "role":"assistant", "createdAt":created_at,
                            "deviceId":"dev-remote", "status":"complete", "parts":[{"kind":"text", "id":"t", "text":"old reply"}]
                        }));
                    }
                    if let Some((timestamp, started, _)) = sent
                        && started.elapsed() >= self.reply_delay
                        && !self.never_reply
                    {
                        messages.as_array_mut().unwrap().push(json!({
                            "id":"new-reply", "role":"assistant", "createdAt":timestamp + self.host_skew_millis,
                            "deviceId":"dev-remote", "status":"complete", "parts":[{"kind":"text", "id":"t", "text":"new reply"}]
                        }));
                    }
                    Ok(stream(json!({"reset":messages})))
                }
                _ => self.world.handle(method, params).await,
            }
        }
    }

    #[tokio::test]
    async fn wait_allows_a_missing_session_and_a_late_remote_transcript() {
        for create in [true, false] {
            let service = Arc::new(DelayedTurn {
                world: World {
                    beta_remote: true,
                    ..Default::default()
                },
                sent: Mutex::new(None),
                reply_delay: Duration::from_millis(450),
                never_reply: false,
                host_skew_millis: 0,
            });
            let tools = Tools::new(Arc::new(Halterio::with_client(
                memory_client(service),
                Origin::default(),
            )));
            let (name, args) = if create {
                (
                    "create_chat",
                    json!({"kind":"chat", "device":"Worker", "prompt":"go", "wait":true, "timeout_secs":2}),
                )
            } else {
                (
                    "send_message",
                    json!({"chat":"Beta", "text":"go", "wait":true, "timeout_secs":2}),
                )
            };
            let result = tools.call(name, args).await.unwrap();
            assert_eq!(result["turn"]["outcome"], "completed", "{result}");
            assert_eq!(
                result["turn"]["replies"].as_array().unwrap().len(),
                1,
                "{result}"
            );
            assert_eq!(result["turn"]["replies"][0]["text"], "new reply");
        }
    }

    #[tokio::test]
    async fn standalone_wait_after_nonblocking_send_keeps_the_send_baseline() {
        for create in [true, false] {
            let service = Arc::new(DelayedTurn {
                world: World {
                    beta_remote: true,
                    ..Default::default()
                },
                sent: Mutex::new(None),
                reply_delay: Duration::from_millis(450),
                never_reply: false,
                host_skew_millis: 0,
            });
            let tools = Tools::new(Arc::new(Halterio::with_client(
                memory_client(service),
                Origin::default(),
            )));
            let sent = if create {
                tools
                    .call(
                        "create_chat",
                        json!({"kind":"chat", "device":"Worker", "prompt":"go", "wait":false}),
                    )
                    .await
                    .unwrap()
            } else {
                tools
                    .call(
                        "send_message",
                        json!({"chat":"Beta", "text":"go", "wait":false}),
                    )
                    .await
                    .unwrap()
            };
            let result = tools
                .call(
                    "wait_for_turn",
                    json!({"chat":sent["chatId"], "timeout_secs":2}),
                )
                .await
                .unwrap();
            assert_eq!(result["turn"]["outcome"], "completed", "{result}");
            assert_eq!(result["turn"]["replies"].as_array().unwrap().len(), 1);
            assert_eq!(result["turn"]["replies"][0]["text"], "new reply");
        }
    }

    /// A remote host stamps replies on its own clock. One running behind the
    /// caller must not hide the reply to this send.
    #[tokio::test]
    async fn wait_returns_the_reply_from_a_host_whose_clock_is_behind() {
        for create in [true, false] {
            let service = Arc::new(DelayedTurn {
                world: World {
                    beta_remote: true,
                    ..Default::default()
                },
                sent: Mutex::new(None),
                reply_delay: Duration::from_millis(100),
                never_reply: false,
                host_skew_millis: -30_000,
            });
            let tools = Tools::new(Arc::new(Halterio::with_client(
                memory_client(service),
                Origin::default(),
            )));
            let (name, args) = if create {
                (
                    "create_chat",
                    json!({"kind":"chat", "device":"Worker", "prompt":"go", "wait":true, "timeout_secs":2}),
                )
            } else {
                (
                    "send_message",
                    json!({"chat":"Beta", "text":"go", "wait":true, "timeout_secs":2}),
                )
            };
            let result = tools.call(name, args).await.unwrap();
            assert_eq!(result["turn"]["outcome"], "completed", "{result}");
            let replies = result["turn"]["replies"].as_array().unwrap();
            assert!(replies.iter().any(|r| r["text"] == "new reply"), "{result}");
        }
    }

    #[tokio::test]
    async fn completed_session_without_new_transcript_times_out_without_old_reply() {
        let service = Arc::new(DelayedTurn {
            world: World {
                beta_remote: true,
                ..Default::default()
            },
            sent: Mutex::new(None),
            reply_delay: Duration::ZERO,
            never_reply: true,
            host_skew_millis: 0,
        });
        let tools = Tools::new(Arc::new(Halterio::with_client(
            memory_client(service),
            Origin::default(),
        )));
        let result = tools
            .call(
                "send_message",
                json!({"chat":"Beta", "text":"go", "wait":true, "timeout_secs":1}),
            )
            .await
            .unwrap();
        assert_eq!(result["turn"]["outcome"], "timedOut");
        assert_eq!(result["turn"]["replies"], json!([]));
    }

    #[tokio::test]
    async fn remote_replies_do_not_require_synchronized_clocks() {
        for host_skew_millis in [-1_000, 1_000] {
            for wait in [true, false] {
                let service = Arc::new(DelayedTurn {
                    world: World {
                        beta_remote: true,
                        ..Default::default()
                    },
                    sent: Mutex::new(None),
                    reply_delay: Duration::from_millis(450),
                    never_reply: false,
                    host_skew_millis,
                });
                let tools = Tools::new(Arc::new(Halterio::with_client(
                    memory_client(service),
                    Origin::default(),
                )));
                let sent = tools
                    .call(
                        "send_message",
                        json!({
                            "chat":"Beta", "text":"go", "wait":wait, "timeout_secs":2
                        }),
                    )
                    .await
                    .unwrap();
                let result = if wait {
                    sent
                } else {
                    tools
                        .call(
                            "wait_for_turn",
                            json!({
                                "chat":sent["chatId"], "timeout_secs":2
                            }),
                        )
                        .await
                        .unwrap()
                };
                assert_eq!(
                    result["turn"]["outcome"], "completed",
                    "offset={host_skew_millis}, wait={wait}: {result}"
                );
                assert_eq!(
                    result["turn"]["replies"].as_array().unwrap().len(),
                    1,
                    "{result}"
                );
                assert_eq!(result["turn"]["replies"][0]["id"], "new-reply");
            }
        }
    }

    #[tokio::test]
    async fn initialize_and_list_over_jsonrpc() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let init = crate::jsonrpc::handle_request(
            &tools,
            json!(1),
            "initialize",
            json!({ "protocolVersion": "2025-03-26" }),
        )
        .await;
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "halterio");
        let list =
            crate::jsonrpc::handle_request(&tools, json!(2), "tools/list", Value::Null).await;
        assert!(list["result"]["tools"].as_array().unwrap().len() >= 10);
        let bad = crate::jsonrpc::handle_request(
            &tools,
            json!(3),
            "tools/call",
            json!({ "name": "nope" }),
        )
        .await;
        assert_eq!(bad["error"]["code"], -32602);
        let whoami = crate::jsonrpc::handle_request(
            &tools,
            json!(4),
            "tools/call",
            json!({ "name": "whoami" }),
        )
        .await;
        assert_eq!(whoami["result"]["isError"], false);
        assert_eq!(
            whoami["result"]["structuredContent"]["localDeviceId"],
            "dev-local"
        );
    }

    /// Codex shows the model only `structuredContent` when a result has it,
    /// so an image (or text meant to be read as is) must not sit beside one.
    #[tokio::test]
    async fn image_results_carry_no_structured_content() {
        let world = Arc::new(World::default());
        let tools = tools(
            world,
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
            },
        );
        let call = |id: i64, name: &str, arguments: Value| {
            crate::jsonrpc::handle_request(
                &tools,
                json!(id),
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
        };
        call(1, "design_open", json!({ "path": "designs/a.html" })).await;
        let shot = call(2, "design_screenshot", json!({})).await;
        let result = &shot["result"];
        assert_eq!(result["isError"], false, "{shot}");
        let content = result["content"].as_array().unwrap();
        assert!(content.iter().any(|block| block["type"] == "image"), "{shot}");
        assert!(result.get("structuredContent").is_none(), "{shot}");
    }

    // ---- orchestration (O1, O2) ---------------------------------------------

    fn queued_runs(world: &World) -> Vec<Value> {
        world
            .writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, params)| {
                method == methods::QUEUE_COMMAND && params["command"]["kind"] == "run"
            })
            .map(|(_, params)| params["command"]["request"].clone())
            .collect()
    }

    #[tokio::test]
    async fn a_worktree_child_sends_the_spec_with_its_first_run() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        let created = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "prompt": "fix it", "worktree": true }),
            )
            .await
            .unwrap();
        assert_eq!(created["worktree"]["base"], "HEAD");
        let created = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "prompt": "fix it", "worktree": { "base": " release/1 " } }),
            )
            .await
            .unwrap();
        assert_eq!(created["worktree"]["base"], "release/1");
        // false, and an object without a base, behave as documented.
        tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "prompt": "fix it", "worktree": false }),
            )
            .await
            .unwrap();
        tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "prompt": "fix it", "worktree": {} }),
            )
            .await
            .unwrap();

        let runs = queued_runs(&world);
        assert_eq!(runs.len(), 4);
        assert_eq!(
            runs[0]["worktree"],
            json!({ "repoPath": "/repo/coral", "base": "HEAD", "spaceId": "space-1" })
        );
        // The run starts in the project folder; the host swaps in the worktree.
        assert_eq!(runs[0]["cwd"], "/repo/coral");
        assert_eq!(runs[1]["worktree"]["base"], "release/1");
        assert!(runs[2].get("worktree").is_none_or(Value::is_null), "{}", runs[2]);
        assert_eq!(runs[3]["worktree"]["base"], "HEAD");
        // The chat row isn't given a branch label: the host stamps the real one.
        let writes = world.writes.lock().unwrap();
        let create = writes
            .iter()
            .find(|(method, params)| method == methods::MUTATE && params["op"] == "createChat")
            .unwrap();
        assert!(create.1.get("branch").is_none() && create.1.get("cwd").is_none());
    }

    #[tokio::test]
    async fn a_follow_up_before_the_worktree_exists_asks_for_it_again() {
        let world = Arc::new(World::default());
        let tools = tools(world.clone(), Origin::default());
        let created = tools
            .call(
                "create_chat",
                json!({ "project": "space-1", "prompt": "start", "worktree": { "base": "dev" } }),
            )
            .await
            .unwrap();
        let id = created["chatId"].as_str().unwrap().to_owned();
        // The stub's chat list never has the new chat, like a send that beats
        // its row to WatchChats; the host hasn't stamped a branch either.
        tools
            .call("send_message", json!({ "chat": id, "text": "and then", "mode": "run" }))
            .await
            .unwrap();
        tools
            .call("send_message", json!({ "chat": "Alpha", "text": "unrelated", "mode": "run" }))
            .await
            .unwrap();
        let runs = queued_runs(&world);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[1]["worktree"], runs[0]["worktree"]);
        assert_eq!(runs[1]["worktree"]["base"], "dev");
        assert!(runs[2].get("worktree").is_none_or(Value::is_null), "{}", runs[2]);
    }

    fn parent_wake_writes(world: &World) -> Vec<Value> {
        world
            .writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method == methods::PARENT_WAKE)
            .map(|(_, params)| params.clone())
            .collect()
    }

    #[tokio::test]
    async fn a_parents_wait_marks_its_childs_result_seen() {
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            ..World::default()
        });
        let parent = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
            },
        );
        parent
            .call("wait_for_turn", json!({ "chat": "Beta", "timeout_secs": 5 }))
            .await
            .unwrap();
        assert_eq!(
            parent_wake_writes(&world),
            [json!({ "op": "seen", "chatId": "chat-beta-2", "finishedAt": null, "by": "chat-alpha-1" })]
        );
        // Someone else's wait isn't the parent seeing it.
        let outside = tools(world.clone(), Origin::default());
        outside
            .call("wait_for_chats", json!({ "chats": ["Beta"] }))
            .await
            .unwrap();
        assert_eq!(parent_wake_writes(&world).len(), 1);
    }

    #[tokio::test]
    async fn report_false_opts_a_side_chat_out() {
        let world = Arc::new(World::default());
        let parent = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
            },
        );
        let created = parent
            .call("create_chat", json!({ "project": "space-1", "report": false }))
            .await
            .unwrap();
        assert_eq!(
            parent_wake_writes(&world),
            [json!({ "op": "report", "chatId": created["chatId"], "report": false })]
        );
        // A standalone chat has no parent to report to.
        parent
            .call("create_chat", json!({ "kind": "chat", "project": "space-1", "report": false }))
            .await
            .unwrap();
        assert_eq!(parent_wake_writes(&world).len(), 1);
    }

    #[tokio::test]
    async fn a_worktree_request_is_refused_before_any_write() {
        let world = Arc::new(World {
            extra_spaces: vec![json!({
                "id": "space-plain", "deviceId": "dev-local", "path": "/notes",
                "gitDetected": false, "createdAt": "2026-09-01T00:00:00Z"
            })],
            ..World::default()
        });
        let tools = tools(world.clone(), Origin::default());
        for (args, expected) in [
            (json!({ "project": "space-1", "worktree": true }), "needs a prompt"),
            (json!({ "project": "space-1", "prompt": "x", "worktree": true, "cwd": "/repo/wt" }), "cwd"),
            (json!({ "project": "space-1", "prompt": "x", "worktree": true, "branch": "b" }), "branch"),
            (json!({ "prompt": "x", "worktree": true }), "needs a project"),
            (json!({ "project": "space-plain", "prompt": "x", "worktree": true }), "isn't a git repository"),
            (json!({ "project": "space-1", "prompt": "x", "worktree": { "base": "--upload-pack=sh" } }), "isn't a branch"),
            (json!({ "project": "space-1", "prompt": "x", "worktree": { "base": "a b" } }), "isn't a branch"),
            (json!({ "project": "space-1", "prompt": "x", "worktree": "yes" }), "invalid arguments"),
        ] {
            let error = tools.call("create_chat", args.clone()).await.unwrap_err();
            assert!(error.contains(expected), "{args}: {error}");
        }
        assert_eq!(world.writes.lock().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn wait_for_chats_any_returns_what_settled_and_names_the_rest() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        // Sent on this connection, and the stub never runs it: it stays pending.
        let created = tools
            .call("create_chat", json!({ "project": "space-1", "prompt": "go" }))
            .await
            .unwrap();
        let running = created["chatId"].as_str().unwrap().to_owned();
        let started = std::time::Instant::now();
        let waited = tools
            .call(
                "wait_for_chats",
                json!({ "chats": [running, "Alpha", "chat-alpha-1"], "timeout_secs": 30 }),
            )
            .await
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        assert_eq!(waited["until"], "any");
        assert_eq!(waited["timedOut"], false);
        // Alpha once, though it was named twice.
        let settled = waited["settled"].as_array().unwrap();
        assert_eq!(settled.len(), 1, "{waited}");
        assert_eq!(settled[0]["chatId"], "chat-alpha-1");
        assert_eq!(settled[0]["turn"]["outcome"], "completed");
        assert_eq!(settled[0]["turn"]["replies"][0]["text"], "hello back");
        assert_eq!(waited["pending"], json!([running]));
    }

    #[tokio::test]
    async fn wait_for_chats_all_runs_to_the_deadline() {
        let world = Arc::new(World::default());
        let tools = tools(world, Origin::default());
        let created = tools
            .call("create_chat", json!({ "project": "space-1", "prompt": "go" }))
            .await
            .unwrap();
        let running = created["chatId"].as_str().unwrap().to_owned();
        let waited = tools
            .call(
                "wait_for_chats",
                json!({ "chats": ["Alpha", running], "until": "all", "timeout_secs": 1 }),
            )
            .await
            .unwrap();
        assert_eq!(waited["timedOut"], true);
        assert_eq!(waited["settled"][0]["chatId"], "chat-alpha-1");
        assert_eq!(waited["pending"], json!([running]));

        // Only idle chats: all of them come back at once.
        let waited = tools
            .call("wait_for_chats", json!({ "chats": ["Alpha", "Beta"], "until": "all" }))
            .await
            .unwrap();
        assert_eq!(waited["timedOut"], false);
        assert_eq!(waited["settled"].as_array().unwrap().len(), 2);
        assert_eq!(waited["pending"], json!([]));
    }

    #[tokio::test]
    async fn a_rejected_first_run_settles_every_wait_at_once() {
        let world = Arc::new(World {
            command_rejected: Some("git: invalid reference: no-such-ref"),
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        let started = std::time::Instant::now();
        let create = |wait: bool| {
            json!({
                "project": "space-1", "prompt": "go",
                "worktree": { "base": "no-such-ref" }, "wait": wait, "timeout_secs": 60,
            })
        };
        let rejected = |turn: &Value| {
            assert_eq!(turn["outcome"], "rejected", "{turn}");
            assert_eq!(turn["timedOut"], false, "{turn}");
            assert_eq!(
                turn["reason"], "git: invalid reference: no-such-ref",
                "{turn}"
            );
        };

        let created = parent.call("create_chat", create(true)).await.unwrap();
        rejected(&created["turn"]);
        let child = created["chatId"].as_str().unwrap().to_owned();

        let waited = parent
            .call(
                "wait_for_turn",
                json!({ "chat": child, "timeout_secs": 60 }),
            )
            .await
            .unwrap();
        rejected(&waited["turn"]);

        let other = parent.call("create_chat", create(false)).await.unwrap();
        let other = other["chatId"].as_str().unwrap().to_owned();
        for until in ["any", "all"] {
            let waited = parent
                .call(
                    "wait_for_chats",
                    json!({ "chats": [child, other], "until": until, "timeout_secs": 60 }),
                )
                .await
                .unwrap();
            assert_eq!(waited["timedOut"], false, "{waited}");
            assert_eq!(waited["pending"], json!([]), "{waited}");
            let settled = waited["settled"].as_array().unwrap();
            assert_eq!(settled.len(), 2, "{waited}");
            for entry in settled {
                rejected(&entry["turn"]);
            }
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );

        // The parent saw it, so the engine doesn't report it as well.
        let seen: Vec<Value> = world
            .writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, params)| method == methods::PARENT_WAKE && params["op"] == "seen")
            .map(|(_, params)| params.clone())
            .collect();
        assert!(!seen.is_empty());
        assert!(seen.iter().all(|p| p["rejected"] == "cmd-1"), "{seen:?}");

        // A retry still asks for the worktree, not the project checkout.
        parent
            .call("send_message", json!({ "chat": child, "text": "again" }))
            .await
            .unwrap();
        let runs: Vec<Value> = world
            .writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p)| m == methods::QUEUE_COMMAND && p["command"]["kind"] == "run")
            .map(|(_, p)| p["command"]["request"].clone())
            .collect();
        assert_eq!(runs.last().unwrap()["worktree"]["base"], "no-such-ref");
    }

    #[tokio::test]
    async fn wait_for_chats_checks_its_arguments() {
        let world = Arc::new(World::default());
        let inside = tools(
            world.clone(),
            Origin {
                chat_id: Some("chat-alpha-1".into()),
                device_id: Some("dev-local".into()),
            },
        );
        for (args, expected) in [
            (json!({ "chats": [] }), "between 1 and"),
            (json!({ "chats": vec!["Beta"; MAX_BATCH + 1] }), "between 1 and"),
            (json!({ "chats": ["Beta"], "until": "first" }), "unknown until"),
            (json!({ "chats": ["Beta", "Alpha"] }), "your own chat"),
            (json!({ "chats": ["nope"] }), "no chat matches"),
        ] {
            let error = inside.call("wait_for_chats", args.clone()).await.unwrap_err();
            assert!(error.contains(expected), "{args}: {error}");
        }
    }

    // ---- O5: report_result -----------------------------------------------

    fn side_chat(world: Arc<World>) -> Tools {
        tools(world, origin("chat-beta-2")).with_parent("chat-alpha-1")
    }

    fn side_reports(world: &World) -> Vec<Value> {
        world
            .writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method == methods::REPORT_SIDE_CHAT_RESULT)
            .map(|(_, params)| params.clone())
            .collect()
    }

    /// Claude Code keeps the first 4,096 characters of a stdio server's
    /// instructions. Everything about delegating, and a side chat's
    /// preface, must fall inside that.
    /// Claude Code shows a loaded tool's description up to 16,384 characters
    /// (4,096 while deferred), so a longer one loses its end: for
    /// `show_visual`, the style rules.
    #[test]
    fn every_tool_description_fits_claude_codes_loaded_cut() {
        const LOADED_CUT: usize = 16_384;
        for tool in super::catalog() {
            let len = tool.description.chars().count();
            assert!(len <= LOADED_CUT, "{} is {len} characters", tool.name);
        }
    }

    #[tokio::test]
    async fn the_lead_fits_code_modes_cut_and_comes_first() {
        // Codex's code mode shows the first 250 characters up front.
        assert!(LEAD.chars().count() <= 250, "{}", LEAD.chars().count());
        let world = Arc::new(World::default());
        let side = side_chat(world.clone());
        for tools in [tools(world, origin("chat-alpha-1")), side] {
            assert!(tools.instructions(crate::jsonrpc::INSTRUCTIONS).starts_with(LEAD));
        }
    }

    #[tokio::test]
    async fn delegation_guidance_fits_claude_codes_instruction_cut() {
        const CUT: usize = 4096;
        let kept_until = |text: &str, marker: &str| {
            let at = text.find(marker).unwrap_or_else(|| panic!("no {marker:?}"));
            text[..at].chars().count()
        };
        let world = Arc::new(World::default());
        // Windows hosts read one more paragraph, after the rest.
        for (windows, sandbox) in [(false, false), (true, false), (false, true), (true, true)] {
            let top = tools(world.clone(), origin("chat-alpha-1")).instructions_on(
                crate::jsonrpc::INSTRUCTIONS,
                windows,
                sandbox,
            );
            // A session with a Cloud sandbox reads one more line first, which
            // costs the end of the visuals paragraph (the customization
            // hint): it keeps delegation, Mesh and when to show a visual.
            let last_kept = if sandbox {
                " To change Halterio's own window instead"
            } else {
                "\n\nPrefer `show_visual`"
            };
            assert!(
                kept_until(&top, last_kept) <= CUT,
                "a top-level chat keeps delegation, Mesh and visuals (windows: {windows}, sandbox: {sandbox})"
            );
            let side = side_chat(world.clone()).instructions_on(
                crate::jsonrpc::INSTRUCTIONS,
                windows,
                sandbox,
            );
            assert!(side[LEAD.len()..].starts_with("You are a side chat"));
            assert!(
                kept_until(&side, "\n\nWhen a chart") <= CUT,
                "a side chat keeps its preface, delegation and Mesh (windows: {windows}, sandbox: {sandbox})"
            );
        }
    }

    /// Claude Code lists MCP tools by name only, so the instructions are
    /// where an agent learns that "a sandbox" is `sandbox_run` and not some
    /// other sandbox skill on the computer.
    #[tokio::test]
    async fn a_session_with_a_sandbox_is_told_which_sandbox_to_use() {
        let world = Arc::new(World::default());
        let top = tools(world.clone(), origin("chat-alpha-1"));
        let with = top.instructions_with_sandbox(crate::jsonrpc::INSTRUCTIONS, true);
        let note = crate::cloud_sandbox::INSTRUCTIONS;
        assert!(with[LEAD.len()..].starts_with(note), "{with}");
        assert!(note.contains("`sandbox_run`"));
        assert!(note.contains("unless the user names it"));
        assert!(!top.instructions(crate::jsonrpc::INSTRUCTIONS).contains(note));
        assert!(
            !top.instructions_with_sandbox(crate::jsonrpc::INSTRUCTIONS, false).contains("sandbox_run")
        );
        // A side chat's instructions are full already; its parent names the tools.
        let side = side_chat(world).instructions_with_sandbox(crate::jsonrpc::INSTRUCTIONS, true);
        assert!(side[LEAD.len()..].starts_with("You are a side chat"));
        assert!(!side.contains(note));
    }

    #[tokio::test]
    async fn windows_agents_learn_to_start_programs_without_a_console_window() {
        let world = Arc::new(World::default());
        for tools in [tools(world.clone(), origin("chat-alpha-1")), side_chat(world)] {
            let windows = tools.instructions_on(crate::jsonrpc::INSTRUCTIONS, true, false);
            assert!(windows.ends_with("for its log."), "{windows}");
            assert!(windows.contains("`terminal_run`"), "{windows}");
            assert!(windows.contains(crate::jsonrpc::INSTRUCTIONS));
            let elsewhere = tools.instructions_on(crate::jsonrpc::INSTRUCTIONS, false, false);
            assert!(!elsewhere.contains("-NoNewWindow"));
            assert!(!elsewhere.contains("terminal_run"));
        }
    }

    #[tokio::test]
    async fn report_result_is_offered_to_side_chats_only() {
        let world = Arc::new(World::default());
        let report = |tools: &Tools| {
            tools
                .list()
                .into_iter()
                .filter(|t| t.name == "report_result")
                .collect::<Vec<_>>()
        };
        let top = tools(world.clone(), origin("chat-alpha-1"));
        assert!(report(&top).is_empty(), "a top-level chat has nobody to report to");
        assert!(!top.instructions("base").contains("report_result"));
        let side = side_chat(world.clone());
        let offered = report(&side);
        assert_eq!(offered.len(), 1, "one report_result, not the automation's too");
        assert_eq!(
            offered[0].input_schema["properties"]["status"]["enum"],
            json!(["done", "blocked", "failed"])
        );
        assert!(offered[0].input_schema["properties"]["artifacts"].is_object());
        let instructions = side.instructions_on("base", false, false);
        assert!(
            instructions[LEAD.len()..].starts_with("You are a side chat"),
            "right after the lead, inside Claude Code's 4,096-character cut"
        );
        assert!(instructions.ends_with("\n\nbase"));
        // Not speaking for a chat at all: nothing to report from.
        let outside = tools(world, Origin::default()).with_parent("chat-alpha-1");
        assert!(report(&outside).is_empty());
    }

    #[tokio::test]
    async fn goal_update_is_offered_to_top_level_chats_and_reports_on_their_own_goal() {
        let world = Arc::new(World::default());
        let offered = |tools: &Tools| tools.list().iter().any(|t| t.name == "goal_update");
        let top = tools(world.clone(), origin("chat-alpha-1"));
        assert!(offered(&top));
        assert!(!offered(&side_chat(world.clone())), "side chats can't have goals");
        assert!(!offered(&tools(world.clone(), Origin::default())));
        assert!(
            !top.instructions(crate::jsonrpc::INSTRUCTIONS).contains("goal_update"),
            "the instructions are past Claude Code's cut already"
        );

        let reply = top
            .call("goal_update", json!({ "status": "achieved", "summary": "All green." }))
            .await
            .unwrap();
        assert_eq!(reply["status"], "achieved");
        top.call("goal_update", json!({ "status": "blocked", "summary": "Need a token." }))
            .await
            .unwrap();
        let sent: Vec<Value> = world
            .writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method == methods::GOAL)
            .map(|(_, params)| params.clone())
            .collect();
        assert_eq!(
            sent,
            [
                json!({ "chatId": "chat-alpha-1", "action":
                    { "kind": "report", "status": "achieved", "summary": "All green." } }),
                json!({ "chatId": "chat-alpha-1", "action":
                    { "kind": "report", "status": "blocked", "summary": "Need a token." } }),
            ]
        );
        let error = top
            .call("goal_update", json!({ "status": "done", "summary": "x" }))
            .await
            .unwrap_err();
        assert!(error.contains("achieved"), "{error}");
        assert!(
            side_chat(world)
                .call("goal_update", json!({ "status": "achieved", "summary": "x" }))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_side_chat_reports_a_checked_result() {
        let world = Arc::new(World::default());
        let side = side_chat(world.clone());
        let recorded = side
            .call(
                "report_result",
                json!({
                    "status": "done",
                    "summary": "  Wrote notes.txt.  ",
                    "artifacts": { "branch": "halterio/beta", "files": ["notes.txt", " "], "prUrl": "" }
                }),
            )
            .await
            .unwrap();
        assert_eq!(recorded["recorded"], true);
        assert_eq!(recorded["parentChatId"], "chat-alpha-1");
        assert_eq!(
            side_reports(&world),
            [json!({
                "chatId": "chat-beta-2",
                "status": "done",
                "summary": "Wrote notes.txt.",
                "artifacts": { "branch": "halterio/beta", "files": ["notes.txt"] }
            })]
        );
        for (args, expected) in [
            (json!({ "status": "no_action", "summary": "x" }), "done, blocked or failed"),
            (json!({ "status": "done", "summary": " " }), "empty"),
            (json!({ "status": "done", "summary": "x".repeat(2049) }), "2048"),
            (json!({ "status": "done", "summary": "x", "artifacts": { "prUrl": "file:///etc" } }), "prUrl"),
            (json!({ "summary": "x" }), "invalid arguments"),
        ] {
            let error = side.call("report_result", args.clone()).await.unwrap_err();
            assert!(error.contains(expected), "{args}: {error}");
        }
        assert_eq!(side_reports(&world).len(), 1, "refusals write nothing");
        // A top-level chat's report_result is the automation one, which
        // refuses a chat that isn't a run; nothing reaches the side path.
        let top = tools(world.clone(), origin("chat-alpha-1"));
        assert!(
            top.call("report_result", json!({ "status": "done", "summary": "x" }))
                .await
                .is_err()
        );
        assert_eq!(side_reports(&world).len(), 1);
    }

    #[tokio::test]
    async fn the_parent_reads_the_result_in_get_chat_and_its_waits() {
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            reported: true,
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        let chat = parent.call("get_chat", json!({ "chat": "Beta" })).await.unwrap();
        assert_eq!(chat["result"]["status"], "done");
        assert_eq!(chat["result"]["summary"], "Wrote notes.txt.");
        assert_eq!(chat["result"]["artifacts"]["branch"], "halterio/beta");
        assert_eq!(chat["result"]["current"], true);
        let waited = parent
            .call("wait_for_turn", json!({ "chat": "Beta", "timeout_secs": 5 }))
            .await
            .unwrap();
        assert_eq!(waited["turn"]["result"]["summary"], "Wrote notes.txt.");
        assert_eq!(waited["turn"]["replies"][0]["text"], "hello back");
        let waited = parent
            .call("wait_for_chats", json!({ "chats": ["Beta"] }))
            .await
            .unwrap();
        assert_eq!(waited["settled"][0]["turn"]["result"]["artifacts"]["files"][0], "notes.txt");
        let read = parent.call("read_chat", json!({ "chat": "Beta" })).await.unwrap();
        assert_eq!(read["messages"][2]["result"]["status"], "done");
        // Without a report the parent has the reply alone, as before.
        let plain = Arc::new(World::default());
        let parent = tools(plain, origin("chat-alpha-1"));
        let chat = parent.call("get_chat", json!({ "chat": "Beta" })).await.unwrap();
        assert!(chat.get("result").is_none());
        let waited = parent
            .call("wait_for_turn", json!({ "chat": "Beta", "timeout_secs": 5 }))
            .await
            .unwrap();
        assert!(waited["turn"]["result"].is_null());
    }

    #[tokio::test]
    async fn a_leads_brief_carries_its_crew_rules() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("CREW.md"),
            "# Rules for Alpha’s crew\n- Never push.\n",
        )
        .unwrap();
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            ..World::default()
        });
        let lead = tools(world.clone(), origin("chat-alpha-1")).with_hive_home(home.path());
        lead.call("send_message", json!({ "chat": "Beta", "text": "Next task", "mode": "run" }))
            .await
            .unwrap();
        lead.call("create_chat", json!({ "kind": "side", "project": "space-1", "prompt": "First task" }))
            .await
            .unwrap();
        // A session of the person's own isn't crew: its prompt stays as written.
        lead.call("create_chat", json!({ "kind": "chat", "project": "space-1", "prompt": "Own task" }))
            .await
            .unwrap();
        let runs = queued_runs(&world);
        for (run, task) in [(&runs[0], "Next task"), (&runs[1], "First task")] {
            let prompt = run["prompt"].as_str().unwrap();
            let (header, body) = prompt.split_once("]\n\n").unwrap();
            assert!(header.starts_with("[Message from Halterio chat Alpha (chat-alp), your parent."), "{prompt}");
            assert!(body.starts_with("Rules for this crew:\n- Never push.\n\nIn your `report_result` summary"), "{prompt}");
            assert!(body.ends_with(&format!("\n\n{task}")), "{prompt}");
            // H15: how to sign a pull request, in the bug's name.
            assert!(body.contains("Opened by Alpha’s crew in Halterio. <!-- halterio-hive -->"), "{prompt}");
        }
        assert_eq!(runs[2]["prompt"], "Own task");

        // Only a lead is offered its files.
        assert!(lead.has("hive_file"));
        assert!(!tools(world.clone(), origin("chat-alpha-1")).has("hive_file"));
        let added = lead
            .call("hive_file", json!({ "file": "crew", "text": "- Drafts only." }))
            .await
            .unwrap();
        assert!(added["content"].as_str().unwrap().ends_with("- Never push.\n- Drafts only.\n"));
        assert!(
            tools(world, origin("chat-alpha-1"))
                .call("hive_file", json!({ "file": "crew" }))
                .await
                .is_err()
        );
    }

    /// H20, H22: only a bug proposes what to measure or asks another bug,
    /// each in its own session's name; the engine's refusal comes back as it
    /// is.
    #[tokio::test]
    async fn a_bug_proposes_an_outcome_and_asks_another_bug() {
        let home = tempfile::tempdir().unwrap();
        let world = Arc::new(World::default());
        let lead = tools(world.clone(), origin("chat-alpha-1")).with_hive_home(home.path());
        let other = tools(world.clone(), origin("chat-alpha-1"));
        for tool in ["propose_outcome", "suggest_goal", "ask_bug"] {
            assert!(lead.has(tool), "{tool}");
            assert!(!other.has(tool), "{tool}");
            assert!(other.call(tool, json!({})).await.is_err(), "{tool}");
        }
        lead.call(
            "propose_outcome",
            json!({ "title": "Flaky failures", "better": "lower", "command": "echo 8" }),
        )
        .await
        .unwrap();
        lead.call("suggest_goal", json!({ "target": 5, "weeklyTurns": 40 }))
            .await
            .unwrap();
        let asked = lead
            .call("ask_bug", json!({ "bug": "API", "message": "Is it frozen?" }))
            .await
            .unwrap();
        assert_eq!(asked["asked"], "API");
        let writes = world.writes.lock().unwrap().clone();
        assert_eq!(writes.len(), 3);
        for (_, params) in &writes {
            assert_eq!(params["chatId"], "chat-alpha-1");
            assert_eq!(params["agentOrigin"]["chatId"], "chat-alpha-1");
        }
        for (method, params) in &writes {
            assert!(halterio_rpc::agent_scope::allowed(method, params), "{method} {params}");
        }
        assert_eq!(writes[0].1["action"]["kind"], "propose");
        assert_eq!(writes[0].1["action"]["proposal"]["command"], "echo 8");
        assert_eq!(
            writes[1].1["action"],
            json!({ "kind": "suggestGoal", "target": 5.0, "weeklyTurns": 40 })
        );
        assert_eq!(writes[2].0, methods::ASK_HIVE_BUG);

        // Refused before it is sent, and by the engine.
        let error = lead
            .call("propose_outcome", json!({ "title": "X", "better": "lower", "command": " " }))
            .await
            .unwrap_err();
        assert_eq!(error, "Say which command measures it.");
        let error = lead
            .call("ask_bug", json!({ "bug": "Nobody", "message": "?" }))
            .await
            .unwrap_err();
        assert!(error.contains("No bug in the Hive is called “Nobody”."), "{error}");
    }

    /// H17: a lead's brief that names a playbook on a line of its own carries
    /// the playbook's text after the rules; a session of the person's own
    /// gets the line as typed.
    #[tokio::test]
    async fn a_leads_brief_carries_the_playbooks_it_names() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("CREW.md"), "# Crew\n- Never push.\n").unwrap();
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            ..World::default()
        });
        let lead = tools(world.clone(), origin("chat-alpha-1")).with_hive_home(home.path());
        lead.call(
            "hive_file",
            json!({ "file": "playbook", "name": "release", "text": "# Release\n- Bump the version.\n- Tag from main." }),
        )
        .await
        .unwrap();
        let listed = lead.call("hive_file", json!({ "file": "playbook" })).await.unwrap();
        assert_eq!(listed["playbooks"][0]["name"], "release");

        lead.call("send_message", json!({ "chat": "Beta", "text": "Playbook: release\nShip 1.2", "mode": "run" }))
            .await
            .unwrap();
        lead.call("create_chat", json!({ "kind": "chat", "project": "space-1", "prompt": "Playbook: release\nOwn task" }))
            .await
            .unwrap();
        let runs = queued_runs(&world);
        let prompt = runs[0]["prompt"].as_str().unwrap();
        let (_, body) = prompt.split_once("]\n\n").unwrap();
        assert!(body.starts_with("Rules for this crew:\n- Never push.\n\n"), "{prompt}");
        assert!(
            body.ends_with(
                "\n\nPlaybook “release”, from your lead. Follow it for this task:\n# Release\n- Bump the version.\n- Tag from main.\n(End of the playbook.)\nShip 1.2"
            ),
            "{prompt}"
        );
        assert!(!body.contains("name: release"), "no front matter");
        assert_eq!(runs[1]["prompt"], "Playbook: release\nOwn task");
    }

    /// H13: a bug's crew is its conversations' crews together, so a message
    /// from any lead of the bug to a crew session of that bug is a brief:
    /// the crew rules, the playbook it names, the attribution, and a header
    /// that asks for `report_result` and names the lead that asked. A lead
    /// of another bug, or a settled conversation, sends a plain message.
    #[tokio::test]
    async fn any_lead_of_a_bug_briefs_the_crew_of_its_conversations() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("CREW.md"), "# Crew\n- Never push.\n").unwrap();
        let world = |conversation_settled: bool| {
            Arc::new(World {
                // Beta is crew the conversation "Morning check" started.
                beta_parent: Some("chat-conv-5".into()),
                extra_chats: vec![json!({
                    "id": "chat-conv-5", "deviceId": "dev-local", "title": "Morning check",
                    "archived": conversation_settled, "spaceId": "space-1",
                    "createdAt": "2026-09-03T00:00:00Z"
                })],
                hive: vec![json!({
                    "sessionId": "chat-alpha-1", "species": "bee", "createdAt": "2026-09-01T00:00:00Z"
                })],
                hive_threads: vec![json!({
                    "sessionId": "chat-conv-5", "bugId": "chat-alpha-1", "createdAt": "2026-09-03T00:00:00Z"
                })],
                ..World::default()
            })
        };
        let live = world(false);
        // The bug's own session, its server stamped with its own id.
        let lead = tools(live.clone(), origin("chat-alpha-1"))
            .with_hive_home(home.path())
            .with_hive_bug("chat-alpha-1");
        lead.call(
            "hive_file",
            json!({ "file": "playbook", "name": "release", "text": "# Release\n- Tag from main." }),
        )
        .await
        .unwrap();
        lead.call("send_message", json!({ "chat": "Beta", "text": "Playbook: release\nNow cut the release.", "mode": "run" }))
            .await
            .unwrap();
        let prompt = queued_runs(&live)[0]["prompt"].as_str().unwrap().to_owned();
        let (header, body) = prompt.split_once("]\n\n").unwrap();
        assert_eq!(
            header,
            "[Message from Halterio chat Alpha (chat-alp), a lead of your crew. Before your final reply, call the Halterio `report_result` tool with your status, a summary and your branch and files: that is what this lead reads. To ask it something, use `send_message`, chat chat-alpha-1."
        );
        assert!(body.starts_with("Rules for this crew:\n- Never push.\n\n"), "{prompt}");
        assert!(body.contains("Opened by Alpha’s crew in Halterio. <!-- halterio-hive -->"), "{prompt}");
        assert!(
            body.ends_with("Playbook “release”, from your lead. Follow it for this task:\n# Release\n- Tag from main.\n(End of the playbook.)\nNow cut the release."),
            "{prompt}"
        );
        // Its wait marks the turn seen, saying whose wait it was.
        tools(live.clone(), origin("chat-alpha-1"))
            .with_hive_home(home.path())
            .with_hive_bug("chat-alpha-1")
            .call("wait_for_turn", json!({ "chat": "Beta", "timeout_secs": 5 }))
            .await
            .unwrap();
        assert_eq!(
            parent_wake_writes(&live),
            [json!({ "op": "seen", "chatId": "chat-beta-2", "finishedAt": null, "by": "chat-alpha-1" })]
        );

        // A lead of another bug: a plain message, its wait not the lead's.
        let other_home = tempfile::tempdir().unwrap();
        let other = tools(live.clone(), origin("chat-other-9"))
            .with_hive_home(other_home.path())
            .with_hive_bug("chat-other-9");
        other
            .call("send_message", json!({ "chat": "Beta", "text": "Hi", "mode": "run" }))
            .await
            .unwrap();
        let prompt = queued_runs(&live)[1]["prompt"].as_str().unwrap().to_owned();
        assert!(prompt.contains("Reply to it with the Halterio `send_message` tool"), "{prompt}");
        assert!(!prompt.contains("Rules for this crew"), "{prompt}");
        // A fresh server: this one's own send would make it wait for it.
        tools(live.clone(), origin("chat-other-9"))
            .with_hive_home(other_home.path())
            .with_hive_bug("chat-other-9")
            .call("wait_for_chats", json!({ "chats": ["Beta"] }))
            .await
            .unwrap();
        assert_eq!(parent_wake_writes(&live).len(), 1);

        // The conversation settled: it leads no more, and its crew isn't
        // the bug's to brief.
        let settled = world(true);
        tools(settled.clone(), origin("chat-alpha-1"))
            .with_hive_home(home.path())
            .with_hive_bug("chat-alpha-1")
            .call("send_message", json!({ "chat": "Beta", "text": "Hi", "mode": "run" }))
            .await
            .unwrap();
        let prompt = queued_runs(&settled)[0]["prompt"].as_str().unwrap().to_owned();
        assert!(!prompt.contains("Rules for this crew"), "{prompt}");
    }

    /// H13: a conversation of the bug briefs the bug's own crew too.
    #[tokio::test]
    async fn a_conversation_briefs_the_bugs_own_crew() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("CREW.md"), "# Crew\n- Never push.\n").unwrap();
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            extra_chats: vec![json!({
                "id": "chat-conv-5", "deviceId": "dev-local", "title": "Morning check",
                "archived": false, "spaceId": "space-1", "createdAt": "2026-09-03T00:00:00Z"
            })],
            ..World::default()
        });
        // No rows are read for the bug's own crew: its id is the server's.
        tools(world.clone(), origin("chat-conv-5"))
            .with_hive_home(home.path())
            .with_hive_bug("chat-alpha-1")
            .call("send_message", json!({ "chat": "Beta", "text": "Next", "mode": "run" }))
            .await
            .unwrap();
        let prompt = queued_runs(&world)[0]["prompt"].as_str().unwrap().to_owned();
        assert!(
            prompt.starts_with("[Message from Halterio chat Morning check (chat-con), a lead of your crew. "),
            "{prompt}"
        );
        assert!(prompt.contains("use `send_message`, chat chat-conv-5.]"), "{prompt}");
        assert!(prompt.contains("Rules for this crew:\n- Never push."), "{prompt}");
        // In the bug's name, not the conversation's.
        assert!(prompt.contains("Opened by Alpha’s crew in Halterio."), "{prompt}");
    }

    /// H6: a lead saves what it is for in its row, through its own engine,
    /// and reads it back from its guide.
    #[tokio::test]
    async fn a_lead_saves_what_it_is_for() {
        let home = tempfile::tempdir().unwrap();
        let world = Arc::new(World::default());
        let lead = tools(world.clone(), origin("chat-alpha-1")).with_hive_home(home.path());

        // No guide yet, or one that says none is saved: nothing.
        let read = lead.call("hive_file", json!({ "file": "purpose" })).await.unwrap();
        assert_eq!(read, json!({ "purpose": null }));
        std::fs::write(
            home.path().join("LEAD.md"),
            "# How Alpha leads\n\n## What you are for\n\nWhat you are for: not saved yet. Save it.\n",
        )
        .unwrap();
        let read = lead.call("hive_file", json!({ "file": "purpose" })).await.unwrap();
        assert_eq!(read["purpose"], Value::Null);

        let saved = lead
            .call("hive_file", json!({ "file": "purpose", "text": " “Keep checkout\ngreen” ", "mode": "append" }))
            .await
            .unwrap();
        assert_eq!(saved, json!({ "purpose": "Keep checkout green" }));
        let mutations: Vec<Value> = world
            .writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method == methods::MUTATE)
            .map(|(_, params)| params.clone())
            .collect();
        assert_eq!(
            mutations,
            [json!({ "op": "setHivePurpose", "chatId": "chat-alpha-1", "purpose": "Keep checkout green" })]
        );
        assert!(!home.path().join("purpose").exists(), "not a file");

        assert!(
            lead.call("hive_file", json!({ "file": "purpose", "text": "  " }))
                .await
                .is_err()
        );
        // The guide, rewritten from the row before the next run, states it.
        std::fs::write(
            home.path().join("LEAD.md"),
            "# How Alpha leads\n\n## What you are for\n\nWhat you are for: Keep checkout green\n",
        )
        .unwrap();
        let read = lead.call("hive_file", json!({ "file": "purpose" })).await.unwrap();
        assert_eq!(read["purpose"], "Keep checkout green");
        // Not a bug: no such tool.
        assert!(
            tools(world, origin("chat-alpha-1"))
                .call("hive_file", json!({ "file": "purpose", "text": "x" }))
                .await
                .is_err()
        );
    }

    /// H13: in one of a bug's other conversations the server keeps that
    /// conversation's digest and publishes it as its own, saves the purpose
    /// as the bug's, and offers no adopting or releasing: those stay home.
    #[tokio::test]
    async fn another_conversation_of_a_bug_leads_from_its_home() {
        let home = tempfile::tempdir().unwrap();
        let world = Arc::new(World::default());
        let thread = tools(world.clone(), origin("chat-alpha-1"))
            .with_hive_home(home.path())
            .with_hive_bug("bug-home-1");
        let own = tools(world.clone(), origin("chat-alpha-1"))
            .with_hive_home(home.path())
            .with_hive_bug("chat-alpha-1");
        for tool in ["take_into_crew", "release_from_crew"] {
            assert!(own.has(tool), "{tool}");
            assert!(!thread.has(tool), "{tool}");
            assert!(thread.call(tool, json!({ "chat": "Beta" })).await.is_err());
        }
        assert!(thread.has("hive_file"));

        let written = thread
            .call(
                "hive_file",
                json!({ "file": "digest", "mode": "replace", "text": "## Needs you\n- Approve #412\n" }),
            )
            .await
            .unwrap();
        assert_eq!(written["needsYou"], json!(["Approve #412"]));
        assert!(home.path().join("threads/chat-alpha-1.md").is_file());
        assert!(!home.path().join("DIGEST.md").exists());
        assert!(
            thread
                .call("hive_file", json!({ "file": "rules", "text": "x", "mode": "replace" }))
                .await
                .is_err()
        );
        thread
            .call("hive_file", json!({ "file": "purpose", "text": "Keep checkout green" }))
            .await
            .unwrap();
        let mutations: Vec<Value> = world
            .writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method == methods::MUTATE)
            .map(|(_, params)| params.clone())
            .collect();
        assert_eq!(
            mutations,
            [
                json!({ "op": "setHiveNeeds", "chatId": "chat-alpha-1", "needs": ["Approve #412"] }),
                json!({ "op": "setHivePurpose", "chatId": "bug-home-1", "purpose": "Keep checkout green" }),
            ]
        );
    }

    /// A bug proposes another bug: only a bug (or one of its other
    /// conversations) is offered the tool; it sends the checked proposal to
    /// its own engine and nothing else, and passes a refusal on as it is.
    #[tokio::test]
    async fn a_lead_proposes_a_bug_and_nothing_else_is_sent() {
        let home = tempfile::tempdir().unwrap();
        let world = Arc::new(World::default());
        let lead = tools(world.clone(), origin("chat-alpha-1")).with_hive_home(home.path());
        let thread = tools(world.clone(), origin("chat-alpha-1"))
            .with_hive_home(home.path())
            .with_hive_bug("bug-home-1");
        let plain = tools(world.clone(), origin("chat-alpha-1"));
        assert!(lead.has("propose_bug"));
        assert!(thread.has("propose_bug"));
        assert!(!plain.has("propose_bug"));
        assert!(plain.call("propose_bug", json!({ "name": "Docs" })).await.is_err());

        let proposed = lead
            .call(
                "propose_bug",
                json!({ "name": "Release notes", "purpose": "Writes the release notes", "species": "moth",
                        "projects": ["space-1"], "githubRepos": ["acme/site"] }),
            )
            .await
            .unwrap();
        assert_eq!(proposed["proposed"], true);
        assert_eq!(
            proposed["note"],
            "Shown to the person as a card. Nothing is made until they press Create."
        );
        let refused = lead
            .call("propose_bug", json!({ "name": "Checkout" }))
            .await
            .unwrap_err();
        assert_eq!(refused, "There is already a bug named Checkout in the Hive.");
        assert!(lead.call("propose_bug", json!({ "name": " " })).await.is_err());
        let writes = world.writes.lock().unwrap().clone();
        assert_eq!(
            writes,
            [(
                methods::PROPOSE_HIVE_BUG.to_owned(),
                json!({ "chatId": "chat-alpha-1", "name": "Release notes", "purpose": "Writes the release notes",
                        "species": "moth", "spaceIds": ["space-1"], "githubRepos": ["acme/site"] })
            )]
        );
    }

    /// H4: a lead takes a session into its crew and releases one; only a
    /// bug is offered the two tools, and each names the lead to the engine.
    #[tokio::test]
    async fn a_lead_takes_a_session_into_its_crew_and_releases_it() {
        let home = tempfile::tempdir().unwrap();
        let world = Arc::new(World::default());
        let lead = tools(world.clone(), origin("chat-alpha-1")).with_hive_home(home.path());
        let plain = tools(world.clone(), origin("chat-alpha-1"));
        for tool in ["take_into_crew", "release_from_crew"] {
            assert!(lead.has(tool), "{tool}");
            assert!(!plain.has(tool), "{tool}");
            assert!(plain.call(tool, json!({ "chat": "Beta" })).await.is_err());
        }
        let taken = lead
            .call("take_into_crew", json!({ "chat": "Beta" }))
            .await
            .unwrap();
        assert_eq!(taken["chatId"], "chat-beta-2");
        assert_eq!(taken["inCrew"], true);
        // H12: the engine keeps the crew, so the lead isn't told to note it.
        let note = taken["note"].as_str().unwrap();
        assert!(!note.contains("Add a line"), "{note}");
        assert!(note.contains("Crew now"), "{note}");
        let released = lead
            .call("release_from_crew", json!({ "chat": "chat-beta" }))
            .await
            .unwrap();
        assert_eq!(released["inCrew"], false);
        let mutations: Vec<Value> = world
            .writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method == methods::MUTATE)
            .map(|(_, params)| params.clone())
            .collect();
        assert_eq!(
            mutations,
            [
                json!({ "op": "adoptIntoCrew", "chatId": "chat-beta-2", "bugChatId": "chat-alpha-1" }),
                json!({ "op": "releaseFromCrew", "chatId": "chat-beta-2", "bugChatId": "chat-alpha-1" }),
            ]
        );
    }

    #[tokio::test]
    async fn a_parents_message_asks_its_side_chat_for_a_result() {
        let world = Arc::new(World {
            beta_parent: Some("chat-alpha-1".into()),
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        parent
            .call("send_message", json!({ "chat": "Beta", "text": "Next task", "mode": "run" }))
            .await
            .unwrap();
        let prompt = queued_runs(&world)[0]["prompt"].as_str().unwrap().to_owned();
        assert!(
            prompt.starts_with("[Message from Halterio chat Alpha (chat-alp), your parent. Before your final reply, call the Halterio `report_result` tool with your status, a summary and your branch and files: that is what your parent reads. To ask it something, use `send_message`, chat chat-alpha-1.]\n\nNext task"),
            "{prompt}"
        );
        // A side chat's first prompt carries it too; a standalone chat's
        // first prompt stays as written.
        parent
            .call("create_chat", json!({ "kind": "side", "project": "space-1", "prompt": "First task" }))
            .await
            .unwrap();
        parent
            .call("create_chat", json!({ "kind": "chat", "project": "space-1", "prompt": "Own task" }))
            .await
            .unwrap();
        let runs = queued_runs(&world);
        let first = runs[1]["prompt"].as_str().unwrap();
        assert!(first.starts_with("[Message from Halterio chat Alpha (chat-alp), your parent. Before your final reply, call the Halterio `report_result` tool"), "{first}");
        assert!(first.ends_with("]\n\nFirst task"), "{first}");
        assert_eq!(runs[2]["prompt"], "Own task");
    }

    // ---- O6: hand-back and cleanup ----

    fn worktree_child(device: &str) -> Value {
        json!({
            "id": "chat-otter-9", "deviceId": device, "title": "Otter",
            "parentChatId": "chat-alpha-1", "archived": false, "spaceId": "space-1",
            "cwd": "/wt/otter", "branch": "halterio/otter",
            "createdAt": "2026-09-04T00:00:00Z"
        })
    }

    fn archived_writes(world: &World) -> Vec<Value> {
        world
            .writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, params)| method == methods::MUTATE && params["op"] == "setChatArchived")
            .map(|(_, params)| params.clone())
            .collect()
    }

    #[tokio::test]
    async fn get_chat_shows_the_checkout_from_the_chats_host() {
        let checkout = json!({
            "kind": "worktree", "path": "/wt/otter", "branch": "halterio/otter",
            "base": { "ref": "main", "sha": "abc" }, "ahead": 2, "unmerged": 2,
            "dirty": false, "diffStat": { "files": 3, "insertions": 40, "deletions": 1 }
        });
        let world = Arc::new(World {
            extra_chats: vec![worktree_child("dev-remote")],
            checkout: Some(checkout.clone()),
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        let chat = parent.call("get_chat", json!({ "chat": "Otter" })).await.unwrap();
        assert_eq!(chat["checkout"], checkout);
        let reads = world.reads.lock().unwrap();
        let asked: Vec<&Value> = reads
            .iter()
            .filter(|(method, _)| method == methods::GET_CHAT_CHECKOUT)
            .map(|(_, params)| params)
            .collect();
        assert_eq!(asked, [&json!({ "chatId": "chat-otter-9", "targetDeviceId": "dev-remote" })]);
    }

    #[tokio::test]
    async fn a_checkout_the_host_cant_read_leaves_get_chat_working() {
        let world = Arc::new(World {
            extra_chats: vec![worktree_child("dev-local"), {
                let mut cloud = worktree_child("cloud-abc");
                cloud["id"] = json!("chat-cloud-7");
                cloud["title"] = json!("Cumulus");
                cloud
            }],
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        let chat = parent.call("get_chat", json!({ "chat": "Otter" })).await.unwrap();
        assert!(chat["checkout"]["error"].as_str().unwrap().contains("not a git checkout"));
        assert_eq!(chat["lastMessage"]["text"], "hello back");
        let cloud = parent.call("get_chat", json!({ "chat": "Cumulus" })).await.unwrap();
        assert_eq!(cloud["checkout"], json!({ "kind": "cloud" }));
        // No cwd yet: nothing to ask the host.
        let beta = parent.call("get_chat", json!({ "chat": "Beta" })).await.unwrap();
        assert!(beta["checkout"].is_null());
        assert_eq!(
            world.reads.lock().unwrap().iter().filter(|(m, _)| m == methods::GET_CHAT_CHECKOUT).count(),
            1
        );
    }

    #[tokio::test]
    async fn archive_chat_removes_the_worktree_first() {
        let world = Arc::new(World {
            extra_chats: vec![worktree_child("dev-remote")],
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        let done = parent
            .call("archive_chat", json!({ "chat": "Otter", "remove_worktree": true }))
            .await
            .unwrap();
        assert_eq!(done["archived"], true);
        assert_eq!(done["worktree"]["branchDeleted"], true);
        let writes = world.writes.lock().unwrap().clone();
        let removal = writes.iter().position(|(m, _)| m == methods::REMOVE_CHAT_WORKTREE).unwrap();
        assert_eq!(
            writes[removal].1,
            json!({ "chatId": "chat-otter-9", "force": false, "targetDeviceId": "dev-remote",
                "agentOrigin": { "chatId": "chat-alpha-1" } })
        );
        let archive = writes
            .iter()
            .position(|(m, p)| m == methods::MUTATE && p["op"] == "setChatArchived")
            .unwrap();
        assert!(removal < archive);
        // A plain archive leaves the worktree alone, as before.
        let world = Arc::new(World {
            extra_chats: vec![worktree_child("dev-local")],
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        parent.call("archive_chat", json!({ "chat": "Otter" })).await.unwrap();
        assert!(!world.writes.lock().unwrap().iter().any(|(m, _)| m == methods::REMOVE_CHAT_WORKTREE));
        assert_eq!(archived_writes(&world).len(), 1);
    }

    #[tokio::test]
    async fn a_kept_worktree_leaves_the_chat_unarchived() {
        let world = Arc::new(World {
            extra_chats: vec![worktree_child("dev-local")],
            keep_worktree: Some("kept the worktree /wt/otter: it has uncommitted changes (1 file)"),
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        let error = parent
            .call("archive_chat", json!({ "chat": "Otter", "remove_worktree": true }))
            .await
            .unwrap_err();
        assert!(error.contains("uncommitted changes"), "{error}");
        assert!(archived_writes(&world).is_empty());
        // force is passed through to the host, which holds the guards.
        let world = Arc::new(World {
            extra_chats: vec![worktree_child("dev-local")],
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        parent
            .call("archive_chat", json!({ "chat": "Otter", "remove_worktree": true, "force": true }))
            .await
            .unwrap();
        let writes = world.writes.lock().unwrap().clone();
        assert_eq!(writes[0].1["force"], true);
    }

    #[tokio::test]
    async fn remove_worktree_refuses_bad_combinations_and_working_chats() {
        let world = Arc::new(World {
            extra_chats: vec![worktree_child("dev-local")],
            sessions: vec![json!({
                "chatId": "chat-otter-9", "deviceId": "dev-local", "status": "working",
                "updatedAt": chrono::Utc::now()
            })],
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        let error = parent
            .call("archive_chat", json!({ "chat": "Otter", "remove_worktree": true }))
            .await
            .unwrap_err();
        assert!(error.contains("still working"), "{error}");
        let error = parent
            .call("archive_chat", json!({ "chat": "Otter", "remove_worktree": true, "archived": false }))
            .await
            .unwrap_err();
        assert!(error.contains("archived: false"), "{error}");
        let error = parent
            .call("archive_chat", json!({ "chat": "Otter", "force": true }))
            .await
            .unwrap_err();
        assert!(error.contains("only applies with remove_worktree"), "{error}");
        assert!(world.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_parents_wait_on_a_worktree_child_says_how_to_hand_it_back() {
        let world = Arc::new(World {
            extra_chats: vec![worktree_child("dev-local")],
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        let waited = parent
            .call("wait_for_turn", json!({ "chat": "Otter", "timeout_secs": 5 }))
            .await
            .unwrap();
        assert_eq!(waited["turn"]["outcome"], "completed", "{waited}");
        let hint = waited["turn"]["handBack"].as_str().unwrap();
        assert!(hint.starts_with("Its work is on halterio/otter"), "{hint}");
        assert!(hint.contains("remove_worktree: true"), "{hint}");
        // A child on the parent's own computer gets the local text, never the
        // remote one (Mesh M5): merge in the checkout, no push and fetch.
        assert!(hint.contains("Merge what you need with git in your checkout"), "{hint}");
        assert!(!hint.contains("exists only there"), "{hint}");
        let waited = parent
            .call("wait_for_chats", json!({ "chats": ["Otter"] }))
            .await
            .unwrap();
        assert!(waited["settled"][0]["turn"]["handBack"].is_string());
        // Not this connection's child, or not in a worktree: nothing to say.
        let other = tools(world.clone(), origin("chat-beta-2"));
        let waited = other
            .call("wait_for_turn", json!({ "chat": "Otter", "timeout_secs": 5 }))
            .await
            .unwrap();
        assert!(waited["turn"]["handBack"].is_null());
        let waited = parent
            .call("wait_for_turn", json!({ "chat": "Beta", "timeout_secs": 5 }))
            .await
            .unwrap();
        assert!(waited["turn"]["handBack"].is_null());
    }

    #[tokio::test]
    async fn a_worktree_child_on_another_device_is_handed_back_through_git() {
        let world = Arc::new(World {
            extra_chats: vec![worktree_child("dev-remote")],
            ..World::default()
        });
        let parent = tools(world.clone(), origin("chat-alpha-1"));
        let waited = parent
            .call("wait_for_turn", json!({ "chat": "Otter", "timeout_secs": 5 }))
            .await
            .unwrap();
        let hint = waited["turn"]["handBack"].as_str().unwrap();
        // The branch is on Worker, so merging "in your checkout" can't work.
        assert!(
            hint.starts_with("Its work is on halterio/otter, in a worktree of its own on Worker"),
            "{hint}"
        );
        assert!(hint.contains("push halterio/otter"), "{hint}");
        assert!(hint.contains("fetch it in your checkout"), "{hint}");
        assert!(hint.contains("remove_worktree: true"), "{hint}");
        assert!(!hint.contains("Merge what you need with git in your checkout"), "{hint}");
        // A device the list doesn't name is still named, by its id.
        let mut unknown = worktree_child("dev-gone");
        unknown["id"] = json!("chat-gone-3");
        unknown["title"] = json!("Gone");
        let world = Arc::new(World {
            extra_chats: vec![unknown],
            ..World::default()
        });
        let parent = tools(world, origin("chat-alpha-1"));
        let waited = parent
            .call("wait_for_turn", json!({ "chat": "Gone", "timeout_secs": 5 }))
            .await
            .unwrap();
        let hint = waited["turn"]["handBack"].as_str().unwrap();
        assert!(hint.contains("of its own on dev-gone"), "{hint}");
    }
}
