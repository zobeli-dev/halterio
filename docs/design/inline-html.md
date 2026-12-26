# Inline HTML pages

> **Since DAN-101, agents aren't offered `show_html` or `html_preview`.** `show_visual` covers
> charts, dashboards and live views natively on every platform, and an HTML page is a design
> (`designs/`, `design_open`). Pages already in chats still render as described here.
> `HALTERIO_SHOW_HTML=1` offers the tools again. See [mcp.md](../mcp.md#inline-pages).

Status: shipped on macOS, on the versions in `PAGES_PASSED_MACOS` with a WebKit train in
`PAGES_PASSED_WEBKIT`. Everything else shows the tile, Linux and Windows until §7's lists are
done. Task **T10** in
[Phase 10 of the plan](../IMPLEMENTATION_PLAN.md#phase-10-ideas-from-t3-code).

An agent calls `show_html` with a page, and the page appears in the transcript. The
agent's HTML is hostile: it may have been written from prompt-injected content, so it
gets no network, no storage and no way to reach the app.

The design in five lines:

- **Tool:** `show_html {title, html | path, assets?}`, built on the path `show_visual`
  already uses. `html_preview` lets the agent look at a page first.
- **Storage:** one file in the host's uploads folder, one `html` part in the doc. Every
  client reads the file from the owning device with `ReadAttachmentChunk`.
- **Inline it's a picture.** A page is rendered off screen, once, and drawn as an image.
  No web view ever lives in the virtualized transcript.
- **Click opens it live** in the chat's side pane at full size, one live page per window.
- **Reuse:** the three Design hosts, with a `ViewPolicy` that swaps the CSP, the
  navigation rule and the scripts. No new scheme and no new helper binary.

## 1. What already exists

**`show_visual` is most of the plumbing.** Halterio already shows agent-authored charts
inline: a Luau script, drawn natively ([visuals.rs](../../crates/ui/src/visuals.rs)). Its
path from tool to pixels is the one this design copies:

| Step | `show_visual` | `show_html` |
| --- | --- | --- |
| Tool | `crates/mcp/src/tools.rs`, offered only inside a chat | `crates/mcp/src/html.rs`, same rule |
| RPC | `PublishVisual`, `LocalOnly` in `policy.rs` | `PublishHtml`, `LocalOnly` |
| Store | `{uploads}/{id}-visual.luau` | `{uploads}/{id}-page.html` |
| Event | `AgentEvent::Visual` through `Sessions::inject_event` | `AgentEvent::HtmlPage`, same |
| Doc | `kind: "visual"`, path and title on `path` and `name` | `kind: "html"`, same fields |
| Row | `RowKind::Visual`, one `Entity` per row in a `HashMap` | `RowKind::HtmlPage`, same |
| Bytes | `read_attachment_bytes` from the `owner` device | same |

**`show_visual` stays the default for charts.** It's native, costs nothing to draw, needs
no sandbox and matches the theme by construction. `show_html` is for what it can't do: a
page the agent already has, a JavaScript library, free SVG or CSS layout. Simple diagrams
stay Mermaid in Markdown. Designs stay files under `designs/`: a design is project work
that lives in the repo, a page is chat output.

**The Design view is most of the sandbox.** `DesignView` has an isolated view per
page, a custom scheme, a private script world, a navigation policy, off-screen layout and
snapshots ([design-canvas.md](design-canvas.md) §3, §5). The project canvas already draws
HTML as PNG thumbnails, rendered by a hidden view that's let go 10 s after its last
render. That is the shape used here.

**T3 Code ships this.** Read at `701e13cebb` (`packages/shared/src/htmlRender.ts`,
`apps/server/src/htmlRender/HtmlRender.ts`, `apps/server/src/mcp/toolkits/html/`). It's a
web app, so a sandboxed iframe in a DOM timeline costs it almost nothing. Halterio has no
DOM, which is why these differ:

| | T3 Code | Halterio | Why |
| --- | --- | --- | --- |
| Inline | a live iframe | a picture, live on click | §4 |
| Height | agent's value, server measures 9 widths in headless Chrome, client fits live up to 20,000 px | measured by the viewer, once per width, shown up to 1,200 px | no headless Chrome here; nothing refits |
| `vh` units | rejected at publish, because a frame that fits a page which follows the frame grows forever | allowed | the loop is real (§4.2), but nothing here refits |
| Theme | bootstrap script spliced into the stored HTML by scanning for `<head>` | a private-world script at document start; the stored bytes stay the agent's | no HTML scanner to get wrong |
| Images | a regex inlines absolute paths in the page | an explicit `assets` map | `show_visual` has the same shape; no guessing at paths |
| Size | 512,000 chars of input, 25 MiB page | 4 MiB page | §3 |
| Network | remote URLs load | none | §5 |
| Sandbox | opaque origin (`sandbox` attribute or CSP) | the same, from a CSP header | kept |
| Links | `postMessage` to the host | navigation policy, then a confirmation | no parent frame to post to |
| Preview | `html_preview` in headless Chrome | `html_preview` through the UI | §2 |

## 2. How the agent sends it

Two tools in a new module, `crates/mcp/src/html.rs`, with the same rule as `show_visual`:
offered only when `HALTERIO_CHAT_ID` is set, and useful only during a turn.

**`show_html`**

```json
{
  "title": "Latency by region",
  "html": "<!doctype html>…",
  "path": "reports/latency.html",
  "assets": { "logo.png": "docs/logo.png" }
}
```

`title` is required, and exactly one of `html` and `path`. `path` is read by the MCP
server on the agent's machine. It exists so a bundled page doesn't have to pass through
the model's output a second time.

**`path` and `assets` stay inside the working directory.** This read isn't the agent's
own file access: it isn't a shell command, so a harness's approval prompt or deny rule
never sees it, and the result is stored and readable by paired devices. Without a limit,
`show_html {path: ".env"}` would make a secret into a page with no prompt. So both are
resolved with links followed and must land inside the process's working directory, which
is the agent's. A UNC path is refused before anything touches it, because on Windows
looking at one reaches that host with the user's credentials. A `path` must also be an
`.html` or `.htm` file, by its resolved name, that starts with `<`. A file outside that
can still become a page through `html`, after the agent reads it the ordinary way.

`assets` maps a name
to a path, as in `show_visual`. The page refers to a file as `asset:logo.png`, anywhere
(an `src`, a CSS `url()`, a string in a script), and the MCP server replaces that exact
text with a `data:` URI. Assets must be images, judged by their bytes, so a renamed
`id_rsa` can't be pulled into a page. Replacing a literal token needs no parsing, and it
leaves one self-contained file for every client to fetch.

The server also prepends `<!doctype html>` when the page has none: a bare fragment
otherwise renders in quirks mode (§4.2).

**What comes back.** The host can't know who reads: a Mac can host for an iPhone and a
Linux box for a Mac, so one honest message goes everywhere, with no version check in the
MCP server. A reader without pages gets only the title, so the agent is told to say the
page's main point:

```json
{
  "page": { "id": "h:…", "title": "Latency by region", "bytes": 48213 },
  "message": "Shown as a picture to readers on macOS with a tested WebKit; anywhere else the reader sees only its title. Don't repeat the page, but say its main point in your reply."
}
```

**Errors** are `isError` text the model can act on, and nothing is shown:

| Case | Message |
| --- | --- |
| Too large | `This page is 5.2 MiB with its assets inlined; the limit is 4 MiB. Use smaller images or fewer libraries.` |
| Network reference | `This page loads https://cdn.jsdelivr.net/npm/d3@7/… and pages have no network. Inline it (write it into the page, or bundle to a file and pass path), or use an image in assets.` |
| Asset not an image | `asset 'x.txt' is not a PNG, JPEG, GIF, WebP or SVG image.` |
| Unknown token | `The page uses asset:foo.png but assets has no foo.png.` |
| Both or neither | `Pass html or path, not both.` |
| Outside the folder | `.env is outside your working directory. Read it yourself and pass it as html.` |
| Not a page file | `notes.txt is not an .html file.` or `key.html doesn't start like an HTML page.` |
| Blank | `The page is empty.` |
| Not UTF-8 | `reports/latency.html is not UTF-8 text.` |
| No turn | `This chat has no running turn on this device; show_html only works from inside a turn.` |

The network check rejects rather than warns, because a warning arrives after a broken
page is already on screen. It's a small scanner that skips comments and the bodies of
`script` and `style`, and looks at `src`, `href` and `srcset` on `script`, `link`, `img`,
`source`, `video`, `audio` and `iframe` for `http:`, `https:` and `//`. `a href` is
allowed. It's a courtesy to the agent and not a security boundary. The CSP is the
boundary, and whatever the scan misses just fails to load.

**`html_preview {html | path, assets?, width?, appearance?}`** runs the same checks,
renders without showing anything, and returns the image, the content height and the
console:

```json
{ "contentHeight": 612, "console": [{ "level": "error", "message": "x is not defined", "line": 12 }] }
```

with the PNG as an image block, like `design_screenshot`. Width is 240–1600 CSS px,
default the transcript's; `appearance` is `light` or `dark`, default the app's. It's
worth a tool because the cost of a blank card is otherwise paid by the reader. It goes
through the Design broker, because rendering needs the UI: a new `htmlPreview` kind on
`WatchDesignRequests`, answered with `DesignRespond`, 20 s at most. With no UI on the
device it fails with `Open Halterio to preview pages`, the same rule as
`design_screenshot`. A page needs no preview to be shown: `show_html` still works on a
device with no UI, and the page is rendered by whoever opens the chat.

Console text comes from the page, so it's untrusted input to the agent, the same as
anything it reads with `design_console`. Nothing from a page reaches the model unless
the agent asks with `html_preview`.

**Which harnesses.** All of them: the `halterio` server is injected into Claude, Codex,
Cursor, OpenCode, the ACP harnesses and Pi ([docs/mcp.md](../mcp.md)), and these are
ordinary tools on it. Pi sees `halterio_show_html`. Halterio's input stripping already
applies: `sanitize_tool_call` drops MCP inputs before the doc, so the HTML stays in the
host's run journal and never reaches the synced doc as tool input.

**Without MCP.** Title runs and a run with no served port get no Halterio tools, so the
tool isn't listed and the agent uses Markdown and Mermaid. No text form exists on
purpose: rendering fenced `html` blocks would run any HTML an agent quotes.

**Instructions.** The tool description carries the rules, and the server instructions
get one paragraph after the `show_visual` one: prefer `show_visual` for charts and
tables, and use `show_html` for a page, a library or free layout. The description says:

> Show a finished HTML page (chart, diagram, report) in this chat, above your final
> reply. On macOS 26 with a WebKit Halterio has tested, the reader sees a picture of it,
> taken about half a second after it loads, and clicks to use it live. Anywhere else, and
> after a Safari update until that WebKit is tested, they see only its title, so say the
> page's main point in your reply as well. Draw the final state at load, with no entry
> animation. Pages have no network: inline every script, style and font. Images go
> in `assets` and are referred to as `asset:name`. Use the CSS variables on `:root`
> (`--background`, `--foreground`, `--muted`, `--muted-foreground`, `--card`, `--border`,
> `--accent`, `--accent-foreground`, `--destructive`, `--warning`, `--success`, `--info`,
> `--code-background`, `--chart-1` to `--chart-6`, `--radius`, `--font-sans`,
> `--font-mono`), not fixed colours. Let the content set the height; avoid `vh`. Pages are
> sandboxed: storage APIs throw, `location.reload()` does nothing, there are no shared
> workers (a dedicated worker from a `blob:` URL is fine), `speechSynthesis` doesn't exist,
> audio and video play only after a click, and a link opens only after the reader confirms
> it. Call `html_preview` first if the page has scripts. At most 4 MiB.

## 3. Storage

**Where.** The engine writes `{uploads}/h_{uuid}-page.html`, written to a temp file and
renamed, as `store_visual` does. Ids are `h:<new_id>`, and the `:` becomes `_` before
`sanitize`, because on Windows `sanitize`'s `Path` reads `h:abc` as drive-relative and keeps
only `abc`. The doc holds `{id, path, title}`. The path never goes back to the agent.

**Which file is a page.** A row runs only a name of exactly that shape. A prefix wouldn't
do: an upload is `{id8}-{name}` and a peer chooses both, so `h_abcdef-x-page.html` can be
had, but the ninth character of an upload's name is always a `-`, which an `h_{uuid}` can't
have. The engine separately reads non-images only from uploads, so an `.html` in a checkout
isn't readable at all.

**Size: 4 MiB, on the final page,** with assets inlined. That fits d3 and a chart library
with room for images, and rules out little that a transcript should hold. It's also what
one read costs: `ReadAttachmentChunk` moves 45 KB a call, so 4 MiB is 93 calls, about 2 s
on a LAN and 9 s at 100 ms a round trip. `PublishHtml` sends the page in one local message;
worst-case JSON escaping is 24 MiB, well under the 512 MiB in `crates/rpc/src/ws.rs`.
The title is cut at 200 characters.

**Restart.** It survives, as visuals do: the doc and the file are both durable, and
the row renders again the first time it's painted.

**Retention.** Like every attachment, the file stays when the chat is deleted, because
nothing removes uploads today. This matters more for pages, which can hold what the agent
was looking at, so it goes in SECURITY.md (§5). Cleaning up uploads is a separate fix for
all of them.

**Doc compatibility.** A new kind instead of reusing `visual`, so an old build can't feed
HTML to the Luau loader. Old desktop builds turn the unknown kind into an empty text part,
which is invisible, and the iOS app ignores it. A part with no path becomes `Page
unavailable`, as visuals do.

**Reaching other clients.** The file is never mirrored to the edge. Every client reads
it from the owner, `entry.device_id`, the way visuals load.

| Client | How the bytes arrive | What it shows |
| --- | --- | --- |
| The host | `ReadAttachmentChunk` locally | the page |
| Controller over Direct Link | `ReadAttachmentChunk` with `targetDeviceId`. It's forwardable, and `Remote(Observe)`, so any pairing can read it | the page, rendered on the controller |
| Another synced device | the same call through the relay | the page, rendered on that device |
| Owner offline | the read fails | a tile: `Page unavailable`, the title, and `{device} is offline`. It retries when the row is painted, at most every 10 s, and keeps the picture, or the height of an evicted one, if it has one |
| iOS | the doc only | one line in the thread: `Page: {title}. Open it on a computer.` |
| Old desktop build | the doc only | nothing |
| `read_chat` over MCP | the doc only | `page: {title}` in the tool list |

**Reads are bounded,** because a forged doc can name any owner and have as many parts as
it likes. Reading stops as soon as the base64 passes what 4 MiB needs, rather than
fetching the general attachment limit first. At most 3 files are read at once across the
app, and each file once however many rows want it. A row that goes off screen gives its
interest up, and a read nobody wants stops. A read gets 60 s in all, and one that ran out
of time waits 60 s to try again, since it held a slot for all of that.

**iOS** gets the line and not a web view in T10. The app has no `ReadAttachmentChunk`
binding and no `WKWebView` today. It's a contained follow-up: the same CSP and the same
ephemeral store, in a full-screen view, with a read added to the link. The line is
in `LiveMapping.swift`, where the `switch part.kind` currently drops anything unknown.

## 4. Rendering

### 4.1 The decision: a picture, then a live page

**Inline is an offscreen snapshot drawn as an image. Clicking opens the live page in the
side pane.**

A live overlay would be a native view positioned over a list row. It fails on the things
the transcript is built around:

- **Clipping.** Rows fade under the glass composer and the frost samples GPUI's own
  scene. A native page can't take part in either: it would need an opaque composer
  whenever it's underneath, the same reason toasts go opaque over a page
  ([design-canvas.md](design-canvas.md) §7).
- **Scrolling.** The stick-to-bottom spring moves rows every frame. On macOS and Windows
  the native view is placed on present, after GPUI's frame, so a scrolling page lags
  its row. The side pane has never had to solve this, because nothing scrolls around it.
- **Count.** Every view is a process (§4.2). A long chat has as many as it has pages, and
  list overdraw keeps some alive off screen. Bounding that means swapping live views for
  pictures on the way out of view, so the picture path has to exist regardless.
- **Linux.** Each repaint of a live page is a whole BGRA frame over a pipe, about 5.8 MB
  for 728 × 500 at 2×. That's fine for one pane and bad for several rows.

Promoting the clicked row to a live view in place was rejected for the same reasons: it's
only the count that it solves. A picture scrolls, clips, fades and takes the pointer like
a generated image, on every platform, with one code path. What it gives up is hover and
animation until the click, and the tool description tells the agent so.

### 4.2 What was measured

Throwaway Swift programs, not committed, on macOS 26 (M1 Pro, Swift 6.4, WebKit from the
27.0 SDK). The session could not draw windows: an ordinary window in front reported
`occlusionState` not visible, with the screen not flagged as locked. Everything below is
true without a drawing display, but **a page on a visible display in a real window was
not observed**, and §7 lists it for a person to check.

| Question | Result |
| --- | --- |
| Can a hidden view load, measure and snapshot? | Yes, in a hidden subview of a window that was never shown and with no window at all. A loaded page snapshots in 3–8 ms. Growing the view to the page's height and capturing 1456 × 2250 px took 7 ms and the picture was right |
| First render in a process | 1.8 s, once. Later fresh views load in 38–140 ms |
| A fresh view and store per render | about 80 ms, load and snapshot. Reusing one view: 5 ms |
| Does `sandbox` in a CSP header work on a custom scheme? | Yes: `origin` is `null`; `localStorage`, `sessionStorage`, `indexedDB`, `caches` and `serviceWorker` throw `SecurityError`. The private world and its message handler still work, and page-world user scripts still run |
| `requestAnimationFrame` in a hidden view | **Never fires.** `visibilityState` is `hidden`, a canvas drawn in rAF is blank, and CSS transitions and animations stay at their start. Library charts come out empty |
| With rAF replaced by a timer at document start | Runs (about 12 ticks a second); the canvas appears in the snapshot |
| `document.getAnimations()`, then `finish()` each | Reaches the final state in the snapshot. Infinite animations throw, so they're paused at the start |
| **A borderless window at (-30000, -30000), view not hidden, `_setWindowOcclusionDetectionEnabled` off** | **The page runs normally:** `visibilityState` `visible`, rAF at full rate, CSS animations advance in real time, the canvas is in the snapshot. Worked with this machine not drawing |
| Exfiltration, against a loopback TCP and UDP listener | Control, no CSP: 15 hits (`img`, `script`, `css`, `@import`, background, SVG image, `fetch`, WebSocket, XHR, beacon, `<a ping>`, video, worker, STUN). With the CSP: **one hit, WebRTC's STUN packet** |
| Stopping WebRTC | `peerConnectionEnabled` off, or deleting `RTCPeerConnection` and friends in a page-world script at document start: `typeof` is `undefined`, zero hits. An injected `about:blank` frame gave no way back (`SecurityError`) |
| **Preconnect** (found by `html-page-fixture`, not these probes) | **With the CSP on, `<link rel=preconnect>`, static or injected, and any click on a link, a script's `a.click()` included, open a TCP connection** before the navigation policy is asked. The policy then refuses a page that has already connected, and a host name carries data out over DNS. Turning off WebKit's `LinkPreconnect` feature closes both: zero hits |
| **UA shadow trees** (reproduced from a security review) | With the CSP on, a style on `::-webkit-slider-thumb`, `::-webkit-slider-runnable-track`, `::-webkit-progress-bar`, `::-webkit-meter-bar`, `::file-selector-button`, `::placeholder` or the search, spin-button and colour-swatch parts reaches the network, and script can build the URL with secrets in it (`?secret=` arrived). WebKit skips the CSP in these trees. A same-document `<use>` of an `<image>` did not reproduce, in seven forms. An empty `_setAllowedNetworkHosts:` stops all of them |
| **Reports** (reproduced from the review) | A `<meta>` can name a `Reporting-Endpoints` and add a stricter CSP with `report-to`, and the report leaves with no CSP check. The empty allow-list stops it. `HTTPEquivEnabled` off doesn't: on WebKit 21624.5.1.11.3 the key is present and reads back off, through `_setEnabled:forFeature:` or `WKPreferencesSetHTTPEquivEnabled`, and the `<meta>` CSP still applies and the report still leaves. A second review read `Document.cpp` in `safari-7624.5.1.11-branch` as an early return when the setting is off; that isn't what this build does. Workers send no reports. |
| **What each fence misses** (`html-page-fixture`'s layers) | Without the CSP, sync XHR and shared workers get past the allow-list. Without the allow-list, UA shadow trees and reports get past the CSP. **A dead SOCKS proxy on the data store, with the CSP and the allow-list both out, stopped every TCP route measured** (66), reports to a real name included; take it out too and they all fire. It skips loopback by name, and QUIC goes past it and the allow-list alike |
| **Where the proxy reaches** | With the CSP and the allow-list out, from a shell here: `127.0.0.1` is skipped, and so is **this Mac's own LAN address**, with 67 hits whether the proxy is on or off. A real name, TEST-NET, an off-link `10.x` address, an unused address on this Mac's subnet and `.local` names, this Mac's own included, go to the proxy: the fence saw them and nothing else did. Link-local gives no hit and no fence connection. Reaching another machine for real isn't measured (§7) |
| **Synchronous loaders** | XSLT `document()`, `xsl:import`, `xsl:include`, external entities and external DTDs fetch nothing, with all layers on, with the fences out, and in a bare `WKWebView`, same-origin with no CSP, where `fetch` from the same page does. A page has no XML document of its own to run a stylesheet from. A worker's sync loaders are XHR and `importScripts`: the allow-list and the CSP each stop both |
| **The proxy's port** | Port 1 could be taken: an unprivileged `nc -l 1` binds the wildcard address and received the SOCKS greeting `05 01 00`, and a silent listener stalled the page. So the app binds `127.0.0.1:0` and holds it. An exact rival on that port is refused, with any options; a wildcard one binds with `SO_REUSEADDR` but got 0 of 8 connections |
| **A page copying itself** | A frameset can't navigate to a fragment in place, so `location.href = url + "#" + n` is a full load: 336 copies of the page in 8 s. A UA-shadow style naming `?1`, `?2`, … skips the CSP, and the allow-list passes a non-`http` scheme: 2,000 inputs gave 2,001 copies. A page now gets one document per load its host asks for: both give 1 |
| **Sound** | With no click, `audio.play()` played and `speechSynthesis` spoke. The gesture setting stops `<audio>`, muted `<video>` and `AudioContext`, which stays suspended; all three run with it out. Speech ignores it, so `SpeechSynthesisAPIEnabled` is off and the page-world script removes it, each enough alone. A click sent to the view plays. Anything else that makes a sound wasn't tried |
| **DNS** | `.local` names go out as multicast mDNS, which needs no root to watch, so this is measured: `<link rel=dns-prefetch>` looks a name up past the CSP and the allow-list, and `LinkDNSPrefetchEnabled` off stops it. `_setDNSPrefetchingEnabled:` is an empty stub: set to true, it still reads false |
| **Shared workers** | WebKit hosts one in **another WebContent process**, which `_webProcessIdentifier` doesn't name. A `for (;;)` in it stopped when the page's process died; a catastrophic regex burned a core for 1.2 s more, because a worker's termination waits for the regex engine. A dedicated worker runs in the page's process and dies with it |
| HLS from a `data:` playlist | The segment is fetched only with the CSP and the allow-list both out, and the proxy stops that too. The player holds up the load event for about 4 s, so such a page takes 4.5 s to render and can pass the 5 s load budget on a first render |
| Other navigation | `location.href`, `meta refresh`, form submit, `srcdoc`: stopped by the CSP or cancelled by the policy, with no hit. `alert` returns; `Notification.requestPermission()` answers `denied`; `navigator.clipboard.readText()` rejects |
| Links | `a.click()` reaches the policy as a link activation. `target=_blank` reaches it only with `allow-popups`, with no target frame; `window.open` doesn't reach it. Origin stays `null` |
| Theme from a private-world script at document start | The page sees the variables while parsing, the agent's CSS still wins, and `compatMode` is unchanged. A page with no doctype is `BackCompat` |
| `prefers-color-scheme` | Follows `view.appearance` |
| Transparent background | Works on macOS with `drawsBackground` off. Not used (§4.4) |
| `vh` | `100vh` + 50 px at height 400 reports 450, at 450 reports 500: T3's loop is real if a frame refits |
| A spinning page | `evaluateJavaScript` and `takeSnapshot` never return |
| **Freeing a view with a spinning page** | **The process keeps burning a core**, at least 12 s after the view was verifiably deallocated. `_close` and `_killWebContentProcess` don't stop it. `SIGKILL` on `_webProcessIdentifier` does, and the view's terminate callback fires in 4 ms |
| Memory bomb | Held 558 MB and was not terminated in 15 s |
| Memory per view | One process per view (6 of 6 distinct). 16 MiB physical footprint and 30 MiB RSS for a small page |

### 4.3 The render

```
row is painted, no picture for (id, width, scale, theme)
  → read the file from the owner (the text of recent pages is cached, 16 MiB in all)
  → PageRenderer queue: one at a time, painted rows first
      new DesignView with ViewPolicy::page(theme)
      stage at the row's width × 800
      when_loaded, ≤ 5 s
      in the private world: wait for document.fonts.ready, finish animations
      snapshot_within(full page, 2000 × 8000 px)
      unless the page is known to be still:
        the rest of 600 ms, then the same two steps again; a match makes it still
      kill the web process, drop the view
  → crop to 1,200 CSS px off the UI thread, decode to BGRA, swap into the row
  → remeasure the row
```

- **A fresh view per render,** because storage isolation between pages is then a fact of
  construction. It costs about 50 ms.
- **Waiting only for a page that needs it.** The 600 ms is for pages that go on drawing
  after load, and a resize used to pay it every time: about 680 of the 850 ms a render took,
  measured. So a render looks twice, and when the look just after load matches the last
  one, later renders of that page in the session wait only 100 ms, so that they look later
  than the first look did. The comparison needs no knowledge of how a page draws, so a
  timer, a canvas or a clock all count as moving and keep the wait. A page's first render
  keeps it too, because nothing is known yet. The first look is inside the 600 ms and adds
  nothing to the render.
- **One deadline of 8 s** covers load, settle and snapshot. Past it the process is
  killed and the row shows a tile: `This page didn't finish rendering`, with Open. A page
  that failed isn't retried on its own in that session, by that row or any other, so going
  back to a chat doesn't run it again. If it had a picture, for another width or theme, the
  picture stays. The last 1,024 failures are remembered.
- **A render that started finishes.** Rows go through a gate of their own in front of
  `PageRenderer`, one at a time, so a render still waiting can be dropped when its row
  scrolls away, and one running is seen through even if every row left. Its failure is
  kept for whoever comes back, and a row that was waiting when it failed doesn't run it.
- **Always kill.** The process is killed after every render, not only a hung one, because
  a page can start spinning after its picture is taken and freeing the view doesn't stop
  it. A view with its own fresh data store has its own process (§4.2), so the kill can't
  reach another page.
- **Measure once.** Height is read at the fixed 800 px stage, and the view is grown once
  to capture. A `vh` page may lose a little off the bottom. That's cosmetic, and it can't
  loop, so `vh` is discouraged and not rejected.
- **Width** is the row's content width, in CSS px at the window's scale. `MAX 8000 px`
  is the existing `SnapshotLimits::FULL_PAGE`.

### 4.4 In the transcript

`RowKind::HtmlPage { owner, path, title }` renders an `Entity<HtmlFrame>` held in a
`HashMap` by row id, exactly as `render_visual` does, so `transcript.rs` gains about 60
lines. The rest lives in `crates/ui/src/html_frame.rs`.

- **What's drawn.** A rounded card with a 1 px border: the native title on a small header
  (an icon, then the title), the picture under it. The header is GPUI's, so a page can't
  redraw it, and it marks the content as coming from a page. The picture is opaque on
  `--background`, the theme's surface colour, rather than transparent: alpha can be
  had on macOS, but not with the same certainty through WebView2's capture and WebKitGTK,
  and an opaque card reads the same on frost, a wallpaper or a plain theme.
- **Scrolling and clipping** come free: it's an `img` in a row. It paints like a
  generated image, with no per-frame work.
- **Height.** Before the first picture the row holds a placeholder of 240 px. Then it
  takes the picture's height, between 48 and 1,200 CSS px, and calls
  `diagram_layout_changed`, which remeasures the row and wakes the spring when pinned. The
  height is an aspect ratio, so the list measures it at any width with no feedback.
  Rows above the viewport don't shift what's visible, because the list anchors on an item
  and an offset. A taller page is cut at 1,200 px with the edge fade and `Open to see all`.
  1,200 at 2× is 2,400 px, the tallest image the project canvas has proved through GPUI's
  atlas. An empty page shows `This page is empty`.
- **Resize.** The picture scales at once, and a new render starts 120 ms after the width
  stops changing, keeping the old picture until the new one lands. The row height is
  scaled too, so the list doesn't jump at the swap more than the content really changed.
- **Theme and scale.** The theme is part of the cache key. A change re-renders rows as
  they're painted, keeping the old picture until the new one lands, so a theme flip costs
  the visible pages and no others.
- **Input.** A hover pill says `Open`, and the whole picture takes the click. Right-click
  is the shared image menu with only Copy image, since a picture has no file to point at;
  the PNG is made again from the decoded pixels. Text in a page isn't found by Find in chat
  and isn't in Copy message.
- **Memory.** Decoded pictures follow `tool_images.rs`: a 48 MiB budget counting CPU and
  GPU bytes, across every transcript in the app, side chats and subagent tabs included;
  only pictures unpainted for 2 s can go, and a painted one never does; a
  chat switch or a disposed transcript releases everything through `gpui::ImageSource`
  eviction. An evicted picture keeps its height, so scrolling back doesn't move the
  list. It re-renders, which is why the page text is cached. "Painted" means painted by its
  window's last draw as well as in the last 2 s: time alone would evict an idle row that's
  on screen. Renders are asked for only by painted rows; one whose row has gone
  unpainted for 2 s leaves the queue, and a row showing nothing goes ahead of one showing
  an older picture.

### 4.5 The live page

Clicking opens the page in a new side-pane surface, `RightSurface::Page(u64)`, keyed in
`Shell` like `PullRequest(u64)`. It uses the Design surface's page path as it is
(`macos_page`, `windows_page`, `linux_page`), with presentation, resize inset and right
occlusion, and none of the Design toolbar. The tab shows the title. A small strip above
the page says `Agent page · no network` and offers Reload and Close.

The pane opens expanded, covering the conversation, so a page gets the window and the
transcript isn't resized: its picture stays as it was, with nothing to scale or re-render.
Closing the page hands the panel back if opening it is what expanded it. A panel the
person expanded stays expanded, and the expand button still gives side by side, where the
picture does scale and re-render.

**At most one live page per window.** Opening another replaces it, and leaving the chat
closes it. A page's in-memory state isn't worth a process, and it reopens in 100 ms. So at
any moment there's at most **one renderer plus one live page per window.** The pane
scrolls the page itself, so nothing needs height feedback from it, and the `vh` loop can't
start. Closing kills the process, for the reason in §4.3.

Theme changes are applied live with the existing `set_var`, and again after a load, because
a reload brings back the theme the view was made with. A flip between light and dark makes
a new view instead, because `prefers-color-scheme` and `color-scheme` are fixed when one is
made and a page's state isn't worth a mismatch. A page reloads with Reload, and a page that
crashed shows the note the Design view already has.

A link waits in the strip with its host named and the whole URL under it, scrolling past
120 px with a line saying so, until the reader answers. A reload or a new page drops it. The
first link, or too-long notice, stays until it's answered and others are ignored meanwhile,
so a page can't swap what's in the strip on its way to being confirmed. Each button carries
the URL it drew, and a mismatch is refused. A URL over 8 KiB isn't offered at all, since the
reader has to be able to read all of what they confirm. The view drops it before copying it,
and a link activated by a real click still reaches the pane as `DesignEvent::LinkTooLong`, so
the strip says it was too long to show. A script's own click gets nothing, by the same gate
as any link.

**What Open takes.** The page knows its own width, and its URL's length sets the strip's
height, so it can put a button where Open will appear. Open is dim and takes a press only if
all three of these hold:

- **500 ms have passed** since the strip was first drawn and since the last press while
  Open was dead, in the strip or in the page. So a rhythm never gets past it, however long
  it runs. The window coming forward restarts it too.
- **The pointer has been 24 px from where it was at that first draw.** A cursor parked
  where Open came up has to leave and come back. This reads the platform's pointer, polled
  every 50 ms: GPUI's copy comes from events it receives, and a click on a link goes to the
  page's native view, so it can be stale exactly then. A press also counts as a position. If
  the pointer can't be known at the first draw, it's taken as parked wherever it's first
  seen, so a first press there doesn't count. That can't happen on macOS, where the platform
  always answers.
- **It isn't the click that activates the window.** macOS delivers that click
  (`acceptsFirstMouse`), and it's refused, and restarts the delay.

Someone who moves to Open and clicks after reading gets it the first time. What this doesn't
do is prove intent. A page can still ask for a click and then a move and a click elsewhere,
timed so the second lands on Open: the reader moved the pointer and clicked on a button
labelled Open link, under the URL, and that's an answer. So a page also runs out: after 3
links turned down, or 6 answered either way, the strip says so and offers no more until the
page is reopened. A reload doesn't reset that. Confirmed links count because confirming by
habit is the actual danger, and they get a higher limit because a report can honestly hold
several links worth following.

The strip's buttons can't be reached from the keyboard. Nothing in the main window moves
focus by Tab, and the page's view holds the keyboard while it's in use.

**Hidden pages.** A page out of sight, behind another tab, under a closed pane or on
another route, keeps its process for 30 s and then loses it, so one that spins doesn't burn
a core for as long as its tab stays open. Showing it loads it again. Quitting needs nothing
of its own: a page at 100% CPU was gone within 10 ms of the app exiting, 6 of 6, whether the
app quit or was sent `SIGKILL`.

### 4.6 Each platform

**macOS.** The renderer doesn't use the hidden view of `stage_offscreen`, because rAF
never fires there and library charts come out blank. It uses a borderless window of its
own at (-30000, -30000), ordered in with `orderFrontRegardless`, never key, ignoring the
mouse, excluded from the Windows menu and transient to Mission Control, with occlusion
detection off through the private `windowOcclusionDetectionEnabled` key. The key is
already used, behind a feature, for the Design fixture. The window exists only while
rendering: it's closed 10 s after the last render, the canvas renderer's idle time.
`Host::parent` becomes that window's content view, and `update_visibility` keeps the clip
shown for this hosting mode. The scale is passed in, since that window's backing scale
isn't the app window's, and snapshots keep `afterScreenUpdates` off, as the probes did:
`take_snapshot` would otherwise turn it on for a shown clip. If the key ever stops responding, the view stays hidden and a
page-world script replaces rAF with a timer and reports `visible`, which §4.2 shows works.
`finish()` runs either way.

The network is fenced three times, in §5's terms. `WKWebsiteDataStore.proxyConfigurations`
(public, macOS 14) points the page's own data store at a dead SOCKS proxy, the CSP is the
header, and an empty `_setAllowedNetworkHosts:` stops WebContent loading from the network;
`halterio-design:` isn't `http`, so the page still loads. WebRTC goes with
`_setPeerConnectionEnabled:`, and `LinkPreconnect`, `LinkDNSPrefetchEnabled`,
`WebTransportEnabled` and `SharedWorkerEnabled` with `_setEnabled:forFeature:` (§4.2). The
proxy's port is the app's own (`design/fence.rs`), bound on `127.0.0.1` and held while the
app runs. It drops and logs anything that arrives, because a connection there means both
WebContent fences failed, and it's the only proof the proxy took effect:
`proxyConfigurations` just returns what it was given, and the network process drops the
setting silently if it can't apply it. The kill reads `_webProcessIdentifier` and sends
`SIGKILL`; with shared workers off, that's the only process a page has.
**All of these are required.** `page_host_ready` checks them by class before a page exists,
and `harden_page` reads them back where it can, so a switch an OS update removes refuses
pages (`RenderError::Unsupported`, and the tile) rather than running one with a hole in it.
That only says a switch exists, not that it works, so `pages_supported` also holds pages to
the macOS majors in `PAGES_PASSED_MACOS`, today 26, and the WebKit trains in
`PAGES_PASSED_WEBKIT`, today `21624`, the part of `CFBundleVersion` before the first dot.
WebKit moves within a macOS through Safari updates. A new macOS or train, or a version that
can't be read, shows the tile until the fixture has passed on it. Only the occlusion key has a fallback. `window.open`
asks the UI delegate for a view and gets nil. Page views have an empty context menu, no
link preview and no AirPlay, because Download Linked File and a preview load a link past
its confirmation, and `unregisterDraggedTypes`, so dropping a file on one can't hand the
file to page scripts. A page loads when its host asks, and an anchor works, but it can't
load itself: a page that reloads forever costs a copy of itself on the UI thread each time.

**Linux.** Unchanged in shape: one page per view in `halterio-webkit-design`, an ephemeral
context each, rendering in a `GtkOffscreenWindow`, `webkit_web_view_get_snapshot`, and
frames only while presented. So the renderer sends no frames down the pipe, and a page
stays awake when a capture asks for it. The `create` command gains a `policy` object, and
the helper uses it for four things:

- `webkit_settings_set_enable_webrtc(FALSE)` and `set_enable_dns_prefetching(FALSE)`
  explicitly.
- The extra user scripts (§6).
- **Strict navigation.** The current rule lets `https` through `decide-policy` because
  WebKitGTK doesn't say which frame navigates, and stops the main frame at
  `WEBKIT_LOAD_STARTED`, after the request has been made. That would be a leak here.
  Pages have no frames (`frame-src 'none'`), so strict mode skips `embeddable` and refuses
  everything that isn't the page itself or a clicked link.
- A `kill` command: `webkit_web_view_terminate_web_process`.
- `LinkPreconnect` and `LinkDNSPrefetchEnabled` off through `webkit_settings_get_all_features`
  (WebKitGTK 2.42), and the `create` signal answered with nothing. A switch that's missing
  refuses the page.

The live page keeps the limits Design has on Linux: no `<select>` popups or context menu,
and typing without an input method.

**Windows.** WebView2 with the Design host's approach: a composition controller, InPrivate
in a profile per view, `WebResourceRequested` for the scheme, CDP for the private world
and `Page.captureScreenshot`, which already captures past the viewport without resizing.
A hidden page is already made to render during capture. The change is **an environment of
its own** (`halterio-webview2-html`), because `AdditionalBrowserArguments` is per
environment and Design needs `https`:

```
--host-resolver-rules="MAP * ~NOTFOUND" --force-webrtc-ip-handling-policy=disable_non_proxied_udp
```

CSP doesn't cover Chromium's DNS prefetch, preconnects or WebRTC, so these do it. The page-world
delete from §4.2 goes in with `Page.addScriptToEvaluateOnNewDocument` as a second layer.
`with_environment` is keyed by purpose instead of holding one `Environment`, and
`user_data_folder` and `environment_options` take the purpose. `WebResourceRequested`
answers any non-scheme request with a 403, also a second layer. The kill is
`ICoreWebView2Controller::Close`, and whether that ends a spinning renderer must be
checked on Windows; if it doesn't, `BrowserProcessId` and the environment's process
list give the renderer's pid. `AllowExternalDrop` is off.

**Elsewhere,** and anywhere `pages_supported` or `page_host_ready` says no: the row shows a
tile, `Page unavailable` and `Pages only show on macOS for now.` (or, on a macOS that hasn't
passed, `Pages aren't available on this version of macOS yet.`), reads nothing and runs
nothing, and `html_preview` fails with the same sentence.

### 4.7 What's reused

| As it is | Changed | New |
| --- | --- | --- |
| Hosting, clip and presentation on all three platforms | `NativeDesign::new`: takes a `ViewPolicy`; macOS can take an off-screen parent | `html_page/`: `PageRenderer`, `PageTheme`, `PageSource` |
| `halterio-design` scheme handlers and the asset queue | `csp_for` answers from the policy | `html_frame.rs`: the row |
| Private worlds, `bridge.js`, `relay.js`, `parse_message`, `Gesture` | navigation calls `page_navigation_decision` under the page policy | `shell/page_pane.rs`: the surface |
| `attach`, `when_loaded`, `snapshot_within` and the snapshot queue | the Linux helper's `policy` and `kill`, the Windows environment by purpose | a `finish` script run in the private world |
| `may_open_external`, `set_var`, `set_presentation`, `release_focus` | `DesignView::for_page` constructor | |

The scheme stays `halterio-design`, and a page is `halterio-design://html-page/designs/index.html`.
`PageSource` answers that one path and refuses the rest. That passes `is_servable_path`
with no change to the handler on any platform, and on Windows and in the Linux helper the
scheme name is fixed anyway. The host is not a security boundary: the origin is opaque.
The Design modes are simply never switched on, and `pick` and `textEdit` go nowhere
because nothing subscribes to them.

### 4.8 Against the performance budget

| Budget | Effect |
| --- | --- |
| Idle memory, 250 MiB (baseline 176.8) | No web view exists at idle, and the renderer window is gone 10 s after the last render. Everything pages keep has a limit: 48 MiB of pictures across the app, 16 MiB of text, 4 MiB for a live page's text out of the cache and about 0.2 MiB of failures, so 245 MiB in the worst case. The picture limit is met within 2 s of rows leaving the screen, because a row is too young to drop before that: a pass that ends over budget with such a row comes back, and with only painted rows left there's no timer until a draw moves something. What's on screen is never evicted, so a window of tall pictures can pass the limit while it shows them: one 1,200 px row at 2× is 28 MiB. The benchmark's replay has no pages, so its number doesn't move |
| Idle CPU, 1% | Nothing runs: pictures are static, and the process is killed after every render, so a page's timers can't keep going |
| Soak growth, 5% | No growth across chats: pictures and rows go on a chat switch. The renderer is process-per-render, so WebKit's memory can't accumulate |
| Frame budgets, 7.1 ms streaming | A picture costs what a generated image costs. Renders happen off the frame. The UI-thread work is a swap, a remeasure and one copy of the page (up to 4 MiB) per load its host asks for. What's bounded is the copies: further requests get a 404 first (§4.2), but each still costs the UI thread a little, and a live page has no deadline, so a page asking for itself in a loop isn't free. That cost wasn't measured against the budget |

Web processes aren't in the budget's UI + engine number, like harness processes. A render
adds a 16 MiB process, plus WebKit's shared GPU and Networking processes at about 30 and
14 MiB RSS, for as long as it takes. A live page holds one more until it's closed.

## 5. Sandbox and threat model

**What's defended.** The HTML is written by an agent that may be following instructions
hidden in a web page, an issue or a file it read. The page may therefore hold secrets from
the agent's context, and it wants to get them out, reach the app, or fool the reader.

**The Content Security Policy** (`model::PAGE_CSP`), a response header on the document:

```
sandbox allow-scripts allow-popups;
default-src 'none';
script-src 'unsafe-inline' 'unsafe-eval' blob:;
style-src 'unsafe-inline';
img-src data: blob:;
font-src data:;
media-src data: blob:;
worker-src blob:;
connect-src 'none';
frame-src 'none';
object-src 'none';
base-uri 'none';
form-action 'none'
```

`unsafe-eval` stays because chart libraries compile functions and the page is already
running arbitrary script. `allow-popups` exists only so `target=_blank` links reach the
navigation policy. No `allow-same-origin`, ever: an opaque origin is what makes the rest
hold. A page can tighten this with a `<meta>`, never loosen it, but that `<meta>` can name a
reporting endpoint, and a report skips the CSP (§4.2).

**The CSP isn't the boundary.** It's one of three fences, because the two inside WebContent
each have measured holes and both run in the process the page's scripts run in:

| Fence | Where it holds | Its holes |
| --- | --- | --- |
| Dead proxy on the data store, on a port the app holds | The network process | Loopback and this Mac's own address, which it skips; UDP, which it doesn't carry; link-local, where it wasn't seen (§4.2) |
| CSP | WebContent | UA shadow trees; reports |
| Empty allow-list | WebContent | Sync XHR; QUIC (and shared workers, which are off) |

Anything that reaches the network through the network process has to get past the proxy,
which is the one fence that would survive a compromised WebContent. Each hole above is
covered by another fence, and `html-page-fixture`'s `LAYERS` show that by taking them out.
What the proxy doesn't carry has its own switches: WebRTC (two), WebTransport (the feature
and the CSP) and DNS prefetch, which has **one fence**, `LinkDNSPrefetchEnabled`. The fence on
the proxy's port also means a same-user process can't stand in for the proxy to read what a
page sends through it.

**The LAN is guarded by the CSP and the allow-list, and the proxy may not cover it.** That's
the position until the run in §7 says otherwise. Loopback already has exactly these two
fences, and this Mac's own address was measured to have only these, so a page reaches a local
or LAN service only through a hole in both. The run is a pre-release check and blocks nothing.

| Decision | How | Why |
| --- | --- | --- |
| **No network, at all** | CSP, plus the per-platform switches in §4.6 | A page with secrets and any outbound URL is an exfiltration tool. The Design view allows `https` and documents that leak. Here the page isn't project work, and the same page must render offline on every device. It also makes a render deterministic |
| **Storage isolated between renders** | Opaque origin, so storage APIs throw; a fresh view, store and process for every render | Nothing persists, nothing is shared with Design or the browser |
| **No app bridges** | The helper and handler live in a private world; the page world sees `window.webkit` undefined. No IPC token, no `halterio://`, no preview proxy | Tested in §4.2 |
| **No local files** | Only `designs/index.html` is served; `file:` is refused by the CSP and by navigation. `path` and `assets` are read by the MCP server and must resolve inside the agent's working directory: a `path` only as an `.html` file that starts like one, `assets` only as images, judged by bytes | A renamed key file can't be inlined, and neither `.env` nor anything outside the project becomes a page without the agent reading it first |
| **Links** | Only `http(s)`, only a trusted click in a live, on-screen page (`may_open_external`), one per gesture, at most 8 KiB, and **a confirmation showing the full URL** in the pane's strip, which nothing the page does can answer or change (§4.5). Never from the picture | A click on a link whose URL holds secrets is the one way out that remains, so it's shown to the person first |
| **The picture has no input** | The click opens the pane; nothing reaches the page. The renderer isn't presented, so it can never open a link | A prompt-injected page can't act because it's scrolled past |
| **Spoofing** | The header on the card and the strip on the pane are GPUI's. A page can draw a fake Approve button, but nothing behind a picture is clickable, and a fake one in the pane does nothing | |
| **Denial of service** | One render at a time, 8 s, then `SIGKILL`. Rows render only when painted, and a failed page isn't retried, even if the reader left before it failed. Reads are bounded (§3). A hidden live page loses its process after 30 s | A spinning page gets every core for 8 s at most, through blob workers: 7 of them were measured at once. A memory bomb is capped by that time |
| **Prompt injection back into the agent** | A page never reaches the model unless the agent calls `html_preview` | |

**Residual risks, stated plainly:**

- A page shown live can write to the clipboard after a click, like any web page.
- A hostile page can burn every core for 8 s each time it's rendered, and it's the reader's
  machine that renders it, not only the host's.
- On loopback the proxy doesn't apply, so a hole in both the CSP and the allow-list would
  reach a local service. None is known.
- WebKit or Chromium bugs are outside this model. The OS sandbox of the web content
  process is the layer below; JavaScript runs on load, unattended, the moment a row is
  painted. That's the real cost of showing agent HTML inline at all.
- A link the reader confirms sends what's in its URL.

**SECURITY.md.** A row in the trust table, next to the Design view:

> | Inline pages (agent-written HTML in chat) | nothing: page scripts are untrusted | own web view per render, a sandbox CSP header with an opaque origin, an empty host allow-list, and a dead proxy on a port the app holds; the LAN is guarded by the CSP and the allow-list, and the proxy may not cover it. No storage, no app bridges, process killed after each render; links open only after a click and a confirmation showing the URL ([docs/design/inline-html.md](docs/design/inline-html.md) §5) |

and a bullet under the defaults:

> Inline pages run an agent's scripts when a transcript row is first painted, on the
> device showing the chat. They can't reach your files or the app, and the network is
> fenced off as the table says. A page stays in the host's uploads folder after its chat
> is deleted, like other attachments, and it can hold whatever the agent put in it.

## 6. Work split

Three pieces in separate worktrees. **Merge order: P1 first, P2 any time, P3 last.** P1
and P2 touch no file in common, so they can run fully in parallel. P3 starts at the same
time, from a branch that merges both pieces' first pushed commit (their API skeletons,
compiling, with bodies that return errors), and rebases on `main` when they land.

Each leaves `main` working alone:

- **P1 alone:** the engine, doc and tools exist, but `SHOW_HTML_LIVE` is `false`, so
  agents aren't offered the tools. A part can only come from a test, and shows the
  fallback row.
- **P2 alone:** a renderer and a fixture that nothing in the app calls.
- **P3** is what turns it on.

### Shared contract

**`crates/proto/src/agent.rs`**

```rust
/// Bounds on an agent's inline page ([`AgentEvent::HtmlPage`]), assets inlined.
pub const HTML_PAGE_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const HTML_PAGE_MAX_TITLE_CHARS: usize = 200;
pub const HTML_PAGE_MAX_ASSETS: usize = 16;

pub enum AgentEvent {
    // …
    /// An agent's HTML page shown inline. `path` is the stored file on the
    /// host device; see docs/design/inline-html.md.
    HtmlPage { id: String, path: String, title: String },
}
```

**`crates/doc/src/parts.rs`, `schema.rs`**

```rust
pub enum MessagePart {
    // …
    HtmlPage { id: String, path: String, title: String },
}
```

On the wire: `{"id": "...", "kind": "html", "path": "...", "name": "<title>"}`. A
`html` part with no path reads as `MessagePart::Error { message: "Page unavailable" }`.

**Storage.** `Uploads::store_html_page(&self, id: &str, html: &str) -> Result<String,
EngineError>` writes `{uploads}/{sanitize(id)}-page.html` through a temp file and returns
the absolute path. `Uploads::remove_html_page(&self, id: &str)`.

**RPC** (`crates/rpc/src/lib.rs::methods`, `methods/all.rs`, `LocalOnly` in
`crates/remote/src/policy.rs`, not in `forwardable`)

| Method | Params | Result |
| --- | --- | --- |
| `PublishHtml` (`PUBLISH_HTML`) | `{chatId, title, html}` | `{id, title, bytes}` |
| `PreviewHtml` (`PREVIEW_HTML`) | `{chatId, html, width?, appearance?}` | `{mime, base64, width, height, contentHeight, console: [{level, message, source?, line?}]}` |

`PublishHtml` checks size (bytes, UTF-8 by type), `has_run` and `turn_in_flight` before
storing, checks the turn again after the write, and removes the file if either that or
`inject_event` fails. A turn ending after that last check still loses the page. Errors are `BadParams` with the
text in §2. Every check in §2 that needs the agent's disk (`path`, `assets`, the network
scan) runs in the MCP server, so the engine's page is always final. `ReadAttachmentChunk`
is unchanged.

