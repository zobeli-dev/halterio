# Cloud computer (POC)

Status: built and live, and named after the proof of concept it started as (2026-11-08):
**a persistent machine per user, where the user signs in to their agents once and every chat
runs**. It replaced one machine per chat
([cloud-device.md](cloud-device.md), section 2 below).

Since 2026-12-22 the machine is made **in the person's own account** at a cloud provider they
connect ([cloud-providers.md](cloud-providers.md)); Halterio sells nothing. This document was
written with Boat as the only provider and most of it still describes Boat. Fly.io Sprites and
Freestyle make Cloud computers too; what differs per provider is
[cloud-providers.md §7](cloud-providers.md#7-the-provider-seam).

## 1. Shape

A Cloud computer is an ordinary Halterio device that happens to run at a cloud provider, here Boat:

```
your computer's engine ── Direct Link (Noise IK) ── wss://<sandbox>-28655.on.boat.dev
                                                      │ Boat's HTTPS relay
                                                      ▼
                                       Boat machine: halterio headless
                                         Direct Link on 127.0.0.1:28655
                                         claude, codex, git, gh
```

- **Engine.** `halterio headless` as a systemd system unit (run as `user`), so it starts at
  every resume. It's a paired Direct Link host like any headless VPS
  ([remote-control.md](remote-control.md) §6), so projects, chats, terminals, files, Git,
  providers and agent logins all work through the existing forwarding, with no Cloud code.
- **Reachability.** Boat gives every machine a stable public URL for a hosted port, and
  relays it to a service listening on localhost. The listener binds `127.0.0.1` only, so no
  raw port is opened on the machine's IP (which changes at every resume anyway). The URL is
  public: Noise is the gate, not Boat's URL token. An unpaired key gets no session and
  counts toward the handshake rate limit.
- **Rate limits behind the relay.** Through the relay every client reaches the listener
  from loopback, so five failures from any scanner used to block everyone for 15 minutes,
  the owner included. A loopback connection that names the client it forwards for
  (`X-Forwarded-For`) is now that client: its failures, its block and its four connection
  slots are its own. Only loopback is believed, since only a relay on the machine itself
  (or something already running there) can connect from it, and only the **last** entry,
  the one Boat's proxy appended (D-04): what a client puts in front of it is its own word,
  so making up addresses neither dodges the limiter nor gets someone else blocked.
  - **Slots.** A loopback connection takes a handshake slot under no address and is counted
    against the client once its request is read, so four sockets held open by one client
    no longer lock out everyone behind the proxy. Once a resume reads the device's key, the
    handshake also counts against that device (two at once). The limiter keeps at most
    4096 addresses however many fail at once (R-14).
  - **Proxy depth.** Boat's proxy is seen to connect from `127.0.0.1` and send
    `X-Forwarded-For` with the client's public address; whether it appends to a header
    the client sent or replaces it isn't documented, and the last entry is right either
    way. `HALTERIO_REMOTE_PROXY_HOPS` (default `1`) names how many relays on the machine
    append; `0` believes none. Unverified against Boat itself (no live machine was touched
    for this).
- **The account directory and the relay** (one-connection-model.md §8). With its vault
  identity's `link` token ([cloud-device.md, "Cloud computer API
  keys"](cloud-device.md#cloud-computer-api-keys)) the engine mirrors the account device
  directory, read only, and hosts its own device room, where it serves Direct Link (`dl`)
  and no plaintext at all (`crates/engine/src/cloud_computer_link.rs`). Every phone,
  browser and computer of the account is a paired device on it with its own key and its
  kind's default scopes (§4 of that design: computers observe, drive, review, workspace,
  terminal; phones observe, drive, review, cloud; browsers observe, drive, review,
  workspace; Cloud computers observe, drive, review), which the person widens in Settings →
  Remote access on the computer. It publishes nothing: its entry is the edge's, pinned at
  the first pairing (D-06), and carries its public URL as its address. It reads the
  directory at start, whenever the edge nudges its device room (on every directory
  change) and every ten minutes. A device the directory revokes loses its live session,
  and on a Cloud computer its code pairing too (`pairings_follow_directory`).
- **What still uses the public listener.** The desktop that made the computer keeps its
  full pairing and dials the Boat URL; pairing itself (XXpsk3) isn't offered through the
  relay; phones dial the directory entry's address before the relay; and every app from
  before this release. So the listener stays, limited as above.
- **Direct Link over a URL.** A dial address may now be a `ws://` or `wss://` URL as well as
  `host:port` (`halterio_remote::client::link_url`). The controller keeps the URL as the
  host's first address, ahead of the `host:port` the offer lists, so resumes go through it.
- **Pairing.** The machine opens an offer (`halterio remote pair --approve`) granting every
  scope, including admin (agent logins) and terminal; it's the user's own machine. The
  controller connects with the link and `--address wss://…`.
  - **Who gets one (D-05).** `POST …/pair {name, deviceId}` binds the offer to the key the
    account directory lists for `deviceId` (`--approve-key`), and only a computer's: a phone
    or browser gets `use_account`, since it reaches the computer with its own directory key
    and needs no pairing (`Account::pair_cloud_computer` in `mobile-link` now only checks
    that the computer knows the phone). Without `deviceId` only the computer's first
    pairing is offered (an older app's, or a phone's when the phone made the computer: that
    first pairing is what pins its identity at the edge, D-06, and the `link` token waits
    for it); after it, `update_required`. So no token holder can mint a
    `terminal+admin` key that the directory doesn't list, and revoking a device in the
    account ends its pairing on the computer. Pairings made before this stay until the
    person removes them in Settings → Remote access on the computer or deletes it.
