# Design canvas

Status: D1–D6 built (2026-10-25), D5 being the project canvas (§9), on macOS, Windows
and Linux. Tasks are tracked as **D1–D6** in
[IMPLEMENTATION_PLAN.md](../IMPLEMENTATION_PLAN.md#phase-8-design-canvas).

A **Design** side-pane surface where an agent builds clickable HTML designs and the
user looks at them, points at an element and says what to change. It follows Claude
Design's model (designs are HTML written by the agent) rather than Pencil's (a vector
scene graph with its own editor). With HTML designs, agents edit with the file tools
they already have, the design lives in the repo, and handing it to an implementation
chat is just a path.

## 1. What a design is

- An HTML file under `designs/` in the chat's checkout, e.g. `designs/onboarding.html`.
  It may reference assets by relative path, and they must live under `designs/` too
  (`designs/assets/logo.svg`, `designs/shared.css`): the view loads nothing outside
  `designs/`, nor any file or folder whose name starts with a dot (§3). Web fonts,
  images and CDN scripts load over `https`.
- `designs/design-system.md` (optional) describes the project's tokens, type, colour
  and components. The agent writes it once per project from the codebase and reads it
  before every design.
- **Tweakable values.** A CSS custom property declared in a `:root` rule with a
  trailing `@tweak` comment gets a slider in the pane:

  ```css
  :root {
    --radius: 12px;      /* @tweak 0 32 1 */
    --gap: 24px;         /* @tweak 0 64 4 */
    --accent: #6d5efc;   /* @tweak color */
  }
  ```

  Grammar: `/* @tweak <min> <max> [step] */` for a number with an optional unit taken
  from the current value (`px`, `rem`, `em`, `%`, none, …), `/* @tweak color */` (or
  `colour`) for a colour. Without a step a number moves by 1, or by a hundredth of the
  range when the bounds or the value have decimals. The comment follows the
  declaration on the same line (after or before its `;`). Only top-level `:root` rules
  (also in a selector list such as `html, :root`) in the design's own `<style>` blocks
  count: rules inside `@media` and other at-rules, linked stylesheets
  (`designs/shared.css`), malformed comments (`min ≥ max`, a step ≤ 0, extra words) and
  numeric tweaks whose value isn't a number are ignored, and a name declared twice
  keeps its first declaration. Dragging applies the value live with `style.setProperty`;
  releasing writes it back into the file (only that declaration's value text changes).
  The parser and writer are `crates/ui/src/design/tweaks.rs`.

## 2. Surface (UI)

`RightSurface::Design` in the chat's side pane (`crates/ui/src/shell/design_pane.rs`,
native view in `crates/ui/src/design/`).

- **Toolbar:** a **Page | Canvas** toggle (Canvas is the project canvas, §9), the
  design picker (every `designs/**/*.html` in the checkout), viewport
  presets (Fit, Desktop 1440, Tablet 834, Mobile 390), mode toggle
  (Browse · Comment · Edit text), a tweaks toggle (only when the open design has
  `@tweak` variables; shown or hidden per chat, shown by default), reload, and a "⋯"
  overflow menu (Export PNG, Export PDF, Implement this, Reveal file).
- **Viewport presets** set the page's layout width; the view scales it to fit the pane
  (page zoom = pane width / preset width: `WKWebView.pageZoom`, WebView2's
  `ZoomFactor`, WebKitGTK's zoom level), so media queries see the preset.
- **Live reload:** the surface watches the checkout (`WatchWorkspaceFiles`) and
  reloads when the open design or any file under `designs/` changes, keeping scroll
  (if the page doesn't say where it's scrolled within 500 ms, a busy script, it reloads
  without). `designs/exports/` and hidden paths (a segment starting with a dot, such as
  the engine's `.halterio-save-<uuid>.tmp` temps) are ignored, so an export or a canvas
  write doesn't reload the page. The watcher follows the engine connection (a
  reconnect gets a new watch), and stops when the chat's Design state is dropped (the
  tab closes, the chat is deleted or archived) or after five failures in a row that
  say the chat is gone.
- **Links between pages:** the view follows the document the main frame commits to
  (`didCommitNavigation`; not the helper's `loaded.path`, which `history.pushState` can
  change). A link to another design moves the view to it: the picker, the tab, text
  edits, tweaks (read from the new file), comments, exports and screenshots all use that
  file. A link to a file of the chat's that isn't a design (an image, a text file)
  shows it, with a hint under the toolbar ("mark.svg isn't a design: editing, tweaks
  and comments are off here" · Back to *design*); edits, tweaks, comments and exports
  are off until the view is back on a design.
- **Tweaks** (`shell/design_pane/tweaks.rs`): when the open design declares `@tweak`
  variables, a strip under the toolbar shows one row per variable: its name, a slider
  and the value for numbers; for colours a swatch with a hex field (applied live as you
  type a valid `#rgb`/`#rrggbb`/`#rrggbbaa`, saved on Enter or after a pause) and six
  preset swatches (the design's original value first). Sliders apply live while dragged
  and save on release. **Reset** puts back the values the design had when it was opened
  in this session (writing them to the file). The source is read again after every
  load, so the rows follow the agent's edits. More than six rows scroll.
- Opening: the surface picker, the `/design-canvas` composer command (not `/design`, which Claude Code uses for Claude Design) (`design_command.rs`:
  `/design-canvas <what to design>` sends the design workflow below and opens the chat's
  Design surface; in a new thread there's no chat to open
  yet and the agent's `design_open` opens it; a side chat leaves the pane alone), or
  the agent calling
  `design_open` / `design_screenshot` (the pane opens on the Design surface for that
  chat, like the Computer surface does).

## 3. Serving and isolation

Designs are loaded from a custom scheme, **`halterio-design://<chat>/<path>`**, by a
dedicated web view that is never the general browser.

- **macOS:** a `WKURLSchemeHandler` registered on the design view's configuration.
  Each request is answered with the bytes from the `ReadDesignAsset` RPC (below), so
  designs from a remote device's checkout load the same way as local ones.
- **Windows:** WebView2 (`design/windows_webview.rs`) in an environment of its own
  (its own user-data folder, `halterio-webview2-design` in the temp folder, with
  `halterio-design` registered as a secure scheme with an authority), never the
  browser's. Each view is InPrivate in a profile of its own. Requests from every frame
  reach `WebResourceRequested`, which defers them until the bytes arrive. The page is a
  DirectComposition visual in the window's overlay layer, like browser tabs; GPUI
  forwards the pointer to it, and app shortcuts pressed while it has the keyboard go
  back to the app (Ctrl+A/C/V/X/Z/Y stay with the page).
- **Linux:** WebKitGTK in a helper process of its own (`design/linux/helper.c`,
  `halterio-webkit-design`, never the browser's helper), one page per view with an
  ephemeral web context each and `register_uri_scheme`; the helper asks the app for
  each file. Pages render offscreen and GPUI paints their frames and forwards the
  pointer and keyboard, as for Linux browser tabs.
- Elsewhere the surface shows a note that the Design preview needs macOS, Windows or
  Linux; the MCP tools answer with the same message.
- **What's served:** only paths under `designs/` with no segment starting with a dot
  (`.git`, `.env`, `.drafts/`), checked by the engine on the path and on the real file
  once links are followed (`designs/` must be a real folder in the checkout; a link
  under it to `.env` or `src/` is refused), and mirrored by the scheme handler, which
  answers anything else with a 404 without asking the engine. HTML, CSS, scripts and
  other non-media files stop at 5 MiB, images, video, audio and fonts at 25 MiB. A view
  answers at most 6 scheme requests at once; the rest wait their turn (a request WebKit
  stops while waiting is dropped).
- **Content Security Policy:** HTML and SVG documents are served with
  `default-src 'self' https: data: blob: 'unsafe-inline'; script-src 'self' https: data:
  blob: 'unsafe-inline' 'unsafe-eval'; style-src …; font-src …; img-src …; media-src …;
  connect-src 'self'; form-action 'none'` (`model::DOCUMENT_CSP`). Fonts, styles,
  scripts and images still come from CDNs; `fetch`, XHR, WebSockets, EventSource and
  beacons can only reach the chat's own `halterio-design://` files.
- **Navigation policy:** top-level navigation only within `halterio-design://<chat>/`.
  Links to `http(s)` open in the user's browser, but only from a view that's on screen,
  within a second of a trusted key or pointer press in the page (the helper posts a
  `gesture` message for those; WebKit marks a script's `a.click()` as a link
  activation too, so that alone doesn't count), at most one link per gesture and one
  per second. Hidden views (another chat's, the canvas's thumbnail renderer) never
  open one. Every other scheme (`halterio:`, `file:`, `javascript:` at top level) is
  refused. Subresources may load over `https` (fonts, CDNs). WebKitGTK doesn't say
  which frame a navigation is for, so on Linux a navigation a frame may make (to
  `https`, `about:blank`, `about:srcdoc`) passes the policy, and the main frame is
  held to the chat's designs when its load starts (anything else is stopped there).
- **Threat: a design reading the checkout.** A design is HTML an agent wrote, maybe
  from content it was fed, so its scripts are untrusted. They run with the page's
  origin, and everything the scheme serves is same-origin to them: before this was
  limited, `fetch('/.env')` or `fetch('/.git/config')` returned the file, and the page
  could send it anywhere. Now the page can read only `designs/` (which the agent wrote
  and the user sees), and `connect-src 'self'` stops it posting what it read with
  `fetch`/XHR/beacons. Residual: a page can still put what it read into the URL of an
  `https` image, script, style or frame (a beacon), since those must load from CDNs; so
  don't keep secrets under `designs/`.
- **Bridge isolation:** the app's helper script and its message handler live in a
  private world: a `WKContentWorld` (macOS 11+), a `WebKitScriptWorld` with the handler
  registered in it (Linux), or, on Windows, which has no content worlds of its own, an
  isolated world from the DevTools protocol (`Page.addScriptToEvaluateOnNewDocument`
  with a `worldName`) whose only way out is a `Runtime.addBinding` bound to contexts of
  that name. Windows takes binding calls only from that world in the main frame (by
  execution context), and runs the app's calls into the helper there
  (`Runtime.evaluate` with its context). Page scripts can't see the helper, call the
  handler or forge messages. The web view uses a non-persistent data store (Windows:
  InPrivate; Linux: an ephemeral context) and has no access to the IPC token,
  `halterio://` links or the preview proxy's login routes.
- **Message set** (helper → app), fixed and validated on the Rust side, each a JSON
  object with `type`:
  `console {level, message, source?, line?}`, `error {message, source?, line?,
  stack?}`, `loaded {path, title, width, height}`, `pick {selector, tag, text,
  html, rect:{x,y,width,height}}`, `textEdit {selector, before, after, truncated?}`,
  `gesture {}` (a trusted key or pointer press, at most four a second; not reported to
  the engine). Unknown types and oversize payloads (> 64 KiB) are dropped. `loaded` is
  reported to the engine with the path the view committed to, not the page's.

## 4. Agent tools (`halterio mcp`)

Implemented in `crates/mcp/src/design.rs`; the engine's `design` module brokers them
to the UI that hosts the chat's Design surface. All take the calling chat from
`HALTERIO_CHAT_ID`.

| Tool | Does |
| --- | --- |
| `design_open {path, viewport?, canvas?}` | Show a design in the chat's Design surface (opens the pane, in Page mode); `canvas: true` shows the project canvas instead (`path` optional) |
| `design_screenshot {path?, viewport?, fullPage?}` | Render the design (default: the open one) and return it as an image |
| `design_console {clear?}` | Console messages and uncaught errors since the last load |
| `design_selection {}` | The element the user last picked (selector, text, html snippet, rect) |

The server instructions get a **Designs** paragraph: where designs live, that they're
self-contained HTML, to read/create `designs/design-system.md` first, to declare
`@tweak` variables for spacing/radius/colour, to check the result with
`design_screenshot` and `design_console` before replying, and (§9) that each project's
canvas is `designs/canvas.json`, that new designs appear on it by themselves, and how to
add frames to put variants side by side (the frame schema in one line).

## 5. Engine broker

`crates/engine/src/design.rs` + `crates/engine/src/rpc/design.rs`. RPC names live in
`halterio_rpc::methods`.

| Method | Caller | Params → Result |
| --- | --- | --- |
| `ReadDesignAsset` | UI scheme handler | `{chatId, path}` → `{mime, base64}`. Path is relative to the chat's checkout, normalised, must be under `designs/` with no segment starting with a dot (also once links are followed, §3); ≤ 5 MiB, or 25 MiB for images, video, audio and fonts. **Forwardable** (remote checkouts) |
| `WriteDesignExport` | UI overflow menu | `{chatId, path, base64}` → `{path}`. `path` must be a `.png`/`.pdf` directly in `designs/exports/` (created if missing; the folders on the way must be real folders in the checkout, not links); ≤ 25 MiB; replaced atomically. **Forwardable**. Needed because `WriteWorkspaceFile` writes only existing text files |
| `WriteDesignCanvas` | UI canvas | `{chatId, text, expectedHash}` → `{written, hash}`. Writes the project canvas, exactly `designs/canvas.json`, if the file's content hash (SHA-256 of its bytes, hex) is still `expectedHash` (`null`: the file must not exist); otherwise writes nothing and answers `written: false` with the current hash. The text must be a JSON object ≤ 1 MiB; `designs/` must be a real folder (created if missing), the canvas a regular file; replaced atomically; writes from one engine are serialised. **Forwardable** |
| `DesignOpen` | MCP | `{chatId, path?, viewport?, canvas?}` → `{}`; queues an `open` request for the host (`canvas: true` makes `path` optional and the request carries `canvas: true`) |
| `DesignScreenshot` | MCP | `{chatId, path?, viewport?, fullPage?}` → `{mime, base64, width, height}`; waits ≤ 20 s for the host. Without `path`, the request carries the design the chat last loaded (`loaded`'s path, if it's still a design file), so it works after the UI restarted |
| `DesignConsole` | MCP | `{chatId, clear?}` → `{entries:[{level, message, source?, line?, at}]}` |
| `DesignSelection` | MCP | `{chatId}` → `{selection?}` |
| `WatchDesignRequests` | UI (stream) | `{}` → a stream of `{requestId, chatId, kind: open\|screenshot, path?, viewport?, fullPage?}` |
| `DesignRespond` | UI | `{requestId, ok, mime?, base64?, width?, height?, error?}` → `{}` |
| `DesignReport` | UI | `{chatId, kind: console\|error\|loaded\|selection, ...}` → `{}`; console ring buffer of 200 entries per chat, cleared on `loaded`. The broker remembers at most 64 chats (the least recently used go) and forgets a deleted chat |

`DesignReport` kinds: `console {level, message, source?, line?}`, `error {message,
source?, line?, stack?}` (stored as `level: "error", uncaught: true`), `loaded {path,
title, width, height}` (clears the console; `DesignConsole` returns it as `page`) and
`selection {selection}` (the picked element as opaque JSON, `null` to clear; fields sent
inline instead of under `selection` are stored as the selection). `loaded` is posted on
window `load`, after inline scripts have run, so the helper holds the console entries and
errors of a page that's still loading (at most 200) and posts them right after `loaded`;
the UI sends its reports one at a time, in order. The engine stamps `at`
(unix ms) and cuts messages at 2000 and stacks at 4000 characters. `DesignConsole`'s
`clear` empties the buffer after returning it. `DesignOpen` doesn't wait for the UI;
`DesignRespond` for an unknown or already answered `requestId` is ignored. A `viewport`
is `fit|desktop|tablet|mobile` or a width of 240–3840 CSS px (a number or a string like
`"1280"`). `path`s are checked to name a file under `designs/` (the rule `ReadDesignAsset`
applies) before a request is sent, and arrive normalised (`designs/a.html`). The MCP
tools hand engine errors to the agent without the RPC plumbing (`DesignOpen: bad
params: …` reads as the cause alone). The UI's reports queue holds at most 256: past
that the oldest console/error entries go, never a `loaded` or `selection`.

**Hosting (UI, `crates/ui/src/shell/design_host.rs`).** The shell subscribes to
`WatchDesignRequests` once per engine connection and resubscribes when the connection
is replaced. `open` shows the Design tab for the chat: on screen if it's the current
chat, otherwise remembered in that chat's pane (open, on Design) without switching
chats. `screenshot` (one at a time) reloads the design in the chat's own design view
if the page shows that file now (otherwise opens it), waits for it to load, snapshots
it and answers once. Each request has 18 s from its arrival (under the engine's 20 s):
one still queued with less than 2 s left is dropped unanswered, without opening the
Design tab, and the load wait (≤ 15 s) is bounded by what's left. Snapshots of one view
run one at a time (a full-page one grows the view; the next waits), and one that hasn't
come back after 12 s is given up so the rest can go. A view that
isn't on screen (another chat, a closed or fit-hidden pane) is still attached to the
window, hidden, and laid out at the requested viewport (Desktop 1440×900, Tablet
834×1194, Mobile 390×844, Fit at the pane's last size); `takeSnapshot` paints a hidden
view's page. On Windows and Linux a hidden page is throttled, so it renders (without
being shown) while it's laid out for a capture and while one runs. Windows captures with
the DevTools protocol's `Page.captureScreenshot` (a full page beyond the viewport,
without resizing the view); Linux with `webkit_web_view_get_snapshot`, scaled to the
page's scale on the helper's reader thread. Images are drawn at CSS px × the backing
scale (the window's scale factor) and capped at 2000 px wide (viewport shots: 2000 px
on the long side; full page: 8000 px tall). Other platforms answer with the
unsupported note.

Only the broker methods are local-only (not in `forwardable`), like Computer Use:
the MCP server and the UI both talk to the engine on this device. When no UI is
subscribed to `WatchDesignRequests`, `DesignOpen`/`DesignScreenshot` fail with
"Open Halterio to render designs".

## 6. Feedback loop

- **Comment mode:** hovering outlines elements; clicking one opens a comment box
  anchored to it. Saving stages a `ReviewComment` with a new `CommentSource::Design
  {selector}` on the composer, so it's folded into the next message the same way diff
  comments are (`comments.rs`), cited as `designs/x.html › selector` under a "Design
  comments" header. The selection is also reported to the engine
  (`design_selection`). The box is a GPUI deferred draw placed next to the element
  (below it, else above, clamped to the pane), which paints above the native page and
  takes the pointer while it's open; the helper keeps the element outlined
  (`highlight(selector)`). Enter stages, Escape cancels.
- **Edit text mode:** double-click a text element to edit it in place; Enter or a
  click elsewhere commits, Escape cancels. The helper posts `textEdit` only for trusted
  (user) events. Text over 8000 characters (before or after) is cut and flagged
  `truncated`; such an edit is always staged as a comment, never written. On commit (`shell/design_pane/edit.rs`) the design's source is read
  through `ReadWorkspaceFile` and matched (`crates/ui/src/design/source_edit.rs`): the
  source is split into text runs (the text between two tags, outside comments,
  `<script>`, `<style>` and `<textarea>`), and a run matches when, after decoding
  character references (`&amp;`, numeric, the common named ones) and collapsing
  whitespace (no-break spaces included) to single spaces and trimming, it equals the
  element's old text normalised the same way. Exactly one match: that run is replaced
  (its surrounding whitespace kept, the new text escaped: `&`, `<`, `>`, no-break
  spaces) and written with `WriteWorkspaceFile` against the content hash just read, so
  a file the agent changed in between is never overwritten; on such a conflict the
  edit is matched once more against the new text. A toast says "Saved to x.html", and
  live reload shows the file. No match (text built by a script, an element with nested
  markup such as `<em>`, an unknown entity), several matches, or a failed write: the
  change is staged on the composer as a design comment, `Change the text of this
  element from "…" to "…".`, with the toast "Added to your next message as a comment
  for the agent" (staged, not sent, like other comments).
- **Comment on frame** (project canvas, §9): the same comment box, next to a whole
  frame; it stages a design comment whose selector is `body (whole page, mobile 390 px)`
  (cited as `designs/x.html › body (whole page, mobile 390 px)`).
- **Implement this:** puts "Implement the design in `designs/x.html` in this codebase.
  Use the project's existing components and styles, match the layout, spacing and
  copy, and keep `designs/` unchanged." into the chat's composer draft (after any text
  already there) without sending it, and focuses the composer.
- **Reveal file:** opens the design file in the pane's editor (a File tab).
- **Export:** PNG (a full-page snapshot, capped like agents' full-page shots at
  2000 × 8000 px) and PDF (one page as tall as the document, at its CSS size: macOS
  `createPDF` (11+); Windows `Page.printToPDF` in the screen media, or the runtime's
  `PrintToPdfStream` on older runtimes; Linux GTK's "Print to File" printer, in the print
  media, or a full-page snapshot on one page where printing isn't available). Print lays
  a page out a little taller than the screen, so a PDF that spills onto a second page is
  printed again, taller (up to three times); the extra is the page's background at the
  bottom. Written as `designs/exports/<name>.png|pdf` through
  `WriteDesignExport` (`designs/a/b.html` → `a-b`). A toast names the file. Exports and
  canvas writes go through a temp named `.halterio-save-<uuid>.tmp`, created
  exclusively (`O_EXCL`, so a link planted under that name isn't followed) and renamed
  over the target.

## 7. Deviations and notes

- Tweak and text-edit writes go through `ReadWorkspaceFile`/`WriteWorkspaceFile`
  (compare-and-swap on the content hash), so they work for remote checkouts too.
- Toasts are opaque while a native page (a design page or a browser tab) is presented
  in the window (`toast::set_over_native_page`, set by the shell each frame), because
  the page shows through translucent material and washes the text out; elsewhere (the
  canvas included) they keep the frost. The overflow menu is opaque for the same
  reason.
- Tweak saves of one design are written one at a time; saves asked for meanwhile are
  merged and go next with the latest values, so the file ends up with the last one.
- The `/design-canvas` command is offered where the preview runs (macOS, Windows, Linux).
- Linux: `<select>` popups and the page's context menu don't open (WebKitGTK would
  draw them in windows of the offscreen helper); typing reaches the page as key events,
  without the platform input method; the pointer shows a hand over links and a text
  cursor over editable text (a crosshair in Comment mode) rather than the page's CSS
  cursor.

## 8. Not in scope (yet)

- Pencil-style vector editing. Agents can drive Pencil through its own MCP server.

## 9. Project canvas (D5)

Every design of a project on one infinite board, side by side, at the viewports that
matter. **Canvas** in the toolbar's Page | Canvas toggle
(`crates/ui/src/shell/design_pane/canvas.rs`; the pure model, with its tests, is
`crates/ui/src/design/canvas_model.rs`).

### Storage

- Each project's canvas lives in its repo: **`designs/canvas.json`**, next to the designs,
  committed with them. Every chat of a project shares it through its checkout. A
  worktree chat has its own checkout, so it sees (and edits) its branch's copy, which
  merges like any other file.
- The UI keys canvas state by checkout (device + root), not chat: two chats on the same
  checkout show the same board, camera (pan, zoom) and selection. That state is in
  memory only; the arrangement is in the file.
- Schema (version 1):

  ```json
  {
    "version": 1,
    "frames": [
      {"id": "landing-desktop", "path": "designs/landing.html", "viewport": "desktop", "x": 0, "y": 0, "label": "Landing"},
      {"id": "landing-mobile", "path": "designs/landing.html", "viewport": "mobile", "x": 1560, "y": 0},
      {"id": "settings-desktop", "path": "designs/settings.html", "hidden": true}
    ],
    "groups": [
      {"id": "onboarding", "label": "Onboarding", "x": -64, "y": 1400, "width": 2078, "height": 1100}
    ]
  }
  ```

  A frame is one design at one viewport: `viewport` is the wire form used elsewhere
  (`desktop|tablet|mobile|<px>`; `fit` reads as desktop), `x`/`y` its top-left in board
  px, `label` optional. Its size is the viewport's width × the height a design is
  rendered at off screen (Desktop 1440×900, Tablet 834×1194, Mobile 390×844, a width W:
  W × 0.625W clamped to 640–1200): the first screen, not the full page, so the layout
  never depends on content. `hidden: true` marks a design removed from the canvas.
  Groups are labelled regions drawn behind the frames.
- **Reading is tolerant:** missing `version` is 1; ids are filled in
  (`<design>-<viewport>`, `marketing/landing.html` → `marketing-landing-mobile`) and made
  unique (`-2`, `-3`…, in linear time however many duplicates there are); `./` prefixes are dropped; a frame without both `x` and `y` is auto-placed; a
  missing or unknown viewport is Desktop. Entries that aren't a design (no path, not
  under `designs/`, in `designs/exports/`, not an object) and malformed groups are kept
  aside and written back unchanged; unknown fields of frames, groups and the file are
  kept. A newer `version` is read as far as it goes, and the board refuses to change
  it. Text that isn't a JSON object, or over 1 MiB, is an error: the board keeps the last
  good arrangement, says so in a note, and refuses edits until it's fixed.
- **Writing is stable:** pretty-printed, one frame or group per line (moving a frame
  changes one line), known fields in a fixed order (`id, path, viewport, x, y, label,
  hidden`; groups `id, label, x, y, width, height`), unknown ones after them sorted by
  name, coordinates as integers. The file is written only when the user changes the
  arrangement (move, add a viewport, remove, move a group, show removed designs), never
  because the board was opened.
- Writes go through `WriteDesignCanvas` (§5) with the hash last read. On a conflict (an
  agent changed the file) the UI reads it again and re-applies its edit (up to three
  tries); edits are queued and written in order. The board shows an edit at once.
- **Live reload:** the checkout watcher's change to `designs/canvas.json` re-reads it (an
  agent's arrangement shows up), and a change to a design re-renders its frames (any
  other change under `designs/`, such as shared CSS, re-renders them all).
  `designs/canvas.json` doesn't reload the page in Page mode.

### Layout

- Listed frames go where the file puts them. Every other `designs/**/*.html` (not in
  `designs/exports/`, not hidden) and listed frames without a position are
  **auto-placed** at Desktop in rows below everything placed (left-aligned with it, 120 px
  apart, 200 px between rows, wrapping after 6400 px).
- An edit first **pins** the auto-placed frames where they are (writes their positions),
  so nothing jumps when what's placed changes; after the first arrangement every design
  on the board is listed. Designs added later still appear auto-placed.
- **Remove from canvas** deletes the frame's entry; when it was the design's last
  visible frame it writes `{"id", "path", "hidden": true}` so the design doesn't come
  back auto-placed. The file is never touched. A note at the bottom ("1 design removed
  from the canvas · Show", also in the board's menu) removes the hidden entries.

### Board

- Drawn by GPUI, not web views. Each frame is a PNG of the design at its viewport,
  rendered by one hidden `DesignView` per project with the off-screen snapshot path
  agents' screenshots use (`attach`, `stage_offscreen`, `when_loaded`, a 300 ms settle,
  `snapshot_within` at most 1440 × 2400 px: about 1× for Desktop, 2× for Mobile), one at
  a time (the renderer is let go 10 s after its last render, so the last design's
  scripts don't keep running; the next render makes a new one), frames in view first (nearest the middle), off-screen frames not at all until
  scrolled to. Thumbnails are cached in memory by (path, viewport) with a generation the
  watcher bumps; a stale picture stays up with a small spinner until the new one lands,
  a failed re-render keeps the last good one. A canvas that goes (its last chat's
  Design tab closes, or the chat is deleted or archived) takes its thumbnails out of
  GPUI's image cache. Placeholders: the design's name and a
  spinner while rendering, a warning with the reason if it couldn't render, "File not
  found" for a listed file that's gone. Frames, groups and labels outside the view
  (plus a margin) aren't drawn; images are GPUI `img` elements scaled by the camera.
- **Pan:** drag empty space, or two-finger scroll / the wheel. **Zoom:** pinch, ⌘- or
  ctrl-scroll (around the pointer), the toolbar's − / percentage (back to 100%) / +, and
  **Fit all** (the toolbar, the board's menu; also the first view of a project). Zoom is
  10%–200%; Fit all never goes past 100%.
- **Select** a frame by clicking it or its label: an accent outline and an accent label
  chip. **Move** by dragging: the frame follows on the 8 px grid and is written on drop.
  Groups move by their label chip, with the frames whose centre is inside them.
  **Double-click** a frame: Page mode on that design at that viewport.
- **Labels** above each frame, at a fixed size: the label (or file name) and, muted,
  the file name and viewport; a frame narrower than 100 points on screen is labelled by
  its viewport ("Mobile"). Hidden below 56 points.
- **Frame menu** (right-click, or the "⋯" on the label when hovered or selected):
  Open, Add viewport → Desktop / Tablet / Mobile (the viewports the design already has
  are ticked; a new frame goes to the right of its source, past any frame in the way),
  Comment on frame (§6), Implement this, Remove from canvas. Right-click on empty space:
  Fit all, Show removed designs, Reload. The toolbar's reload re-reads the file and
  re-renders every frame.
- The board fills the pane and follows its size, including the pane's expand button
  (the camera stays where it was; Fit all fits the new size). The tab reads "Design ·
  Canvas".
- `design_open {canvas: true}` opens the chat's pane in Canvas mode; a `design_open` with
  a path switches back to Page mode.

### Limits

- Thumbnails show the first screen at the frame's viewport, not the whole scroll
  height, and aren't interactive (double-click to use the page).
- Groups are created by editing `canvas.json` (agents or by hand); the board moves them
  but doesn't draw, resize or rename them.
- The camera isn't saved across launches; only the arrangement is.