`WatchDesignRequests` gains `{requestId, chatId, kind: "htmlPreview", html, width,
appearance}`. `DesignRespond` gains optional `contentHeight` and `console`. `PreviewHtml`
waits 20 s, and fails with `Open Halterio to preview pages` when no UI subscribes.

**MCP** (`crates/mcp/src/html.rs`: `catalog()`, `handles()`, `call()`, the shape of
`design.rs`)

```rust
const SHOW_HTML: &str = "show_html";
const HTML_PREVIEW: &str = "html_preview";
/// Off until the renderer and the row are in; P3 turns it on.
pub(crate) const SHOW_HTML_LIVE: bool = false;
```

`Tools::list` filters both by `in_chat && SHOW_HTML_LIVE`. Tests set no flag: they call
`crate::html::call` directly, and P3 adds the `list` test. The MCP module also holds
`prepare(args) -> Result<String, String>` (read, inline assets, doctype, scan, size).

**`crates/ui/src/design/model.rs`**

```rust
pub const PAGE_CSP: &str = "…"; // §5, one line
pub const PAGE_CHAT: &str = "html-page";
pub const PAGE_PATH: &str = "designs/index.html";

/// How a view treats its page. `Design` is today's behaviour, unchanged.
#[derive(Clone)]
pub enum ViewPolicy {
    Design,
    Page {
        /// Run in the private world at document start: the theme.
        world_script: Arc<str>,
        /// macOS only: host in the renderer's off-screen window.
        offscreen: bool,
    },
}

impl ViewPolicy {
    pub fn csp_for(&self, mime: &str) -> Option<&'static str>;
    /// `Design`: `navigation_decision`. `Page`: only the page itself is
    /// allowed; a link-activated top-level or no-target `http(s)` URL is
    /// `OpenExternal`; everything else is `Cancel`, frames included.
    pub fn navigation(&self, url: &str, chat_id: &str, top_level: bool, link: bool) -> NavDecision;
}

/// Page-world, at document start, in every frame: removes RTCPeerConnection,
/// webkitRTCPeerConnection, RTCDataChannel, RTCIceCandidate,
/// RTCSessionDescription, RTCRtpSender, RTCRtpReceiver, RTCRtpTransceiver.
pub const PAGE_WORLD_SCRIPT: &str = "…";
/// Private world, before a snapshot: resolves after document.fonts.ready and
/// finish() on each animation, pausing those that throw.
pub const PAGE_SETTLE_SCRIPT: &str = "…";
```

