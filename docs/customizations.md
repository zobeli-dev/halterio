# Customizations

A customization is something an agent adds to Halterio's window on this computer: a chip above
the message box, an item in the session's title bar, a badge on sidebar rows, a clock on the
new-session canvas, a panel of its own, an item in the sidebar's navigation with a page of its
own. It can also draw **in place of** some of Halterio's own
(sidebar rows, the session's title, the new-session heading) and hide a few parts.
The agent writes it with the MCP tools below and its own file tools, and Halterio reloads it on
every save. Customizations are local: there's no package, store or sharing.

A customization keeps working as Halterio updates. It depends only on the customization API
described here, which Halterio holds stable ([Updates](#updates)).

## The folder

`~/.halterio/customizations/<id>/` (`%LOCALAPPDATA%\Halterio\customizations\<id>\` on Windows):

| File | What it is |
|---|---|
| `halterio-customization.json` | The manifest: id, name, and what it asks for |
| `init.luau` | The window code. It places views in the window's slots |
| `service.luau` | Optional. The headless half, run by the engine |
| `*.png`, `*.jpg`, … | Optional. Pictures its views show ([Pictures](#pictures)) |

### Manifest

```json
{
  "id": "checkout-status",
  "name": "Checkout status",
  "description": "The branch and how many files changed, beside the message box.",
  "api": 1,
  "service": "service.luau",
  "capabilities": ["service", "commands"],
  "commands": ["git"]
}
```

- `id`: 2 to 40 lowercase letters, digits and dashes, the same as the folder's name.
- `api`: the customization API it's written for. `create_customization` writes the newest; one
  without the field runs under API 1. A customization written for an API this Halterio doesn't
  offer yet is listed as broken and says to update Halterio. It rarely changes:
  [when it does](#when-api-changes-and-when-it-doesnt).
- `entry`: the window code, `init.luau` unless named.
- `capabilities`: `service`, `commands`, `network`, `window`. Leave it out for a customization
  that only draws beside Halterio's own: that one turns on as soon as it's saved. `window` doesn't
  have to be named: Halterio adds it when the code uses `replace` or `halterio.hide`.
- `commands`: the programs the service runs, by name as found on the PATH (`git`, `gh`).
  A shell, an interpreter (`sh`, `bash`, `python3`, `node`, …) or a program that starts others
  (`env`, `xargs`, `find`, `sudo`, …) is refused, and so is a path.
- `network.hosts`: the only hosts the service may reach (`api.github.com`, `*.example.org`,
  `localhost:8080`). Without it, any public address.

The JSON Schema is `crates/customize/src/halterio-customization.schema.json`.

## Capabilities and approval

| Capability | What it allows |
|---|---|
| (none) | Draw in the window, beside Halterio's own. The code runs in a sandbox with no files, no programs and no network |
| `window` | Draw in place of Halterio's own, or hide parts of it: it could show a session's title or status as something it isn't |
| `service` | Run `service.luau` in the engine, with no window open |
| `commands` | From the service, run the programs `commands` names, as you |
| `network` | From the service, make HTTP requests |

Each capability waits for the person. Halterio shows a toast and lists the customization as
"Waiting for you" in **Settings → Customizations**. **Review…** opens the approval window, which
says what it asks for in Halterio's own words. Nothing of the customization runs until the person
allows it.

The approval is bound to the capabilities as they were shown and to the service's code
(`service.luau`): their digest. Window code, names and descriptions can change freely, also in a
customization that was allowed to replace Halterio's own. Asking for
more (another program, another host, a new capability) or changing the service's code asks again.
The person's decisions are kept in `{data_dir}/customization-approvals.json`, outside the folder
agents write in.

### What holds

Each of these is tested (`crates/engine/src/customizations/tests.rs`,
`crates/engine/tests/customizations_mcp.rs`, `crates/rpc/src/lib.rs`):

- **An agent can never allow a customization.** Agents' MCP servers dial the engine with an
  agent-scoped token (`ipc-token-agent`). The engine refuses that caller, and other devices, any
  Allow, any "turn back on", any removal, and any call to a service. Only the app's full-token
  connection can.
- **No capability is granted without asking.** `service`, `commands`, `network` and `window` each
  wait, and the service can't be called meanwhile. The window refuses `replace` and
  `halterio.hide` to code that hides them from the check.
- **Changed capabilities or service code ask again.** A stale approval can't be replayed, and a
  service edited after it was allowed doesn't run until the person allows it again.
- **A snapshot shows the customization only.** `customization_status {snapshot: true}` gives the
  agent the part of the window its customization draws in, never the rest of the window.
- **`commands` never reaches a shell or a path.** The manifest check refuses shells,
  interpreters, launchers and paths. At run time the guard (`crates/customize/src/guard/`)
  runs only the named program from the PATH, with no shell, a filtered environment, git hooks off
  and git/gh arguments restricted.
- **The network stops at the guard.** Requests never reach link-local space (such as
  `169.254.169.254`), `0.0.0.0` or multicast, even when named. They reach this device or your
  network only when `hosts` names the host exactly. Every address a name resolves to is checked,
  the connection goes to a checked address with no proxy, and each redirect is checked before
  it's followed.
- **A failing customization can't break the window.** A build, handler or callback that errors
  or runs past its budget draws nothing. After 3 failures the window turns the customization off
  and says why; editing its files turns it back on.
- **Halterio's own is always the fallback.** What a customization replaces stays in the app. It
  draws whenever the replacement returns nil, fails, or is turned off, and so do the parts it
  hid (`crates/ui/src/customizations/mod.rs`, tests).
- **Nothing draws before it's checked.** Each load runs the code and builds every placement once
  with a sample `ctx`. Code that fails the check draws nothing at all, not even its placements
  that would have worked.
- **The API only grows.** Everything a customization can use is recorded in
  `crates/customize/api/v1.json`. A change that removes or renames any of it fails the tests that
  run on every pull request (`crates/customize/src/api.rs`).
- **The approval window is out of reach.** It shows no customization content, Allow arms only
  after 800 ms, and Computer Use never sends input to Halterio's windows.

**Known gap:** an agent with a shell and full access runs as you and can read
`~/.halterio/ipc/ipc-token`, the app's full token. Closing it needs a user-presence check on Allow
(Touch ID or Windows Hello) or an OS-protected token. That's a follow-up.

## Window code (`init.luau`)

Luau, in the same sandbox and with the same `ui.*` nodes as `show_visual`: `ui.column`, `ui.row`,
`ui.text`, `ui.button`, `ui.toggle`, `ui.tabs`, `ui.slider`, `ui.link`, `ui.stat`, `ui.table`,
`ui.chart`, `ui.canvas`, `ui.scene`, `ui.rule`, `ui.space`, `ui.icon`, `ui.image`. Colors are
theme tokens (`muted`, `accent`, `success`, …), so it looks native in every theme.

```lua
halterio.place { at = "#chat-composer", after = function(ctx)
  if not ctx.session then return nil end         -- nil draws nothing here
  return ui.text { ctx.session.branch or "?", size = "xs", color = "muted" }
end }
```

| Call | What it does |
|---|---|
| `halterio.place { at, before \| after = function(ctx) … end }` | A view in a slot (top level only). One copy per match: each sidebar row gets its own |
| `halterio.place { at, replace = function(ctx) … end }` | A view in place of Halterio's own, where the slot offers it ([below](#in-place-of-halterios-own)). Once per slot |
| `halterio.hide { selector, … }` | Hide parts of Halterio's own window ([below](#hiding-parts)). Top level only |
| `halterio.api` | The API number its manifest names |
| `halterio.panel { title, build = function(ctx) … end }` | A panel tab, opened from the right panel's picker (one per customization) |
| `halterio.page { title, icon?, build = function(ctx) … end }` | An item in the sidebar's navigation and the page it opens ([below](#a-page-in-the-sidebar)). One per customization |
| `halterio.call(method, args, function(value, err) … end)` | Call the service. `err` is `reason: message` (`not_approved`, `unknown_method`, `failed`, `timeout`, `offline`, …) |
| `halterio.every(seconds, fn)` | A timer, every 1 s at least (top level only) |
| `halterio.refresh()` | Build every view again |
| `halterio.now()` | Seconds since 1970, to the millisecond |
| `halterio.date(seconds?, "utc" \| "local")` | `year, month, day, hour, min, sec, ms, weekday` (1 is Monday), `yday`, `offset` (seconds east of UTC). Now, here, by default. The sandbox has no `os.date` |
| `print(…)` | A line in `customization_status`'s logs |

Handlers (`on_click`, …) change state, and Halterio builds the view again after each one. So do
service callbacks and timers.

**Limits:** 64 MB per customization, 50 ms per build, handler or callback, and 250 ms for loading
`init.luau`. Builds slower than 1 ms per node, or 8 ms for all of one customization's views in a
frame, are flagged as slow in Settings and in `customization_status`.

### Slots

`describe_elements` returns this list. These are the only places.

| Selector | Where | Room | `replace` |
|---|---|---|---|
| `#chat-composer` | Above the message box, in the row where staged attachments and review comments sit | One line, 24 px high, drawn as a chip | No |
| `#session-header` | After the open session's title in the title bar | One line, 22 px, about 240 px wide | The agent's glyph and the title |
| `.session-row` | Each sidebar row's corner, before its time | 14 px high, about 64 px wide. Built once per row | The row's lines |
| `#new-session` | The new-session canvas, centred under the message box | A block up to 560 × 200 px: a clock, a few stats, a `ui.canvas`. Halterio's mark and headline make way when the window is short | The mark and the headline |
| `#panel` | A tab of its own in the right panel | A whole pane: anything, including charts, canvases and 3D scenes | No |
| `#page` | An item of its own in the sidebar's navigation, under Pull requests, and the page it opens | A whole page under Halterio's page title | No |

Every slot's `ctx.session` holds `id, title, status (working, needs_you, errored, done, idle),
harness, device, cwd, branch, project, updated` (seconds since 1970 of its last message, to the
minute). It's read-only, and `nil` on the new-session canvas. `ctx.project` is the session's
project, or the canvas's. In `.session-row`, `ctx.row` holds `selected`, `compact` and `height`
(the pixels the row's lines get).

### A page in the sidebar

```lua
halterio.page { title = "Dashboard", icon = "home", build = function(ctx)
  return ui.column { gap = 12,
    ui.text { "Coming soon…", size = "lg", weight = "semibold" },
    ui.text { "For " .. (ctx.project or "every project"), color = "muted" },
  }
end }
```

The item sits under Halterio's own (New session, Automations, Pull requests), drawn
the same way from `title` and the glyph `icon` names (`list` unless named; the names are under
[Glyphs and pictures](#glyphs-and-pictures)). Clicking it opens the page in the main area: Halterio
draws the title and `build` draws the rest, with the whole `ui.*` vocabulary. Back and forward
reach it like any page. `ctx.session` is nil; `ctx.project` is the sidebar's project filter, or nil
under "All projects". A customization adds one page. With the customization off, the item goes.

### In place of Halterio's own

```lua
halterio.place { at = ".session-row", replace = function(ctx)
  if ctx.row.compact then return nil end          -- nil: Halterio draws its own
  return ui.row { gap = 6, align = "center",
    ui.icon { ctx.session.status == "working" and "play" or "chat", size = 12 },
    ui.text { ctx.session.title, size = "sm", truncate = true, grow = true },
  }
end }
```

| Slot | What `replace` draws in place of | What stays Halterio's |
|---|---|---|
| `.session-row` | The row's lines: project, title, status, time, branch, pull request | The row: its height (`ctx.row.height`), hover and selection, the click that opens the session, its menu and its drag. Rows in the command palette, and a row being renamed |
| `#session-header` | The agent's glyph and the session's title. One line, 22 px high | The bar and its buttons |
| `#new-session` | The colour mark and the headline above the message box. A block up to 560 × 120 px | The message box and everything under it. A window too short for the block shows neither |

- **Halterio's own is the fallback.** It stays in the app and draws whenever the build returns
  nil, fails, or the customization is off. So return nil for the cases you don't draw (a compact
  row, a status you don't handle).
- One customization replaces a slot at a time: the first by id whose build drew.
- A replaced row loses what Halterio's lines carried: "Settle" on hover, the pull request badge,
  renaming in place (double-click still renames: that row is Halterio's own while it's edited).
  The row's menu still has all of them.
- `before` and `after` views in the same slot draw as before, beside whichever lines show.

### Hiding parts

```lua
halterio.hide { "#new-session-mark", ".session-row-agent" }
```

| Selector | What it hides |
|---|---|
| `#new-session-mark` | Halterio's colour mark above the new-session headline |
| `#new-session-headline` | The new-session headline, and the mark above it |
| `#new-session-summary` | The line under the new-session message box ("3 running · 2 need you") |
| `#session-header-agent` | The agent's glyph before the open session's title |
| `.session-row-agent` | The agent's glyph before each sidebar row's title |

These are the only parts that hide; each is a hook in Halterio's own code, and the list grows one
hook at a time. A customization that only hides (no `halterio.place`) is a whole customization.
Turned off or failing, what it hid shows again.

### Glyphs and pictures

`ui.icon { "branch", size = 12, color = "muted" }` draws one of Halterio's glyphs (8 to 64 px,
`muted` unless coloured). The names are part of the API, not Halterio's icon files:

`archive`, `arrow-down`, `arrow-left`, `arrow-right`, `arrow-up`, `bell`, `bolt`, `bot`, `branch`,
`calendar`, `chat`, `check`, `chevron-down`, `chevron-left`, `chevron-right`, `chevron-up`, `clock`,
`close`, `cloud`, `copy`, `download`, `error`, `eye`, `file`, `folder`, `github`, `globe`,
`halterio`, `home`, `info`, `key`, `laptop`, `list`, `minus`, `moon`, `paperclip`, `pen`, `phone`,
`pin`, `play`, `plus`, `pull-request`, `refresh`, `search`, `settings`, `star`, `stop`, `sun`, `tag`,
`target`, `terminal`, `trash`, `warning`.

<a id="pictures"></a>`ui.image { "art/cat.png", height = 48, fit = "contain" | "cover", radius = 8 }`
shows a picture from the customization's folder (`width` too, to fix both sides). A picture is a
plain file in the folder or one folder down, ending in `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp` or
`.svg`: 2 MB each at most, 32 pictures, 8 MB together. Halterio reads them for the code, which
still has no files of its own; a link is never followed. Changing a picture loads the
customization again. A name with no picture, or a glyph this Halterio doesn't draw, keeps its box
empty.

In a `ui.row`, a `ui.column` without a `width` fills the row's spare width. Give it a `width` to
keep a `justify = "center"` row centred.

## Service code (`service.luau`)

Runs in the engine on a thread of its own, once allowed.

```lua
halterio.serve("status", function(args)
  local r = halterio.run("git", { "status", "--porcelain=v1", "--branch" }, { cwd = args.cwd })
  if r.status ~= 0 then error(r.stderr, 0) end
  return { text = r.stdout }
end)
```

| Call | What it does |
|---|---|
| `halterio.serve(name, function(args) … end)` | Answer `halterio.call(name, …)` (top level only). `error(…)` fails the call |
| `halterio.run(program, args, { cwd, stdin, timeout, env })` | `{ status, stdout, stderr }`. Needs `commands`. Status `-1` means it hit its timeout (60 s by default, 300 s at most) |
| `halterio.fetch(url, { method, headers, body, timeout })` | `{ status, headers, body }`. Needs `network`. 4 MB at most, 5 redirects |
| `halterio.get(key)`, `halterio.set(key, value)` | Its own store, kept between runs (1 MB) |
| `halterio.json.encode(v)`, `halterio.json.decode(s)` | JSON |

**Limits:** 64 MB, and 2 s of Lua work per call. Time spent waiting on a program or a request
doesn't count. A service starts on its first call and stops after 5 idle minutes, when its files
change, or when it's turned off.

## Updates

A customization is written once and then has to keep working. Three things make that hold.

**1. It depends on an API, not on Halterio's code.** Everything it can use is in this guide: the
manifest's fields, the slots and what their `ctx` holds, the parts that hide, `halterio.*`,
`ui.*`, the glyph names and the colour tokens. Within an API number Halterio only adds. Nothing
is renamed or removed, whatever Halterio's own interface turns into: a replaced row is drawn from
`ctx.session`, not from Halterio's row.

That rule is tested. `halterio_customize::api::describe()` reads the API off the code that
implements it, and three tests hold it to `crates/customize/api/v1.json`:

- everything in the snapshot is still offered (a removal or a rename fails);
- the snapshot lists everything offered, so an addition is recorded on purpose:
  `HALTERIO_UPDATE_API=1 cargo test -p halterio-customize api::`, which refuses to write a
  snapshot that lost anything;
- the customizations in `crates/customize/api/v1/`, written against API 1 and pinned by their
  SHA-256, still load, build every placement and answer their service calls.

They run on every pull request (`scripts/ci/test-core.sh`). A change that can't be made by adding
becomes API 2: Halterio then offers both, and a manifest that says `"api": 1` keeps the API it
was written for.

**2. Halterio's own is the fallback.** What a customization replaces or hides stays in the app,
and nothing of a customization draws before its code has loaded and built every placement once
with a sample `ctx`. So the worst an update can do to a customization is turn it off; the window
is whole either way.

**3. An update that breaks one says so, and an agent fixes it.** The window remembers which
Halterio each customization last passed its check under (`customizations-checked.json` in the data
folder). The same code failing under a newer Halterio is told apart from code an agent is still
writing:

| What failed | What happens |
|---|---|
| New or edited code | It's listed with its error, as before. The agent editing it reads why in `customization_status` |
| The same code that passed under another Halterio | It's turned off at once. A toast and its row in Settings → Customizations say which update it stopped working with, with **Fix with an agent**: a new session with the customization, the two versions and the error already in the message box, for the person to send. Editing its files turns it back on |

`HALTERIO_CUSTOMIZATIONS=off` starts Halterio with no customization running, should one ever get
in the way of reaching Settings.

### When `"api"` changes, and when it doesn't

`"api"` says which API the code was written for. It's a fact about the code, not a setting to
try values on.

**An agent writing or fixing a customization:**

| Situation | The manifest's `"api"` |
|---|---|
| Making a new one | `create_customization` writes it. Leave it |
| Editing its code, adding a placement, a capability, a picture | Leave it |
| Halterio updated and it still works | Leave it. Nothing to do |
| Halterio updated and it broke ("Fix with an agent") | Leave it. Fix the code against `describe_elements` |
| Using something `describe_elements` lists that a later Halterio added to the same API | Leave it. Additions don't change the number. (An older Halterio doesn't have them, which only matters if the folder is copied to one) |
| `describe_elements` says `api` is higher than the manifest's, and you rewrite the code for the newer API on purpose | Raise it to that number, in the same edit as the code |
| It's listed as broken: "written for customization API N … Update Halterio" | Don't lower it. The code uses what API N has: tell the person to update Halterio |

Never raise it past what `describe_elements` reports, and never change it alone to make an error
go away.

**An agent working on Halterio itself** follows the rule in [AGENTS.md](../AGENTS.md): adding to
the API records the addition in `crates/customize/api/v1.json` and changes no number and no
manifest; only a change that can't be made by adding becomes API 2, and API 1 keeps working
beside it.

## The agent's loop (MCP)

| Tool | What it does |
|---|---|
| `create_customization { id, name, description?, capabilities?, commands?, hosts? }` | Makes the folder with a starter manifest, `init.luau` and `service.luau` (if any). Returns the folder |
| `list_customizations` | Each one's status (`on`, `waiting`, `declined`, `off`, `broken`) and why |
| `describe_elements` | The API of this Halterio: its number, the slots (with what `replace` draws in place of), the parts that hide, the glyphs |
| `customization_status { id, snapshot? }` | Status; what the window made of it (each placement and its side, how many it drew, the parts it hides, errors, slow builds, logs, `brokeOnUpdate`) and `serviceStatus` (running, methods, load error, logs). With `snapshot`, a PNG of the part of the window it draws in (macOS) |

The loop: create it, write the files, check `customization_status`, fix, save again. When it
asks for capabilities, tell the person it waits in Settings → Customizations. The agent can't
allow it.

**A change to Halterio's window is a customization, not an edit to Halterio.** That holds even
when Halterio's own repository is the project the agent works in: it edits Halterio's code only
when the person says they're developing Halterio itself. When they want something
`describe_elements` doesn't offer, the agent says so, names the closest thing it does offer, and
asks. `create_customization` and `describe_elements` both say this.

## Reference

`crates/customize/examples/checkout-status`: a composer chip showing the branch, ahead/behind and
changed files, with the git work in its service. `crates/customize/examples/gmt-clock`: a dial and
the time in GMT on the new-session canvas, built again every second; it asks for nothing.
`crates/customize/examples/own-rows`: sidebar rows and the session's title drawn in place of
Halterio's, and two parts hidden. `crates/ui/examples/customizations-fixture.rs` shows every
surface, and one customization an update broke. To see one in the real window:
`HALTERIO_SIDEBAR_CUSTOMIZATION=<its init.luau> cargo run -p halterio-ui --example sidebar-fixture
--features project-palette-fixture` (add `HALTERIO_SIDEBAR_CANVAS=1` for the new-session canvas).

## Code map

| Where | What |
|---|---|
| `crates/customize` | Manifest, digest, guard (`guard/`), slots and hideable parts, window runtime, service runtime, pictures |
| `crates/customize/src/api.rs`, `api/` | The API as a contract: `describe()`, the snapshot, the pinned API 1 customizations |
| `crates/visual/src/node.rs`, `prelude.luau` | The `ui.*` nodes, `ui.icon` and `ui.image` among them |
| `crates/visual/src/shared.rs` | The sandbox, shared by a customization's views |
| `crates/rpc/src/caller.rs`, `ipc_auth.rs` | Caller identity and the agent-scoped token |
| `crates/engine/src/customizations*` | Scan, watch, approvals, services, guarded fetch, RPCs |
| `crates/mcp/src/customizations.rs` | The agent's tools |
| `crates/ui/src/customizations/` | The host (views, replacements, hidden parts, the check before drawing), `checked.rs` (which Halterio each one passed under), `glyphs.rs` (glyph names to icons), the approval window, snapshots |
| `crates/ui/src/settings/customizations.rs` | Settings → Customizations |
| Hooks (marked `Halterio:`) | `composer.rs` (chips), `shell/tabs.rs` (header, its replacement), `shell/canvas_summary.rs` (the canvas, its heading's replacement, hidden parts), `shell.rs` (row badges, the row's replacement, `RightSurface::Customization`, `Route::Customization`, Settings), `shell/sidebar_nav.rs` (a page's item), `shell/customization_pane.rs` (panels, pages) |
