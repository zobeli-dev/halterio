# Halterio — Architecture

Halterio is a native Rust controller for coding agents (Claude Code, Codex, Cursor, Devin,
Grok, Hermes, Pi, opencode, Antigravity, GitHub Copilot, oh-my-pi), with a gpui UI. It is local-first and can
optionally run across devices. It is a ground-up Rust rewrite of an earlier
TypeScript/Electron app. In this document, "the TypeScript original" means that predecessor.

§1–§9 describe the core. §10 covers what came later. Delivery order is in
[docs/IMPLEMENTATION_PLAN.md](docs/IMPLEMENTATION_PLAN.md).

**Pillars (from the goal):**
- Optional sync uses Loro CRDT docs (loro-mirror model) through Cloudflare Durable Objects; the same docs persist locally when sync is disabled.
- Durable Objects stay **TypeScript** (decision + evidence: `docs/research/durable-objects-language.md`).
  Everything device-side is Rust.
- Feature parity with the TypeScript original **except token-usage display** (poor fit for CRDTs; excluded).
- Frontend is **gpui** (pinned Zed rev). Virtualization + markdown techniques ported from
  **mugen + pretext** (`docs/research/mugen-pretext.md`).
- One binary, **headed or headless**. Smooth transitions/animations matching the original
  (catalog in `docs/research/feature-inventory.md` §1.12).

## 1. Topology (unchanged shape, new materials)

```
gpui UI ─ in-proc/localhost RPC ─ engine A ══ DeviceRoom DO relay ══ engine B ─ RPC ─ gpui UI
                    │       optional edge Worker: auth, rooms, R2        │
                    └── optional chat2 sync ──  ChatRoom DO (per chat) ──┘
                                          └─ Workspace registry room ────┘
```