**`crates/ui/src/html_page/`**

```rust
/// The app's theme as a page sees it.
#[derive(Clone, PartialEq)]
pub struct PageTheme {
    /// `:root{…}` and base rules; the variables in §2.
    pub css: Arc<str>,
    pub dark: bool,
    /// Hash of `css`; part of a picture's cache key.
    pub key: u64,
}
impl PageTheme { pub fn from_theme(theme: &Theme) -> Self; }

pub struct RenderRequest {
    pub html: Arc<str>,
    /// CSS px.
    pub width: f32,
    /// The app window's scale.
    pub scale: f32,
    pub theme: PageTheme,
    /// Higher goes first: a row painted now over one waiting.
    pub priority: u8,
}

pub struct RenderedPage {
    pub png: Vec<u8>,
    pub width_px: u32,
    pub height_px: u32,
    /// The whole page, in CSS px, uncut.
    pub content_height: f32,
    pub console: Vec<model::ConsoleMessage>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RenderError {
    TimedOut,
    Crashed,
    Unsupported,
    Failed(String),
}

/// One render at a time, across the app.
pub struct PageRenderer { /* … */ }
impl gpui::Global for PageRenderer {}
impl PageRenderer {
    pub fn render(
        request: RenderRequest,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<RenderedPage, RenderError>>;
}

impl DesignView {
    /// A view of one page under `ViewPolicy::Page`. It serves `html` at
    /// `model::PAGE_PATH` and nothing else.
    pub fn for_page(html: Arc<str>, theme: &PageTheme, cx: &mut Context<Self>) -> Self;
    /// End the web process now. Safe on a hung page.
    pub fn kill(&mut self);
}
```

