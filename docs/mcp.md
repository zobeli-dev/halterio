# Halterio MCP server

`halterio mcp` serves the Model Context Protocol on stdin/stdout and proxies every
tool into the running engine's localhost IPC (`ws://127.0.0.1:$HALTERIO_IPC_PORT`,
default 28654) — the same `halterio_rpc` surface the headed app and `halterio sync`
dial. It is a subcommand of the one `halterio` binary: no Node runtime, no extra
install, a few MB resident.

Crate: `crates/mcp` (`halterio-mcp`). The protocol layer is hand-rolled
(`initialize`, `ping`, `tools/list`, `tools/call`; newline-delimited JSON-RPC
2.0) — the repo already owns JSON-RPC framing for the Codex and ACP drivers and
the stdio tool-server subset is tiny, so no SDK dependency was taken.

## Identity

The engine can inject this server into a harness's MCP config with the
originating chat in the environment:

| Variable               | Meaning                                                  |
| ---------------------- | -------------------------------------------------------- |
| `HALTERIO_IPC_PORT`       | Engine to proxy (default 28654).                         |
| `HALTERIO_IPC_TOKEN_FILE` | The engine's IPC bearer file (see below).                |
| `HALTERIO_CHAT_ID`        | The chat whose agent spawned this server.                |
| `HALTERIO_DEVICE_ID`      | That chat's host device.                                 |
| `HALTERIO_PARENT_CHAT_ID` | That chat's parent, for a side chat (offers its `report_result`). |
| `HALTERIO_HIVE_HOME` | The folder of a chat that is a bug in the Hive (offers `hive_file`; its messages to its side chats start with the crew rules kept there). See [design/hive.md](design/hive.md#5-a-bug-that-leads). |

### IPC authentication

The IPC port is loopback-only, but loopback is not an identity: any local
process could otherwise drive the engine (start agents, broker Cloud vault
grants). Every engine start that binds the port mints a fresh 32-byte token
and writes it to `{data_dir}/ipc/ipc-token` (owner-only `0600` in an
owner-only `0700` folder, atomic replace; on Windows the file inherits
`%LOCALAPPDATA%\Halterio`'s per-user ACL). Engines up to 0.9.2 wrote
`{data_dir}/ipc-token`; clients still read it when the new file is missing. The
WebSocket handshake must carry `Authorization: Bearer <token>` (compared in
constant time) and is refused with `401` otherwise; the browser `Origin`
rejection (`403`) still applies on top. In-process (in-memory) transports are
unaffected.

Clients resolve the token at every dial — `$HALTERIO_IPC_TOKEN`, then the file
named by `$HALTERIO_IPC_TOKEN_FILE`, then `{HALTERIO_DATA_DIR or ~/.halterio}/ipc/ipc-token`
(`halterio_rpc::connect_ipc`) — so they follow the rotation across engine
restarts. The engine hands injected servers the file PATH
(`HALTERIO_IPC_TOKEN_FILE`), never the token itself: Claude receives this env on
its command line (`--mcp-config <inline json>`), which other local users can
read with `ps`. A client run against a different data dir (e.g. a viewport on
a daemon's port) sets `HALTERIO_IPC_TOKEN_FILE` to the daemon's file.

The servers the engine injects into agents' runs get the agent-scoped token
(`{data_dir}/ipc-token-agent`), never the full one. A connection with it is
served as an agent (`Caller::Agent`) and reaches only the methods this server
calls (`crates/rpc/src/agent_scope.rs`; `Mutate` and `Goal` only the tools'
verbs). The person's approvals and switches (saving, approving or deleting
automations, answering secret requests, the notify hook, pairing and remote
access, Mesh, Computer Use and keep-awake settings, the account lock, updates)
are refused before any handler runs. The full token sits in its own folder so
a sandboxed run's `denyRead` covers it.

The engine also holds what an agent's calls do (`crates/engine/src/rpc/agent_gate.rs`):
reaching another computer at all needs Mesh on (reads too), and an agent writes
only the memory of the automation whose run it is. A chat whose run is held to
Read only or Can edit (an automation run, a phone or web "Read only" chat, or a
chat such a run started) stays held through these tools: a chat it starts gets
at most its level (Can edit only inside the run's own folder, Read only
elsewhere) and runs held; it messages, answers and stops only the chats it
started; it can't reach other computers or Cloud computers, run automations,
or use Computer Use; and it gets no connectors. Claude runs held this way get
`--strict-mcp-config` (Halterio's server alone), Codex runs the other servers
turned off.

When `HALTERIO_CHAT_ID` is set, every `send_message` is prefixed with a
`[Message from Halterio chat <title> (<id8>) …]` line so the receiving agent and the
human reading that transcript can tell an agent-to-agent message from a typed
one, and the server refuses to message its own chat. The transcript renders
this routing header as “Message from **chat name**”, keeping the full routing
instructions in the stored prompt for agents. A parent's messages to its own side chat, the `create_chat` first prompt
included, use the side chat variant, `[Message from Halterio chat <title> (<id8>),
your parent. Before your final reply, call the Halterio report_result tool …]`,
which the transcript shows the same way (see [Side chats hand back a
result](#side-chats-hand-back-a-result)).

### Parent links

`create_chat` and each request in `create_chats` accept `kind`:

| Input | Placement |
| --- | --- |
| `kind: "chat"` | Standalone session, visible in the left **Sessions** sidebar; no `parentChatId` is written. |
| `kind: "side"` | Child of the explicit `parent` or origin chat. Requires one of those. |
| Kind omitted, origin or parent supplied | Child, preserving the previous default. |
| Kind omitted, no origin or parent | Standalone, preserving terminal usage. |

`kind: "chat"` with a nonempty `parent`, `kind: "side"` without an origin/parent,
and unknown kinds fail before any writes. Empty `parent` uses the default.
The creation result includes the effective `kind`, `chatId`, `deviceId`,
`project` and `parentChatId`. Kind is derived from the parent; it is not persisted.

Children record `Chat.parent_chat_id` (proto) ⇄ `parentChatId` on the registry
row (`Mutate createChat { parentChatId? }`). Any chat may delegate to any provider.
How deep delegation goes is a device setting, `orchestration.maxDepth` (default 1,
at most 3; see [Delegation depth and budgets](#delegation-depth-and-budgets)). At the
default, a chat that has a parent creates no chats at all, and a new chat's parent
(the origin, or an explicit `parent`) must be top-level. Standalone sessions have no
parent.

`cloud: true` runs the child on the user's Cloud computer, never on a new machine
(HC11, docs/design/cloud-computer.md §2): the one `device` names, else the least busy
(woken through the edge if asleep). It runs with the agents signed in on that computer
(or an API key saved for Cloud), so any of them works and `harness` defaults to a
signed-in one. With a `project`, the computer clones its GitHub repository once
(`~/.halterio/repos/<name>`), fetches it, and the chat runs in that clone; pass
`worktree: true` for parallel children (it branches off what GitHub has). It's refused,
saying what the person has to do, when there is no Cloud computer, this computer isn't
connected to one, or the harness isn't signed in there. A child of a chat on an old
per-chat Cloud machine still shares that machine; such a machine refuses `cloud: true`.

For children, `parent` (id, prefix, or title) overrides the origin (`HALTERIO_CHAT_ID`).
`list_chats { parent }` returns children, and chat summaries carry `parentChatId`.
Rows from older engines read as parentless; a dangling parent id is tolerated.

The left sidebar hides chats that have a parent: `AppState::visible_chats`
(the Sessions list, project tabs, jump slots) and the Archived section both
require `parent_chat_id == None`. Children remain addressable by id, deep
link, and every MCP tool; `list_chats { parent }` is how an orchestrator
finds them. The parent's row carries them instead (`3 side · 1 needs you`),
and moves into Needs you while one waits on an answer. A child's questions and
failures notify the person under "<parent> › <child>"; its finished turns don't
(see [Questions and failures reach the person](#questions-and-failures-reach-the-person)).
How an agent runs a team of side chats is in
[Orchestrating side chats](#orchestrating-side-chats).

### Injection

The host engine stamps this server onto every run it drives
(`RunRequest.mcp`, additive): the same `halterio` binary with `args: ["mcp"]`
and the variables above, pointed at the port the engine itself serves
(never a port it lost the bind race for). Each driver spells it in its own
dialect and leaves the user's configured servers alone:

| Harness | Where |
| ------- | ----- |
| Claude  | `--mcp-config <inline json>` (no `--strict-mcp-config`)             |
| ACP (Devin, Grok, Hermes, Antigravity) | `session/new` and `session/load` → `mcpServers: [{name, command, args, env}]` |
| Pi | Per-run `--extension` bridges stdio MCP into Pi tools in the native RPC process |
| OpenCode | Child-only `OPENCODE_CONFIG_CONTENT`: `mcp.halterio` on 1.x, `mcp.servers.halterio` on 2.x |
| Codex   | `thread/start` config overrides `mcp_servers.halterio.{command,args,env}` |
| Cursor  | SDK `Agent.create` / `Agent.resume` → inline `mcpServers.halterio`, plus `local.settingSources: ["user", "team", "mdm", "plugins"]` so `~/.cursor/mcp.json` and plugin servers load (not `project`: the SDK skips MCP approvals, so repo-defined servers would run unprompted) |

OpenCode preserves inherited inline configuration and other servers. Its config
shape follows the installed binary's major version. Cursor uses the SDK's
[inline MCP configuration](https://cursor.com/docs/sdk/typescript); OpenCode's
[1.x config layer](https://opencode.ai/docs/config/) and
[2.x MCP format](https://opencode.ai/v2/docs/mcp-servers) differ.
Pi's temporary extension lives only for the native RPC process lifetime;
user settings, extensions, and session arguments remain intact. The bridge
registers `halterio_<tool>` tools, propagates cancellation and errors, and closes
the MCP child when the Pi session shuts down.

Title runs never carry it. A run with no served port (embedded engine that
lost the bind) gets no Halterio tools rather than a dead server.

### Forks and the session card

`ForkSideChat { chatId, sourceChatId, parentChatId? }` copies a chat's
history through its latest completed response into a new chat and appends
a `fork` part (a system entry: `sourceChatId`, `sourceTitle`) as the seam;
the transcript draws it as "This chat was forked from <title>". `parentChatId`
defaults to the source; a side chat's own fork button passes its parent so
the copy lists as a sibling. The lanes card, under the session card, draws
a chat as a main line with its **side chats** (its children: forks and
`kind: "side"` spawns) and **subagents** (its spawn chips) branching off it,
and opens either in the right pane.

## Tools

Chat status uses the same shared derivation as the sidebar, including OSC 7501
reports from chat-owned terminals. `status` is `working`, `awaitingInput`,
`completed` (an unseen result), `errored`, or `idle`; `sessionStatus` retains the
native execution state. `statusStale` distinguishes expired live reports, and
`terminalActivity` identifies a terminal's input reason or result. Native waits
can return `interrupted`; a lost host is never interpreted as successful
completion. See [agent and terminal status](program-status.md).

Chats are referenced by full id, a unique id prefix, or an exact title.
Projects by id, path, display name, or unique path suffix. Devices by id,
exact name, or unique id prefix of 4+ characters (default: the local engine's
device).

| Tool               | Engine calls                                              |
| ------------------ | --------------------------------------------------------- |
| `whoami`           | `LocalDevice`, `EngineInfo`, origin chat summary          |
| `list_devices`     | `WatchDevices` snapshot (`online`: this device, or a heartbeat within 70 s) |
| `mesh`             | `WatchDevices` + `WatchSpaces` + `WatchSessions`, then `ListHarnesses` per online device at once (see [Mesh](#mesh)) |
| `list_projects`    | `WatchSpaces` snapshot                                    |
| `list_harnesses`   | `ListHarnesses` + `ListAgentAccounts` (`targetDeviceId?`) |
| `list_models`      | `ListModels {harness, targetDeviceId?}`                                    |
| `list_chats`       | `WatchChats` + `WatchSessions` snapshots (status merged)  |
| `get_chat`         | above + `WatchDocMessages` opening frame (pending input) + `GetChatCheckout {chatId, targetDeviceId}` |
| `create_chat`      | `GetOrchestrationSettings` (side chats), `Mutate createChat` (+ `renameChat`; optional first send, carrying a `WorktreeSpec` for `worktree`; `ParentWake` for `report: false`) |
| `create_chats`     | Concurrent `create_chat` requests with per-request results |
| `send_messages`    | Concurrent `send_message` requests with per-request results |
| `read_chat`        | `WatchDocMessages` opening `reset` frame, rendered        |
| `send_message`     | `QueueCommand` Run / Steer, or `QueueMessage`             |
| `wait_for_turn`    | `WatchSessions` until the chat settles, `GetCommandStatus` for this connection's send; `ParentWake seen` for its own side chat |
| `wait_for_chats`   | `wait_for_turn` on 1–32 chats at once, `until: any \| all` (see [Orchestrating side chats](#orchestrating-side-chats)) |
| `interrupt_chat`   | `QueueCommand` Interrupt                                  |
| `respond_to_input` | `QueueCommand` RespondInput                               |
| `archive_chat`     | `Mutate setChatArchived`; with `remove_worktree`, `RemoveChatWorktree {chatId, force, targetDeviceId}` first |
| `show_visual`      | `PublishVisual {chatId, title, script, assets}` (origin chat only; assets base64 by name, read by the MCP server from the agent's cwd) |
| `show_image`       | `PublishImage {chatId, name, data}` once per image, in order (origin chat only, during a turn; see [Images in the chat](#images-in-the-chat)) |
| `show_html`        | Off (see [Inline pages](#inline-pages)). `PublishHtml {chatId, title, html}` (origin chat only, during a turn) |
| `html_preview`     | Off. `PreviewHtml {chatId, html, width?, appearance?}` → image block, `contentHeight`, `console` |
| `design_open`      | `DesignOpen {chatId, path, viewport?}` (origin chat; see [Designs](#designs)) |
| `design_screenshot` | `DesignScreenshot {chatId, path?, viewport?, fullPage?}` → image block |
| `design_console`   | `DesignConsole {chatId, clear?}`                          |
| `design_selection` | `DesignSelection {chatId}`                                |
| `simulator_list`   | `RefreshSimulators {agent}` (see [Simulators](#simulators)) |
| `simulator_open`   | `OpenSimulator {platform, id, agent, caller}`             |
| `simulator_screenshot` | `SimulatorScreenshot {platform, id, agent}` → image block |
| `simulator_close`  | `ShutdownSimulator {platform, id, agent}`                 |
| `list_automations` | `ListAutomations` (`targetDeviceId?`; see [Automations](#automations)) |
| `get_automation`   | `ListAutomations` + `GetAutomationMemory`                 |
| `list_automation_runs` | `ListAutomationRuns {id, status?, limit?}`            |
| `run_automation`   | `RunAutomation {id, text?}`                               |
| `create_automation` | `ProposeAutomationChange {automation}` (waits for approval) |
| `update_automation` | `ProposeAutomationChange {automationId, patch}` (waits for approval) |
| `update_automation_memory` | Automation runs: `SetAutomationMemory {chatId, content}` (its own automation only) |
| `report_result`    | Automation runs: `ReportAutomationResult {chatId, status, summary}`. Side chats: `ReportSideChatResult {chatId, status, summary, artifacts?}` (see [Side chats hand back a result](#side-chats-hand-back-a-result)) |
| `hive_file`        | A bug in the Hive only: reads, adds to or replaces `rules`, `crew`, `notes` or a `report` in its home, and reads the `guide`. Files only, no RPC |
| `reschedule_automation` | `RescheduleAutomation {chatId, at}` (automation runs only) |
| `link_pull_request` | `Mutate linkChatPullRequest {chatId, url, byAgent}` (origin chat; see [Pull requests](#pull-requests)) |
| `unlink_pull_request` | `Mutate unlinkChatPullRequest {chatId, url}` (origin chat) |
| `list_pull_requests` | `WatchSidebarPreferences` snapshot, filtered to the origin chat |
| `request_secret`   | `RequestSecret {chatId, label, reason, placeholder?, delivery?, timeoutMs?}` (origin chat; waits for the person; see [Secrets](#secrets)) |
| `ask_with_dialog`  | `OpenDialog {chatId, dialog, images}` (origin chat; returns at once; see [Dialogs](#dialogs)) |
| `close_dialog`     | `CloseDialog {chatId, dialogId?}` (origin chat) |
| `waiting_on`       | `SetChatWaiting {chatId, on, needsYou?, link?}` or `{chatId, ended: true}` (origin chat; returns at once; see [Waiting on](#waiting-on)) |
| `watch`            | `StartWatcher {chatId, on, link?, triggers, note?, expiresInHours?}` (origin chat; starts at once, no approval; see [Waiting on](#waiting-on)) |
| `sandbox_run`      | `CloudSandboxRun {chatId, command, cwd?, timeoutSecs?, background?, needs?, env?}` → `SandboxRunResult` (origin chat; listed only when `CloudSandboxTools` says so; see [Cloud sandboxes](#cloud-sandboxes)) |
| `sandbox_status`   | `CloudSandboxRuns {chatId}`, trimmed to live runs and the five newest, 2 KB tails |
| `sandbox_output`   | `CloudSandboxOutput {chatId, runId, offset, limit: 65536}` |
| `sandbox_stop_run` | `CloudSandboxStopRun {chatId, runId}`                     |
| `sandbox_expose`   | `CloudSandboxExpose {chatId, port}` → a public URL         |
| `sandbox_release`  | `CloudSandboxRelease {chatId, delete?}`                   |
| `screenshot`       | `ComputerUseScreenshot` → image block (see [Computer Use](#computer-use)) |
| `computer_action`  | `ComputerUseAction` → image block                         |
| `list_apps`        | `ComputerUseApps` (macOS, Windows)                        |
| `get_app_state`    | `ComputerUseAppState` → text + image blocks (macOS, Windows) |
| `click`, `type_text`, `press_key`, `set_value`, `scroll`, `perform_secondary_action` | `ComputerUseAppAction` (macOS, Windows) |
| `drag`             | `ComputerUseAppAction` (Windows)                          |
| `desktop`          | `ComputerUseDesktop`                                      |

Watch streams are the engine's only read surface (there is no one-shot "get
transcript" RPC); a snapshot is "subscribe, take the first item, drop" — drop
cancels server-side, exactly what the sidebar does on attach.

`send_message` mode `auto` starts idle chats and steers working chats through
their live mailbox without interrupting tools or child processes. Providers
consume it at their next supported input boundary. Only explicit `queue` mode
creates a held queue row. `awaitingInput` refuses and points at
`respond_to_input`. Quiet, long-running turns still receive steering; the host
falls back to starting a turn if the live runtime has already exited.

Claude uses `priority: "next"` and confirms consumption through replayed user
messages. Cursor uses the SDK's native `Run.steer`, waits for active tools to
finish, and retains input until its delivery acknowledgment. New injections do
not wait for earlier delivery acknowledgments; that wait serializes responses
even when the SDK reports a single active turn. These are mid-turn
paths; they do not terminate the harness process. Adapters that only accept input
between turns are labeled **Send next** in the composer.

The opt-in `steering_live` engine test checks a rapid burst, foreground and
background process survival, retained context, exactly-once effects, and ordered
normal queue delivery. For Claude, Cursor and Codex it additionally requires the
burst to finish within the original turn. Set `HALTERIO_TEST_BURST=6` to reproduce a
six-message burst; select an inexpensive model with `HALTERIO_TEST_MODEL` and the
harness with `HALTERIO_TEST_HARNESS`. Codex is checked for child survival during
the active tool: its runtime cleans up background jobs on normal tool completion
even without steering. Other providers also check a job that outlives that tool.

For conversational redirection, run `cargo run -p halterio-harness --example
cursor_steering_probe -- gemini-3-flash`. It sends six bare digits during streamed
prose and requires only the latest requested answer. Counting turn completions
alone cannot distinguish real steering from serial responses inside one run.

`wait_for_turn` after a send is edge-triggered on the `Session` row captured
before the send: it returns on a new `last_completed_turn`, an
`awaitingInput`/`errored` stamp newer than the baseline, or a working→idle
edge. A brand-new chat has no session row until the host picks the run up, so
the wait keeps waiting in that case rather than reporting the unstarted run as
done (this was the one bug the first live run found).

The wait also watches the send's command (`GetCommandStatus`, polled every
300 ms on the local copy of the chat doc). A Run or Steer that the host rejects
before a turn starts, for example a worktree it couldn't make or a device that
keeps agents out, settles the wait at once with `outcome: "rejected"` and the
host's resolution in `reason`. A command that expires or is cancelled
undelivered settles the same way. Such a chat never reads `completed`, and it
stays rejected for this connection's waits until another send replaces it. A
later send to a worktree child whose worktree was never made asks for it again.
An engine from before `GetCommandStatus` leaves the wait on the session alone.

### Images in the chat

`show_image {paths}` is listed only when `HALTERIO_CHAT_ID` is set. It puts up to
8 image files (a screenshot, a before and after, a rendered plot) in the calling
chat at that point of the agent's reply, in order. The MCP server reads each
file as the agent, relative to its working directory or absolute, and turns the
call away before showing anything unless every file is a PNG, JPEG, GIF or WebP
by its bytes, at most 10 MiB (`SHOWN_IMAGE_MAX_BYTES`) and 4096 pixels on a side
(`SHOWN_IMAGE_MAX_SIDE`, what the desktop decodes). Then it sends each one as
`PublishImage {chatId, name, data}` (base64, one WebSocket message per image).

The engine (`crates/engine/src/rpc/shown_images.rs`) checks the bytes again,
needs a turn in flight on this device, stores the file in the uploads folder
(`img_{id}-image.{ext}`, the extension its bytes say) and folds it into the
live turn as `AgentEvent::GeneratedImage`: the same `image` part a
Codex-generated image becomes, so the desktop and web app draw it the same way
and other devices read it with `ReadAttachmentChunk`. Engine-made events skip
the Codex import step in the run loop, which would refuse a file outside
Codex's own folder. `PublishImage` is local only, like `PublishVisual`. The
phone apps don't draw image parts in agent replies yet.

### Visual replies

`show_visual` is listed only when `HALTERIO_CHAT_ID` is set: it shows an
interactive visual (chart, table, dashboard, diagram, simulation, 3D view)
inline in the calling chat, above the agent's final reply. A visual is a Luau
script, not a web page. The script builds its data and state once and returns a
view function; the view returns a tree of `ui.*` nodes (rows, columns, grids,
text, stats, tables, charts, tabs, toggles, sliders, buttons, links, 2D
canvases, 3D scenes, and GPU shaders). Controls call the script's handlers, and Halterio renders
the view again.

`crates/visual` (`halterio-visual`) is the runtime. Scripts run in a Luau sandbox
with only the `string`, `table`, `math`, `utf8` and `bit32` libraries (no I/O,
network, or `require`), a 64 MB memory cap, and a time budget per call (250 ms
for setup, renders and handlers, 60 ms per canvas or scene frame), so a runaway
script fails with an error instead of freezing the app. `math.random` is
reseeded from the visual's id before every call, so random data is identical on
every render and device. The style rules are the API rather than advice: colors
are theme tokens (`text`, `muted`, `faint`, `accent`, `on-accent`, `success`,
`warning`, `danger`, `border`, `chart1`…`chart6`), text sizes are steps on the
transcript's type scale, the font is always the interface font, and layout nodes
have no fill, border, shadow, padding, or font props; using one is an error that
names the rule. 3D scenes render on the GPU (`halterio-visual-gpu`: physically
based materials, shadows, glass with dispersion, glTF models, textures,
environment maps, sprites and bloom), with the runtime's software rasterizer
(`raster.rs`) as the fallback where there's no GPU: Halterio frames an orbit
camera on the geometry and draws it into one transparent image. A visual's
files (`assets`: at most 16, 8 MB each, 10 MB together) are stored beside its
script as `{id}-asset-{name}` with an `{id}-assets.json` list, and travel to
other devices like attachments. `ui.shader` takes Shadertoy-style GLSL
(`mainImage`, `iResolution`, `iTime`, `iMouse`, plus `iCamera` for an orbit
camera, named float inputs bound to the script's state, `iNoise`, and up to four
Shadertoy-style buffer passes read as `iChannel0`-`3`, with feedback from their
own previous frame); `halterio_visual::shader` wraps each pass in a GLSL 4.50
program and validates it with naga, so a compile error reaches the agent with
its pass and line. A shader composites onto the chat by `blend` (`alpha`,
`light` for emitted light where black is clear, or `opaque`) with optional
bloom, so it never sits in a black box.

The engine runs every script before showing it (`halterio_visual::check`: setup,
the first render, every canvas and scene draw, then each tab, toggle, slider
end, and button once) and returns the first error with its line, so the agent
fixes it before the reader sees anything. A passing script is stored in uploads
(`{id}-visual.luau`) and a `visual` doc part is folded into the chat's live turn
through the run's engine event channel; with no live turn on this device the
call fails and nothing is stored. The doc carries only the path and title, so
clients read the script with `ReadAttachmentChunk` like any attachment; old
clients see an empty part.

The desktop (`crates/ui/src/visuals.rs`) renders the tree with the transcript's
own GPUI elements: markdown's table treatment, the settings tab, switch, and
button idioms, canvases as GPUI paths and shaped text in theme colors, and
scenes and shaders as images. Shaders run offscreen on the GPU through wgpu
(`crates/visual-gpu`, one shared device, pipelines cached by source) and are
read back like a scene's image. Nothing foreign is hosted, so a visual scrolls, clips, blurs under
the glass composer, and takes input like any other row, identically on Linux,
macOS, and Windows, and it follows theme, appearance, and text-size changes
without rerunning the script.

### Inline pages

**Agents aren't offered `show_html` or `html_preview` any more** (DAN-101). `show_visual` draws
natively on every platform, while a page showed only on macOS with a tested WebKit, and agents
reached for a page for what a visual does (a clock, a chart). A page is a design now: a file
under `designs/`, shown with `design_open`. Pages already in chats, or sent by a peer, still
show as below. `HALTERIO_SHOW_HTML=1` in the MCP server's environment offers the tools again
(`html-row-fixture` does); what follows describes them then.

`show_html` and `html_preview` are listed only when `HALTERIO_CHAT_ID` is set.
`show_html {title, html | path, assets?}` puts a page of HTML in the calling chat,
above the agent's final reply, for what `show_visual` can't do: a page the agent
already has, a JavaScript library, or free SVG or CSS layout. A reader whose device has
pages sees a picture of it, taken about half a second after it loads, and a click opens
it live at full size. So a page draws its final state at load. Any other reader sees
only its title.

The agent can't know who reads, so it's told the same thing everywhere: a page is a
picture on macOS with a tested WebKit and a title elsewhere, so it shouldn't repeat the
page, but it should say the page's main point in its reply. The host doesn't try to
guess: a Mac can be hosting for an iPhone, and a Linux box for a Mac.

`path` and `assets` are read by the MCP server, must resolve inside the working
directory, and aren't the agent's own file access: a `path` has to be an `.html` file
that starts with `<`, and an asset has to be an image by its bytes. Assets are inlined
as `data:` URIs wherever the page says `asset:name`. The final page is at most 4 MiB.

A page is hostile until proven otherwise, so it's sandboxed
([docs/design/inline-html.md](design/inline-html.md) §5): a page that loads `http:` is
turned away with a message saying so, nothing in it can load from the network, storage
APIs throw, and it can't reach the app. It also has no shared workers (dedicated workers
from a `blob:` URL work), no WebTransport, no AirPlay, no context menu and no speech:
`speechSynthesis` doesn't exist, even after a click. Audio and video play only after a
click. `location.reload()` does nothing; the pane's Reload is the only reload. A link
opens only after a click and a confirmation that shows the whole URL, and one over 8 KiB
isn't opened at all.

Pages run on macOS 26 with a WebKit that has passed `html-page-fixture`
(`PAGES_PASSED_MACOS`, today 26, and `PAGES_PASSED_WEBKIT`, today the `21624` train).
Everything else gets the tile, and that includes a Mac after a Safari update moves WebKit
to a new train: pages stay off there until the fixture has passed on it. On a device
without pages `show_html` still stores the page for those with them, and `html_preview`
fails saying why.
`html_preview` renders through the UI, so with no UI open it fails with `Open Halterio
to preview pages`. Its console text comes from the page: treat it as untrusted.

### Designs

The `design_*` tools drive the calling chat's Design surface
([design canvas](design/design-canvas.md)). They are always listed but need
`HALTERIO_CHAT_ID`. A design is an HTML file under `designs/` in the chat's
checkout; `path` is checkout-relative and must name a file inside it. `viewport`
is `fit`, `desktop` (1440), `tablet` (834), `mobile` (390) or a CSS px width.
The engine's `design` broker hands `open` and `screenshot` requests to the
Halterio window subscribed to `WatchDesignRequests` and fails with "Open
Halterio to render designs" when there is none; a screenshot waits up to 20 s
for the window's `DesignRespond`. `design_console` reads the console the
surface reports (200 entries per chat, cleared on each load), and
`design_selection` the element the user last picked in Comment mode.

### Simulators

The `simulator_*` tools reach this computer's iOS Simulators and Android
Emulators through the engine's `simulators` module (ARCHITECTURE §10.6). They are
always listed. The engine refuses them (`agent: true`) until the user turns on
the device hub and allows agent access in the Simulators side pane. `id` is a
UDID, an emulator serial, an AVD name, or a simulator's exact name.
`simulator_open` boots it when off, attaches its stream and shows it in the
calling chat's side pane. Driving apps is left to `xcrun simctl` and `adb`.

### Automations

The automation tools reach the automations of a device's engine
([design/automations.md](design/automations.md) §4.8). Any agent can list them,
read their history ("why did it do nothing this morning?") and run one.
`create_automation` and `update_automation` never take effect directly: they
create a pending change, which the person approves with a diff on the
Automations page (or from a paired device with the `admin` scope).

An automation's tools (Slack, Linear, any MCP server the person added) also come
through this server: an automation run's server starts them and lists their tools as
`<server>__<tool>` (`crates/mcp/src/proxy.rs`), fetching them, tokens included, with
the local-only `GetAutomationRunTools`.

The computer's connectors (Settings → Connectors, [design/connectors.md](design/connectors.md))
come the same way to every session's server, fetched with the local-only
`GetSessionConnectors`. An automation's own tool wins over a connector of the same name.

An automation run's agent is started with `HALTERIO_AUTOMATION_RUN=1`, which adds
`report_result` (`done`, `no_action`, `blocked` or `failed`, with a summary for
the inbox) and `reschedule_automation` (only when the automation allows it) to
its tool list. Other agents don't see them.

### Pull requests

`link_pull_request`, `unlink_pull_request` and `list_pull_requests` work on the calling
chat, so they're listed only when `HALTERIO_CHAT_ID` is set. A pull request the agent
creates with `gh pr create` attaches by itself; `link_pull_request` is for one it took
over, and an unlinked pull request doesn't attach itself again
([design/inbox.md](design/inbox.md)).

### Secrets

`request_secret` asks the person for a token, password, PIN or pairing code through a
masked card above the composer, so the value never enters the conversation. It is listed
only when `HALTERIO_CHAT_ID` is set, and waits until the person answers, the turn ends or
`timeoutMs` (default 10 minutes) runs out. `delivery: "secretRef"` (default) returns a
one-use `secretRef` that an automation tool's `env` in `create_automation` /
`update_automation` accepts; `delivery: "file"` returns the path of an owner-only file for
the agent's own commands. `declined` means don't ask again. The value travels only over
local IPC or Direct Link, never the account relay
([design/secret-requests.md](design/secret-requests.md)).

### Waiting on

`waiting_on` tells the person what the agent is waiting on (CI on a pull request, a build,
a deploy, or the person), shown as a "Waiting on …" line under the conversation until the
agent calls it with `done: true`, the person dismisses it or sends a message. `needsYou`
marks a wait only the person can end. `link` is an http(s) URL, or a Halterio place that
opens in the app: `halterio://settings/<page>` (`computer-use`, `providers`, `cloud`,
`remote-access`, `notifications`, `usage`). It returns at once. Listed only when
`HALTERIO_CHAT_ID` is set ([design/waiting.md](design/waiting.md)).

`watch` (DAN-111) is the wait that wakes the agent: a watcher for a pull request event, a
git push or tag, or a time to check back (`at`), which messages this conversation once when
it fires and then ends. It starts at once, with no approval, and shows as the same line;
Dismiss, or `waiting_on` with `done: true`, stops the conversation's watchers. Not listed
in an automation run. Recurring work still goes through `create_automation` and the
person's approval ([design/waiting.md](design/waiting.md#watchers)).

### Dialogs

`ask_with_dialog {title, blocks, approval?}` asks the person something in a dialog the agent
puts together from text, images, choices and fields; Halterio draws it. It returns at once,
and the agent ends its turn: the answer arrives as the person's next message, now or days
later. Images are files the MCP server reads as the agent, checked as `show_image`'s are.
`close_dialog` takes one back, or all of the session's. Listed only when `HALTERIO_CHAT_ID`
is set. `read_chat` and `get_chat` name a session's open ones; no tool answers them
([design/agent-dialogs.md](design/agent-dialogs.md)).

### Cloud sandboxes

`sandbox_run` runs a command in the session's **sandbox**: a short-lived Cloud machine of its
own, with no agent and no credentials, so builds, test suites and dev servers don't disturb
other agents on this computer. The agent keeps editing its files here; before each run the
host syncs them to the sandbox as a git snapshot (tracked changes and non-ignored new files;
ignored files stay on the sandbox between runs), and after a blocking run brings the run's
changes back to the folder, or holds them when the folder changed meanwhile. The first call
creates the sandbox and syncs everything; `steps` in the result says what happened.
`background: true` leaves a server running (read it with `sandbox_output`, stop it with
`sandbox_stop_run`, open it with `sandbox_expose`, whose URL is public). `needs` asks for more
cores, memory or a GPU (refused by the edge for now). `env` is for that command only and is
never stored. Runs in one session take turns; while a background run is alive, nothing is
synced. Git checkouts only.

The six tools are listed only for an agent in a session whose host allows sandboxes: the
MCP server asks `CloudSandboxTools {chatId}` at each `tools/list` (the host's switches, its
sign-in, and the plan's `limit > 0`), and the host checks again on every call. Claude Code
cuts server instructions at 4,096 characters, so the guidance is in the tools'
descriptions. Design, states and every shape: [design/cloud-sandboxes.md](design/cloud-sandboxes.md).

### Computer Use

These tools operate this computer's screen and apps (ARCHITECTURE §10.4), and the engine
owns every rule: nothing works until the user turns Computer Use on, the RPCs are local
only, and protected apps refuse input. `screenshot` and `computer_action` work on the
whole display on macOS and Windows; on Linux they point at `desktop`. App mode
(`get_app_state` and the actions after it) uses one app in the background; with the user's
Hidden desktop switch on (Windows, experimental) it opens apps on a desktop the user doesn't
see, and each state says where the app is. `desktop` is
the bundled agent-desktop CLI ([design/agent-desktop.md](design/agent-desktop.md)).

### Mesh

Mesh is an agent running work on the user's other devices
([design/mesh.md](design/mesh.md)). The routing is the host selection below:
`create_chat {device}` runs the chat on that host, and reads and sends follow
the chat to its host through the account relay. `mesh` is the overview an
agent needs first. For every device it returns `label` (the name, plus a short
id when names repeat), `local`, `online`, `working` (chats it is running now),
its `projects`, and for each online device the `harnesses` connected there.
Online devices are probed concurrently, 8 s each; a failed probe is that row's
`error`, and offline devices are never dialed. The server instructions tell
agents that a remote child sees only its host's files.

## Selecting a host and project

`list_projects {device?}` filters by device id or exact name; without arguments
it lists all projects. `list_harnesses {device?}` and
`list_models {harness, device?}` query the selected host with `targetDeviceId`;
without `device` they retain the local engine catalogs.

For creation, project alone determines the host. Device alone creates a session
without a project on that device. With both, the project is resolved **within**
the selected device, and a project id belonging to another device is rejected.
Neither argument means a projectless session on the local engine. Repeated names
or paths are errors with candidate ids and devices; use ids from discovery.

Before writing, creation checks the chosen engine's harness catalog, chooses
its connected default (Claude Code when connected, otherwise the first connected
non-mock harness, falling back to an available provider), and validates any
explicit model against that host's catalog.
An explicit harness must be offered, installed and enabled. Catalog failures,
including model lookup failures, are returned with the device id; there is no
fallback to the local catalog. A successful remote query checks reachability;
`lastSeenAt` alone does not establish that an engine is online.

Discover and launch a standalone session:

```text
list_devices {}
list_projects { device: "<device-id>" }
list_harnesses { device: "<device-id>" }
list_models { device: "<device-id>", harness: "codex" }
create_chat {
  kind: "chat",
  device: "<device-id>",
  project: "<project-id>",
  harness: "codex",
  model: "<model-id from that host's catalog>",
  title: "Implement feature",
  prompt: "Implement the feature...",
  wait: false
}
```

Without a project (the host uses its home directory unless `cwd` is given):

```json
{"kind":"chat", "device":"<device-id>", "harness":"codex", "prompt":"Reply with pong", "wait":true}
```

A mixed `create_chats` batch, with an origin chat or explicit top-level parent:

```json
{
  "requests": [
    {"kind":"chat", "device":"<device-id>", "project":"<project-id>", "title":"Feature", "prompt":"Implement the feature"},
    {"kind":"side", "parent":"<parent-chat-id>", "project":"<project-id>", "prompt":"Review the API"}
  ]
}
```

The first prompt and later sends use durable chat commands drained by the host.
Transcript reads target the chat's host; session status comes from the shared
registry. Sends remember the session and existing message ids on the MCP connection before
sending, so a subsequent `wait_for_turn` after `wait:false` waits for that send,
even before a session row appears. A separate MCP server has no send baseline
and reports the chat's current posture. Creation records the send time before dispatching its first
prompt. If completion arrives before the transcript, the wait allows the new
assistant response to arrive within the **same timeout**. A previous response
is never substituted for a missing response to a new send. An unfinished
transcript or missing response at the deadline returns `timedOut`.

## Delegating across providers

The `halterio` server is injected into every real harness (table above), and
`create_chat` takes any `harness`, so every provider agent can hand work to any
other: Claude Code → Codex and the reverse, or to Cursor, OpenCode, and so on.
`list_harnesses` marks each provider:

- `available` — installed and enabled on this device.
- `signedIn` — whether a login for it is present on the selected host
  (`ListAgentAccounts`), or `null` when that could not be determined.
- `connected` — available and not known to be signed out. This is what a
  delegating agent should choose from; `create_chat` without a `harness` also
  prefers a connected provider (claude-code first).

`signedIn` is advisory: credential detection does not see every source (an API
key in the environment, say), so only an explicit `false` counts against a
provider. `create_chat` still creates the chat but returns a `warning` when the
chosen provider looks signed out, rather than refusing.

## Switching a chat's provider

A chat is not tied to the provider it started on. Picking another provider in
the composer (or `Mutate setChatConfig` with a different `harness`) moves the
conversation between turns; it is refused while a turn is running.

- A harness-native resume id only means something to the harness that minted
  it, so the chat row stores which one that was
  (`Chat.harness_session_harness`). `resume_for` turns away an id owned by a
  different harness; rows from before the tag are attributed from the run
  journal on first use.
- On the first run after a switch the host writes a `switch` part (a system
  entry: `from`, `to` display names) into the transcript, sets the session doc's
  `providerSwitched` flag, and hands the new provider's fresh session the prior
  conversation once (`Inner::fork_history_prompt`, the side-chat bootstrap,
  generalised). That replay is capped (about 80k characters, newest messages
  win; long messages and tool output are clipped), so a long chat continues
  with its recent context and a note that earlier messages were omitted.
- Later turns on the new provider resume its own session natively; switching
  back starts a fresh session there and replays again.

## Orchestrating side chats

An agent can lead a team: hand tasks to side chats on any harness, let them work in
parallel, get their results back, and take their work in. This section follows that
loop in the order an agent meets it. The design and the live results behind it are in
[design/agent-orchestration.md](design/agent-orchestration.md).

1. **Fan out**: start independent tasks together, in one call.
2. **Isolate writers**: give children that may write in the same project a worktree
   each.
3. **Wait or end the turn**: block on `wait_for_chats`, or end the turn and let reports
   wake you.
4. **Read results**: side chats end with `report_result`, and waits and reports carry
   it.
5. **Questions reach the person**: a blocked child notifies the person as well as its
   parent.
6. **Hand back and clean up**: review the checkout, merge with git, then `archive_chat
   { remove_worktree }`.
7. **Stay within limits**: delegation depth and a per-tree budget of running side
   chats.

[What agents are told](#what-agents-are-told) lists where each piece of this guidance
reaches the model, which matters as much as the tools themselves.

### Fanning out

Use `create_chats` with a `requests` array to launch independent workers in one tool
call, including when the harness executes its tool calls sequentially:

```json
{
  "requests": [
    {"project": "/repo", "title": "Review tests", "prompt": "Review test coverage"},
    {"project": "/repo", "title": "Review API", "prompt": "Review API compatibility"}
  ]
}
```

Use `send_messages` with the same envelope for existing chats; each item uses
`send_message` arguments. Both accept 1–32 requests, run them concurrently, and return
`results` in input order with `index`, `isError`, and either `result` or `error`. A
failed request does not cancel or roll back successful requests. Each request defaults
to `wait: false`; explicit waits also run concurrently. Only batch independent work,
not ordered messages to the same chat.

When using individual tools, launch **all** chats/messages with `wait: false` first,
then collect them (see below). Waiting on each launch before issuing the next
serializes work at the caller, even though both the MCP transport and the engine run
chats concurrently. A child doesn't see its parent's conversation, so its prompt must
carry everything it needs.

### A worktree per child

Children that may write files in the same git project at the same time should each get
`worktree: true` (or `{"base": "<branch, tag or commit>"}`; the default base is the
project's `HEAD`, so a parent that wants children to build on its own work commits it
and passes its branch). The first Run carries a `WorktreeSpec`, and the host makes the
`halterio/<name>` worktree when that turn starts, as the composer's New worktree does
(`doc_host.rs` `materialize_worktree`), then stamps the chat's `cwd` and branch. Later
sends reuse the checkout. `worktree` needs a git project and a `prompt`, and can't be
combined with `cwd`, `branch` or `cloud`; a base that starts with `-` or holds
whitespace is refused. All of these fail before any write. With `device`, the project
is on that device and so is the worktree: its host makes it on its own disk.

Isolation is the agent's choice, never a default: children that only read, or that
each create distinct new files, can share the checkout, and then their work is already
where the person looks for it.

A base the host can't check out (a branch that doesn't exist, say) fails the child's
first Run: the wait returns it as `rejected` at once, and a parent that didn't wait gets
a report ([below](#side-chats-report-back)).

### Waiting, or ending the turn

A parent collects its children in one of two ways:

- **Wait** with `wait_for_chats` when it needs the results in this turn, for example to
  combine them into one answer, review them or start the next step.
- **End its turn** when it has nothing to do until they finish. Each side chat reports
  back when its turn ends, stops on a question, or fails, and the report starts a new
  turn for the parent. There is nothing to poll.

Either way the parent sees each child exactly once: a wait that returns a child's turn
drops the report for it.

#### Waiting on several chats

`wait_for_chats { chats, until, timeout_secs }` waits on each chat the way
`wait_for_turn` does: the turn this connection sent, else what the chat is doing now.
`until: "any"` (the default) returns once one chat settles, together with every chat
that settles within half a second of it; `"all"` returns when every chat has settled or
the deadline passes. The result is `{until, settled: [{chatId, title, turn}], pending:
[chatId], timedOut}`, where each `turn` is what `wait_for_turn` returns: `outcome`,
`replies`, `result` (below), `handBack` (below), `pendingInput` and `reason`. A chat
whose first Run the host rejected settles with `turn.outcome: "rejected"` and
`turn.reason`: `any` returns it, and `all` counts it as settled. A chat whose wait fails
settles with `error` instead of `turn`, without ending the wait for the others. Pass
only `pending` to the next call: a chat that already settled settles again at once. A
chat this connection just created is waited on even before its row reaches
`WatchChats`.

#### Side chats report back

A side chat whose turn its parent agent started reports back to that parent when the
turn finishes, stops on a question, or fails (`crates/engine/src/parent_wake.rs`, on
the parent's device). The report is a new turn for the parent, sent once its own turn
has ended (never a steer), and reports within 2 s of each other go as one message:

```text
[Reports from 2 Halterio side chats you started. Nobody typed this.]

Side chat "Fix tests" (0123abcd), chat <id>, finished its turn.
Its last reply:
<up to 1,000 characters>

Side chat "Docs" (4567cdef), chat <id>, is waiting for an answer (get_chat shows the question; answer with respond_to_input).

Use read_chat or get_chat for details, send_message to continue a side chat, or wait_for_chats for the others. If there's nothing to do, reply briefly.
```

- Only turns the parent drove report: the child's latest Run or Steer command must
  carry the parent as its `agent`. A person typing into the child takes it over. A
  report the watcher itself started doesn't count as the person's, so a middle chat
  woken by its own side chat's report still reports to its parent when that turn ends.
- A wait that returns a child's state to its parent (`wait_for_turn`,
  `wait_for_chats`, `wait: true`) sends `ParentWake {op: "seen", chatId, finishedAt,
  rejected?}`, and the report for that turn is dropped.
- A child whose latest Run from the parent the host rejected (or that expired) before
  it ever ran has no session row. The watcher reads the commands of each such child
  created since the engine started, and reports it once as a failure with the host's
  reason: "Side chat … never started: its device rejected the message you sent it.
  Reason: …".
- Never to an archived parent, at most 20 reports a parent in 10 minutes, none with
  `sideChatsReportBack: false` in `ui-settings.json` (Settings → General → Side chats),
  and none for a chat created with `report: false` (`ParentWake {op: "report", chatId,
  report}`). Only side chats report: a standalone `kind: "chat"` session has no parent,
  and `report` does nothing there.
- A turn is keyed by its completed outcome's `finishedAt`, persisted in
  `parent-wake.json`, so a restart neither replays a report nor loses one.

### Side chats hand back a result

A side chat ends its task with `report_result { status: done | blocked | failed,
summary, artifacts?: { branch?, files?, prUrl?, notes? } }`, and its parent reads that
instead of guessing from the last reply:

- The tool is offered only to a chat with a parent: the host stamps
  `HALTERIO_PARENT_CHAT_ID` on its MCP server. An automation run has no parent and
  keeps its own `report_result`, so a chat sees one of the two under that name.
  `ReportSideChatResult` refuses a chat without a parent, so a chat can't fake a child's
  report.
- The child's host appends a system entry with one `result` part; the transcript draws
  it as a card (status, summary, branch, pull request, files, notes). Summary and notes
  are at most 2 KB, files at most 200, `prUrl` http(s); longer input is refused, not
  cut.
- The parent sees it as `result: {status, summary, artifacts?, reportedAt}` in each
  wait's `turn` (`wait_for_turn`, `wait_for_chats`, `wait: true`), as `result {…,
  current}` in `get_chat`, as a message's `result` in `read_chat`, and in a report,
  where it replaces "Its last reply":

  ```text
  Side chat "Fix tests" (0123abcd), chat <id>, finished its turn.
  Its result: done
  <summary>
  Branch: halterio/fix-tests
  Files: a.rs, b.rs
  ```

- A wait or report counts only a result sent since the last message to the chat, so an
  earlier task's result never stands in for this one. Without a result, the parent gets
  the last reply.
- Nobody has to tell a child to call it: the parent's messages to it carry the request
  in their routing header ([Identity](#identity)), and a side chat's server
  instructions start with it.

### Questions and failures reach the person

A side chat that asks a question (`awaitingInput`) or fails reaches its parent agent
(a report, or the wait's `pendingInput`) and the person too. Its finished turns don't
notify anyone but the parent:

- A desktop banner titled "<parent> › <child>" opens the parent with the side chat
  beside it.
- The parent's sidebar row reads `3 side · 1 needs you` and moves into Needs you.
- Next needs you (⌘⇧J) goes to the question, and the lanes card's **Stop all**
  interrupts every running side chat.

A parent answers with `respond_to_input` only when it knows the answer; otherwise it
leaves the question to the person, whose answer resumes the child as usual. The phone
apps show the same rollup and Stop all, without notifications. See
[design/agent-orchestration.md](design/agent-orchestration.md) §4 O4.

### Reviewing and cleaning up after side chats

`get_chat` carries the chat's `checkout`, read on the chat's host (`GetChatCheckout`,
`crates/engine/src/chat_checkout.rs`):

```jsonc
"checkout": {
  "kind": "worktree",            // project | worktree | cloud
  "path": "…/worktrees/repo/otter", "branch": "halterio/otter",
  "base": { "ref": "main", "sha": "…" }, // the project checkout's HEAD, and the merge base
  "ahead": 2,                     // commits since base
  "unmerged": 2,                  // on no other branch, and not cherry-picked onto base
  "dirty": false,                 // uncommitted changes, untracked files included
  "diffStat": { "files": 3, "insertions": 40, "deletions": 1 } // since base, uncommitted included
}
```

The project checkout has no `base`, `ahead` or `unmerged`, and its `diffStat` is what's
uncommitted. A Cloud chat gives `{kind: "cloud"}`, a worktree the host hasn't made yet
`{kind: "worktree", pending, base}`, a chat without a working directory `null`, and a
host that can't answer within 15 s `{error}`; none of them fail the call.

No tool merges: the parent merges or cherry-picks with git in its own checkout, or
opens a pull request. Then `archive_chat { remove_worktree: true, force? }` removes the
chat's worktree before archiving it, and its branch when Halterio made it
(`halterio/…`). The host refuses, and nothing is archived, while the worktree has
uncommitted changes, unmerged commits, or other unarchived chats working in it, unless
`force: true`, which discards them. It never removes the project checkout, and the MCP
refuses while the chat is working. Archiving doesn't stop a turn either way:
`interrupt_chat` does.

When a side chat that worked in its own `halterio/…` worktree finishes, the parent's
wait has a `handBack` line in its `turn`, and a report a line after the result, saying
how to hand the work back:

```text
Its work is on halterio/otter, in a worktree of its own. Merge what you need with git in your checkout, then call archive_chat with remove_worktree: true: it removes the worktree and the branch, and keeps them if they hold work that exists nowhere else. Don't remove them with git yourself, which leaves the chat behind.
```

A side chat on another device (Mesh, [design/mesh.md](design/mesh.md) M5) has its
worktree and branch on that device's disk, not in the parent's checkout. The line says
so, with the device's name, and tells the parent to have the child push the branch (or
open a pull request) and to fetch it before merging:

```text
Its work is on halterio/otter, in a worktree of its own on Studio, not in your checkout: the branch exists only there. To take it back, send_message the side chat to push halterio/otter (or open a pull request from it), then fetch it in your checkout and merge what you need. Then call archive_chat with remove_worktree: true: it removes the worktree and the branch on Studio, and keeps them if they hold work that exists nowhere else, such as commits not pushed yet. Don't remove them with git yourself, which leaves the chat behind.
```

Once the branch is pushed, its commits exist on the remote too, so `remove_worktree`
no longer counts them as unmerged. A Cloud child keeps the first text.

An archived chat whose worktree was removed revives on a later message like any
archived chat, but its working directory is gone.

### Delegation depth and budgets

Two settings on each device, under `orchestration` in its `ui-settings.json`
(Settings → General → Side chats), shared by the engine and the MCP server through
`halterio_proto::orchestration`:

```jsonc
"orchestration": {
  "maxDepth": 1,         // levels of side chats below a top-level chat, 1–3
  "maxLiveChildren": 8   // side chats one root's tree runs at once, 1–64
}
```

The MCP server reads them with `GetOrchestrationSettings` (an engine from before them
gives the defaults), and a change applies to the next `create_chat`.

- **Depth.** Depth is found by walking `parentChatId` up to the top-level chat (0 for
  it, 1 for its side chat). `create_chat` refuses, before writing anything, when the
  chat it speaks for is already `maxDepth` levels down, or when the new chat's parent
  is: "This chat is a side chat 1 level deep, and side chats on this device go at most
  1 level deep (orchestration.maxDepth, Settings → General → Side chats), so it can't
  create chats of its own. Do the work in this chat, or ask the chat that started you."
  The engine enforces the same rule on every `Mutate createChat` (its `parentChatId`,
  and `agentOrigin.chatId` when an agent asks), so a raw IPC call can't go around the
  MCP server (`crates/engine/src/delegation.rs`). `ForkSideChat`, the person's fork of
  a transcript, isn't limited: it starts no run. A parent on another device that this
  engine doesn't know counts as top level.
- **Budget.** When a `create_chat` (or one `create_chats` request) would start a side
  chat, the MCP server counts the side chats of the new chat's whole tree, at any
  depth, that have a turn open: working or waiting on an answer, archived or not, since
  archiving doesn't stop a turn. Side chats this connection created count as starting
  until their session row appears (2 minutes at most), so a fan-out can't overshoot
  before its children start. At the cap it refuses with the running ones: "Not started:
  this chat tree already has 2 side chats running, and this device runs at most 2 at
  once per tree (orchestration.maxLiveChildren). Running: "one" (chat <id>, working);
  "two" (chat <id>, starting). Wait for one to finish (wait_for_chats on those ids,
  until: any), or stop one you no longer need (interrupt_chat, then archive_chat), then
  create this chat again." In a batch, each request takes a place in turn, so the first
  ones start and the rest are refused. A chat created without a prompt doesn't run and
  isn't counted, and standalone `kind: "chat"` sessions belong to the person and aren't
  counted. A per-device cap across roots would be another key in the same object.
- **Deeper trees.** A grandchild is a side chat of its parent: its parent's MCP server
  creates it, attributes its messages, offers it `report_result`, and is the only one
  that hands its worktree back. Reports go one level up only: the grandchild reports to
  its parent, never to the root, and the parent's turns still report to the root when
  they end, including a turn that a report started. A report to a parent that is itself
  a side chat ends by reminding it to call `report_result`. The desktop lanes card and
  the rollup's "3 side" show one level at a time, while Needs you, "1 needs you", Next
  needs you and Stop all cover the whole tree, and a grandchild's banner opens it beside
  the top-level chat. The phone apps follow the same rules (`crates/mobile-link`).
- **Cloud.** A chat on a Cloud computer is a chat on a device: the same depth. Only a
  delegated chat on an old per-chat Cloud machine stays one level deep (the edge
  answers `too_deep`, and `create_chat` says so instead of trying).

### What agents are told

Live rounds on real Claude (design doc §9) showed that where a piece of guidance sits
decides whether a model follows it, not only what it says:

- **Claude defers MCP tools.** Until a model loads a tool, it sees only the tool's
  name, so a description can't teach a habit the model hasn't yet decided to use. The
  guidance a model needs before it picks a tool therefore lives in the server
  instructions too, and the guidance it needs at the moment to act rides in what the
  tools return.
- **Claude Code keeps only the first 4,096 characters of a stdio server's
  instructions** (2.1.318: `CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH`, default 4096; tool
  descriptions get 4,096 until loaded and 16,384 after). The instructions are about
  6,300 characters, so their order is the priority: chats and hosts, delegation,
  providers and limits, Mesh, then visuals. Later paragraphs (inline pages, Computer
  Use, designs, simulators) are cut for Claude and rely on their tools' descriptions. A
  side chat's own paragraph goes first, so for a side chat the cut falls in the visuals
  paragraph instead. Before O9 that paragraph came last, and no Claude side chat ever
  saw it. `delegation_guidance_fits_claude_codes_instruction_cut` keeps the delegation
  guidance inside the limit.

Where each piece lives:

| Guidance | Server instructions | Tool descriptions | In results and messages |
| --- | --- | --- | --- |
| Fan out together | "Delegating" paragraph | `create_chats`, `send_messages`, `create_chat`, `send_message` | — |
| A worktree for parallel writers | "Delegating" | `create_chats`, `create_chat`, `worktree` | — |
| Wait, or end the turn and rely on reports | "Delegating" | `wait_for_chats`, `create_chats`, `create_chat`, `report` | The report's closing line |
| Side chats call `report_result` | A side chat's instructions start with it | `report_result` | The routing header on every message from the parent, and the end of a report to a middle chat |
| Answer questions or leave them to the person | "Delegating" | `wait_for_turn`, `respond_to_input` | `pendingInput`; the report's "is waiting for an answer" line |
| Merge with git, then `archive_chat { remove_worktree }` | "Delegating" | `archive_chat`, `create_chats`, `get_chat` | `handBack` in a wait's turn and after a report's result |
| Depth and budget | "Any provider…" paragraph | `create_chat`, `create_chats` | The refusal names the setting, the running chats and what to do |

Live check on a real agent (`crates/mcp/examples/orchestration-live.rs`, which
also says how to start the isolated engine it needs; build `halterio` too, since
`--example` builds only the example):

```sh
cargo build -p halterio && cargo build -p halterio-mcp --example orchestration-live
target/debug/examples/orchestration-live \
    --port 49890 --data-dir <data> --work <dir> \
    [--scenario scripted|natural|wake|wake-busy|wake-natural|result|result-wait|result-natural|handback|handback-natural|attention|rejected|rejected-wake|budget|depth2|depth-refused] \
    [--model …] [--parent-model …]
```

## Smoke recipe

```sh
BIN=target/debug/halterio
{ echo '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}'
  echo '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_chats","arguments":{"limit":5}}}'
  sleep 5; } | HALTERIO_IPC_PORT=28655 HALTERIO_DATA_DIR=/path/to/that/engine/data $BIN mcp
```

`create_chat` with `"prompt": "Reply with exactly the word pong", "wait": true`
against a live daemon returns the assistant's `pong` in a few seconds; archive
the chat afterwards with `archive_chat`. Unit tests (`cargo test -p halterio-mcp`)
drive the whole tool set against an in-memory stub `RpcService`.

An isolated stdio instance is available with
`cargo run -p halterio-engine --example mcp_standalone_smoke`. It provides a temporary
project, an origin coordinator and a scripted `codex` adapter (`smoke-1`) returning
`pong`. Discover its ids with the list tools, create `kind: "chat"` with a prompt
and `wait: true`, then check `read_chat`, `send_message` and a mixed batch. The
profile is removed on exit. This checks MCP dispatch and engine execution without
changing your running app's sessions or requiring provider credentials.

The `mcp_standalone_session_executes_on_the_selected_device` test in
`device_routing` additionally runs two engines with a shared registry and device
relay, verifies execution on the selected host (and absence of execution on the
caller), and retrieves responses through MCP.
