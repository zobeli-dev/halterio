# Web app (app.halterio.com)

Status: 2026-11-11. WA1–WA6 are built (`apps/web`), with the Computers page and Cloud
computer start, stop and add through an online computer from WA7, and a Cloud computer's
screen (Cloud desktop, Cloud browser) through the edge proxy. WA13 makes the right
pane a surface host; the Files surface (§5.2) is the file explorer part of WA11, WA14 adds side chats and subagent transcripts (§5.3), WA11 also adds the Terminal surface (§5.4), and WA15 makes Changes and Pull request act (§5.5: commit, discard, History, merge and hand-offs, comments). Tested against a local
edge and mock-agent engines (`scripts/web/dev-rig.sh`); not yet against real WorkOS sign-in
or real Cloud computers. The service runs on Railway since 2026-11-11, and every release
deploys it (§7).

Halterio in a browser: sign in with the Halterio account, see every session, and run agents
on the computers that are already signed in and on Cloud computers. The shape is Devin
Cloud, Cursor's web agents and T3 Code's web client: the same product as the desktop app,
reached from any browser, with the agents running somewhere else.

## 1. What exists

- **No web UI.** The desktop UI is gpui. The private gpui copy has a `gpui_web` backend, but
  `halterio-ui` needs tokio, a PTY, native web views and local IPC, and a canvas UI has weak
  IME and no DOM accessibility. The web app is a new DOM UI.
- **Browser sign-in** on halterio.com/account (`site/account.ts`): WorkOS AuthKit, code
  exchange through the edge's `/auth/exchange`, tokens in a sealed HttpOnly cookie on the
  site's own server.
- **The account relay.** A signed-in engine hosts its DeviceRoom on the edge
  (`/device/{id}/ws?role=host`). Any other socket of the same account can join as
  `role=client` and call that engine's RPC surface, minus six refused groups: secret
  requests, Computer Use, the design broker and HTML pages, simulators, remote-access
  and WSL management, and the computer's Halterio account (sign-in, sign-out and
  organizations, WA9) (`crates/engine/src/lib.rs`, `HostRelay::spawn`). The edge takes the
  token as `?token=`, so a browser WebSocket can authenticate.
- **The registry room** (`/registry/{org}/ws`): JSON rows for devices, projects, sessions,
  live status and preferences, with presence. It answers with no device online.
- **Cloud computers** are Direct Link hosts at `wss://…on.boat.dev/link`. They are not on
  the account relay and have no registry rows. A desktop engine paired with one forwards
  calls to it (`targetDeviceId`) and wakes it when a call does something.
- **Thin-client precedent:** the iOS and Android apps mirror about fifteen RPCs by hand
  (`docs/design/mobile-app.md` §6.3).

## 2. Goals and non-goals

Goals:

1. Sign in at app.halterio.com and see the desktop's sidebar: every session, its status,
   project, branch and pull request.
2. Open a session and follow it live. Send, steer, queue, stop, answer questions.
3. Start a session on any online computer, in a project, on a branch or a new worktree,
   with the agent, model and effort pickers.
4. See what changed (diff) and the session's pull request.
5. Use Cloud computers: first through an online computer of the same account, then with no
   computer online at all.
6. Look and read like the desktop app: same tokens, fonts, icons, words.