P2 added three things the contract didn't have:

- `ViewPolicy::pages_supported()` and `design::page_host_ready()`. A platform that hasn't
  passed the leak test, or a machine missing a private switch, gets `RenderError::Unsupported`.
- `DesignEvent::OpenLink(String)`: a page's link that passed `may_open_external`. A page's
  view never opens a link itself, so **the pane must subscribe to it and confirm the URL**;
  until something does, links from a live page go nowhere.
- `BridgeMessage::Settled`, which is how `PAGE_SETTLE_SCRIPT` reports the page's height.

After the security review:

- `ViewPolicy::pages_supported()` isn't `const` any more: it reads the macOS version.
- `ViewPolicy::load_allowed(url, current, reload, host_asked)` stands behind `navigation`'s
  `Allow`. **A page can't reload itself.** `DesignView::reload` still works, because the
  host asks. `location.reload()` in a page does nothing, so the pane's Reload must call it.
- `model::page_layer` and the `HALTERIO_PAGE_WITHOUT` it reads exist only in the fixture.
- A page's context menu is empty, and shared workers, WebTransport and AirPlay are off.

After the second review:

- A page gets one document per load its host asks for. Anything else that asks for it,
  a frameset's fragment navigation included, gets a 404, so such a page shows `Not found`.
- `pages_supported()` also reads WebKit's version, through `design::webkit_version()`.
- `<audio>`, `<video>`, muted included, and `AudioContext` need a click, so a picture never
  shows a page's video playing. `speechSynthesis` and `SpeechSynthesisUtterance` aren't there
  at all, even after a click.