- **Engine = backend** (was the TypeScript original's backend package): runs agents, owns auth, terminals, repos/worktrees,
  diff sync, doc hosting. Pure Rust daemon, fully functional headless.
- **UI = viewport** (was Electron): gpui app rendering engine state. Talks the same typed RPC whether the engine is in-process or a separate daemon. Organized around **spaces** — (device, folder) pairs, local or synced according to the active profile. The sidebar is the data: an attention-sorted Sessions list, filtered by a searchable spaces dropdown ("All spaces" included) that also hosts space management. The horizontal tabs are a **device-local viewport** onto that list (`ui-settings.json` `openTabs`, cross-space): closing a tab is local-only — archiving is an explicit sidebar action — and a sidebar click (re)opens a session as a tab. The new-session canvas carries a space picker (defaulting to the sidebar filter, else the last selected space); new sessions are minted onto the picked space's device via relay-forwardable RPCs.
- **Edge (TypeScript, ported from the TypeScript original's `apps/edge`)**: Worker + ChatRoom DO (per chat, the
  chat2 row protocol; the legacy SessionRoom DO remains deployed only for pre-cutover clients —
  no current client dials it) + DeviceRoom DO (per device) + R2 attachments + WorkOS JWKS auth.
  Absorbs the old `apps/server` responsibilities (WorkOS code exchange/refresh, orgs) so
  **Postgres, the Hono server, and the WebRTC/signaling stack are all gone**.
- **Cloud** (`docs/design/cloud-device.md`): a checkout option — a session in any project
  whose GitHub repository the Halterio GitHub App reaches can run on its own hosted sandbox,
  with Cloud's own providers — an ordinary headless engine
  provisioned per session by the edge's CloudAccount DO + Workflows behind a provider-neutral
  sandbox interface, sleeping when idle, authenticated with its own device key (runner tokens
  scoped to that one session's device), and fed the user's own API keys and GitHub access by
  the separate service-binding-only `halterio-vault` Worker (one Durable Object per account
  serializes refreshes, so parallel sessions never race a refresh token). The vault holds no
  Claude or ChatGPT sign-in session: a plan is signed in on the machine that runs the agent.
  For machines nobody can sign in to, it keeps a Claude plan token the user's own CLI made
  ([agent-sign-in.md](docs/design/agent-sign-in.md) §3.6).

### Headed / headless
Binaries `halterio` (app + CLI) and `halterio-engine` (the app's background engine, no UI linked):
- `halterio` — headed. If an engine is already listening on the IPC port, connect to it. Otherwise
  start the **background engine** (`crates/engine/src/managed.rs`) — `halterio-engine` beside the app
  ("Halterio Engine" in the macOS bundle's `Contents/Helpers`, so the app is the only long-running
  process from `Contents/MacOS`), or `halterio engine` where no separate executable ships
  (Windows, which updates as a single `halterio.exe`) — and attach to it. It is spawned detached from
  the app (own session/process group, no inherited pipes), not through a service manager, so on
  macOS privacy permissions stay attributed to the app and no background-item approval is needed.
  Closing or quitting the app leaves it running with every session; it shows up as its own process.
  The app reconnects when the connection drops (starting it again if it is gone) without resetting
  what's on screen, and stops it itself only to replace the runtime (sign-out, the local→synced
  switch). After an app update it restarts into the new version once no run or terminal is live.
  If it can't start — or the port is 0, or something else holds the port — the app embeds the
  engine **in-process** as before (RPC over an in-memory duplex — same protocol — and serving that
  engine on the IPC port); `HALTERIO_EMBED_ENGINE=1` forces it. An engine that went away unasked is
  started again after 1, 2, 5 and 15 s; a fifth loss within five minutes stops and shows the failure
  (with Retry) rather than embedding — an engine bug would crash an in-process engine too.
  The engine stops by itself once idle if its app is moved to the Trash or uninstalled, and its log
  (like every long-running mode's) moves to `.old` past 64 MB rather than growing for weeks.
- While it runs, the background engine shows an icon (`crates/tray`, `crates/engine/src/managed_tray.rs`):
  in the macOS menu bar, in the Windows notification area. Its menu lists recent sessions, New
  session and Open Halterio (each opens the app on a `halterio://` link), and Quit Halterio, which
  answers the app's pending `WaitEngineQuit` (the app quits instead of starting the engine again)
  and then stops the engine. On Windows the engine shows the icon from a thread of its own. On
  macOS a status item needs an `NSApplication`, which the engine can't be: inside the bundle, with
  no Info.plist of its own, it would check in with Launch Services as Halterio itself, and opening
  Halterio would activate it instead of starting the app. So the engine starts `halterio-menubar` from
  `Contents/Helpers` (embedded Info.plist: `LSUIElement`, `dev.halterio.app.menubar`) and drives it
  in JSON lines over stdin/stdout; it quits when stdin closes. The first time the app closes while
  the engine stays up (the app's last `SetViewportFocus` carries `closing`), a banner says where
  Halterio went. No icon on Linux yet; `HALTERIO_DISABLE_TRAY=1` turns it off.
- Desktop banners are the engine's (`desktop_notify.rs`, advertised as `desktop-notifications-v1`):
  finished runs, questions, failures, connection loss and agent updates keep arriving with the app
  closed. Preferences come from the app's `ui-settings.json`; "only in the background" uses window
  focus the app reports (`SetViewportFocus`). The app keeps the chimes, decided by the same baselines.
- `halterio headless` — engine only. A clean installation immediately serves its local profile over localhost IPC; when a saved account selects the synced profile at startup and a bearer is available, it also hosts its DeviceRoom for remote control. A VPS can run this while a laptop's UI drives it.

### Local-first workspace profiles

Authentication and workspace selection are deliberately separate state machines:

- `AuthState` is live credential state: `SignedOut`, `NeedsOrganization`, or `SignedIn`. It may change after login, refresh, revocation, or logout.
- `WorkspaceScope` is the immutable storage and transport boundary captured once at engine startup: `Local`, `Synced`, or explicit `Development`.

The engine never re-resolves an open store because `AuthState` changed. This prevents a sign-in, token refresh, or revocation from silently swapping databases or attaching online transports to a runtime that started local-only.

| Startup condition | `WorkspaceScope` | Online transports |
| --- | --- | --- |
| WorkOS enabled, no parseable saved `session.json` | `Local` | Disabled |
| The same session, and `{data_dir}/workspace-choice.json` says Local | `Local` | Disabled |
| Parseable saved WorkOS session | `Synced` | Enabled when a bearer is available; organization onboarding completes before opening the store when needed |
| WorkOS disabled without a dev bearer | `Development` | Disabled |
| Explicit non-empty dev bearer | `Development` | Enabled |

`halterio login` and `halterio logout` operate on `session.json` while the engine is stopped. Login selects `Synced` for the next start; logout selects `Local` for the next start. The UI may update live authentication status, but the active `WorkspaceScope` still changes only after restart.

A person can be signed in and stay in Local: “Open Local” in the synced workspace, or “Stay in Local” before the first switch, writes `workspace-choice.json` (`crates/engine/src/workspace_choice.rs`), and every start opens Local until “Open synced workspace”, `halterio login` or a sign-out removes it. What the two share in the data directory (the limit, retry and scheduled-message books, a bug’s home in the Hive) is kept for the other: neither drops an entry for a session it never had. In that state the engine is an ordinary `Local` one: no relay, account directory, Cloud or push, and nothing is uploaded.

The resolved profile selects the session snapshots, registry snapshot, run journals, and attachment cache that may contain workspace data:

| Scope | Store and journals | Uploads |
| --- | --- | --- |
| `Local` | `{data_dir}/profiles/local/` | `{data_dir}/profiles/local/uploads/` |
| `Synced` | `{data_dir}/orgs/{org_id}/{user_id}/` | `{data_dir}/orgs/{org_id}/{user_id}/uploads/` |
| `Development` | `{data_dir}/orgs/{org_id}/{user_id}/` | `{data_dir}/orgs/{org_id}/{user_id}/uploads/` |

The synced and development store roots preserve the historical cloud layout while their attachment caches are account-scoped. Local identity lives in `{data_dir}/local-profile.json`; its UUID is stable across restarts and is not an account or development identity.

Older releases wrote every synced and development attachment to `{data_dir}/uploads/`, and persisted those absolute paths in transcripts. On upgrade, the first synced or development account that opens this legacy cache claims it in `{data_dir}/legacy-uploads-owner.json`. That account may read the cache as a compatibility fallback, but all new staging and commits use its account-scoped uploads root; other accounts cannot read or write the legacy cache.

Device identity and machine resources remain device-scoped under the common data directory: `device-id`, repository registration, managed worktrees, agent credentials/accounts, and UI settings. They are available across profiles, but they do not contain or expose another profile's transcripts or attachments.

#### Privacy boundary and follow-ups

Signing in does not upload, import, link, or delete local sessions by itself. A synced start that finds sessions or projects only Local has says so in the sidebar, whether or not an import ran before, until the person imports them or puts the card away; it comes back when Local has something newer (`crates/engine/src/local_import.rs`, which also lists what an import brings and what stays). Local attachments remain jailed under the local upload root and are not readable through the synced attachment cache. Returning to local-only mode reopens the same local identity and data.

##### Remote workspace file trust boundary

Devices authenticated to the same synced account are trusted peers for remote workspace control. A peer may send relay-forwarded workspace file requests to the device that owns a checkout; the owning engine resolves the target and enforces workspace-relative path, containment, symlink, and write-conflict checks before touching its filesystem.

Ignored-file visibility is not an authorization boundary. A remote peer may request ignored entries and then read or write them, including potentially sensitive files such as `.env`, when `includeIgnored` is enabled. `.git` remains unavailable regardless of that option. Inside a checkout, Halterio intentionally does not maintain a filename denylist because it would be incomplete and could imply a security guarantee it cannot provide.

Around the checkout, the owning engine fences remote callers (`crates/engine/src/workspace_files/remote_fence.rs`; [docs/security/account-remote-review.md](docs/security/account-remote-review.md) A-01/A-02). A relay peer or a Direct Link device (`halterio_rpc::Caller::is_remote`, which survives forwarding) never gets a chat folder that is `/`, the home folder or above it, or the engine's data folder (its `scratch`, `worktrees` and `repos` checkouts aside), and never starts a session in one. An absolute path outside the folder is read only when the chat's transcript names it, as an agent's link or a file its tools touched. The engine's data folder and the credential and shell-config files in the home folder (`~/.ssh`, `~/.claude`, `~/.codex`, `~/.config`, `~/.agents`, shell rc files and the like) are refused after symlinks are resolved. The computer's own app keeps the old reach. This narrows what a well-behaved remote client can do; it is not a sandbox against a peer that can open a terminal.

If authenticated devices must no longer trust one another with the full workspace, that policy must be enforced by the owning engine for remote requests. Hiding entries only in the UI is not a security control.

The following product work is intentionally deferred:

1. Explicit session selection and copy between local and synced profiles, including attachment copying, provenance, and conflict behavior.
2. Browsing both scopes simultaneously or switching the visible scope without restarting the engine.
3. A supported self-hosted backend contract covering authentication modes, room APIs, authorization, persistence, and blob storage. Current endpoint and bearer overrides remain development/deployment seams, not a promised compatibility surface.

## 2. Data model — all Loro

Two persistent doc kinds. When sync is enabled, session docs ride the chat2 row protocol (loro updates as append-only rows + Range-resumable checkpoints, ChatRoom DO) and the registry rides its own row-frame protocol; local-only profiles persist the same docs without joining rooms:

1. **Session doc** (per chat) — the transcript + durable command queue. Schema is a Rust port of
   `packages/session-doc` (same container names/shapes so the edge's tail materializer keeps
   working): `meta` map, `messages` list (parts as list-of-maps with **LoroText bodies** — the
   measured 1.03× oplog shape; never LWW value rewrites), `commands` list with ledger rules 1–3
   (append-only per-device entries; host-only outcomes; dedupe/TTL/supersede evaluation).
   Continuation splitting at 256KB, render-only tool parts (full inputs stay in the host's local
   run journal), tail/diff sidecars. Constants carried over (`STREAM_COMMIT_MS=120`,
   `DO_FLUSH_MS=5s`, compaction at 8MB, retain 30d, tail 64).

2. **Workspace registry doc** (per profile) — the `registry1` snapshot stores spaces (id, deviceId, path, name?, gitDetected, checkoutId, repositoryId), the chats index (id, deviceId, title, archived, cwd, branch, checkoutId, spaceId, lastSeenAt, lastMessagePreview/At, config), devices, session-status rows, and checkout-diff summary pointers. A space is a device+folder pair in the active profile; the owning device's `SpacesSync` stamps git presence so branch pickers and the diff sidebar can gate without another RPC, plus a repository identity (the trunk's root commit, so renames, transfers and remote spellings don't split a repository; a shallow or empty history falls back to the normalized origin remote, then a device-scoped common-git-dir hash) that groups clones and worktrees of one repository in the sidebar's project mode. It is saved whole a second after a change; keepalives of working sessions wait for the next one ([docs/registry-sync.md](docs/registry-sync.md)). Local scope keeps the registry entirely in its profile store. Synced and development scopes join `/registry/{orgId}/ws`, backed by the private per-user room `reg1/{orgId}/{userId}`; rows are never visible to every member of an organization.

   Writer discipline: each device writes its own device and session-status rows, rows for chats it hosts, and git stamps for spaces it owns. Creates, renames, archives, and seen marks are LWW sets accepted from any device. `deleteSpace` tombstones the space and every chat/session row in it in one commit. Presence uses ephemeral room frames rather than durable heartbeat writes.

   *Why one registry and not N tiny docs:* the sidebar needs one subscription for the whole list (grouping, resort animations, unseen markers). Its rows contain indexes rather than transcripts, so one local snapshot and, when enabled, one room connection remain bounded and cheap.

3. **Mirror layer** (`halterio-doc` crate) — Rust equivalent of loro-mirror: typed structs for the
   schema, **incremental** application of `doc.subscribe` diffs into cached state (no full
   re-hydration per change — this is also what fixes the TypeScript original's known O(transcript) re-projection
   inefficiency, remaining-work item 1a), and a diff-reconcile write path (evaluate `lorosurgeon`
   0.2.x as a dep; our schema is small enough to hand-roll if it doesn't fit). The UI renders
   mirror state directly with per-entry change notifications — the "endgame" the TS
   implementation documented but never reached.

### Command plane
Send/steer/interrupt/respondInput = durable command entries in the session doc (`QueueCommand`),
executed by the chat's **host** device (executor gated on chat ownership; mark-processed BEFORE
execute; steer with no live run dispatches as the next turn). Offline sends queue in the doc.
This is the TypeScript original's proven design, kept verbatim.

## 3. Cargo workspace

```
halterio/
  Cargo.toml                 # workspace
  crates/
    proto/        halterio-proto    # wire types: AgentEvent, ToolCall, RunRequest, Model,
                                 # entities, RPC envelopes (serde; ndjson framing);
                                 # `view` = the pure derivations both frontends share
                                 # (sort orders, staleness gating, grouping, boot gate)
    doc/          halterio-doc      # session-doc + workspace-registry schemas, mirror layer,
                                 # parts fold, continuations, command ledger, sidecars
    sync/         halterio-sync     # loro room client (join/VV backfill/fragments/backoff),
                                 # ephemeral presence, DocsStore (SQLite snapshots,
                                 # each with a log of the saves since +
                                 # processed-command ledger)
    harness/      halterio-harness  # Harness trait + claude-code (stream-json subprocess),
                                 # codex (app-server JSON-RPC), mock; steering mailbox,
                                 # requestInput, models/reasoning/options catalogs
    engine/       halterio-engine   # sessions engine (pub/sub, run journal, recovery, stall
                                 # watchdog), doc host + command executor, repos/worktrees,
                                 # checkout-diff sync, terminals (portable-pty), uploads,
                                 # agent accounts (cred swap), auth (WorkOS via edge),
                                 # device-room host/peers, identity
    rpc/          halterio-rpc      # UiRpc/ControlRpc: typed req/resp/stream over WS (tokio-
                                 # tungstenite) + in-memory transport; device-room virtual
                                 # sockets ({s,k,to,from} frames)
    remote/       halterio-remote   # Direct Link (docs/design/remote-control.md): device
                                 # identity, Noise XXpsk3/IK, fragmenting transport codec
    mobile-link/  halterio-mobile-link # Direct Link for the iOS app, exported with UniFFI
    agent-desktop/ halterio-agent-desktop # runs the bundled agent-desktop CLI
    theme/        halterio-theme    # source-neutral theme schema + built-in/custom registry,
                                 # validation, provenance, and local VS Code compiler
    voice/        halterio-voice    # desktop-local optional Parakeet model, capture and inference; no RPC/sync
    ui/           halterio-ui       # gpui app: shell, sidebar, conversation, composer,
                                 # terminal view, diff pane, settings, animation kit
  apps/
    halterio/                       # the binary (headed default, `headless` subcommand)
    ios/                            # the SwiftUI iOS app (§10.9)
  edge/                          # TypeScript Worker + DOs (ported from halterio/apps/edge,
                                 # + auth-exchange routes absorbed from apps/server)
  docs/                          # this file + research reports
```

Engine async runtime: **tokio** throughout; the UI bridges via `gpui_tokio` (`Tokio::spawn`
futures surfaced as gpui `Task`s). In-process mode runs the engine on its own tokio runtime
thread; the UI never blocks on it.

## 4. UI plan (gpui) — parity + smoothness

Reference: `docs/research/gpui.md`, `docs/research/mugen-pretext.md`,
feature spec `docs/research/feature-inventory.md` §1.

- **Deps**: `gpui` + `gpui_platform` pinned to one Zed rev (Apache-2.0). **We do not use Zed's
  GPL crates** (`markdown`, `ui`, `theme`, `editor`) — markdown, components, and theme are ours.
- **Transcript**: gpui `list()` + `ListState::new(n, ListAlignment::Bottom, overdraw)` (sum-tree
  offsets, follow-tail). On top of it, port the mugen behaviors that gpui doesn't give us:
  - stick-to-bottom **spring** with feed-forward tracking of streaming growth; interrupt from
    *user input* (wheel-up / drag), re-engage within a 70px band; own-send re-engages + smooth
    scrolls;
  - **block-granularity rows** (one row = one markdown block / tool group, not one message) with
    stable ids `msgId#blockId`; live turn stays unsplit, re-splits on persist; optimistic echo
    rows share the client-minted id so persistence never flickers;
  - row height memoization keyed by (row id, content length, width) so a streamed token
    re-measures one row;
  - scroll-anchor absorption for above-viewport height changes.
- **Markdown** (`halterio-ui::markdown`): `pulldown-cmark` parsing on `background_spawn` with
  coalescing (Zed's proven pattern), block-level incremental re-parse of the streaming tail
  (incremark's O(delta) idea: only re-parse from the last stable block boundary), monochrome
  theme where **numbers drive layout, colors are paint**. Code blocks: monospace, no wrap ⇒
  height = lines × line-height (layout independent of highlight); syntax highlighting via
  `synoptic`/`syntect`-class tokenizer run time-sliced in the background, colors applied as text
  runs (paint-only). Streaming **fade-in veil** on newly appended text via `with_animation`
  opacity (paint-layer, never affects layout). `prefers-reduced-motion` honored.
- **Composer**: hand-rolled gpui text input (start from Zed's `examples/input.rs`: IME, selection,
  clipboard, key actions), compact↔expanded auto-flip by measured text width, auto-grow 76–260px,
  Enter/Shift+Enter, Send→Steer→Stop morph, drafts + attachments per chat, drag-drop/paste
  images, QuestionPanel (paged, 1-9 keys, 220ms auto-advance) replacing the composer while input
  is requested. Pickers (harness/model, traits, repo w/ folder browser, branch w/ worktree
  toggle) as gpui popovers with `menu-in` scale/fade.
- **Terminal**: `alacritty_terminal` (vte state machine, MIT/Apache) + `portable-pty` on the
  engine side; custom gpui grid element; tabs w/ drag-reorder (150ms sliding transforms), height
  drag 160px–55vh, 12ms input coalescing / 80ms resize debounce, 1MB replay, detach ≠ close.
- **Diff pane**: unified-patch parser → virtualized file/hunk/line rows, per-file collapse
  (180ms height tween), time-sliced highlight, 200ms width transition on the pane itself.
- **Animation kit** (`halterio-ui::motion`): small helpers over gpui `Animation` reproducing the
  original's catalog — `fade-in` (0.5s, cubic-bezier(0.16,1,0.3,1), translateY 4→0), `splash-out`,
  `halterio-pulse` staggered cell wave, the working wings' 1.4s fold (`wing_beat`; sidebar
  rows, the transcript's working line + rotating flavour word, the boot splash), `menu-in`/`dialog-in` scale-fades, 200ms
  ease-out width/height transitions for sidebar/panes, sidebar-resort **slide animation**
  (we own the list, so animate row positions directly — the View Transitions equivalent, 260ms
  cubic-bezier(0.22,1,0.36,1)), reduced-motion switch. A window nobody is working in moves its
  loaders three times a second, draws one-time motion at its end and everything else at most
  ten times a second (`vendor/gpui`, `window/background_motion.rs`), so a covered window costs
  little on platforms that can't tell it is covered.
- **Theme**: independent light/dark resolved variants, theme-owned semantic/syntax/terminal
  palettes, optional interaction-accent overlays, and a device-local surface preference that
  resolves each variant's recommended frost/opaque treatment without changing theme selection.
  Forced frost derives contrast-checked tints from mapped theme surfaces. Local VS Code
  file/package compilation and imported/linked custom families retain last-known-good
  persistence. Colors remain paint-only; hairline borders and bundled Geist/Geist Mono remain
  shared presentation foundations.

## Starts that resume nothing

A start normally picks work back up: turns the last engine cut off, waits for a usage limit, retries, scheduled messages, goals, automations, watchers and the Hive. Three starts leave all of it waiting (`crates/engine/src/boot_hold.rs`), show cut-off sessions as interrupted, and say why in the app:

- **A copied or moved data directory.** `{data_dir}/installation.json` records the directory’s canonical path and, on file systems with lasting ids (APFS, ext4, NTFS and the like), its id and that of `engine.lock` (`crates/engine/src/installation.rs`). A start whose record doesn’t match resumes nothing until “This is my Halterio now” writes a new one. A directory without a record is adopted silently, so the first start after an update is an ordinary one. That is also the limit: a copy made from a version before the record can’t be told apart, and neither can a clone of a whole disk or virtual machine. Open those with `--no-resume`.
- **A start that was asked to**: `--no-resume`, `HALTERIO_NO_RESUME=1`, or Settings → General → Restart without resuming. The app hands the first two to the background engine it starts; the last is kept in `{data_dir}/boot-hold.json`.
- **Local opened from the synced workspace** (kept the same way; it holds Local only, also after signing out there).

The kept ones last over restarts until “Start waiting work” (`halterio resume`). A message the person sends starts its session as always, and that session’s own goal, retries and side chats go on. A copy has the original’s device id, so other devices see one computer; while it is held it carries out nothing that is sent to that computer from elsewhere, not even a Stop, which the original must get. Cloud computers are never held.

## 5. Engine plan

Direct ports of the TypeScript original's behaviors (spec: feature-inventory §3):
- **Model lists** (`model_catalogs`, `model_discovery`): an agent's list is saved per binary,
  version, account and settings, and reused for 30 minutes. A client asks ahead of time
  (nothing), on opening the picker (`revalidate`) or for a new list (`force`). At most two
  agents are asked at once, requests for one list share the answer, a signed-out agent is only
  asked again after a sign-in, a turn it finished or on request, and other failures wait longer each time.
- **Sessions engine**: per-session broadcast hub; on-disk run journal (resumable `seq` replay,
  crash auto-resume); persistent steerable sessions (steering mailbox at step/turn boundary; idle
  reaper; 10min stall watchdog); recovery stamps `aborted`.
- **Doc host**: per-chat handle (join room, VV backfill, write user entries + stream assistant
  segments at 120ms commits, drain commands host-only with processed-ledger idempotence, publish
  diff sidecar, presence); warm-open recent chats (14d/cap 30); nudge-driven cold open; SQLite
  snapshot store. A save appends the Loro updates since the last one to the chat's log, with the
  room cursor, in one transaction (`halterio_sync::ChatLog`); the log is folded into the snapshot
  when it reaches half its size, after five quiet minutes, on eviction and on shutdown. Read a
  chat through `DocsStore::load_stored`: its `snapshots` row alone may be older than the chat.
- **Harness** (research pending — `docs/research/harness.md`): trait mirroring the TypeScript original's
  `HarnessShape`; Claude Code via `claude` CLI stream-json in/out (control protocol for
  permissions/AskUserQuestion→requestInput, resume, steering); Codex via app-server JSON-RPC or
  `codex exec --json`; model/reasoning/option catalogs ported from `packages/harness`.
- **Repos/diffs**: git2 or `git` subprocess (subprocess — matches halterio, avoids libgit2 edge
  cases); worktrees under `~/.halterio/worktrees`; fs watchers (`notify`) + 2min repair; diff
  capture (patch + numstat + untracked, 3MiB cap, sha256) → workspace registry summary + DO diff
  sidecar.
- **Agent accounts**: credential-slot swap (macOS Keychain via `security-framework`, files
  elsewhere), plan labels, usage probes, paste-code/browser-poll OAuth flows.
- **Auth**: WorkOS through edge routes (`/auth/exchange`, `/auth/refresh`, orgs); loopback
  callback server headed, paste-code headless; dev mode (no key ⇒ bearer = configured user id).

## 6. Edge plan (TypeScript, `edge/`)

Port `halterio/apps/edge` nearly verbatim (it is already Loro-native and smoke-tested: session room
w/ hibernation + two-level compaction + daily alarm backups, device room byte relay + nudges +
sidecar slots, R2 attachments, JWKS auth). Additions:
1. Private per-user registry rooms (`/registry/{orgId}/ws` → `reg1/{orgId}/{userId}`) with authenticated row sync and ephemeral device presence.
2. `/auth/*` routes absorbed from `apps/server` (WorkOS API key in Worker secret).
3. Drop `/seed` migration path and legacy sync anything (fresh app).
Hibernation hygiene: no idle timers (flush timer only while dirty), auto-response ping/pong —
per `docs/research/durable-objects-language.md`.

## 7. Parity exclusions & deliberate changes

- **Excluded**: token-usage display (profile heatmap, lifetime stats, per-message token columns,
  `WatchUsage`). Rate-limit meters on agent accounts are *kept* (separate concern; probed from
  CLIs, not CRDT-synced).
- **Changed**: Postgres entity sync/server → workspace registry + edge; Electron/React/mugen → gpui with
  ported techniques; Node harness SDKs → subprocess protocols; WebRTC → device-room relay (the TypeScript original
  had already made this move); mobile app → written fresh later (docs/design/mobile-app.md).
- **Kept verbatim**: session-doc schema shape + constants, command ledger rules, edge DO design,
  render-parts privacy policy, UX behaviors and animation timings.

## 8. Milestones of the rewrite

These are the milestones of the Rust rewrite. The ones since then are in
[docs/IMPLEMENTATION_PLAN.md](docs/IMPLEMENTATION_PLAN.md).

Status legend: ✅ shipped · 🟡 shipped with named gaps (see `docs/PARITY.md`).

- ✅ **M0 Scaffold** — workspace builds; `proto`/`doc` crates with ledger + parts + continuation
  unit tests; gpui hello-window runs.
- ✅ **M1 Doc + sync core** — `halterio-doc` mirror over loro 1.13; room client syncs with the edge
  running under `wrangler dev`; Rust⇄edge⇄Rust convergence test (M1 exit: two Rust peers converge
  through a real SessionRoom DO, tail endpoint serves).
- ✅ **M2 Engine core** — Claude harness end-to-end headless: `halterio headless` + dev auth runs a
  turn, journal + doc writes, recovery test.
- ✅ **M3 UI core** — shell (sidebar/panes/header), transcript (virtualized, markdown, streaming,
  stick-to-bottom), composer (send/steer/stop, question panel); local chat fully usable headed.
- ✅ **M4 Multi-device** — device-room host/client virtual sockets, remote device control, workspace
  registry sync, WorkOS auth + org gate, presence. Proven live by `scripts/e2e-smoke.sh`:
  two headless engines against a real edge — B queues a run into the chat doc, the durable
  nudge wakes host A, A executes (mock harness), transcript + session status sync back to B.
- 🟡 **M5 Full surface** — terminals, diff pane, repo/branch/folder pickers + worktrees,
  agent accounts UI, settings (devices/shortcuts/archived), Codex harness. Gaps: composer
  attachment UI (engine upload RPCs exist), Cursor harness.
- 🟡 **M6 Polish** — wire reconciliation (proto AuthState on the wire, `LocalDevice`),
  two-device e2e smoke, keyboard map, clippy/fmt sweep, Linux packaging
  (`scripts/package-linux.sh` + release profile), macOS bundling config (`dist/macos/`,
  not executed — needs a Mac). Gaps: prefers-reduced-motion, engine hardening
  (instance lock, watchdogs), edge production deploy.

## 9. Open questions (tracked, non-blocking)

1. loro-protocol Rust client ⇄ TS edge interop — verify at M1; fallback is a ~300-line hand-rolled
   client (the frame protocol is small and we control both ends).
2. `lorosurgeon` fit for the mirror write path vs hand-rolled reconcile.
3. Cursor harness (the TypeScript original has it; CLI surface for Rust TBD) — parity item, scheduled after Codex.
4. Text shaping performance for analytic row heights: gpui measures shaped text natively (Rust ⇒
   cheap), so we start with gpui `list()` measurement + memoization rather than porting pretext's
   full analytic kernel; revisit only if cold-open of huge transcripts measures slow.

## 10. Later additions

### 10.1 Names and places

The engine's IPC port is `28654`, the data directory `%LOCALAPPDATA%\Halterio` or
`~/.halterio`, the bundle and launchd id `dev.halterio.app`, and the URL scheme
`halterio://`. The default edge is the Cloudflare Worker at `api.halterio.com`
([docs/guides/self-hosting-edge.md](docs/guides/self-hosting-edge.md)).

### 10.2 Shell and sidebar

The sidebar has primary nav (New session, Automations, Pull requests), one
list of sessions by default (By attention, By project and By device are options), and an
agent usage card in its footer. Frosted Halterio Dark is the default theme, and Halterio
Night is opt-in. ⌘K opens the command palette; the titlebar has an activity hairline and
a remote-status pill. Spec: [docs/design/sidebar-redesign.md](docs/design/sidebar-redesign.md).

It also works as an inbox: snooze, undo, sessions that settle by themselves, a Working
section, multi-select and pull requests attached to their session
([docs/design/inbox.md](docs/design/inbox.md)). Most of that is presentation over the
registry and session state; what has to reach every device is stored in synced sidebar
rows such as `snooze:<chatId>`.

### 10.3 Remote control: Direct Link

An account-free second transport beside the DeviceRoom relay. Devices pair with a
QR code; Noise (`XXpsk3` to pair, `IK` to resume) gives end-to-end encryption; each
paired device has a scope set, enforced deny-by-default by a `ScopedService` in front
of the same `RpcService` / `serve_connection` seam that IPC and the relay use. New
crate `crates/remote`. Spec: [docs/design/remote-control.md](docs/design/remote-control.md).

```
local UI ── IPC 127.0.0.1:28654 ───────────────┐
paired device ── Direct Link :28655 (Noise) ── ScopedService ──► RpcService (engine)
signed-in peer ── DeviceRoom relay (edge) ─────┘
```

### 10.4 Computer Use

An agent on this device can see the primary display and operate it: look, do one
action, look again. The engine owns everything (`crates/engine/src/computer_use`): GDI
capture and `SendInput` injection on Windows, ScreenCaptureKit capture and CGEvent
injection on macOS (other platforms report unsupported), the current frame and its
coordinate/zoom mapping, and the rules: off until the user turns it on (the main switch is
saved in `computer-use.json`, so an update or engine restart keeps it on; the clipboard
switches are not), no action before a screenshot, one action per call and one call at a
time, no nudging after a click that changed nothing, one agent holding the display at a time, and no input to
protected apps (`computer_use/protected.rs`: Halterio itself, terminals, password managers,
system authentication prompts) or while a password field holds secure input. Agents reach
it through `halterio mcp` (`screenshot`, `computer_action`, returning the new screenshot
as an MCP image); the UI is only Settings → Computer Use, the switch, a viewport fed by
`WatchComputerUse` and, on macOS, the permission rows. The RPCs are local only: not
`forwardable`, and refused on the device-room relay.

A result that carries an image or an app's tree has no `structuredContent`: Codex shows
the model only that when it's there. For Codex the harness also keeps every turn at the
full access the run was launched with, approves Halterio's own tools
(`default_tools_approval_mode`), turns off Codex's own Computer Use, keeps the tools' field
descriptions (`tool_input_schema_max_bytes`) and has `tools/list` answered at once
(connectors.md). In Codex's code mode the model sees only the first 250 characters of the
server's instructions until it looks a tool up, so they open with the tool names, how to
call them from code and to pass an image block to `image()` (`tools::LEAD`).

Every platform also has the **`desktop` tool**
([docs/design/agent-desktop.md](docs/design/agent-desktop.md)): the agent-desktop CLI from
Vercel Labs, shipped beside the engine (`crates/agent-desktop`, pinned by
`dist/agent-desktop/pin.txt`), behind the same switch, lease and protected-app rules
(`computer_use/desktop_tool.rs`). It reads an app's accessibility tree into refs, with a
skeleton for dense apps, search, UI waits, window control, batches and, when a step needs
it, the real pointer. The clipboard and notifications sit behind a second switch. The
Computer surface follows the app it's using (`computer_use/desktop_preview.rs`). On Linux it
is the only Computer Use: `Desktop::supported` follows whether the CLI is installed, and the
whole-screen tools point at it.

On Windows and macOS there is also **app mode** (`computer_use/apps.rs`, `macos_apps.rs`,
`windows_apps.rs`), modeled on Codex's Computer Use: the agent works in one app in the
background without moving the user's pointer or focus. `get_app_state` returns the app's
window as a numbered accessibility tree plus an image of just that window (captured even
when covered), and `click`, `type_text`, `press_key`, `set_value`, `scroll` and
`perform_secondary_action` act on an element number or an image point, then return the new
state. The engine picks the route for each step: the element's own accessibility action,
then, on Windows, pointer input for that window alone (`AppDesktop::pointer`), and only when
neither exists an error that points to the whole-screen tools, which remain the fallback. The same switch, lease, one-call-at-a-time
and protected-app rules apply. The session side pane's Computer surface
(`shell/computer_pane.rs`, fed by `computer_use_feed.rs`) shows the holding chat what the
agent sees.

On macOS the image is a ScreenCaptureKit capture, and actions go through the accessibility
API (press, focus, select, value, scroll-bar position) or key events posted to the app's
process. Shortcuts are carried out through the menu item that owns them, because macOS
routes shortcuts only to the active app. Apps that are not running are launched with
`open -g`.

On Windows the tree is UI Automation's control view of the app's frontmost window, read in
one cached call, and the image is `PrintWindow` (window-sized for apps the system scales,
so image points still map through the physical frame). Actions use UI Automation patterns
(invoke, toggle, select, expand, value, scroll) for apps that serve them in process (XAML,
WPF, Chromium). Classic Win32 and Windows Forms controls are reached through client-side
proxies whose invoke, toggle and value routes bring the window to the front, so those get
what the control itself would send: `BM_SETCHECK` and `BN_CLICKED` for buttons, edit
messages for text, and otherwise the control's own `IAccessible` default action or
selection. Typing is `WM_CHAR` posted to the field the agent clicked, or to the browser window
that draws it; XAML and WPF fields take their text through the value pattern. A shortcut
chooses the classic menu item that shows it, with a `WM_COMMAND` (`alt+f4` posts `WM_CLOSE`),
or is a key press with Ctrl, Alt or Shift down for that app alone.

What no pattern covers (canvases, drags, context menus, clicks with keys held) goes to the
window as input of its own (`windows_input.rs`): mouse messages posted to the innermost
control, with the held keys marked in that thread's key state only. Some apps look at what is on
screen: Windows Forms drops a click when another window lies over the spot, and Chromium stops
drawing a page that is fully covered, and then opens no lists either. For the moment such a step takes, the window goes above the
others at 1/255 opacity, without the focus, and then back to its place (`windows_lift.rs`). It
stays there while a menu it opened waits for the next step, 15 seconds at most, and out of
reach of the user's own clicks: Chromium's lets them through, and of a Forms window
only a dot around the point goes up. WPF takes posted keys but no mouse messages, and XAML takes
neither, so there only patterns work and a custom-drawn spot needs the whole-screen tools.
Injected touch would reach WPF, but Windows turns it into mouse input that takes the user's
pointer along, so it is not used. A system drag-and-drop follows the real pointer; it is called off and the
result says so. Input waits while the user is typing or clicking in the same app. Open context
menus and dropdowns are windows of their own, listed after the window's elements and drawn on
its image (`windows_popups.rs`); classic menus are otherwise listed from the window's menu
without opening it. A window `PrintWindow` draws black is captured with Windows Graphics
Capture (`windows_capture.rs`), a minimized one is restored behind the others, and a browser's
first look waits for its page, which Chromium describes only once asked. While it gets input, a
window carries the no-activation style, so an app that was never in front doesn't take that
place. During a step Windows lets no program take the foreground, and for three seconds after it
a thread gives it back at once, unless the user clicked or pressed Alt to go there
(`windows_front.rs`). The window also goes back to its place among the others. `windows_live.rs`
checks all this against Forms, WPF and Edge windows, by hand. Apps that are not running are started by
name only (a Start menu shortcut's target, without its arguments; an App Paths entry; a
system program or Store alias), never from a path or `PATH`, and never a script host or
installer, so an agent cannot start a file it wrote. They start through the shell with
`SW_SHOWNOACTIVATE`; an app that comes to the front as it starts (Store apps do) is put behind
the user's window again, and any window opened this way goes below it.
UI Automation lives in the process's multithreaded apartment, which a parked thread keeps
open.

**Hidden desktop** (experimental, Windows, `windows_hidden.rs`): with the user's switch on
(`SetComputerUseHiddenDesktop`, saved in `computer-use.json`), apps an agent opens start on a
second Win32 desktop of the same session, which is never the one on screen. It needs no rights
and no Remote Desktop. A thread sees the windows of the desktop it is attached to, so
`Desktops` runs each step for an app over there on a short-lived thread attached to it, with the
same `WinApps` code, and starts apps with `CreateProcessW` and `lpDesktop`. An app the user has open
is used where it is: most apps run once, and a second start would open a window in front of the
user. For the same reason an app that was already running without a window, and a Store app, can
open on the user's desktop, where the rules above apply. The real pointer does not reach the
hidden desktop, so a step that needs it is refused without pointing to the whole-screen tools,
and the `desktop` tool's `launch`, which knows only the user's desktop, points to
`get_app_state`. The clipboard and sound are shared. Nobody can see or close what is left there, so turning the
switch or Computer Use off closes it (`WM_CLOSE`, then terminated after three seconds). After an
engine restart the desktop, named after the data directory, is taken up again, or cleared if the
switches are off.

On macOS, screen space is the main display's backing pixels and events are posted in
points. Looking needs Screen Recording and input needs Accessibility; because the engine
is spawned detached from the app rather than through launchd, macOS attributes both to
Halterio.app. Turning Computer Use on asks macOS to prompt for whichever is missing, and
the view reports both (`ComputerUseStatus` re-reads them).

```
agent ── halterio mcp ── IPC ── ComputerUse{Apps,AppState,AppAction} ─┐   app mode: AX tree / UI Automation,
agent ── halterio mcp ── IPC ── ComputerUse{Screenshot,Action} ───────┤   window capture, posted keys/messages
agent ── halterio mcp ── IPC ── ComputerUseDesktop ───────────────────┤   desktop tool: agent-desktop CLI
Settings / side pane ── IPC ── SetComputerUseEnabled / Watch ─────────┴─► computer_use
                                                     screen mode: GDI / SendInput, ScreenCaptureKit / CGEvent
```

### 10.5 Design canvas

A **Design** surface in the session side pane where agents build clickable HTML designs
under `designs/` in the chat's checkout and the user reviews them
([docs/design/design-canvas.md](docs/design/design-canvas.md)). The page is a
dedicated web view (`crates/ui/src/design/`: a `WKWebView` on macOS, WebView2 in an
environment of its own on Windows, WebKitGTK in its own helper process on Linux) served
from a `halterio-design://` scheme by the engine's forwardable `ReadDesignAsset`, with
its helper script in a private world (on Windows an isolated world set up over the
DevTools protocol). The user browses at viewport presets, comments on elements
(staged on the composer like diff comments), edits text in place (written back to the
file when it matches exactly once, otherwise sent to the agent as a comment) and drags
`@tweak` sliders for CSS variables (written back into the declaration). The toolbar
exports PNG/PDF into `designs/exports/` (`WriteDesignExport`) and hands the design to
the agent ("Implement this"); `/design-canvas <what>` starts the workflow. A Page | Canvas toggle
switches to the **project canvas**: every design of the project side by side on an
infinite GPUI board (thumbnails rendered one at a time by a hidden design view),
arranged by `designs/canvas.json` in the repo, so it's per project and shared by the
project's chats (state keyed by checkout); the UI writes it with `WriteDesignCanvas`
(forwardable, compare-and-swap on the content hash). Agents drive it
through `halterio mcp` (`design_open`, `design_screenshot`, `design_console`,
`design_selection`), brokered by the engine's `design` module to the UI hosting the
chat's view; those broker RPCs are local only, like Computer Use.

```
agent ── halterio mcp ── IPC ── Design{Open,Screenshot,Console,Selection} ─► design broker ─► UI (WatchDesignRequests)
Design view ── halterio-design:// ── ReadDesignAsset (forwardable) ─► chat's checkout
Design pane ── Read/WriteWorkspaceFile, WriteDesignExport, WriteDesignCanvas (forwardable) ─► chat's checkout
```

### 10.6 Simulators

Ported from t3code's Device panel. The session side pane's **Simulators** surface shows
this computer's iOS Simulators and Android Emulators, live and interactive, and agents can
open and look at them. ("Devices" in Halterio already means the computers that run an
engine, so the feature and its RPCs say *simulators*.)

The engine (`crates/engine/src/simulators`) owns [Expo Device Hub](https://github.com/expo/expo-device-hub),
which discovers, boots and streams both platforms. It is pinned (`expo-device-hub@0.19.0-canary-20261023-1357114`, as in
t3code) and installed only after the user turns the hub on, through the managed npm prefix the
ACP adapters use (`halterio_harness::npm_tools`). It then starts on demand as a supervised
`node` child on a loopback port, restarted with backoff, with a hub left by a dead engine
reaped by pid (`hub.json`). It runs with `--require-token`, because serve-sim exposes a
shell-exec route: only the engine and its viewport hold the session token the hub prints. The
engine finds the Android SDK where Android Studio puts it (or `ANDROID_HOME`) and explains
missing pieces, adds stopped AVDs to the hub's listing, and attaches serve-sim helpers when an
iOS Simulator is opened. Settings (`simulators.json`: hub on, agent access, setup done) persist
in the data directory.

The viewport streams straight from the hub's loopback origin (`crates/ui/src/simulators/stream.rs`).
For iOS that is serve-sim's MJPEG body plus its tagged binary input socket; for Android,
serve-emu's SEMU-framed H.264 over one WebSocket, decoded with OpenH264 off the UI thread.
Frames reach gpui as BGRA `RenderImage`s through a watch channel, so a slow paint skips frames.
Clicks and drags become touches, the wheel becomes a drag, and keys become HID usages (iOS) or
key codes and text (Android). A stream runs only while its viewer is on screen.

First use is t3code's three-step setup in the surface: turn on the device hub (nothing is
downloaded or started before), check iOS and Android support, and choose agent access. With
access, `halterio mcp` offers `simulator_list`, `simulator_open`, `simulator_screenshot` and
`simulator_close`. The engine refuses them without access, and an open shows the simulator in
the calling chat's side pane. Driving apps is left to `xcrun simctl` and `adb`. The RPCs are
local only: not `forwardable`, and refused on the device-room relay.

```
agent ── halterio mcp ── IPC ── {Refresh,Open,Shutdown}Simulator(s), SimulatorScreenshot ─┐
side pane ── IPC ── WatchSimulators / ConfigureSimulators / … ────────────────────────────┴─► simulators ─► node expo-device-hub (loopback, token)
side pane ◄──────── MJPEG + input socket (iOS) / H.264 + input socket (Android) ──────────────────────────────┘
```

### 10.7 Automations

Device-local triggers (schedule, git, pull request events, Linear, Run now) that create
normal chats, in a fresh worktree by default. The engine owns them
(`crates/engine/src/automations.rs`, `crates/engine/src/automations/`), and the page is
`crates/ui/src/automations/`. Agents propose changes through `halterio mcp`, and nothing
takes effect until the user approves it. Spec:
[docs/design/automations.md](docs/design/automations.md).

### 10.8 Mesh

An agent starts and follows work on the user's other devices, signed-in ones and paired
Direct Link hosts alike. Mesh adds no transport: it uses the existing host selection, and
the device that receives the work enforces the Settings → Devices → Mesh switches. Spec:
[docs/design/mesh.md](docs/design/mesh.md).

### 10.9 iOS app

A SwiftUI app in `apps/ios` that controls agents and runs none. It reaches hosts over
Direct Link through `crates/mobile-link` (UniFFI over the client in `crates/remote`), and
holds only the scopes a host granted it. Spec:
[docs/design/mobile-app.md](docs/design/mobile-app.md).