- **Agent sign-in.** Settings → Providers on the Cloud computer starts Claude Code's own
  `claude auth login` *on the machine* (SI1, [agent-sign-in.md](agent-sign-in.md)). The
  browser-callback tunnel rides WebRTC with the edge's signaling, which a computer that
  isn't signed in to Halterio doesn't have; then a sign-in on a Direct Link host starts on
  the paste-code page instead of a callback that would never connect. The person signs
  in, copies the code, and the app sends it to the CLI's prompt (Cloudroom's "Connect
  Claude" works the same way). Tokens are written by the CLI on the machine and never
  pass through us, which is what Anthropic's terms allow for a platform hosting the
  unmodified CLI.
- **A plan for every Cloud machine.** The Claude Code card's **Use my Claude plan** makes a
  plan token on the person's own computer and saves it to the vault
  ([agent-sign-in.md §3.6](agent-sign-in.md#36-a-claude-plan-for-every-cloud-machine)). A
  computer with no Claude sign-in of its own runs on it, like a key below; so does a
  machine nobody can sign in to.
- **API keys.** The same cards also take an API key (**Add API key**), saved to the vault
  for every Cloud machine. The edge gives the computer a vault identity for grants only (API
  keys, and GitHub per repository for the clones of Cloud chats, section 2)
  (`halterio vault-enroll` at create, start and update; [cloud-device.md, "Cloud computer
  API keys"](cloud-device.md#cloud-computer-api-keys)), so a run with no sign-in on the
  machine uses the key. A sign-in on the machine comes first. The identity changes nothing
  else: the machine keeps its device id, pairing and Direct Link.
- **Source.** The POC builds the engine from the checkout on the machine (the machine has
  no GitHub credentials). The product's
  machines at Boat start from the shared base image instead (HC12, [halterio-cloud.md](halterio-cloud.md)
  section 5): Halterio and every harness preinstalled, ready in seconds.
- **Updates (HC13).** A computer is never left on the release it was made with. The edge
  runs its installer (`computerInstallCommand`, `edge/src/cloud/computer-script.ts`) at
  create, at every start, and on `POST /cloud/{org}/computers/{id}/update`, which Settings →
  Cloud offers as "Update" on a running computer behind `releases/latest.txt`. The
  installer treats a `halterio` that resolves into `~/.halterio/app/` as its own, the base
  image's included, so an image-made machine moves on like any other; a binary put
  there by hand is left alone at a start. Update (`HALTERIO_ADOPT=1`) also replaces one
  linked at `/usr/local/bin/halterio`, where the release's link goes: a `halterio-dev`
  image's build in `/opt/halterio`, or a build linked in by hand. Its files stay; the
  link moves to the release once the engine is idle, and from then on the computer follows
  releases. A `halterio` elsewhere on PATH is never touched. It restarts the engine only when the release or the unit
  changed, and first runs `halterio quiesce`: a busy engine keeps its release (the switch
  waits for the next start or update) instead of losing its turn. 0.4.0 has neither
  `quiesce` nor `idle`, so the move off 0.4.0 can't ask: it restarts the engine as a
  0.4.0 machine starts (nothing runs yet) or when the person picks Update. Direct Link is turned on
  again only when it isn't already listening on 127.0.0.1:28655, since that restarts the
  listener and drops every connection. It keeps the new release and the one before it, and
  prints `halterio-version <v>`, which the edge records on the computer (`version` in
  `GET …/computers`, next to `latestVersion`).
  - States: an update runs as `updating` (awake, busy: other actions wait), then `ready`.
    The edge first asks `halterio idle --json` and refuses a busy engine with
    `409 engine_busy`. A failed update reads `error` with `failedAction: "update"`; Start
    runs the installer again. A start whose install fails starts the installed engine
    anyway (logged as `update` in the ledger), so a broken release server never keeps a
    computer down.
  - The restart drops this engine's link to the computer. `CloudComputerUpdate` follows the
    update and redials the host as soon as it reads `ready`, instead of waiting out the
    link's backoff; a call meanwhile waits through `updating` like a wake
    (`wake_computer_of_device`).

## 2. Chats and machines

- **Threads don't make machines.** Every chat a person starts on a Cloud computer runs on
  it, each in its own worktree, and child chats an agent spawns land there too. They share
  the machine's CPU and memory; agents mostly wait on the model, builds compete.
- **As many Cloud computers as the person adds**
  ([cloud-providers.md §5](cloud-providers.md#5-no-limits-a-warning-and-a-setting)): Halterio sets no
  limit, only a warning when many machines run. One is usually enough: parallel work is the sandboxes'
  ([cloud-sandboxes.md](cloud-sandboxes.md)), and every computer needs its own sign-ins. The
  person picks the size next to "Add" in Settings → Cloud, among the ones the provider can
  make in their account. Each computer is its own device ("Cloud computer", "Cloud computer 2",
  …): its own disk, its own Direct Link pairing and its own agent sign-ins. The person picks
  one in a new chat's device menu, as with any device.
- **Only the person adds one**, in Settings → Cloud, or by sending
  their first Cloud chat (below). The edge creates the machine with the credential of the
  connected provider, which it leases from the vault for that call
  ([cloud-providers.md §3](cloud-providers.md#3-the-credential)), and refuses
  with nothing connected; an agent never creates a Cloud computer. A computer stays with the
  provider that made it, also after the person connects another.
- **Deleting one** (Settings → Cloud) deletes the machine and its files and revokes its
  vault identity. The engine that asked also forgets its pairing with it
  (`crates/engine/src/rpc/cloud_computer_delete.rs`), so it doesn't stay in the sidebar as a
  computer that is offline for good. Another device paired with that computer keeps its
  pairing until the person removes it there (Settings → Devices).
- **Bigger, not more:** resuming a computer as `large` keeps its disk and sign-ins, for
  heavy builds without a second sign-in.

### The first Cloud chat

Decided on 2026-11-13: Cloud should take two clicks (pick Cloud and a repository, then
send), not a trip through Settings → Cloud and Settings → Providers first.

- **The send sets up the first computer.** With no Cloud computer on the account, the
  composer's Cloud row reads "Set up when you send" and can be picked. The person's own
  `createChat {cloud: true}` (not an agent's, not a paired device's: `may_pair`) adds one at
  the provider's default size (`EngineRpc::first_cloud_computer`), one at a time per engine so two
  sends make one computer, then waits for it like any computer being set up. The send shows
  the boot card as "Setting up Cloud computer", and the app reads the list again when the send
  comes back. With no cloud provider connected the edge refuses with
  `provider_not_connected`: the message stays in the composer, which offers **Connect a cloud
  provider**.
- **One sign-in, every computer.** Claude Code picked while the vault has no Claude plan or
  Anthropic key, and while every computer is still being set up (nobody can have signed in on
  one), is refused at once with `cloud_chats::CLAUDE_PLAN_NEEDED`, before the wait, so the
  person signs in while the machine is set up. A computer that is up but has no Claude sign-in
  refuses the same way afterwards (`harness_refusal`). Both carry
  `cloud_chats::CONNECT_CLAUDE_PLAN`, and the composer's failure notice for them offers
  **Connect Claude plan**: the `claude setup-token` sign-in of
  [agent-sign-in.md §3.6](agent-sign-in.md#36-a-claude-plan-for-every-cloud-machine), run
  on this computer and kept by the vault, so every Cloud computer, now and later, runs Claude
  Code on it. When it lands, the draft the failed send handed back is sent again
  (`crates/ui/src/cloud_plan_connect.rs`). A sign-in that wants a pasted code says to finish in
  Settings → Providers, whose dialog takes one. On Windows the engine has no pseudo-terminal
  for `claude setup-token`, so the notice says to sign in on the Cloud computer instead and
  its button opens Settings → Cloud (`cloud_plan_connect::RUNS_HERE`).
- **Asked for only when it's missing.** A computer's row in Settings → Cloud says **Sign in to
  Claude** when the computer answers that it has no Claude sign-in and the vault has none for
  every machine; otherwise the same place is behind a quiet **Agent sign-ins**
  (`settings/cloud/claude_sign_in.rs`).
- **Why not copy the sign-in itself.** A Claude Code login (`.credentials.json`) holds a
  refresh token that rotates: two machines sharing it sign each other out, and Anthropic's
  terms name session tokens. The setup token is made for machines nobody sits at, lasts a
  year and doesn't rotate. It is still §3.6's unconfirmed exception.
- **Codex** has no plan for machines nobody signed in to, so its refusal still says to sign
  in on the computer or add an API key.

### Agents on a Cloud computer

A Cloud computer is a Direct Link host, so agents already reach it through Mesh
([mesh.md](mesh.md)), with no Cloud code:

- `create_chat { device: "Cloud computer", prompt }` starts a chat there.
- `send_message` gives work to a chat that is already there.

"Do this in the cloud" means exactly that, from the app or from an agent: use an existing
chat on a Cloud computer, or create a new chat on one. It never means a new machine.

**"Cloud" means the user's Cloud computer** (HC11, done 2026-11-09), from the composer and
from an agent alike. `createChat {cloud: true}` (the composer's Cloud row, `create_chat
{ cloud: true }`) is placed by the asking engine (`crates/engine/src/rpc/cloud_computer_chat.rs`),
and `ResolveCloudComputer {deviceId?, harness?, wake?}` answers which computer a chat would
go to and the agents ready there:

- With `deviceId` (MCP `device`: id, name or id prefix), that must be one of the user's Cloud
  computers this computer is paired with.
- Without it, the least busy (`halterio_proto::cloud_chats::pick_computer`, which the
  composer uses too): online first, then one that already has the project's repository,
  then fewest running turns, then the one used last. Mesh: an agent's call skips computers
  the person kept from agents.
- An asleep one is started through the edge and dialed (`wake_cloud_host`). Naming an asleep
  Cloud computer with `device` wakes it the same way, and so does `send_message` to a chat
  on it. A resume counts as a start at Boat, on the person's own account.
- No Cloud computer (an agent's or a paired device's chat; the person's own sets one up),
  this computer not connected to one, or the chat's agent neither signed in there nor covered
  by a Cloud API key or Claude plan: refused, saying what the person has to do (add one in
  Settings → Cloud, connect it, connect the Claude plan, or sign in in Settings → Cloud /
  Providers with that computer picked). An agent can't sign in for them.
- **The repository.** With a project, the computer clones its GitHub repository once
  (`CloneRepo`, into its `~/.halterio/repos/<name>`; GitHub access per repository through
  its vault identity, cloud-device.md "Cloud computer API keys"), adds it there as a
  project, and fetches it before every chat. A computer that already has a project for the
  repository uses that one. The reply carries the computer's project, the clone, and a
  worktree spec off the picked branch as fetched (`origin/<branch>`, else `origin/HEAD`).
- **A worktree per chat.** The composer always runs the chat in that worktree, so parallel
  chats don't collide; an agent asks for one with `worktree: true`.
- The harness is any agent signed in on that computer, not only Codex and Claude Code, and
  delegation depth is `orchestration.maxDepth` as on any device.
- **The composer.** For a project Cloud reaches, the device menu's Cloud row is the Cloud
  computer ("Cloud"; one row per computer, by name, when there are several). The draft
  pins the least busy one until the person picks another. The agent and model chips list
  that computer's own agents (`ListHarnesses` / `ListModels` forwarded with
  `wakeCloudComputer: true`, which may start it; the chip reads "Waking Cloud computer…"
  meanwhile), never the vault-key list. Without a Cloud computer the row reads "Set up
  when you send" and the send sets one up ("The first Cloud chat" above).
- **The transcript.** A chat on a Cloud computer has no doc on the person's own computer:
  its transcript and queue are watched on the computer (`WatchDocMessages` / `WatchQueue`
  with `targetDeviceId`). The app opens a new chat's watches before the chat exists
  anywhere, so it opens them again on the computer as soon as the chat's row says it runs
  on a paired host (`AppState::rebind_chat_watches`); before that fix the reply never
  showed and the chat read "Sending…" until it was selected again.
- **The chat stays where it was typed.** Picking Cloud is like picking any device: the
  message opens one chat and the conversation carries on in it. The computer writes the
  chat's row seconds after the send (it may have to start and fetch first), and the app
  used to drop a selected chat that a chats frame didn't list, so any frame in between (a
  chat running elsewhere, the computer's own rows) put the person back on the new-chat
  screen and the reply showed up as what looked like a second chat. A chat the composer
  just sent stays selected until its row arrives (`AppState::select_sent_chat`), and the
  project then follows it to the computer's clone.
- **Existing chats** on the old per-chat machines keep working as they are (side chats
  share their machine); only new chats go to a computer. An engine on such a machine
  refuses `cloud: true`.

A phone reaches Cloud computers through a paired computer: with the `cloud` scope it
lists them, starts and stops them, starts Cloud sessions and drives the sessions on them,
the computer placing and forwarding as it does for its own composer
([remote-control.md §5.3a](remote-control.md), [mobile-app.md §4.5a](mobile-app.md)).

A Cloud computer takes work from agents on the person's other devices by default (Mesh's
per-device setting); the person can turn it off like on any device.

This replaced the earlier meaning, "a Cloud machine of its own" per chat
([cloud-device.md](cloud-device.md) "Delegation").

### Agent machines

History: agent machines (`create_chat { cloud: true, machine: "own" }`, HC8) were planned
from 2026-11-10 until 2026-12-08 and never built: short-lived machines with one chat each,
which nobody signed in on, Claude Code on the person's plan token (SI8), the chat's branch
pushed and the machine deleted when the chat ended. They replaced the command-only helper
machines (`create_machine` / `machine_exec`) and were themselves replaced by Cloud
sandboxes ([cloud-sandboxes.md](cloud-sandboxes.md), [halterio-cloud.md](halterio-cloud.md)
section 6): machines an agent runs builds and tests on, with no agent and no sign-in on
them. Sandboxes don't count as Cloud computers. How many run at once is the person's setting
(as many as agents need, by default).

The POC script keeps one machine per `CLOUD_COMPUTER_DIR`; a second directory makes a
second computer.

### Automations

A Cloud computer runs automations like any device ([automations.md §12](automations.md#12-on-a-cloud-computer)):
its engine is a plain `linux` device, so the automations loop starts there, while a
per-chat runner (`HALTERIO_DEVICE_PLATFORM=cloud`) never runs it. The Automations page
switches to it with a select next to the title. Scheduled runs survive idle sleep:

- `halterio idle --json` adds `nextRunMs`, the next scheduled run.
- At an idle stop the edge keeps a computer whose run is 15 minutes away or less
  awake (`AUTOMATION_KEEP_AWAKE_MS`), else stops it and records `wakeAt`, 5 minutes
  ahead of the run (`AUTOMATION_WAKE_LEAD_MS`). The account's alarm starts it then, as
  Start does (ledger `wake`, detail `automation`).
- Any other action clears `wakeAt`: a computer the person stopped stays stopped. Its missed runs are recorded `missed` when it next starts.

### Watching the screen

A session on a Cloud computer has two more surfaces in its side pane, **Cloud desktop**
and **Cloud browser**: that computer's Linux desktop, or only its Chrome, live, with the
person's mouse and keyboard. They are in the surface picker (under "On Cloud computer")
and the `+` menu, and only for a session that runs on a Cloud computer whose provider can show
a screen (`screen` on the computer in the edge's list). Today that is Boat only.

Boat plays a machine's screen in a page of its own
([docs.boat.dev/desktop-streaming](https://docs.boat.dev/desktop-streaming)): Moonlight
over WebRTC, 1920x1080 at 60 fps, made for an iframe. `POST /sandboxes/{id}/desktop` and
`POST /sandboxes/{id}/browser` return the page's URL, which carries a secret and must be
opened within 10 minutes; a reload needs a new one. Halterio shows that page instead of
porting Moonlight:

| Step | Where | What |
| --- | --- | --- |
| Ask | `crates/ui/src/cloud_screen.rs` | The surface, once on screen, reads the computer's state (`CloudComputers`) and asks for a page (`CloudComputerScreen {id, view, theme}`) |
| Page | engine `cloud_client.rs`, edge `POST /cloud/{org}/computers/{id}/screen` | The edge asks Boat with the computer's own connection (`SandboxProvider.screen`), turns Boat's own overlay off (`overlay=0`) and returns the URL to the owner only. Only an `https` page under `*.on.boat.dev` is ever handed on |
| Show | `crates/ui/src/browser` (embedded) | The browser pane's native web view loads the page with no address bar, in a 16:9 stage the pane sizes itself, so Boat's letterbox color never shows |

Rules:

- **Looking never starts a machine.** A stopped computer shows "Cloud computer is
  stopped" and a Start button. The stream comes up by itself when something else
  starts the computer (a message to a session on it).
- **An open pane never keeps a machine up.** Each page restarts the computer's idle
  window once (`lastActiveAt`), as pairing does; a page that stays open asks for
  nothing more. A person who only uses the screen for longer than the idle time
  (`computerIdleMinutes` of How agents use Cloud: 30, or what the person chose, or never) is
  stopped like any idle computer.
- **A page is asked for only while the surface is on screen.** A hidden surface drops
  its stream after 30 s (`HIDDEN_GRACE`) and asks again when shown.
- **One stream per computer and view.** Boat gives a view to one window at a time, so
  sessions on the same computer share one surface. "Open in a new window" moves the
  stream to a Halterio window of its own (macOS and Windows); closing that window brings
  it back to the pane. "Open in your browser" moves it to the web app's page for the
  computer, `app.halterio.com/computers/<cc-id>/<desktop|browser>` (the staging web app
  for a staging edge; `HALTERIO_WEB_APP_URL` overrides), which asks the edge for its own
  stream and keeps working after a reload. The pane says where it went.
- **The URL is a secret.** It is never stored, logged or shown: `CloudComputerScreen`'s
  `Debug` leaves it out, the web view uses no browser profile, and no surface hands
  Boat's address to the person's browser: "Open in your browser" opens a Halterio page.
- **A stream that isn't up yet is not an error.** The edge waits 12 s for Boat
  (`SCREEN_BUDGET_MS`), then answers `pending` while Boat goes on; the engine asks
  again every 3 s for up to 45 s.

The person's Boat connection needs the `desktop` action: signing in asks for it, and a pasted
key must allow it. Without it the pane says what is missing.

Platforms: the stream plays in the pane on macOS and Windows. Linux's browser pane
paints pages from pictures of an offscreen view, which can't carry video, so there the
surface opens the web app's page for the stream in the person's browser.

The web app (app.halterio.com) has the same two surfaces in its right pane, and "Open
desktop" / "Open browser" on its Computers page. It asks the edge for the page through
its own server's proxy rather than an engine, so it works with none of the person's
computers online, and frames Boat's page in a sandboxed iframe
([web-app.md](web-app.md) §3.4).

Live since 2026-11-11: the edge with the route is deployed to staging and production,
and the Boat key of that time had the `desktop` action. Checked in the Halterio Dev app
against production with a real Cloud computer (`large`, 0.5.0): Cloud desktop is Live
within seconds of the click (its page came back in 1 s), a click in the stream opens
Chrome on the machine, and Cloud browser is Live too (its first page took 19 s: the
edge answered `pending` and the engine asked again). An app ahead of its edge used to say only "Not found."; it now says
"Halterio's servers can't show a Cloud computer's screen yet. They need an update."

Measured on 2026-11-11 (two `default` sandboxes, macOS 26 app):

- The desktop page comes back in 1 to 6 s, also right after a resume, and plays in
  the pane's WKWebView.
- The browser page comes back in 4 s the first time. **After a stop of more than 10
  minutes (the machine is removed), the browser view used to fail on a machine that
  had it up before**: Boat answered `browser_not_ready` after 50 to 90 s, every time
  ("browser Moonlight-Web did not pair with browser Sunshine"). Cause, found on the
  machine on 2026-11-11: Boat's setup script for the view writes a new password for the
  stream's Sunshine on every ask (it looks for Sunshine's state file beside the
  stream's config, and Sunshine keeps it in the `browser` user's home) and never
  restarts a running Sunshine, which after a cold start came up with no credentials
  and so refuses the script's PIN call. The edge now repairs that before each ask for
  the browser view (`edge/src/cloud/providers/boat-browser-stream.ts`): if the stream's
  Sunshine does not accept the stored password, it writes that password as its
  credentials and restarts that one service, and it links the state file to where the
  script looks. Checked on a production Cloud computer put back into the failing state:
  the repair, then Boat's browser view in 24 s. A working stream is left alone. A
  resume inside the 10 minutes never had the problem. Not reported to Boat yet.

Not done:

- The phone apps don't show the screen.
- Windows is unverified at runtime (WebView2 is Chromium, which Boat's viewer
  targets).
- The agents on a Cloud computer don't drive this desktop through Halterio. Boat
  registers its own `computer` MCP server in `~/.claude.json`; a Halterio session's
  agent reads its config home instead.
- Clipboard between the person's computer and the stream is whatever the page gets
  from the web view; not tested.
- Recording (`ascii-record-desktop`) and Chrome profiles (`--profile`) aren't offered.

### Pages the session runs

A dev server a session starts (`http://localhost:5173/`) listens on the session's
computer, so its address means nothing on the person's own. Three ways reach it. None
asks for another sign-in: pairing is what lets a device in.

**Its own address (desktop app, Windows so far).** In the browser pane of a session on
another computer, `localhost` *is* that computer: `http://localhost:5173/` opens as
written, on any port, whether or not Halterio discovered a server there. The address stays,
so cookies, OAuth redirects, a page's calls to `localhost:3001`, WebSockets and hot reload
work as they do there, and no port is taken here. It works for any computer paired over
Direct Link, a Cloud computer included, that has `host-ports-v1`.

- The page loads in a browser context of its own (`crates/ui/src/browser/there.rs`): one data
  folder per computer, so two computers' `localhost` share no cookies with each other or
  with this one's.
- That context's HTTP proxy (`crates/preview/src/computer_proxy.rs`) listens on a random
  loopback port of this computer, behind a password only the app gets
  (`OpenComputerProxy`, local callers only). Every loopback host goes to the other computer
  over the tunnel below. Anything else a page loads goes straight out from here, and a public
  name that resolves to loopback leads nowhere. There is no fallback to a direct connection.
- It carries nothing while no tab holds it open: the way closes with the last one.
- Only that computer's loopback is open there. A page that goes elsewhere (a sign-in on another
  site, a link) continues in the ordinary context, where the person's own sign-ins are, and
  comes back when it leads to `localhost` again; Back crosses too. A page that *posts* to the
  other side arrives without the form.
- On the other computer a tunnel dials `127.0.0.1:<port>`, then `[::1]:<port>`, never
  another address (`crates/preview/src/ports.rs`). Halterio's own ports, 7331 and the port a
  sign-in's callback waits on are refused. Only a Direct Link tunnel gets this, which needs
  the `terminal` scope: a shell there reaches the same ports. The account's preview mesh
  keeps to the discovered servers.
- The person's own browser can't use it. "Open in default browser" gives it the preview
  address, when the page has one.

macOS and Linux use the preview address until their web views are shown to send `localhost`
through a proxy.

**The preview address (desktop app).** The page opens in the browser pane at
`http://<device>.<project>.localhost:7331`, like the previews of the account's other
computers ([preview-networking.md](../preview-networking.md)). A Cloud computer signs in to
no account, so the preview mesh between account devices never reaches it; its Direct Link
carries the same frames instead:

| Step | Where | What |
| --- | --- | --- |
| List | `WatchHostPreviews`, engine `preview_links.rs` | The viewer's engine follows every paired host that has `host-previews-v1` and adds its servers to its own previews |
| Carry | `OpenPreviewTunnel`, `SendPreviewTunnel`, `crates/preview/src/link.rs` | The preview multiplexer's frames, in batches, over the encrypted link. One tunnel per host, opened by the first page; four at most per device |
| Any port | `OpenPreviewTunnel` with `host-ports-v1` | The same tunnels take `port:<n>` as a service, for the page's own address above |
| Open | `crates/ui/src/shell/remote_page.rs` | A localhost link in the session's transcript or terminal opens at the preview address of the server on that port, with its path and query. So does one typed in the browser pane |

The three methods need the `terminal` scope, which already reaches those servers from a
shell. They are served over a direct connection (the computer's own address, or Boat's for
a Cloud computer) and refused to a session that comes through the account relay
(`policy::DIRECT_ONLY`): page bytes never cross Halterio's servers. A link that fails before
a request was sent leaves it to the account's preview mesh, for a server the computer
advertises there too. Both ends need this version or later.

**The Cloud browser (desktop and web app).** The computer's own browser opens the page,
and Cloud browser shows it. Its stream takes no paste (Boat: the browser view "has no
clipboard routes"), so the address goes another way: `POST
/cloud/{org}/computers/{id}/open {url}` runs a short script on the machine
(`edge/src/cloud/providers/boat-open-link.ts`) that hands it to the streamed Chrome. It works
whatever version the computer runs.

- Cloud browser has a field for it: type or paste an address, press Enter. `localhost`
  there is the Cloud computer's.
- The desktop falls back to it when a link has no preview address: an older Halterio on the
  computer, a server outside the session's project, `https`, a name under `.localhost`.
- In the web app, which has no local proxy, localhost links in replies, terminals and
  Servers open there.
- A Cloud computer whose Halterio predates `host-previews-v1` gets its links there at once.
- A link given before the browser shows waits for it. It never starts a computer.
- The edge takes `http` and `https` addresses up to 4096 characters with no sign-in in
  them, for the account's owner only, and neither stores nor logs them. The address and the
  script reach the machine base64-encoded, so nothing in an address is run.

**A page that isn't found.** In a session on another computer, a `localhost` address never
opens as this computer's: its own port would answer. Asked at its own address, the tab says
that nothing answered. Otherwise it
(`crates/ui/src/browser/other_computer.rs`) looks for its preview address for six seconds, long
enough for a server that just started, then names the computer and offers to look again, to
open it in the Cloud browser, or to open it on this computer after all, for a port the
person forwards themselves. A WSL distro's address does open as written then: Windows
forwards its localhost.

## 3. Running it

```bash
export BOAT_API_KEY=boat_…        # or BOAT_API_KEY_FILE
scripts/cloud-computer.sh up      # create, build (~20–30 min on `default`), pair
scripts/cloud-computer.sh status
scripts/cloud-computer.sh stop    # resume brings the engine and the URL back
scripts/cloud-computer.sh delete
```

`pair` drives the running Halterio on this computer through its CLI (`HALTERIO_BIN`, or
`HALTERIO_DATA_DIR` / `HALTERIO_IPC_PORT` for an isolated engine). The Cloud computer then
shows in the sidebar's device groups; add a project on it (clone a repository in its
terminal first), sign in to Claude Code in Settings → Providers with the Cloud computer
picked, and start a chat there.

Boat needs its $20 plan or its trial (card on file) to create machines. On the
trial, machines must auto-stop within 2 hours, and the script falls back to that; `resume`
brings the engine back.

## 4. What the POC proves, and what it doesn't

Proven by tests: pairing and resuming through a URL address
(`crates/remote/tests/link.rs::a_websocket_url_address_pairs_and_resumes`), relayed
clients rate-limited one by one (`a_relayed_stranger_is_blocked_without_blocking_the_relay`),
and URL addresses kept as typed (`remote_peers::with_default_port`).

Proven live on one computer (2026-11-08): a "host" engine with Direct Link on loopback
behind a real HTTPS relay (a Cloudflare quick tunnel standing in for Boat's URL), and a
"controller" engine that paired through `wss://…trycloudflare.com` with every scope,
forwarded `ListHarnesses`, and started a Claude Code sign-in on the host: the host ran
`claude auth login`, and the controller got the paste-code page at once.

Proven live on Boat (2026-11-08, `default` machine on a trial account, Ubuntu 24.04
x86_64): `scripts/cloud-computer.sh` built this checkout on the machine in about 8 minutes
and started the engine; an engine on a Mac paired through
`wss://<sandbox>-28655.on.boat.dev` with every scope and stayed connected; `ListHarnesses`
showed the machine's Claude Code, Codex, Cursor, Hermes, Pi and OpenCode; a Claude Code
sign-in started from the Mac ran `claude auth login` on the machine, the person signed in
at claude.com and pasted the code, and the machine's `claude auth status` then read
`loggedIn: true` (Max) and `claude -p` answered. Boat's relay (`ascii-agents-server`)
connects from `127.0.0.1` and sends `X-Forwarded-For` with the client's public address, so
relayed clients are rate-limited one by one there too.

**`create_chat` on the Cloud computer** (2026-11-08, same machine, Claude Max sign-in from
above). The person's running Halterio Dev app on a Mac paired with the machine through
`scripts/cloud-computer.sh pair` (a controller built before PR #133 can't dial a `wss://`
address and fails with `Couldn't reach the computer (127.0.0.1:28655 …)`; rebuild it
first). Then, driving the app engine's own `halterio mcp` over stdio as an agent would:

- `list_devices` and `mesh` showed "Cloud computer" online (linux, the
  `direct-link-host` capability in `WatchDevices`), and `list_harnesses { device }` showed
  `claude-code` connected and signed in.
- `create_chat { device: "Cloud computer", harness: "claude-code", prompt, wait: true }`
  ran on the machine: the reply had the Boat hostname and `Linux x86_64`, and the chat
  showed in the app's sidebar. `send_message` plus `wait_for_turn` answered the second
  turn (`user`, `/home/user/.halterio/scratch/…`). Each turn took 3–9 s.
- With a project on the machine (a public repo cloned there, added with `createSpace` for
  the Cloud computer's device id), a side chat with `worktree: true` ran in
  `~/.halterio/worktrees/Hello-World/<name>` on `halterio/<name>`; `get_chat`'s `checkout`
  (dirty, one file) came from the machine, and `archive_chat { remove_worktree }` refused
  the dirty worktree until `force`, then removed it and its branch.
- Found and fixed: `get_chat` on a projectless chat said `~/.halterio/scratch/… no longer
  exists`. `GetChatCheckout` read the chat's logical cwd as a path instead of mapping it to
  the host's scratch folder as sessions do; this hit projectless chats on every device.
  With the fix built on the machine, the same chat's `checkout` reads
  `/home/user/.halterio/scratch/… is not a git checkout`, and the app reconnected to the
  restarted engine by itself and ran another turn.
- The agent's `git commit` failed: the machine has no git identity. See the gap below.

**Cloud chats end to end on production** (2026-11-10, the person's Dev app, their Max
plan, one Cloud computer signed in to Claude). The production edge and vault were on code
from before HC11 to HC13 and the computer's engine predated HC11, so a Cloud chat failed at
the clone with git's `could not read Username for 'https://github.com'`: the machine had no
vault identity and never asked for a GitHub grant. With the edge and vault deployed from
`main` and a `main` build on the machine:

- `CloudComputerUpdate` ran the installer and `halterio vault-enroll`; the engine logged
  `cloud computer: API keys from the vault`, with no restart and the link kept.
- `create_chat { cloud: true, project, worktree: true, wait: true }` through `halterio mcp`
  answered in 15 s, the first time included: the computer cloned the private
  `zobeli-dev/halterio` with a per-repository App token, added it as a project and ran
  Claude in `~/.halterio/worktrees/halterio/<name>` on `halterio/<name>`, off `origin/HEAD`.
- The same from the app's composer (Cloud row, the project picked): the chat ran on the
  computer in a new worktree and answered in 5 s. The app never showed the reply, which
  is the watch fix in section 2.
- A second computer from the `halterio-dev` image (`CloudComputerAdd`) read `ready` 36 s
  after the request, paired through `CloudComputerConnect`, was enrolled with the vault,
  listed every harness as installed and cloned the same repository in 7 s. With no Claude
  sign-in on it, a chat naming it was refused with what to do, and a chat naming no
  computer went to the one that was signed in. Deleting it removed the machine and revoked
  its vault device; the pairing stayed behind, which is the delete fix in section 2.
- A computer whose Halterio is too old for this, or that has no vault identity yet, now
  answers with what to do (stop and start it in Settings → Cloud) instead of git's error
  (`halterio_proto::cloud_chats::clone_refusal`).

Not covered by that run: "Use my Claude plan" (reading a real plan token needs a person to
approve it), an API key in place of a sign-in, a chat that wakes a stopped computer from
the composer, and the release path itself (`halterio-base`, and a 0.4.0 computer moving to
the release at its next start).

Boat's image comes with Claude Code, Codex and other agents behind lazy installers
(`/usr/local/lib/ascii-harnesses/lazy-run`): the engine's first provider probe starts
installing some of them (Hermes, for one). A product template should pin what it
installs.

Snapshots on Boat (2026-11-08, trial account): the trial refuses saved snapshots
(`403 trial_saved_snapshots_not_allowed`), and `POST /sandboxes {from}` takes only a saved
snapshot's name or share code (a machine id answers `404 snapshot_not_found`). Forking, which
`from` follows, works: two forks of one stopped builder, the second made while the first was
stopped, both had the builder's files and apt package, didn't see each other's changes, and
each had its own hostname and `/etc/machine-id`. A fork answered its first command in 3.5 s
(3.4 s with 2 GB of changes on the source, all of it readable by 22 s as files copy in
lazily), against about 8 minutes to build Halterio on a fresh machine. A stopped machine
cost no machine time. So one base image can seed every Cloud computer; the details and the
fallbacks are in [halterio-cloud.md](halterio-cloud.md) section 5 (Base image).

Left for the product (Phase 11):

| Gap | Note |
| --- | --- |
| Provisioning from the app | Edge side done (2026-11-08, `edge/src/cloud/computers.ts`): `GET/POST /cloud/{org}/computers`, `POST …/{id}/start\|stop`, `DELETE …/{id}`, people only; needs a connected provider that makes Cloud computers and room in the limit (4) since 2026-12-22, a paid plan before; starts from the base image's share code at Boat (`BOAT_BASE_SHARE`), from the installer elsewhere. Verified live on Boat through a local edge. Settings → Cloud → Cloud computers lists them, adds one (and connects this computer once it runs), starts, stops and deletes |
| Pairing without a script | Edge side done (2026-11-08): at create the edge publishes port 28655 (`hostPort`, public, loopback) and installs the release (`CLOUD_RELEASES_URL`, default this edge's `/releases`) as `halterio.service` with Direct Link on 127.0.0.1; `POST /cloud/{org}/computers/{id}/pair {name}` opens a `halterio remote pair --json --approve` offer on the machine and returns `{link, address}` to the owner only, and records the host's device id. Verified live: a 0.4.0 machine ready in 6 s, an isolated engine paired with every scope through `wss://…on.boat.dev`, and the pairing survived stop and start. The app's Connect (`CloudComputerConnect`) pairs the engine through the edge's offer; verified live through the engine |
| Updates | Done (HC13, 2026-11-09): start and update install `releases/latest.txt` (section 1, Updates); Settings → Cloud shows the version and "Update" |
| Release install | Done (HC12, 2026-11-09): `halterio-base`, reached through its share code (`BOAT_BASE_SHARE`) since 2026-12-22, rebuilt by `publish-release.sh`; release binary and every harness preinstalled, identity made on first boot, engine answering about 17 s after the create ([halterio-cloud.md](halterio-cloud.md) section 5) |
| Offers that list the URL | `Offer` addresses are `host:port` only, so a phone scanning the machine's QR can't reach it; offers should carry `wss://` URLs too |
| Sleep and wake | Edge side done (2026-11-08): the alarm runs `halterio idle --json` on running computers and, after the person's `computerIdleMinutes` (How agents use Cloud: 30 unless they changed it, or never) without a turn or terminal activity, and with no agent waiting for background work or a watch (that holds it at most 8 hours after its last use, `idle_hold.rs`), stops them after `halterio quiesce` (busy declines). An engine without `idle` is never stopped for idleness (the TTL still applies). `halterio idle --json` reads the engine's last turn, waiting message or terminal activity (sampled every 15 s). A call that does something (not an observe/review read) to a stopped Cloud computer starts it through the edge and waits for the link (`wake_cloud_host`); only the person's own engine wakes, never a relayed device. Verified live: a terminal opened on a stopped computer woke it in 3 s. Machines get `idle` with the next release. Automations: the idle report's `nextRunMs` keeps a computer up for a close run or wakes it for a later one (2026-11-10, section 2, Automations) |
| `cloud: true` | Done (HC11, 2026-11-09): the composer's Cloud row and `create_chat { cloud: true }` run on a Cloud computer, in a worktree of its clone (section 2) |
| Disk lifetime | Boat may delete a stopped disk after 14 days (other providers keep it; `stoppedDiskDays` says which); save a snapshot before then. Of HC5 only the warning half is built (PR #345); pushing the work to its session branch before sleep is not. The warning is done (2026-11-20): the edge records `stoppedAt` when a computer stops (its own stop or the provider's) and clears it when it runs again, and the list sends it while the computer is stopped (`lastActiveAt` for one stopped before that). Settings → Cloud and the web app's Computers page say "Stopped N days ago. Its disk is deleted after 14 days. Start it to keep it." from day 7, in the warning colour from day 11. Nothing starts it automatically, because the person pays for it, and no email is sent. The snapshot is still left |
| Handshake slots behind the relay | Done (D-04): slots are counted against the client Boat's proxy names once the request is read, and per device once its key is read; 8 handshakes in all remain, so 8 slow clients from 2 addresses can still fill them for the 10 s handshake window |
| Sign-in callback without signaling | Carry the login tunnel over Direct Link itself, so the browser finishes the sign-in without a pasted code |
| Parallel chats | One machine shares CPU between chats; worktrees keep their files apart |
| Git identity | Set from the GitHub login of the first repository grant (HC11) unless the person set one; a computer that never cloned through Halterio still has none |