### P1: engine, doc and tools

About 700 lines, mostly copying `show_visual`.

- `crates/proto/src/agent.rs`
- `crates/doc/src/parts.rs`, `schema.rs`: the variant, the fold and the round trip
- `crates/engine/src/uploads.rs`, `rpc.rs` or `rpc/html.rs`, `design.rs` (the broker kind),
  `sessions.rs` (`tail.reached_provider`)
- `crates/rpc/src/lib.rs`, `methods/all.rs`, `crates/remote/src/policy.rs`
- `crates/mcp/src/html.rs` (new), `lib.rs`, `tools.rs`, `transcript.rs`
- `crates/ui/src/transcript.rs`: `RowKind::HtmlPage`, the row, the fingerprint at the
  `MessagePart::Visual` one, and a fallback line with the title
- `apps/ios/Halterio/Link/Wire.swift` (`name` on the part), `LiveMapping.swift`
- Tests: `crates/engine/tests/e2e.rs`, unit tests beside the code

### P2: the sandboxed renderer

About 900 lines plus the fixture. The risky piece, and the only one with native code.

- `crates/ui/src/design/model.rs`, `mod.rs`, `macos.rs`, `linux.rs`, `linux/helper.c`,
  `windows_webview.rs`
- `crates/ui/src/html_page/mod.rs`, `theme.rs`, `renderer.rs` (new); `crates/ui/src/lib.rs`
- `crates/ui/examples/html-page-fixture.rs`, `crates/ui/examples/html-page-fixture/`
  (pages), `crates/ui/Cargo.toml`