Not in the first release: file explorer (built since: the Files surface, §5.2, PR #208),
attachments beyond images (since WA11), automations,
the Pull requests and Code review routes, Computer Use, design canvas, simulators, voice,
settings other than appearance, offline transcripts, push notifications. (Phone and
tablet layouts came later: §5.8.)
§9 orders the ones that will come.

## 3. Architecture

```
browser (React)                     Bun server (app.halterio.com)        edge (Workers)
  ├─ /auth/*, /api/*  ───────────▶  sign-in, sealed cookie, refresh ───▶ /auth/exchange|refresh|orgs
  │                                 GET /api/token (access JWT, short)
  │                                 /api/edge/* (allowlisted proxy)  ───▶ /cloud, /vault, /device/…/status
  ├─ wss registry?token=  ──────────────────────────────────────────────▶ RegistryRoom (rows, presence)
  ├─ wss device/{id}?role=client&token= ────────────────────────────────▶ DeviceRoom ──▶ engine RPC
  └─ wss …on.boat.dev/link (Noise, WA8)  ───────────────────────────────────────────▶ Cloud computer
```

### 3.1 The app is a remote UI for engines

The browser runs no agent and holds no session doc. It talks to engines with the same JSON
RPC the desktop UI uses over local IPC (`crates/rpc`): `{id, method, params}` out;
`{id, ok}`, `{id, err}`, or `{id, item}`… `{id, done}` back.

- **Link.** One RPC pipe to one engine. Two transports carry the same envelope: the account
  relay (WA3) and Direct Link (WA8).
- **Home engine.** The online computer the app uses for account-wide calls: `Mutate`,
  Cloud computer calls, and anything addressed to a device the browser cannot dial
  (`targetDeviceId`, which reaches that engine's paired Cloud computers and wakes them).
  The app picks the most recently seen online desktop and lets the person change it.
- **Session host.** Transcript, queue, catalogs, diffs and uploads go to the session's own
  host when it is online, over its own DeviceRoom. A send to an offline host goes through
  the home engine, which writes the durable command and nudges the host.

### 3.2 Sidebar data

The registry room is the base, because it works with nothing online. The browser sends
`hello` with a `web-{8 hex}` id and never sends `presence`, `beat=1` or a `devices` op, so
it does not show up as a device. When a home engine is connected, the sessions, projects
and devices it reports that the registry lacks (its paired Cloud computers) are merged in.

The desktop's pure view rules are ported to TypeScript: indicator with the 45 s staleness
rule, sort order, project grouping, attention groups, "Done" (finished after last seen),
snooze, settle, and the tool-group summary strings (`crates/proto/src/view.rs`).

Writes go through the home engine's `Mutate`. `markChatSeen` and `setChatArchived` are
also written as direct registry ops so they work with no computer online. A browser never
re-seeds the room from local rows after a full resync.

### 3.3 Sign-in and tokens

A Bun server in `apps/web/server`, on the `site/account.ts` pattern:

- `/auth/sign-in` → WorkOS → `/auth/callback` → edge `/auth/exchange`, then an org-scoped
  `/auth/refresh`. The refresh token stays in a sealed HttpOnly `__Host-` cookie.
- `GET /api/token` returns the access JWT, its expiry and the edge URLs. The page keeps the
  token in memory only and uses it to dial the edge WebSockets. Refresh is single-flight
  per session, since WorkOS refresh tokens are single-use.
- `/api/edge/*` proxies an allowlist of edge HTTP routes (Cloud, vault, device status and
  nudge) with the bearer added, because the edge has no CORS. The edge needs no change.
- Dev mode (`AUTH_MODE=dev`) signs in as `user@org` against a local edge for the test rig.

The server must run as one replica (the single-flight map is in memory).

### 3.4 Cloud

- **With a computer online (WA7).** The home engine already does everything: lists Cloud
  computers, starts and stops them, places a session (`createChat {cloud: true}`), forwards
  and wakes. The web app calls it.
- **Computers page with no computer online (WA7).** The Cloud list, Start, Stop, Add and
  Update fall back to the edge's own routes through the allowlisted proxy
  (`lib/backend/live/cloud-edge.ts`), read the way the engine reads them
  (`cloud_client.rs`: a read the edge can't route, 404/501/503, is "Cloud isn't offered
  here"). The home engine is asked first; the edge only when there is none, it is
  offline, or the call certainly never reached it (`BackendError.notSent`), so a refusal
  from the engine is never asked again. A refusal of the browser itself is not one: over
  Direct Link the engine lets no paired device add, update or delete a Cloud computer, and
  one without the Cloud scope not even list them, so those then go to the
  edge too. A list read this way also tells the workspace
  which devices are Cloud computers. A Delete through the edge ends the machine, which
  the person pays for, and its directory entry; an engine paired with it keeps the pairing,
  as after a delete from another computer, until it is removed there (Settings → Devices).
  Connect (pairing an engine) stays engine-only and says none of the computers is online;
  GitHub repositories and branches too. Placing a session on Cloud with nothing online
  is WA8.
- **Cloud provider ([cloud-providers.md](cloud-providers.md)).** Cloud runs in the
  person's own account at a provider. The Computers page's "Cloud provider" card connects,
  picks defaults and disconnects, always straight at the edge (`/cloud/{org}/providers…`),
  whatever is online: an API key passes no other computer. A key lives in its field until
  it has been sent or refused, and neither the page nor the app server logs it. A sign-in
  opens the provider's page in a new tab (an https page only, without an opener), and the
  card asks the edge how it went until it is done. With `CLOUD_RETURN=1` on the app server
  and `https://app.halterio.com` in the edge's `CLOUD_RETURN_ORIGINS`, that tab comes back
  to `/computers`; otherwise it ends on the edge's own page. With several providers
  connected, adding a Cloud computer offers the choice, and an add that names one goes to
  the edge, because an older engine would drop it. An edge from before cloud providers
  answers 404, and one that offers none answers an empty list: the card isn't there, and
  with no Cloud computer left either the page says Cloud isn't available. A 503 of
  `/computers` or `/sandboxes` means "nothing connected" only with
  `reason: "provider_not_connected"`; any other is a failure to show, and never ends a
  sign-in that is being followed. With the web app and its edge both on localhost, the
  sign-in page may be an http one there (the local edge's fake provider).
- **How agents use Cloud ([cloud-providers.md §5](cloud-providers.md#5-no-limits-a-warning-and-a-setting)).**
  `use` in the edge's Cloud answers is kept in one store (`cloud.use`), whichever call brought
  it last: the list through an engine, or the sandboxes', which always come from the edge. The
  Computers page shows its warning above the Cloud computers and under Add, counts without a
  limit, and has the setting as a section of its own, changed straight at the edge
  (`PUT /cloud/{org}/use`). An engine from before `use` drops it, which changes nothing; an
  edge from before it sends none, and its `limit`s count as they did.
- **Sending to Cloud with nothing connected.** Run on lists one "Cloud" row, "Connect a
  cloud provider", never chosen by itself while a computer is online. Sending keeps the
  message in the composer and says what is missing, with a button to the Computers page. A
  stopped Cloud computer whose provider needs reconnecting does the same. This reads the
  `/providers` list, not the engine's `CloudStatus`.
- **New session on Cloud.** A device is a Cloud computer when the account's Cloud list
  names it (`CloudComputers[].deviceId`): a Cloud computer registers as a plain Linux
  device, so `buildWorkspace` takes those ids (`cloudDevices`). Run on lists Cloud
  computers that are starting, asleep, stopped or not paired yet as choosable; a send
  names a paired one by `deviceId`, any other by `cloudComputerId`, and the home engine
  starts, wakes or pairs it inside `createChat`. With a Cloud computer, the project picker
  has a GitHub section (`ListGithubRepos`, minus the repositories a project already
  covers); a repository picked there runs on Cloud only, with GitHub's branches
  (`ListCloudBranches`), as `createChat {cloud, githubRepo}`. While the computer is not up,
  the canvas shows a dot-matrix cloud with "Starting Cloud computer" or "Waking Cloud
  computer" (`src/ui/new-session/cloud-boot.ts`, the desktop's spec); after that, the usual
  progress text.
- **With nothing online (WA8).** The browser becomes a Direct Link controller:
  `POST /cloud/{org}/computers/{id}/pair` through the proxy, then Noise XXpsk3 once and IK
  afterwards, with a non-extractable WebCrypto X25519 key in IndexedDB. A TypeScript client
  on `@noble` primitives reproduces snow's test vectors. The browser ports the placement
  sequence (start, wait for ready, clone, `createSpace`, `createChat`), because a paired
  controller may not call the Cloud methods. A Cloud computer accepts four connections, so
  tabs share one link (SharedWorker).
- **Screen (WA7).** Cloud desktop and Cloud browser are right-pane surfaces
  (`src/ui/surfaces/cloud-screen`) for a session whose host is a Cloud computer, and for
  a running Cloud computer's pane on the Computers page ("Open desktop", "Open
  browser"). They talk to the edge, not to an engine, so they work with no computer
  online: the computer list (`GET /cloud/{org}/computers`), Start
  (`POST …/computers/{id}/start`) and the page (`POST …/computers/{id}/screen
  {view, theme}`) go through the allowlisted proxy (`backend.screen`,
  `lib/backend/apis/screen.ts`). The edge asks Boat with its key, turns Boat's overlay
  off (`overlay=0`), hands on only an https page under `*.on.boat.dev`, answers
  `pending` while the stream is being prepared, and restarts the computer's idle window
  once per page.
  The surface is the desktop's `CloudScreen` ported (`machine.ts`), with its phases and
  words: looking never starts a machine (a stopped one shows Start); a page is asked for
  once per showing, so an open tab is no keep-alive; a hidden tab (another tab of the
  pane, or the browser tab in the background) drops its stream after 30 s; `pending` is
  asked again every 3 s for up to 45 s; a stopped or vanished computer says so, and a
  stopped tab shown again reads the list at once, to come up if something started it
  meanwhile. The
  browser view's stream that never comes up (Boat's `browser_not_ready` after a stop
  of more than 10 minutes) fails with Try again and "Open the desktop instead".
  Cloud browser has a field that opens a link on the computer (`backend.screen.open`,
  `POST …/computers/{id}/open {url}`), and localhost links in a reply, a terminal or
  Servers open there for a session on a Cloud computer (`cloud-screen/links.ts`). The
  address stays in memory: never in tab params or storage
  ([cloud-computer.md](cloud-computer.md) "Pages the session runs").
  Boat's page plays in an iframe in a 16:9 stage the surface sizes in whole pixels, so
  Boat's lighter letterbox never shows; Expand panel gives it the whole window. "Open in
  a new tab" asks for a fresh page and moves the stream there (one window plays a view
  at a time). The new tab is opened on the click and pointed at the page when it
  arrives; opening it hides the app's tab, so that ask is exempt from the 30 s drop, and
  the new tab is closed whenever its ask ends without a page (a failure, Reconnect, the
  surface's tab closing).
  `/computers/{id}/desktop` and `/computers/{id}/browser` (`id` the computer's own
  `cc-…`, so an unpaired one plays too) show the same stream filling the window, with no
  shell: a slim bar (view, name, Live, Reconnect, "Open Halterio") over the stage
  (`ScreenPage.tsx`). It is where the desktop app's "Open in your browser" goes, so the
  address bar shows a Halterio address, and a reload or bookmark asks for a fresh page.
  Signed out, the gate's Sign in returns to the same path (`/auth/sign-in?next=`); an
  id the account's list never had reads "This Cloud computer isn’t on your account."
  Whether a session's host is a Cloud computer comes from the edge's list. Until that
  list is known (loading, or failed before it arrived) the surfaces count as available,
  so a restored tab never reads "doesn’t work for this session" by mistake; the surface
  reads the list itself and a failure there says "Couldn’t …" with Try again. An account
  Cloud isn't offered to (the edge's 404) has no Cloud computers.
  Checked live on 2026-11-11 against a real Cloud computer, in the production build
  under the app's CSP: Boat's stream page sends no `X-Frame-Options` and no CSP, so it
  frames; the picture arrives and a click and typing reach the machine in headless
  Chromium and WebKit. A second check framed it the same way from a page with the app's
  CSP, COOP and Permissions-Policy: the picture arrived in WebKit and Google Chrome.
  Playwright's own Chromium build can lack H.264 and then shows no picture, even
  top-level. The browser view of that computer answered `browser_not_ready`
  (it had been stopped for hours), which is the Boat bug above.

Open before WA8: whether Boat's proxy passes browser WebSockets, and the security review in
§6.

## 4. Client structure (`apps/web`)

```
server/            Bun: sign-in, cookie, /api/token, edge proxy, static files, tests
src/lib/protocol/  device-frame codec, RPC client, relay link, registry socket, token source
src/lib/model/     wire types, view rules, transcript reducer
src/lib/backend/   Backend interface; LiveBackend (edge); DemoBackend (fixtures)
src/ui/            shell, sidebar, transcript, composer, pickers, new session, right pane
src/styles/        tokens generated from the desktop theme
public/            Geist fonts, the desktop's icons and agent marks
```

- React, Vite and TypeScript. Plain CSS on custom properties; no CSS framework.
- **`Backend`** is the only thing the UI imports. `DemoBackend` plays scripted sessions for
  screenshots and UI tests, as the phone apps do; `?demo=1` selects it.
- The transcript reducer applies `WatchDocMessages` reset and delta frames. `count` and
  `len` (UTF-8 bytes) are tripwires: on a mismatch it resubscribes.
- Markdown is rendered with raw HTML off. Agent-written pages (`htmlPage`, `visual`) show
  a card that says to open them on a computer.

## 5. UX

The desktop's layout, in the browser:

- **Sidebar** (256 px): New session, the session list (one list; by attention; by project;
  by device), Snoozed and Settled shelves, account footer. Rows are the desktop's: project
  and status word, agent mark and title, branch and pull request.
- **Conversation** (736 px column): user bubbles, markdown, tool groups that fold to one
  summary line, question panel in place of the composer, result and error cards.
- **Composer:** the pill with attach, the agent, model and effort picker, and one button
  that is Send, Queue or Stop. Attach (picker, paste, drop) takes any file up to the
  engine's 32 MiB (`attachmentFits`: the engine measures staged base64, so 33,554,430
  bytes), at most 12 per message. Images show as thumbnails; any other file is a chip
  with its name and size in the pill and a name tile in the transcript, and its bytes are
  never fetched or rendered. Every file rides the same prompt trailer
  ("Attached images (local files — open them to view):") that the engine and the desktop
  already parse. Attaching from the Files surface is not built.
- **New session:** project and computer pickers, checkout (Local, New worktree, Cloud),
  branch.
- **Right pane:** a surface host (§5.1). Changes (diff), Pull request, and Cloud desktop
  and Cloud browser (WA7); Files (§5.2); side chats and subagents (§5.3); Terminal (§5.4);
  commit, discard, History and pull request actions (§5.5).
- **Notifications (WA12, in the tab only).** Settings → Notifications has one switch, off
  by default. Turning it on asks the browser for permission on that click, and the choice
  is kept in this browser (`halterio.notifications` in localStorage). While a Halterio
  tab is open and hidden, the app posts a browser notification for the desktop's two
  session events: a session starts waiting on you ("Waiting on your input"), and a session
  completes a new turn ("Run finished"). Failures don't notify. The rule is the desktop's
  (`src/lib/notify/rule.ts`, mirroring `desktop_notify.rs`). A session's first appearance
  only sets its baseline. A completion seen while a local send is pending, or on a row
  older than 45 s, is quiet. A side chat notifies only when it needs you, titled
  "<parent> › <side chat>". A change seen while notifications are off or the tab is
  visible is never posted later. One notification per session (`tag`); clicking it
  focuses the tab and opens the session. The tab's title starts with the number of
  sessions that need you ("(2) … · Halterio"). There is no service worker, so nothing
  arrives with the tab closed, and Android Chrome, which allows notifications only from a
  service worker, shows none. Web push is a separate task: VAPID keys, an edge route and a
  deploy. Per-session notification levels (IM15) aren't read here yet.
- **Continued sessions** ([design](continue-on-another-computer.md)). A session that went on
  as a new one on another computer says so above its composer, with Dismiss, and the new one
  has "Continued from {computer}" in its transcript. Each title opens the other session while
  it is in this app. Continuing starts on the desktop.
- **Offline states.** A session whose host is offline stays readable from what the app has
  loaded and says "{computer} is offline". With no computer online the list still loads and
  the app offers Cloud.

Vocabulary follows the desktop: session, side chat, computer, Cloud computer, agent,
Sign in, sentence case.

### 5.1 The right pane (WA13)

The desktop's side pane (`render_right_pane`, `RightSurface`) and T3 Code's right panel:

- **Surfaces.** Each is a folder in `apps/web/src/ui/surfaces/<name>/` whose `index.ts`
  registers a descriptor: id, label, icon, one key, availability for a context (available,
  unavailable with a one-sentence reason, or hidden), whether several may be open, a lazily
  loaded component, a hook for the tab's title and hint, and whether it wants width or to
  stay mounted (while the pane is mounted; a session switch or hiding the pane unmounts
  it). `surfaces/list.ts` is the one ordered list, with a slot line per planned surface;
  adding a surface replaces its slot with one line.
- **Tabs** per session, and per computer on the Computers page (whose header and launcher
  name the computer). Opening a single-instance surface again focuses it; opening a
  surface that allows several focuses the one visited last, while "+" and `newInstance`
  add another ("Terminal 2"); closing the showing tab shows the one visited most recently;
  no tabs, or "+", shows the launcher. Tabs, the selection and the expanded state are kept
  per viewer in localStorage (`halterio.surfaces`, guarded; parameters are flat JSON and
  are checked on read). A tab whose surface became unavailable shows the reason and a
  Close button.
- **Launcher.** "Open a surface", the surfaces that are not hidden in list order, each
  with its key; the key opens it while the launcher has focus. Unavailable ones are listed
  disabled, with their reason.
- **Chrome.** Resizer; Expand panel / Collapse panel (also Shift+Escape in the pane)
  covers the conversation column, which stays mounted and inert (Cmd/Ctrl+F then goes to
  the browser's find, not the hidden session's); a surface may ask for width, which widens
  the pane once, the first time the surface shows in this browser (the layout store
  remembers it), and leaves the resizer in charge after that, across reloads. In a window
  too narrow for the saved width the pane yields first: it renders narrower, so the
  conversation keeps 440 px (`CHAT_MIN`); with no room for both at the pane's 360 px
  minimum, the pane slides over the conversation instead (§5.8).
- **Opening from elsewhere.** `openSurface(id, { params, chatId | computer, newInstance })`
  in `surfaces/open.ts`: the composer's diff stat and pull-request chip use it today.
- **Backend.** A surface's calls are a `SurfaceApis` member in `backend.ts`, with one file
  per API in `lib/backend/apis/`, `live/apis/` and `demo/apis/`, and one line in each
  shared file, each in its own slot so parallel additions merge cleanly.

Nothing here changes the trust picture: tab parameters are data the page wrote itself,
read back through a validator, and never rendered as HTML.

A surface may also say what closing one of its tabs lets go of (`onClose`): the terminal
ends its shell there, while hiding the pane, switching sessions or reloading only detach.

### 5.2 Files (WA11, file explorer part)

The desktop's Files surface (`crates/ui/src/files/`) as a right-pane surface in
`apps/web/src/ui/surfaces/files/`, over the engine's workspace file RPCs
(`ListWorkspaceDirectory`, `SearchWorkspaceFiles`, `ReadWorkspaceFile`,
`ReadWorkspaceImage`, `WriteWorkspaceFile`, `WatchWorkspaceGitStatus`,
`WatchWorkspaceFiles`), which the account relay already carries. The engine resolves the
session to its own folder and checks every path; the browser sends paths as the engine
defines them (workspace-relative, or absolute for a read-only file outside the folder).

- **Tabs.** As on the desktop, the explorer is one tab and each open file is a tab of its
  own (`instanceKey` is the path). `openFile(path, { chatId, cwd })` in
  `surfaces/open.ts` opens one from anywhere: a reply's file link (`src/a.ts#L12`,
  absolute, `file://`), a tool row that reads, writes or edits one file, and a Changes file
  header. An absolute path inside the session's folder becomes relative; on a Windows
  computer `C:\repo\src\a.ts` and `src\a.ts` become `src/a.ts` (the engine's grammar),
  and other drive or backslash paths are not offered. Every tab stays mounted while
  another shows (`keepMounted`), so the viewer's scroll, the editor's caret and undo, and
  the explorer's open folders survive a tab switch; across a session switch the scroll
  and caret come back from page memory (undo does not).
- **Explorer.** A folder at a time (500 entries a page, "Load more…"), folders first; Git
  marks from `WatchWorkspaceGitStatus` with the desktop's rules (a folder shows the
  strongest mark under it; a partial status marks nothing); the eye shows ignored and
  hidden files; folders reload when `WatchWorkspaceFiles` reports a change in them. The
  search field is the engine's name search. Enter opens the best match for the text in
  the field now: matches left from earlier text never open, and while the new matches
  are on their way Enter waits for them. Reveal in Files keeps the eye, and turns it on
  when the path is hidden or ignored.
- **A file.** Colours from highlight.js for the whole file up to 512 KB (one pass, read
  back into tokens, never HTML), line numbers, drawn in a window over fixed-height rows so
  an 8 MB file scrolls. Over 1 MiB it is read-only and plain; over 8 MiB, binary,
  undecodable or a symlink it says why; PNG, JPEG, GIF, WebP, BMP and icons preview from
  `ReadWorkspaceImage` bytes (SVG shows as text). Copy path, Copy relative path, Copy
  contents, Download (the file's own line endings and byte order mark), Reveal in Files.
- **Editing.** A textarea beside a line-number gutter (no editor library: the browser's
  own undo, IME and accessibility). Save sends the snapshot's content hash; the engine
  writes only if the file on the computer still has it. On a conflict, or when the file
  changes on the computer while there are unsaved edits ("This file changed outside
  Halterio."), the edits are kept and saving stops until the person reloads, after copying
  their edits if they want: Halterio never writes over a change it has not shown, as on the
  desktop. Unsaved edits live in page memory only; closing the tab asks ("Discard unsaved
  changes?") through a new optional `confirmClose` on surface descriptors, and leaving
  the page asks through `beforeunload`.

Not yet: rename, move, delete and new files (the engine has them), content search, a
Markdown preview, file chips for code spans and bare paths, attachments from Files. Unlike
the desktop, an editable file opens in the read view (with colours) and Edit switches to
the plain editor; a coloured editor would need an editor library. Reply links resolve
against the session's folder only; the desktop also tries the parent chat's and the
projects' roots, so a side chat's link into its parent's checkout opens read-only here.

### 5.3 Side chats and subagents (WA14)

The desktop's side chat tab and lanes card (`shell/side_chats.rs`, `shell/session_lanes.rs`)
and its subagent tabs (`add_subagent_surface`), as two surfaces:

- **Side chat** (`S` in the launcher). Opened from the launcher it forks the session, as
  the desktop's surface picker does (`create_side_chat`): `ForkSideChat {chatId,
  sourceChatId, parentChatId}` on the session's computer copies the conversation through
  its latest completed response into a new side chat with the parent's computer, folder,
  branch and agent settings, and the tab then shows it. The id is minted into the tab
  first, so a reload mid-fork asks again for the same one (the engine answers with the
  side chat it made). One **Side chats** tab per session (a side chat's All side chats
  button) is the desktop's lanes card: the session's live side chats (the ones that need
  you first, then failed, then the most recent; status pill or time, agent mark, branch
  when it is not the parent's, Stop all while any runs, side chats of side chats
  included) and its subagents, with Fork session and a composer whose first message starts
  an empty side chat the way the desktop's New side chat does: `Mutate createChat` with
  the parent's computer, project, folder (worktree), branch and agent settings and
  `parentChatId`, then the run. A fork that is refused (no completed response yet, the
  session gone) closes its tab and opens or focuses the session's one list, which says
  why. A fork cut off on the way (the connection dropped, it timed out, the computer is
  offline) may have been made, so its tab keeps the id and offers Try again, which the
  engine answers with the same side chat; the tab also moves on by itself once the
  copy's row arrives. A side chat's tab is
  the session's own transcript and composer (pickers, queue, questions, Stop), with a
  header for All side chats and Open as session. A deleted side chat closes its tab.
- **Subagent.** A spawn chip in a transcript is a link, as on the desktop: it opens the
  subagent's doc (`WatchDocMessages {chatId: subagentRef}` on the session's computer) as a
  read-only tab that follows it live. It is not in the launcher (`launcher: false`); the
  side chat list also opens it. A subagent of a subagent opens nothing.
- **In a narrow pane.** The transcript and composer are the conversation's components,
  narrowed through their custom properties (`--transcript-gutter`); Cmd/Ctrl+F finds in the
  transcript whose surface has focus (`data-tr-scope`).
- **Sidebar.** Side chats stay listed under their session (the rollup, “2 side · 1 needs
  you”, unfolds them; as the desktop's `render_rollup`, “2 side” counts direct side chats,
  “needs you” counts at any depth, and a compact row shows only what needs you, else just
  the chevron). Opening one opens its session with the side chat in the right pane,
  as the desktop's banners and Needs you do, and a session that is in Needs you only for a
  side chat's question opens with that side chat beside it (`open_chat_for_attention`);
  a side chat's menu has Open as session.

Nothing here changes the trust picture: side chats and subagent docs are sessions the
browser could already read and drive over the relay, `ForkSideChat` is a call the account
relay already allows (it copies one of the account's sessions into another on the same
computer), and their text is rendered as the conversation's is.

### 5.4 Terminal (WA11)

The desktop's terminal (`crates/ui/src/terminal/panel.rs`, embedded in the side pane) on
xterm.js (`@xterm/xterm` 6.0.0 and `@xterm/addon-fit` 0.11.0, pinned, bundled into the
surface's lazy chunk; `src/ui/surfaces/terminal/`):

- **What it runs.** `OpenTerminal {chatId, cols, rows}` on the session's computer: the
  person's login shell in the session's checkout, as on the desktop. Every "Terminal" in
  the launcher or "+" opens another; tabs are titled by the shell (OSC 0/2), else
  "Terminal", "Terminal 2"…. The calls go to the computer's own link, else through the
  home engine with `targetDeviceId`; the relay lets all five through.
- **Reattach.** The tab keeps the engine's terminal id in its params. The engine keeps the
  shell when nobody watches and the last 1 MB of output, numbered by `seq`. A stream that
  drops resubscribes from the last `seq` shown, so a relay flap loses nothing the engine
  kept (and says "Reconnected. Some output … isn’t shown." when it lost some). A reload or
  a return to the session starts a new emulator and replays the backlog from the start;
  the emulator's answers to queries in that backlog (cursor position, device attributes)
  are dropped, or they would be typed into the shell. A shell the tab opened itself has
  no backlog: its startup queries (fish's device attributes, a prompt asking for the
  cursor) are answered. A terminal the engine no longer has (it restarted, the tab was
  closed elsewhere) reads "This terminal is no longer running." with "New terminal".
- **Lifetime.** Closing the tab ends the shell (`CloseTerminal`); nothing else does.
  Terminal tabs `hold` their shell: a full pane (16 tabs) drops only tabs that hold
  nothing, and when every other tab is a terminal it opens nothing more and says so;
  stored panes with terminal tabs are the last of the 40 to be forgotten. What the web
  cannot cover: storage that is lost (a private window, cleared site data, another
  browser) or a session deleted with its terminal tabs open leaves those shells running
  on the computer until they exit or the engine restarts, counted against the engine's
  32 terminals (which the desktop shares). The engine has no call that lists a chat's
  terminals and no reaper for live shells nobody watches; either would let the web adopt
  or end them. Not in WA11.
- **Input and size.** Keys coalesce for 12 ms, writes go one at a time and at most 48 KiB
  each; a failed write is a toast, once per outage. Resizes follow the pane and debounce
  80 ms. Paste is bracketed when the program asks for it, and cleaned first: the surface
  takes the paste event before xterm, drops every control character but tab and line
  breaks (so an embedded end-of-paste marker cannot run the lines after it; the desktop
  strips that marker), then hands the text to xterm to bracket.
- **Floods.** Output the emulator has not parsed yet is bounded: past 2 MiB the stream
  stops, below 256 KiB it resubscribes, and what the engine dropped meanwhile is noted as
  skipped. 500 000 lines through the rig: 4 s, frames at p95 17.7 ms, the page's heap
  at most 36 MB.
- **States.** As the transcript shows them: before a shell opens, "{computer} is offline"
  (it opens when the computer is back), "This session’s Cloud computer is asleep" with
  Wake, "Waking the Cloud computer…"; with a shell, a strip ("{computer} is offline —
  showing what was loaded", "Reconnecting…", "The shell exited." with "New terminal").
  A failed open and an ended terminal are told once, in that strip, not also in the
  terminal.
- **Keys and focus.** A new shell takes the keyboard when the pane had it, never from the
  composer. Tab goes to the shell; Shift+Escape is the way out: it collapses an expanded
  pane, else moves focus to the showing tab (any surface's panel, in fact). On Linux and
  Windows Ctrl+Shift+C / V copy and paste and plain Ctrl+C is the interrupt; on a Mac
  ⌘C / ⌘V. The input is labelled "Terminal on {computer}", described "Press Shift+Escape
  to leave the terminal." 10 000 lines of scrollback.
- **Theme.** The tokens (`--bg-terminal`, `--term-fg`, `--ansi-*`), resolved by the
  browser, again when the theme changes.
- **Demo.** `?demo=1` plays a scripted shell (`demo/fixtures/terminal-shell.ts`); its
  backlog replays like the engine's when the pane remounts. A page reload starts a new
  demo backend, so a stored terminal tab then reads as no longer running.

### 5.5 Changes and Pull request act (WA15)

The desktop's rules, over RPCs the account relay already carries (`backend.commit`,
`backend.pullRequestComments` and `backend.pullRequestHandoff`; the engine follow-ups below are WA15's engine part):

- **Commit** (`Commit…` on the working tree scope; `shell/commit_dialog.rs`, Q9): the dialog
  opens over the diff on screen, `DraftCommitMessage` drafts a message with the session's
  agent (what was typed meanwhile stays), and `CommitCheckout` commits every change in the
  working tree with the message as edited. "Commit and push" and "Commit and open PR" are
  offered only on a branch that isn't `main` or `master`; the host checks again (the
  checksum the dialog showed, no agent working, never the default branch, the push names
  the branch on both sides). When the push or the pull request fails after the commit
  landed, the dialog says what landed and why in a sentence; a dismissed dialog finishes
  as a toast. Choosing files is not offered: `CommitCheckout` commits the whole tree, as on
  the desktop.
- **A started commit runs to the end.** The engine runs `CommitCheckout` in a task of its
  own (`commit_in_task`; a discard runs inside its call, `crates/engine/src/rpc.rs`), so
  when the tab closes or the relay drops mid-commit the
  commit, push and pull request still finish on the host (WA15; before, the host dropped
  the work and could leave the changes staged with no commit). The page still asks before
  it unloads while a commit runs, and a call that was sent when the link failed says
  "Couldn’t tell whether the commit was made … Check Changes and History before you commit
  again." and reloads the changes, never "Try again" (the commit may have landed with only
  the reply lost; a retry is then refused because the tree moved).
- **Forwarded drafts, commits and discards get their own deadlines.** A call the browser
  can't dial goes through the home engine with `targetDeviceId`, and the engine's
  `forward_deadline` bounds each forwarded call. `DraftCommitMessage` gets 100 s (the
  writer has 90 s on the host), `CommitCheckout` 10 min (hooks 5 min, push 3 min, `gh`
  1 min) and `DiscardWorkingTree` 2 min, where every unlisted method gets 30 s. The web's
  own waits (100 s and 10 min, `apps/web/src/lib/backend/live/apis/commit.ts`) match.
  All three apply when the home engine forwards over the account relay to another
  signed-in computer. A Cloud computer is reached over Direct Link instead (`dialable()`
  is false for it, and the home engine is its paired controller), and Direct Link still
  refuses `DraftCommitMessage` and `CommitCheckout` as local only
  (`crates/remote/src/policy.rs`, "not classified for Direct Link yet"), so on a Cloud
  computer only `DiscardWorkingTree` (scope Workspace) gets its 2 min. Classifying the two
  commit methods for Direct Link is a separate decision.
- **Discard** (`Discard changes`): the desktop's confirmation ("Discard working tree
  changes?" / "Discard all uncommitted changes in this working tree? This can’t be
  undone."), then `DiscardWorkingTree` with the checksum. Off for a truncated diff. Only the
  whole tree: the engine has no per-file discard.
- **History** (a surface of its own, key H): `ListGitHistory` pages with refs and the
  desktop's "Compared with origin/main: 2 ahead, 0 behind"; a commit opens its own changes
  (the Commit scope, `GetCheckoutDiff mode: commit`) in the same tab, with Back to history.
  Not here: the graph, search and Fetch. Split view is not here either.
- **Pull request:** Merge (squash, merge commit or rebase) and the desktop's hand-offs
  (Review, Address feedback, Fix failing checks, Resolve conflicts, from the same
  assessment) stage the desktop's and the phone apps' prompts; the person reads and edits
  the prompt, then sends it. As on the phones it goes to **This session** (sent, or queued
  while the agent works) or a **New session**: the desktop's only target
  (`StartPullRequestSession`), on the session's computer, in a new worktree off the pull
  request's base branch of a project checkout whose remote is the pull request's
  repository (`GetChangeRequestRepository` per project, the session's own first, 15 s, as
  `matching_checkout` does). This session is the default only for the pull request the
  session's own branch resolves to: the prompts start with `gh pr checkout`, which for
  another pull request would switch the session's working tree, and choosing it then says
  so. The desktop stages the prompt in the new session's composer; the web sends it from
  the dialog the person already read it in, as the phones do.
  Merge is offered for an open, non-draft pull request with no blockers on an online
  computer, as on the phones; the agent re-checks and runs `gh pr merge` there. A comment
  box posts to the conversation (`PostChangeRequestComment`) and keeps the draft when that
  fails. A session with several linked pull requests lists them above the page.
- **Not possible without an engine change:** merging directly (a merge RPC exists,
  `MergeChangeRequest`; the relay refuses it on purpose — a merge runs with this computer's
  GitHub account, from this computer only, `crates/engine/src/source_control_merge.rs`),
  replying to
  or resolving review threads (`PostChangeRequestComment` posts only to the conversation),
  committing chosen files and discarding one file.

### 5.6 Servers

The dev servers running in the session's project on its computer: what the desktop's
session card lists under Servers. A row shows `localhost:<port>` and what it is ("Vite",
or for a generic server the command without its flags, "node wrangler dev"), then who
started it and when ("This session · 5m ago", another session's title, "Not from an
agent"). The open session's servers come first. Every agent process the engine starts
carries `HALTERIO_STARTED_BY_CHAT=<chat id>`, which its children inherit, so a server
keeps its session even after its shell exits; discovery reads that one variable from the
listener's environment (`/proc/<pid>/environ`, `KERN_PROCARGS2` on macOS, the PEB on
Windows) and drops the rest. The session's computer finds them itself (its user's HTTP
listeners whose working folder is in one of its projects, `crates/preview`); the web app
follows `WatchPreviews {chatId}` over a direct link to that computer. That RPC is not
forwarded, so through a home engine the surface says it can't reach the computer. A
server listens on its computer's localhost, so a row copies its address instead of
opening it: a browser elsewhere would reach its own localhost. Opening one from the web
would need the preview tunnel the desktop uses for a remote session (`crates/preview`
`peer`).

### 5.7 The Hive (H5)

The Hive ([hive.md](hive.md)) as the desktop has it, from the same rows and in the same
words:

- **Rows.** `projectRegistry` reads the `hive:<chatId>` preferences rows (only
  `member: true`; an unknown species reads as the ant); `buildWorkspace` keeps the bugs
  whose session it knows and is top-level, the oldest first (`WorkspaceSnapshot.hive`,
  `SessionView.bug`). This tab's own writes show at once and give way when the registry
  says the same (`overlayHive`).
- **The section** (`src/ui/hive/HiveSection.tsx`) sits under the search row, on the
  desktop and in the phone drawer: face, name, age and the desktop's line (`bugLine`,
  `bugStatus` in `src/lib/model/hive.ts`), up to four crew rows, then "N more". A bug
  leaves the session list. Snoozed or settled, it is on its shelf like any session.
  Search includes conversations and the full crew, even behind “more”. A lead may
  appear for context. Only direct matches count, and Enter opens the first one.
  A bug's menu is its right-click or its ⋯ (always shown on
  a touch screen): Overview, Edit…, Take out of the Hive.
- **Faces** are SVG in device pixels (`faceDotMetrics` at the screen's pixel ratio), so
  dots land on whole pixels as the desktop snaps them; the tones on dark and light are CSS
  from each species' hue.
- **The kickoff** never shows: `buildRows` skips it and `bugLine` doesn't quote it. While it
  is the only message the transcript shows the face, the name and "Setting up <name>…".
- **The Overview** is a surface (`src/ui/surfaces/overview`, only for a bug). Files come
  from `HiveFiles {chatId, file?}` on the bug's host (`hostCall`: straight to it, else
  through the home engine with `targetDeviceId`), read again every four seconds while it
  shows.
- **Making one** (`src/ui/hive/BugDialog.tsx`): face, name, projects with "Select
  multiple". `planNewBug` decides where it lives as the desktop does, except that a
  browser isn't a computer: where the desktop prefers "this computer", the web prefers one
  that is online. `backend.hive.create` runs `createSession` with a `beforeRun` step, so
  the calls go out in the desktop's order: `createChat`, `renameChat`, `setHiveBug`, then
  the kickoff as the first run, which therefore already leads. The greeting runs on the
  agent and model the New session canvas would use. The Overview opens with a new bug and
  the first time a bug is opened in a browser, but not on a phone, where it would cover
  the conversation.
- **Level with the desktop (2026-11-24, H3b–H11).** The row's `needs`/`needsAt`,
  `pullRequestNews`, `purpose`, `paused` and `held` are read (`parseHiveRow`, cleaned by
  ports of the proto's rules with their test vectors: `hive-needs.ts`, `hive-purpose.ts`,
  `hive-done.ts`). The bug's line counts its digest ("Answer its question" first), says
  "Paused · 3 waiting", and names a computer that is away ("Build-box is offline · your
  message waits", with what a send does as its tooltip; `src/ui/hive/where.ts`). The bug's
  menu adds "Turn off pull request news" and Pause/Resume; the section's ⋯ or right-click
  has "Pause the Hive". A session's menu has "Move to the Hive" (a page of bugs) and a crew
  session's "Release from crew". The Overview has the purpose and where it lives under the
  name, the paused card with Resume, the digest's Needs you lines first (a line naming a
  crew session opens it; its answers are buttons that queue `answerMessage`, remembered per
  tab in `src/ui/hive/answered.ts`), crew rows with the desktop's actions
  (`src/ui/hive/crewMenu.ts`), Done, and "Hive’s mind". A new digest item rings in the tab
  by the engine's rule (`src/lib/notify/hive.ts`). Pause and pull request news aren't
  optimistic: the engine tells a paired host first and fails the op when it can't.
- **Part 2 (2026-11-24, H7, H8, H13–H17).** The bug dialog starts a bug from a template
  (`hive-templates.ts`, the proto's golden file). The Overview lists playbooks among the
  files, edits `RULES.md` and `CREW.md` by hand (`WriteHiveFile` with the base it read; a
  conflict keeps the text), has the Schedule (`ListAutomations` on the bug's host every
  30 s while shown and only while that host is online; a switch is `SetAutomationEnabled`;
  webhook triggers are shown, not edited; "Ask <name> to set one up" stands in for the
  desktop's "Add…", there being no automation editor), the tidy switch and the tidied
  notes card, and the bug's conversations (`hive-thread:` rows; New conversation is
  `createChat` then `setHiveThread`). The bug's menu has "Look around on weekday
  mornings…", which reads the host's timers again before it saves one. A bug's proposal
  of another bug is a card in the transcript (`hiveProposal`, asked for with
  `knownParts`) that opens the dialog filled in. In a session's composer `@` lists the
  bugs; a send with a bug's chip queues the hand-off on that bug (`hive-handoff.ts`),
  except a chip naming the composer's own session, which sends as usual. Calls that may
  start a stopped Cloud computer wait 120 s for it. An older engine answers each new call
  with the Outdated message; nothing new is sent at startup.
- **You talk to the bug (H19).** A bug's session and its conversations show its face in the
  header (`bugFace`) and "Message Checkout…" in the composer (`talksTo`,
  `replyPlaceholder`).
- **Needs you (H19)** is one component (`src/ui/hive/NeedsYou.tsx`) for the Overview and the
  Hive page; `bugNeeds.ts` makes its rows from the workspace. The outcome's ask comes first,
  then the digest's lines (`hive-needs.ts`, ported from `crates/proto/src/hive/needs.rs`
  with its cases), then crew sessions that wait and no line names. The suggested answer has
  the filled button and keeps its place; without one, none is filled. A line's answer goes to
  the conversation it came from, or to the bug when that conversation is gone. "Later" offers
  the sidebar's snooze presets and "Let it go" (`snoozeHiveNeed`); `buildWorkspace` drops a
  put-off whose time is up, so the line returns by itself, and rings (`src/lib/notify/hive.ts`).
  Nothing put off is counted: not in the section, the Overview, the page or the bell. A crew
  session that still waits is listed as itself when the line that named it is put off.
- **Outcome (H20).** `src/lib/model/hive-outcome.ts` is checked against
  `crates/proto/src/hive/outcome.golden.json`; its test for a command's unseen characters goes
  by Unicode property and is stricter than the proto's list. The Overview's card and its
  dialogs are in `src/ui/hive/outcome/`. The trend is inline SVG with its geometry in
  `trend.ts`, a text alternative and the numbers in a table under it. A list only ever says
  "Review…": the approval dialog is the one place that calls `ApproveHiveOutcome`. It shows
  the whole command (the box grows, the dialog scrolls) and sends exactly the text shown. A
  refusal for want of `admin` says to approve it on that computer. Goals, measuring and ending
  are `HiveOutcome`; both calls go to the bug's host. The block hides when the host doesn't
  advertise `hive-outcomes-v1`. Without an outcome, "Track a number…" fills an empty composer.
- **New bug (H18)** asks "What should it take care of?" first. The templates are in view, the
  person's own first (`TemplateList.tsx`, `pickTemplate.ts`: a typed purpose or name is never
  overwritten); face, hue and name are the preview beside them, under them on a phone, and
  Create stays in reach. "Save as template…" in the bug's menu (`SaveTemplateDialog.tsx`) shows
  each rule that goes in with a tick to leave it out. The dialogs are mounted in the shell
  (`HiveDialogs.tsx`), so they work with the phone's drawer closed. The template's first jobs
  are buttons under the bug's first reply (`starters.ts`) until the person sends something. The
  Overview ends with Settings: pull request news, tidying, pause and Edit….
- **The Hive page (H21)**, `/hive` (`src/ui/hive/page`), opens from the section's title; the
  chevron beside it folds the section. Needs you across all bugs, answered in place, then a
  card a bug, in one to three columns. "Needs you first" or "Oldest first", the sidebar's
  order, is kept in the browser.

Theme: Halterio Dark and Light with the desktop's resolved values. A page has no window
vibrancy, so the shell uses the opaque rendition (`#0d0d0d` shell, `#060606` right pane);
menus and the composer keep `backdrop-filter`.

### 5.8 Phones, tablets and touch

Three tiers by window width, chosen from real devices (`shellLayout` and `tierFor` in
`apps/web/src/app/layout.ts`, with tests):

| Tier | Width | Devices | Sidebar | Right pane |
| --- | --- | --- | --- | --- |
| Phone | below 768 | phones in portrait, iPad mini portrait (744), iPad Split View halves | a drawer over the conversation | covers the conversation, kept per session (`compactPane`) |
| Tablet | 768–1023 | iPad portrait (768–834), Android tablets portrait (800), phones in landscape, two-thirds Split View | a drawer | slides over the conversation from the right, under a scrim that closes it |
| Desktop | 1024 and up | tablets in landscape (1024–1366, Android 1280) and computers | docked | docked beside the conversation when it keeps `CHAT_MIN` (440) and the pane its 360 minimum; else it slides over as on a tablet |

So an iPad Pro 11" shows the conversation full width in portrait, with the pane over it;
in landscape (1194) the sidebar, the conversation (440) and the pane (498) sit side by
side; at 1024 the pane slides over the conversation until the sidebar is closed. An
overlaid pane stays clear of the titlebar's buttons (`TITLEBAR_CLUSTER`) and leaves at
least `OVERLAY_GAP` of the conversation in view beside a docked sidebar. The conversation
under a drawer, an overlay or a covering pane stays mounted and inert, so its scroll and
draft survive. The drawer closes on any navigation and when the window changes tier.
Opening the drawer moves focus to navigation. Escape closes a nested menu first,
then the drawer, restoring focus at each step. An open shelf leaves space for
the session list. At very short heights the column scrolls to the account footer.
When the keyboard is up, the reply box stays in reach and the trays above it scroll.
On phones the model picker is a modal with a Done button. On wide screens it stays
anchored to the model button. Tab accepts a suggestion while typing. Shift+Tab
can focus the suggestions, where arrows navigate and Escape returns to the draft.
Code blocks and file diffs take a keyboard stop while their lines overflow.
Left and Right scroll across the code.

Resizing never loses state: the open session, the pane's tabs and drafts are untouched,
and crossing into or out of the phone tier carries the pane's open state across
(`paneAcrossTiers`: a pane that was showing keeps showing). The saved sidebar choice and
widths belong to the desktop tier and are left alone below it. The Hive opens a bug's
Overview on first open only where the pane docks (`usePaneDocks`).

Touch (`@media (pointer: coarse)` and `(hover: none)`):

- Every control takes taps in at least 44 × 44 px. Small buttons keep their design size,
  with an invisible `::after` around them (primitives.css for `.icon-btn`, `.btn` and
  segmented options; each feature's coarse block for its own controls), and neighbours
  sit 44 px apart on touch (titlebar, pane header, queue actions, Hive header), so no
  area covers another control. Menu items, sidebar nav rows, shelf headers, Hive crew
  rows and queued messages are 44 px tall. Full sidebar rows are 45–63 px.
  When a side chat or pull request is available on touch, the full row is
  85 px tall with a 44 px action line. The menu sits in its own column.
  For a coarse pointer the virtual list reserves at least 44 px for each compact
  row, side chat and group header so adjacent menus have separate touch targets.
- Nothing is hover-only: a sidebar row's ⋯ (with Settle and the rest), the Hive's ⋯, a
  message's strip (time, Copy), the model picker's star, attachment and queue actions,
  and the selected pane tab's close button show without hover. Unselected tabs show no
  close button, so a tap can't close one unseen.
- Resizers take a finger: 20 px wide, outside their panel, so they never cover the
  panel's own buttons. A phone has none.
- `index.html` sets `viewport-fit=cover` and `interactive-widget=resizes-content`; #root
  sits inside the safe area (`env(safe-area-inset-*)`), and on the visual viewport
  (`src/app/viewport.ts`), so on iPadOS and iOS Safari, which don't resize the page for
  the keyboard, the composer stays above the keyboard and the titlebar on top. Android
  Chrome resizes the page itself. Pinch zoom leaves the box alone.
- The page never scrolls sideways (`.shell` clips; checked at 390, 768, 834, 1024, 1180,
  1280 and 1440 px).

Not checked on a real iPad or Android tablet: the keyboard handling and safe areas were
verified only in emulation (Playwright with touch), not under iPadOS Safari's keyboard.

## 6. Security

| Topic | Decision |
| --- | --- |
| Trust | Since P3 of [one-connection-model.md](one-connection-model.md) a browser is a device of the account: a non-extractable WebCrypto key pair (X25519 for Noise, Ed25519 for signing) in IndexedDB (in Safari, which drops X25519 keys there, the Noise key is kept wrapped under a non-extractable AES key), made at the first sign-in and listed in the account directory as kind `browser`. Computers that advertise `relay-noise-v1` take it only over Direct Link through the relay (`dl` frames, Noise end to end), with a browser's scopes: observe, drive, review and workspace; terminal, admin and Cloud are allowed per computer in Settings → Remote access. Computers without the capability still get plaintext frames and treat the browser as a full account peer until P6. Sign-out revokes the browser's entry and deletes its keys. A browser that can't hold such a key says "This browser can’t connect securely" and reaches no `dl` computer. |
| Token custody | Refresh token: sealed HttpOnly cookie, never in page script. Access JWT: page memory only, minutes of life, never in storage, never in a URL: each WebSocket upgrade carries a single-use 30 s ticket bound to its path (`POST /ticket` through the proxy, edge/src/tickets.ts), not the token (E-02). Script on the page can still use the token and the device key while the page is open, but not carry the key away. |
| XSS | CSP with no inline script and no third-party script; `connect-src` limited to the app's own origin and the edge; markdown without raw HTML; agent pages never rendered in the app origin. File contents (WA11) are text nodes only: highlight.js markup is read back into tokens, images are shown only for raster types from a `blob:` URL, SVG shows as source, and downloads are `application/octet-stream`. |
| CSRF | State-changing routes require `Origin` equal to the app's own origin; cookies are `SameSite=Lax`, host-only. |
| Secrets | Secret requests are refused over the relay, so the web shows the card and says where to answer. Over Direct Link (WA8) they can be answered. |
| Edge frames | The edge can read relay frames (TLS ends there). Unchanged from today. |
| Direct Link from a browser (WA8) | Through the relay it exists since P3, with the browser's account key and scopes (above). Direct dials (the LAN listener, a Cloud computer's URL) and QR pairing from a browser are still WA8: a pairing grants every scope, including terminal and admin, so script injection would mean code execution on the Cloud computer. Needs the second reviewer `IMPLEMENTATION_PLAN.md` asks for. |
| Cloud screen frames (WA7) | Boat's stream page is the only third-party page the app frames: `frame-src https://*.on.boat.dev`, nothing else loosened. The hosts are one list, `server/screen-hosts.ts`, for the CSP and the page's own check; a provider without a screen isn't on it. The frame is sandboxed (`allow-scripts allow-same-origin allow-pointer-lock`: no top navigation, popups, forms or modals), gets no referrer, and is allowed only `autoplay; fullscreen; clipboard-read; clipboard-write`. Boat's page uses both clipboard permissions while the frame has focus: it reads the person's clipboard on paste (Ctrl+V) to send it to the machine, and polls the machine's clipboard and writes it to the person's. So anything on the Cloud computer, an agent included, can set the person's clipboard while the stream has focus. Only an https URL under `*.on.boat.dev` is framed (checked by the edge and again in the page). The URL carries a short-lived secret: it is held in page memory and the frame's `src` only, never in tab params, storage, the router URL or a log, and the app server passes it through without logging bodies. A page script could read it, as it could read the access token; the CSP keeps third-party script out. |
| Terminal (WA11) | The web app now opens shells: a login shell on the session's computer, in its checkout, as a signed-in device already could. Terminal output comes from that computer and is untrusted: xterm.js draws it as text, never as HTML. Paste is cleaned of control characters before it is bracketed, so text a web page put on the clipboard cannot end the bracket and run commands (paste-jacking). OSC 52 (clipboard) and OSC 1337 are swallowed, window reports and manipulation (CSI t) are off, the bell does nothing; titles are shown as plain text, at most 80 characters. Links (plain URLs and OSC 8) open only on ⌘-click (Ctrl-click elsewhere), only http(s), with `noopener,noreferrer`, and hovering one shows its real target. The CSP is unchanged: xterm's three `<style>` elements are swapped, while it opens, for hidden stand-in elements whose text is mirrored into constructed stylesheets (`adoptedStyleSheets`, CSSOM), so nothing inline is parsed and Chrome reports no violation; `script-src` is untouched. Measured under the app server's CSP in Chrome: no violations. Terminal ids are kept in the tab's params in localStorage; an id only names a shell to the engine that holds it. A shell whose tab was lost with the browser's storage keeps running on its computer until it exits or the engine restarts (§5.4 Lifetime). |
| Git and GitHub actions (WA15) | Commit, push, discard and comments run on the session's computer with its git and `gh` sign-in, over RPCs the relay already allowed; the host enforces the checksum, agent and default-branch rules. Hand-off and merge prompts carry untrusted pull request text, reduced to one plain line each (no backticks, control or invisible characters), and are shown in full and editable before they are sent. Git's and `gh`'s own output is never shown. |
| Account lock (P5) | A banner over the conversation (`src/ui/account/AccountLockBanner.tsx`): approved, it lists each device that wants to join ("Pixel 9 wants to join your account", its kind and code) with Deny and Approve, signed with the browser's key; waiting, it shows "Approve this sign-in on another device" with the browser's own code and a recovery code field (Later puts it away for the tab); under a request, a link to turn the lock off. Off, which it is until the person turns it on, the banner never shows: signing in is enough to join. Settings → Account turns it on (the recovery code shows once: Copy, I saved it) and off. While the lock is on (a record a listed device signed), the browser dials only computers the approval chain vouches for; it keeps no pin of its own (computers do). Sign-out revokes the browser's entry with its own signature. Logic and vectors: `src/lib/protocol/account-lock.ts`, `src/lib/backend/live/device.ts` ([one-connection-model.md](one-connection-model.md) §6, §8 "What P5 built"). |
| Account | The relay refuses the whole Auth group (`AuthStatus`, the sign-in calls, `SignOut`, `ListOrgs`, `CreateOrg`, `SelectOrg`), as Direct Link does, so no other peer of the account can sign a computer out or move it to another organization (WA9, `crates/engine/src/auth_relay.rs`). Neither the web app nor the phones call them. |

`SECURITY.md` gets a row for the web app when WA2 merges.

## 7. Hosting

A second Railway service, `halterio-app`, next to `halterio-landing` in the `halterio` project: Bun, one replica,
`app.halterio.com` as a CNAME in the halterio.com zone, which is on Cloudflare, not
Porkbun. Not the landing service, which has one canonical
host, one CSP (`connect-src 'self'`) and claims `/auth` and `/api`. Workers static assets
beside the edge would give same-origin sockets, and the halterio.com zone is on Cloudflare
now (the edge serves `api.halterio.com`, `scripts/publish-release.sh`), so this can be
revisited.

The service runs since 2026-11-11 in the Railway project `halterio`, beside the landing
site (`halterio-app-production-fe922897.up.railway.app`), and the
WorkOS redirect `https://app.halterio.com/auth/callback` is registered. Every release
deploys it from its tag (`scripts/publish-release.sh` → `scripts/web/deploy.sh`), so the
web app always matches the desktop app and edge it talks to. The custom domain is set:
`app.halterio.com` resolves to the service. Left, for a cloud provider's sign-in to
come back to the app: an edge deploy with `https://app.halterio.com` in
`CLOUD_RETURN_ORIGINS`, followed by `CLOUD_RETURN=1` on the Railway service (until then
that tab ends on the edge's own page).

## 8. Testing

- **Unit** (`bun test`): frame codecs, RPC client, registry replica, view rules against
  cases taken from the Rust tests, transcript reducer, server routes against a fake edge.
- **Rig** (`scripts/web/dev-rig.sh`): a local edge in dev auth, and headless engines on the
  mock agent, isolated from the person's data. The live backend's integration test creates
  a session, runs a turn and reads the transcript through the relay; `terminal.rig.test.ts`
  drives real PTYs (echo and pwd, resize, an alternate screen, reattach, a relay flap, a
  flood, close, exit).
- **Browser**: Playwright against the rig and against `?demo=1`; screenshots of each
  surface in the PR.
- **Direct Link** (WA8): snow test vectors, then the rig engine's `/link`.

## 9. Phases

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| WA1 | This document, plan entry | S | |
| WA2 | `apps/web` scaffold: Bun server (sign-in, token, edge proxy, CSP), Vite app, tokens, fonts, icons, primitives, `Backend` contract, `DemoBackend` | M | WA1 |
| WA3 | Protocol and `LiveBackend`: registry socket, relay links, RPC, view rules, transcript reducer; rig scripts | M | WA2 |
| WA4 | Sidebar, conversation, composer with pickers, question panel | M | WA2 |
| WA5 | New session: project, computer, checkout, branch | S | WA4 |
| WA6 | Right pane: Changes and Pull request | S | WA4 |
| WA7 | Cloud through the home engine: computers page, start and stop, screen. ✅ Screen through the edge proxy; the Computers page falls back to the edge with no computer online; cloud providers connect there (§3.4) | M | WA5 |
| WA8 | Direct Link in the browser: Noise client, pairing, placement, shared link | L | WA7, review |
| WA9 | Relay refuses the Auth group | S | |
| WA10 | Deploy: Railway service, DNS, WorkOS redirect, link from halterio.com. ✅ Done: the service, the WorkOS redirect, the deploy on every release, DNS (`app.halterio.com`, on Cloudflare) and the link from halterio.com's pages (PR #270) | S | WA4 |
| WA11 | Attachments, terminal (xterm.js), file explorer. 🟡 Terminal (§5.4): PR #210 | M | WA6 |
| WA12 | Phone layout, offline transcript (chat2 with `loro-crdt`), notifications. 🟡 Phone layout shipped (PR #274), the tablet tier and touch (§5.8) after it, and in-tab notifications are done (PR #335); offline transcripts left | L | WA10 |
| WA13 | Right pane as a surface host (§5.1): registry, tabs per session, launcher, expand, `openSurface`, backend API seam | M | WA6 |
| WA11 (files) | Files surface (§5.2): explorer, quick open, viewer, editor with the engine's conflict check, Open in Files. ✅ PR #208 | M | WA13 |
| WA14 | Side chat and subagent transcripts in the right pane (§5.3) | M | WA13 |
| WA15 | Commit, discard and pull request actions in the web app (§5.5): commit with a drafted message, push and open a pull request off the default branch, discard, History and the Commit view, merge and hand-offs as staged prompts, comments, linked pull requests | M | WA13 |