- `.github/workflows/ui-tests.yml`: the fixture in the Linux browser job

The Design view must not change. `ViewPolicy::Design` keeps today's behaviour exactly, and
the existing design tests prove it.

### P3: the row, the pane and turning it on

About 800 lines.

The row must check what it gets, because `path` and `owner` come from the doc and
`read_attachment_bytes` reads up to 24 MiB: require the path to end in `-page.html`, and
refuse anything over `HTML_PAGE_MAX_BYTES`, before anything reaches the renderer. Otherwise
a peer's part can have any upload rendered as HTML. Don't check the mime type:
`ReadAttachmentChunk` reports pages as `application/octet-stream`.

- `crates/ui/src/html_frame.rs` (new), `crates/ui/src/transcript.rs` (replace the fallback)
- `crates/ui/src/shell/page_pane.rs` (new), `crates/ui/src/shell.rs` (`RightSurface::Page`),
  `shell/tabs.rs`
- `crates/ui/src/shell/design_host.rs`: `htmlPreview`
- `crates/mcp/src/html.rs` (`SHOW_HTML_LIVE`), `crates/mcp/src/jsonrpc.rs` (instructions)
- `docs/mcp.md`, `SECURITY.md`, `docs/IMPLEMENTATION_PLAN.md` (tick T10), `docs/design/inbox.md`

## 7. Verification

**Unit tests, on Linux CI (P1 and P2):**

- Doc: the `html` part round-trips; no path reads as `Page unavailable`; the fold replaces
  by id; `sanitize_tool_call` drops `show_html`'s input.
- Engine: `publish_html_lands_in_the_live_turn` next to the visual test in `e2e.rs`: too
  large, no turn, the file removed when the turn ends mid-call, and `ReadAttachmentChunk`
  returns the bytes.
- Remote: the existing classification test forces `PUBLISH_HTML` and `PREVIEW_HTML` into
  `policy.rs`; `device_routing.rs` gains a forwarded read of a page.
- MCP: `prepare`: both or neither input, assets by bytes, a text file refused under an
  image name, unknown tokens, doctype, size after inlining. The scanner: `<script src>`
  caught; the same text in a comment, an inline script or an `a href` not caught.
- Model: `PAGE_CSP` has `sandbox`, no `allow-same-origin`, no `https:`, and is one line.
  `ViewPolicy::Page` navigation: its own URL allowed; a frame's `https` cancelled; a link
  opens outside; a script's top-level navigation cancelled. `Design` answers match
  `navigation_decision`.
- UI: `PageTheme` keys differ across themes; `HtmlFrame` states in a `TestAppContext`
  (placeholder, picture, tile, cut); an evicted picture keeps its height; 48 MiB eviction, across transcripts,
  spares painted rows.

**The fixture, `html-page-fixture`.** `--capture <dir>` renders each page in
`crates/ui/examples/html-page-fixture/` through the real `PageRenderer`, checks it and
exits non-zero on failure. It holds a TCP and a UDP listener on loopback, and pages
are templated with the port. It's run by hand on macOS and Windows:

| Page | Check |
| --- | --- |
| `chart.html` | a bar chart from inline script; the picture isn't blank; the content height matches |
| `raf-canvas.html` | a canvas drawn only in `requestAnimationFrame` isn't blank |
| `transition.html` | an entry fade ends at its final state |
| `theme.html` | the page uses the variables; light and dark differ |
| `tall.html` | 3,000 px is cut at 1,200, `content_height` is 3,000 |
| `vh.html` | one render, no loop |
| `leak.html` | every path in §4.2: **zero hits on the listeners**, storage throws, `origin` is `null`, `window.webkit` undefined |
| `spin.html` | `TimedOut` at 8 s, and the process is gone (by CPU time) |
| `spin-late.html` | spins after the snapshot; gone after the render |
| `link.html` | a script's click opens nothing; a scripted top-level navigation hits nothing |

The UI side is `html-row-fixture`, `tool-images-fixture`'s pattern with an isolated session:
rows scrolling past the composer, the theme flipping, a resize, the pane opening, a link
waiting, a second page replacing the first, leaving the chat. `--capture <dir>` writes a PNG
of each step and exits with the result in `result.txt`. A live page is a native view that a
GPUI capture can't see, so it's snapshotted too. Link clicks are `NSEvent`s sent to the
window, which WebKit takes as trusted, so they pass through `may_open_external` and the
strip's press handling for real. They need no permission and don't move the cursor, and
the URL they could open is recorded instead. AGENTS.md's rule applies: look at it.

```
cargo build -p halterio --bin halterio-engine
cargo run -p halterio-ui --features ui-fixture --example html-row-fixture -- \
  --capture /tmp/pages --engine target/debug/halterio-engine
```

`--engine` goes end to end with no model: the real MCP server, as an agent in a held turn,
calls `html_preview` and `show_html`, and the page reaches the transcript over the real
watch. What it leaves out is a harness and a model calling the tool.

**What Linux-only CI proves.** The Rust, the doc, the engine and the contract. In the
browser job under xvfb, the fixture also proves WebKitGTK's strict policy, snapshots and
the zero-hit leak test.

**What it can't prove.** These need a person or a dispatched run (macOS and Windows
workflows are manual):

- **macOS, on a visible display:** the probes here ran on a machine that wasn't drawing.
  Confirm the renderer window never shows or takes focus, in Mission Control and on a
  second display; that `takeSnapshot` is right from it at the app window's scale, for a
  grown page; and that the live page works in the pane with the frost on. P2's fixture
  does most of this; the look of it needs eyes.
- **macOS private keys:** they could change in any release. A missing one refuses pages;
  one that stops working is what the fixture catches, which is why `PAGES_PASSED_MACOS` and
  `PAGES_PASSED_WEBKIT` have to be added to by running it. The fixture's layers need
  `localtest.me` to resolve for the proxy's cases, and fail if it doesn't.
- **The LAN: a pre-release check, which blocks nothing** (§5 states the worst case). Run it
  from a bundle of its own, never a shell. A shell run takes on its parent's permission: from
  a shell under T3 Code, this Mac's address gets 67 hits, and from the bundle, with nobody
  answering, it gets none.
  1. Make the bundle: a folder `HalterioPageFixture.app/Contents/MacOS` holding the fixture
     binary, and a `Contents/Info.plist` with its own `CFBundleIdentifier`,
     `CFBundleExecutable`, `CFBundlePackageType` `APPL` and `NSLocalNetworkUsageDescription`.
     That key has to be added: `dist/macos/Info.plist` has no Local Network keys, even
     though `crates/remote` uses `mdns-sd`. Sign it with `codesign --force --sign - <bundle>`.
  2. Launch it with `open`, so macOS treats it as its own app:
     `open -W -n --stdout <out> --env HALTERIO_PAGE_BIND=0.0.0.0 --env HALTERIO_PAGE_HOST=<en0
     address> --env HALTERIO_PAGE_WITHOUT=csp,network-hosts,dead-proxy -a <bundle> --args
     --capture <dir> --hits leak`. A person answers the prompt, then the run is repeated.
  3. That's the control. It must give hits, or the permission isn't held and the run proves
     nothing. Unanswered, here, it gave none, so nothing about the LAN is proved yet.
  4. Run the same line without `dead-proxy`. `(fence)` with no hits means the proxy covers
     the LAN; hits mean only the CSP and the allow-list do.
  5. This Mac's address may not stand for the LAN, because the unused `.254` went to the
     proxy while the Mac's own address didn't. So run steps 3 and 4 once more against a second
     machine: `nc -lk 28999` there, with `HALTERIO_PAGE_TCP_PORT=28999` and
     `HALTERIO_PAGE_HOST=<that machine>`. What `nc` prints is the hit.
  6. Run a `.local` name and a link-local address once each.
- **DNS through the proxy.** mDNS shows `.local` lookups only, and those may not go by the
  proxy. To show a public name isn't resolved locally, which takes root:

  ```
  sudo tcpdump -i any -n -l 'port 53' | grep --line-buffered halterio-socks-test &
  HALTERIO_PAGE_HOST=halterio-socks-test.example.com HALTERIO_PAGE_WITHOUT=csp,network-hosts \
    html-page-fixture --capture <dir> --hits leak
  ```

  No query should appear, and one should when `dead-proxy` joins the list.
- **Before Linux can be turned on,** besides the fixture passing in the `linux-browser` job:
  - The same two holes apply, and WebKitGTK has no `_allowedNetworkHosts`. Point the page's
    context at a dead proxy (`webkit_website_data_manager_set_network_proxy_settings`), and
    check the CSP's holes and reports against it. On macOS the proxy skipped loopback by
    name, so use a real name, as `LAYERS` does, and measure QUIC and shared workers.
  - Page snapshots have no height limit: `helper.c` asks for `FULL_DOCUMENT` and `linux.rs`
    has no cap, so a very tall page stalls the helper's one main thread, `kill` included.
    `tall.html` is too short to catch it.
  - `webkit_web_context_set_sandbox_enabled` is on for pages now. It's off by default on this
    API, and §5 relies on it. It needs `bubblewrap` and `xdg-dbus-proxy`, which the job now
    installs, and unprivileged user namespaces, which Ubuntu 24.04 may restrict. It's
    compiled, not run.
  - `ViewPolicy::load_allowed` isn't in the helper's policy yet, so a page can reload itself.
  - `HTTPEquivEnabled` is set, as on macOS, where it stopped nothing.
  - The proxy's port has to be one the app holds, as `design/fence.rs` does: any process of
    this user can take a port nobody holds.
  - A gate on the WebKitGTK version, as `PAGES_PASSED_WEBKIT` is on macOS.
  - A link past `PAGE_MAX_URL` is dropped with nothing said. macOS sends
    `NativeEvent::LinkTooLong` so the reader is told; the helper needs the same.
  - One document per host load and a gesture for media are in, compiled and not run. The
    feature and the script take speech out here too, also not run.
  - A running page may take a Reload's document, because the token here is armed when the
    host asks. macOS lost 2 of 11 reloads once, late in a full run, and not in 5 runs since,
    so that's not proved. It now sets the token in the navigation policy, for that URL
    alone, which a `?n` request can't match. Do the same here.
- **Before Windows can be turned on,** besides the fixture passing:
  - `kill()` on a spinning renderer is unproved, and so is everything in §4.6.
  - `load_allowed` isn't in `NavigationStarting` yet, so a page can reload itself.
  - Shared workers aren't off, and Chromium's process for one needs measuring.
  - A page-world script that fails to install now fails the page instead of being logged.
  - A gate on the WebView2 runtime's version, as `PAGES_PASSED_WEBKIT` is on macOS.
  - A link past `PAGE_MAX_URL` is dropped with nothing said, as on Linux.
  - One document per host load and `--autoplay-policy` are in, not compiled and not run.
    Whether that argument covers `AudioContext` is unknown; the script takes speech out.
  - A Reload's document, as on Linux.
- **Windows, all of §4.6:** nothing here ran on Windows. The arguments (`disable_non_proxied_udp`
  against the STUN listener in particular), whether closing the controller ends a spinning
  renderer, and rAF while capturing are all unproved until the fixture runs there. **If
  `leak.html` gets a hit on a platform, pages on that platform show the tile instead of
  rendering until it's fixed.** The check belongs in `ViewPolicy`, not in a flag.
- **DNS.** The fixture watches mDNS, so `LinkDNSPrefetchEnabled` is measured for `.local`
  names. A public name's lookup can't be seen without root, which is the proxy item above.
- **Feel:** scrolling past a picture at 120 Hz, the swap from placeholder to picture, and
  resizing, on real displays.
- **Budgets:** `perf-budget.mjs` on an unlocked Mac before the release that ships this.

## 8. Not in T10

- **iOS rendering,** §3.
- **Live pages in the transcript.** If hover turns out to matter, one live view over the
  hovered row is possible later, at the costs in §4.1. Nothing here blocks it.
- **Bundled libraries.** Shipping d3 or similar so that pages can be small. Pages inline
  their own for now.
- **Comments on pages,** as the Design view has. A page isn't a file in the repo to
  change.
- **Removing uploads with their chat,** §3.
- **The same spin in the Design view.** §4.2 applies there: a design whose script spins
  keeps a core busy for at least 12 s after its view is freed, including the canvas's
  renderer. `DesignView::kill` is the fix, as a separate change.
