# Halterio web app

Halterio in a browser, for app.halterio.com: sign in, see every session, and run agents on
the computers that are already signed in and on Cloud computers. The design is
[`docs/design/web-app.md`](../../docs/design/web-app.md). Nothing is deployed yet.

The app is a remote UI for engines. It runs no agent and holds no session data of its own.

## Run it

### Demo mode

```sh
cd apps/web
bun install
bun run dev          # Vite on http://127.0.0.1:5173
```

Open **http://127.0.0.1:5173/?demo=1**. Demo mode needs no server and no account: a
`DemoBackend` plays 16 scripted sessions across three projects and three computers.
The working one, “Fix flaky relay reconnect test”, has two side chats (one waits on a
question) and a running subagent, for the side chat and subagent surfaces. “Crash on cold
start when offline” went on as a new session on the MacBook, for the links between the two
(`src/lib/model/continuation.ts`). The Hive has
three bugs: Checkout leads a crew of five (one needs you, two run) and has files for its
Overview, Docs keeper is alone, and Release train was just made (its greeting is running,
so it shows "Setting up Release train…").

| Query | Effect |
| --- | --- |
| `?demo=1` | Use the `DemoBackend`. Without it the app uses the `LiveBackend` and asks to sign in. |
| `&demoSpeed=2` | Scale the demo's clock. `0` freezes it: nothing streams, so screenshots are stable. |
| `&demoConn=none` | Start in a connection state: `none` (no computer online), `unreachable`, `reconnecting`, `offline` (the browser has no network). |
| `&demoCloud=asleep`, `stopped`, `new` | Start the Cloud computer asleep (woken on send), stopped, or just added and not paired yet. A new session on it then wakes or starts it first, and the canvas shows the Cloud card (`src/ui/new-session/CloudBoot.tsx`) until it is up. |
| `&demoWorkspace=none`, `several` | Start signed in with no workspace chosen: a new account with none (the gate offers to create one), or two to pick from. |
| `&demoLock=pending`, `waiting`, `off` | Start the account lock with Pixel 9 waiting to join (the banner's request card), with this browser waiting for an approval (its recovery code is `GJWC-XD5J-9GT7-C24X-VRKZ-XEC7`), or off, as on a new account. Without it the lock is on and nobody waits (`src/lib/backend/demo/account-lock.ts`). |
| `&demoFail=send,create` | Simulate a failed call with `send`, `answer` (retry a pending question), `create`, `mutate`, `diff`, `pr`, `catalog`, `cloud`, `github` (GitHub isn’t connected for Cloud), `clone` (a new Cloud session’s clone), and the kinds each surface API's fixtures check (listed in the header of its `src/lib/backend/demo/apis/<name>.ts`): for example `commitDraft`, `commit`, `commitLost`, `push`, `openPr`, `discard`, `history`, `prComment` and `handoffRepo`. |
| `&demoSandbox=none`, `busy` | Cloud sandboxes (`src/lib/backend/demo/fixtures/sandboxes.ts`). Without it the Cloud benchmark session’s sandbox runs `cargo bench` (its transcript calls `sandbox_run` in every outcome, with held changes and a public port), the relay session’s is ready, the audit session’s (Read only) stopped, and the edge lists one whose session isn’t here. `none`: no sandboxes and nothing working on the Cloud computer. `busy`: the Cloud computer and a workstation, twelve agents, thirteen sandboxes, 8 awake. The header’s count is worked out from the rows, as the edge counts them (creating, starting and ready ones). |
| `&demoSandboxState=running` | The benchmark session’s sandbox in one state, for the line above the composer: `creating`, `starting`, `syncing`, `running`, `background`, `idle`, `stopped`, `error`, `held`, `heldSafety` (held for safety: Drop only), `deleted` (deleted on another device: the record stays a day). Its failure kinds (`sandbox`, `sandboxPatch`, `sandboxList`, `sandboxAction`, `sandboxNoRoute`) are in the header of `src/lib/backend/demo/apis/sandbox.ts`. |
| `&demoProvider=none`, `reconnect`, `refused`, `several`, `unoffered`, `old` | The cloud providers (`src/lib/backend/demo/providers.ts`). Without it Boat is connected. `none`: nothing connected and no Cloud computer, so the Computers page offers every provider and a new session on Cloud asks to connect one. `reconnect`: Boat no longer accepts the sign-in. `refused`: Boat turns starts down with a billing problem. `several`: Boat, Fly.io Sprites and Daytona, so there are defaults to pick. `unoffered`: the server offers no cloud provider, so there is no Cloud to connect. `old`: an edge from before cloud providers, so nothing about them shows. An API key with “bad” in it is turned down; a sign-in opens halterio.com and is done after a few seconds. |
| `&demoUse=warning`, `max`, `never`, `old` | How agents use Cloud, and the warning (`src/lib/backend/demo/use.ts`). Without it agents use as many machines as they need and the warning comes from 8 (`demoSandbox=busy` has 9). `warning`: it comes from 3. `max`: at most 3 at once, and 3 run. `never`: nothing idle stops, and what the provider does all the same. `old`: an edge from before the setting, with its fixed limits. |
| `&sbStress=300`, `&trStress=2000` | Development builds only: pad the sidebar or the open transcript, to measure. |

The query string is kept across in-app navigation.

### Local interaction and accessibility checks

From the repository root, build the demo and install the optional test tools under
`target/`. The checks intercept browser requests locally. They use no account, live
engine, or listening server.

```sh
(cd apps/web && bun install --frozen-lockfile && bun run build)
npm install --prefix target/ux-audit/tools --no-save playwright@1.56.1 axe-core@4.14.1
target/ux-audit/tools/node_modules/.bin/playwright install chromium webkit firefox
NODE_PATH="$PWD/target/ux-audit/tools/node_modules" node scripts/web/ux-smoke.mjs --matrix
```

Omit `--matrix` for the shorter keyboard, focus, touch and small-window checks.
They include selecting an answer, overriding it with text, clearing the override
and recovering all three pages after the demo computer disconnects.
The full run opens all eight right-pane tools in both themes on wide and narrow
screens. It captures each demo state and writes `violations.json` in
`target/ux-audit/{chromium,webkit,firefox}/`. Inspect the captures for clipping and visual
hierarchy even when axe reports no violations.

### Against real engines (the local rig)

`scripts/web/dev-rig.sh` at the repository root starts a local edge in dev auth and two
headless engines on the mock agent, isolated from your own Halterio data. Then serve the
app through the app server in dev mode:

```sh
scripts/web/dev-rig.sh start                      # from the repository root
eval "$(scripts/web/dev-rig.sh env)"              # this rig's edge and app URLs
cd apps/web && bun run build
AUTH_MODE=dev DEV_BEARER=rig-user@rig-org EDGE_URL=$HALTERIO_RIG_EDGE_URL \
  SITE_URL=$HALTERIO_RIG_APP_URL PORT=${HALTERIO_RIG_APP_URL##*:} bun run start
```

Open `$HALTERIO_RIG_APP_URL` (by default **http://localhost:5190**; `localhost`, not
`127.0.0.1`) and press Sign in. The server reads `dist/` when it starts: restart it after
a build. `bun server/test/rig-proof.ts` checks sign-in, the token, the registry socket and
the proxy against it, and fails if the server talks to another rig's edge. The mock agent is hidden
from the agent picker, as on the desktop; it is the default for sessions the rig made.

To check the signed-in UI, leave the local app and both mock engines running.
In a second terminal at the repository root, use the Playwright install above.
The browser check uses a fresh profile in each engine, follows the development
sign-in, waits for both computers, exercises search recovery at two sizes and
reloads with the server's content security policy in force.

```sh
eval "$(scripts/web/dev-rig.sh env)"
NODE_PATH="$PWD/target/ux-audit/tools/node_modules" node scripts/web/ux-smoke.mjs --rig
```

For an end-to-end answer check, start the rig with `HALTERIO_MOCK_QUESTION=1`
and add `--questions` after `--rig` in the command above. This creates a mock
session on each of the two scratch computers per browser. Write-in answers differ
by computer. Each browser chooses two options on the next page, goes back and
submits at phone width. The check compares both replies with the expected labels,
reloads the second session and reopens the first to confirm they stayed separate.

`src/lib/backend/live/commit.rig.test.ts` commits, discards and pushes (to a local bare
repository) in engine a's scratch project and checks the result with git, and reads the
project's GitHub repository for a hand-off; it leaves the project on `main`, clean. `HALTERIO_MOCK_DELAY_MS=60 scripts/web/dev-rig.sh restart` paces its replies so streaming
is visible, and `HALTERIO_MOCK_QUESTION=1` makes it ask questions.

The rig's edge has no Boat, so it has no Cloud computers: Cloud desktop and Cloud browser
are tried in `?demo=1` (its Cloud computer plays a placeholder; `&demoFail=screen`,
`screenStart` and `browserStuck` reach the failures) and in unit tests against a fake
edge. A real stream needs a real Cloud computer; `docs/design/web-app.md` §3.4 says how
it was checked.

#### A private rig

When someone else may be using the default rig (ports 27740–27772, app port 5190), run
your own: write `scripts/web/rig.local.env` (machine-local, git-ignored), and every rig
command, `rig.test.ts` and `rig-proof.ts` use it. Without `HALTERIO_RIG_APP_PORT`, a rig
with its own edge port gets its own app port too (5190 plus the edge port's offset from
27740: 27800 gives 5250), so it never lands on the default rig's app:

```sh
HALTERIO_RIG_DIR=/tmp/halterio-rig-mine        # its own engines, edge state and logs
HALTERIO_RIG_EDGE_PORT=27800
HALTERIO_RIG_INSPECTOR_PORT=27801
HALTERIO_RIG_IPC_BASE=27802                    # engine a, b = base + 1
HALTERIO_RIG_CALLBACK_BASE=27805
HALTERIO_RIG_LINK_BASE=27808
HALTERIO_RIG_APP_PORT=5200                     # optional: where you serve the app server for it
```

Put a `halterio` binary at `$HALTERIO_RIG_DIR/bin/halterio` (or set `HALTERIO_RIG_BIN`),
run `npm ci` in `edge/` once, then use the commands above unchanged: `dev-rig.sh env`
prints this rig's URLs. The rig resolves its directory to the physical path (`/tmp` is
`/private/tmp` on macOS), and `dev-rig.sh status` shows what is up.

### Scripts

| Script | What it does |
| --- | --- |
| `bun run typecheck`, `bun run typecheck:server` | `tsc --noEmit`, strict, with `noUncheckedIndexedAccess` |
| `bun test src`, `bun run test:server` | unit tests (`bun:test`); `bun test` runs both. `src/lib/backend/live/rig.test.ts`, `rig-side-chat.test.ts` and `terminal.rig.test.ts` (real PTYs) run against the rig when it is up and skip otherwise. `src/lib/protocol/noise.host.test.ts` dials the Rust Direct Link host live once `cargo build -p halterio-remote --example web_link_host` has built it, and skips otherwise |
| `bun run build` | production build into `dist/` (no inline script or style, so it runs under a strict CSP) |
| `bun run start` | the app server (`server/`): sign-in, `/api`, the edge proxy and `dist/`. See `server/README.md` |
| `bun run icons` | regenerate `src/ui/primitives/icon-names.ts` after adding an SVG to `src/assets/icons` |

## Where things live

```
index.html             no inline script
public/                Hanken Grotesk and JetBrains Mono fonts, favicons, brand marks, licences
src/assets/icons/      the desktop's icons and agent marks (inlined at build time)
src/styles/            tokens.css (the desktop's resolved theme), fonts.css, base.css
src/lib/store.ts       createStore / derive / useStore (useSyncExternalStore)
src/lib/model/         types.ts (wire types), view.ts (view rules), transcript.ts (reducer)
src/lib/word-diff.ts   changed words of a line pair (Changes and the transcript's edit diffs)
src/lib/backend/       backend.ts (THE CONTRACT), errors.ts, demo/, live/
src/app/               main, App, Shell, router, layout, theme, hooks
src/ui/primitives/     Button, Menu, Tooltip, Dialog, … and Icon / AgentMark
src/ui/<feature>/      one folder per feature, each with its CSS beside it
src/ui/right-pane/     the surface host: tabs, launcher, expand
src/ui/surfaces/       the right pane's surfaces: list.ts, one folder each
```

Routes: `/` new session, `/s/:chatId` a session, `/computers`,
`/computers/:id/desktop` and `/computers/:id/browser` (a Cloud computer's screen filling
the window, no shell; `id` is its `cc-…`), `/settings/account` (also `/settings`),
`/settings/appearance`, `/settings/notifications`.

## The contract

`src/lib/backend/backend.ts` is the only interface UI code uses for data. Two
implementations sit behind it: `DemoBackend` (`src/lib/backend/demo`) and `LiveBackend`
(`src/lib/backend/live`, over the registry socket and relay links in `src/lib/protocol`).
Each is loaded as its own chunk.

- Everything live is a `ReadableStore`; read it with `useStore`. A store starts its work
  on the first subscriber and stops after the last one leaves.
- Everything one-shot is a method that returns a Promise and rejects with a
  `BackendError`. Show `error.message` as it is: it is already a sentence
  ("Couldn’t rename the session because …").
- `backend.session(chatId)` and `backend.catalog(deviceId)` are free to call and return
  the same object for the same id.
- `backend.workspace` holds devices, projects and sessions with their derived status.
  Lay the sidebar out with `buildSidebar` from `src/lib/model/view.ts`.
- Each method's doc comment names the engine RPC it maps to.
- The header of `backend.ts` lists what works with nothing online, with a home engine
  online, and with the session's own computer online. The states a screen must draw are
  in the stores: `TranscriptState.hostPresence` and `hostWaking` (offline, or an asleep
  Cloud computer that `wakeHost` starts), `PendingSend.state`, `SessionActivity.sendBlocked`,
  `stopping` and `lastCommand`, `historyPending`.
- `src/lib/model/parse.ts` is the one place wire JSON becomes a workspace entity. Registry
  rows carry epoch milliseconds and the engine's streams carry RFC 3339 strings; the model
  holds epoch milliseconds only. `normalizeTranscriptUpdate` does the same for transcript
  frames. Text lengths on the wire (`len`, the replay baseline) are UTF-8 bytes: use
  `baselineLength` to turn one into a string offset.

## Folders

| Folder | What it holds |
| --- | --- |
| `src/ui/sidebar/` | `Sidebar.tsx`: session list, shelves, account footer |
| `src/ui/transcript/` | `Transcript.tsx`: messages, markdown, tool groups, cards |
| `src/ui/composer/` | `Composer.tsx`: the pill, pickers, queue tray, question panel |
| `src/ui/new-session/` | `NewSession.tsx`: the canvas with project, computer, checkout and branch |
| `src/ui/right-pane/` | `RightPane.tsx`: the surface host (tabs, "+", expand); `Launcher.tsx`: "Open a surface" |
| `src/ui/surfaces/` | `list.ts` (the ordered list), the tab model and store, `open.ts`; `terminal/`, `changes/` (Changes with Commit… and Discard, and History), `pull-request/` (with Merge, the hand-offs and comments), `files/`, `cloud-screen/` (Cloud desktop and Cloud browser), `sandbox/` (a session’s Cloud sandbox: runs, output, held changes, ports), `side-chat/`, `subagent/` |
| `src/ui/computers/` | `ComputersPage.tsx`: computers and Cloud; `ProviderSection.tsx`: the Cloud provider card, with connecting (a sign-in in a new tab, or an API key), defaults and disconnecting (rules and words in `provider-rules.ts`); `UseSection.tsx`: “How agents use Cloud” (words in `use-rules.ts`); `Agents.tsx`: each computer’s agents and the sandboxes they control, its sandbox switch, Other sandboxes (rules in `sandbox-rules.ts`) |
| `src/ui/settings/` | `AccountSettings.tsx` (the Halterio pass, cloud provider, devices, account lock), `AppearanceSettings.tsx`, `NotificationSettings.tsx` |
| `src/ui/account/` | the account lock: `AccountLockBanner.tsx` over the conversation, `LockCards.tsx` (the request, waiting and recovery code cards) |
| `src/lib/protocol/` | frame codecs, RPC client, relay links (plaintext, or Direct Link `dl` frames: `noise.ts`), this browser's device key (`device-key.ts`), connection tickets, registry socket, token source |
| `src/lib/backend/live/` | `LiveBackend` over `src/lib/protocol` |
| `server/` | the app server: sign-in, token, edge proxy, static files |

### Import rule

A feature folder imports only from:

- `src/lib/backend/backend.ts` (types, `BackendError`, `connectionNotice`, `WORKING_TREE`)
- `src/lib/model/*`
- `src/lib/store.ts`
- `src/ui/primitives` (the index)
- `src/app/hooks.ts` and `src/app/router.tsx`
- `src/ui/surfaces/open.ts` (`openSurface`, to open a right-pane surface)
- the API type modules in `src/lib/backend/apis/` (types only)

`src/app/hooks.ts` re-exports everything a feature needs from the shell: `useBackend`,
`useWorkspace`, `useSessionView`, `useSession`, `useNow`, `useLocalStorageState`,
`useLoadable`, `useLayout` / `setLayout`, `useTheme` / `setTheme`.

Feature folders do not import from each other, the demo backend, or the live backend.
There are three exceptions, and their interfaces are frozen:

- `src/ui/new-session` imports `DraftComposer`, `DraftComposerProps`, `DEFAULT_CONFIG` and
  `rememberSessionAccess` from `src/ui/composer/Composer.tsx`, so the canvas uses the same
  pill and pickers as a session.
- `src/ui/surfaces/side-chat` imports the same, and `Composer`, and `Transcript` from
  `src/ui/transcript/Transcript.tsx`; `src/ui/surfaces/subagent` imports `Transcript`. A
  side chat and a subagent run the session's own transcript and composer in the pane.
  The props they use beyond `chatId` are optional: `Transcript`'s `subagentRef` (a
  subagent's doc, read-only) and `label`, `Composer`'s `autoFocus`. A surface that hosts a
  transcript marks its root `data-tr-scope`, so Cmd/Ctrl+F finds in the one with focus,
  and narrows it through `--transcript-gutter` rather than forking its CSS.
- `src/ui/settings/AccountSettings.tsx` imports `JoinRequestCard`, `KindTile` and
  `RecoveryCodeCard` from `src/ui/account/LockCards.tsx` and the rules in
  `src/ui/account/account-view.ts`, so a device waiting to join reads the same in
  Settings → Account as in the banner.

### What the shell gives each feature

- The exported component names and props are fixed: `<Sidebar />`,
  `<Transcript chatId />`, `<Composer chatId />`, `<NewSession />`,
  `<RightPane context />` (a session `{ chatId }` or a computer `{ computer }`),
  `<ComputersPage />`, `<AppearanceSettings />`.
- `Transcript` and `Composer` are stacked in a flex column and remount when the session
  changes. The transcript must scroll inside itself.
- The titlebar is a 38px strip laid over the columns. The sidebar and the main column
  start below it. The right pane does not: its own header (the tab strip) sits in that
  band and leaves 44px free at the right for the pane toggle.
- The shell calls `backend.markSeen` for the open session, sets the document title, and
  mounts the toast host. Report failures with `toastError(error)`.
- Pages in the main column (`ComputersPage`, `AppearanceSettings`) use the shell's
  `.page`, `.page-column`, `.page-title`, `.page-section`, `.card` and `.card-row` classes.
- CSS class prefixes keep folders apart: `sb-`, `tr-` and `md-`, `cmp-`, `ns-`, `rp-`,
  `cp-`, `st-`; a surface picks its own (`term-`, `fx-` …) and may use the right pane's
  surface kit (`rp-panel`, `rp-toolbar`, `rp-center`, `rp-strip`, `rp-link`, `rp-note`).
  Use the custom properties in `src/styles/tokens.css`; add no colour literals.

## Adding a surface

The right pane hosts surfaces (docs/design/web-app.md §5.1). A surface is a folder; the
pane, its tabs, the launcher and storage need no change.

### The folder

```
src/ui/surfaces/<name>/
  index.ts         registerSurface({...}): the descriptor. Small: no heavy imports
  <Name>.tsx       export default function: the surface (loaded lazily)
  <name>.css       its styles, imported by <Name>.tsx, with its own class prefix
  *.ts, *.test.ts  its logic and unit tests
```

and **one line** in `src/ui/surfaces/list.ts`: replace your surface's `// slot: …` line
with `import "./<name>";` and keep the blank lines around it (the slots are in launcher
order: the desktop's picker, with T3 Code's places for Files and Side chat; a surface
without a slot goes where that order puts it, on its own line between blank ones). That
file is the only shared one; no test lists every surface, so nothing else needs an edit.
Surface folders import from `../types`, `../registered`, `../rules`, `../open` (to open
another surface), and what the import rule allows any feature; never from each other, and
never `../store` or `../registry` (the pane's own). Importing `../open` from `index.ts`
makes a module cycle (list → your folder → open → store → registry → list); it is safe
because the registry and the store read the list on first use, never while modules load
(`src/ui/surfaces/load-order.test.ts` holds that). Keep it that way: nothing in those
files may look surfaces up at the top level.

### The descriptor (`src/ui/surfaces/types.ts`)

```ts
registerSurface({
  id: "terminal",               // stable: stored in tabs. camelCase
  label: "Terminal",            // the desktop's word, sentence case
  icon: "terminal",             // an IconName (src/assets/icons; `bun run icons`)
  shortcut: "T",                // one key, unique; list.ts throws on a clash
  multiple: true,               // several tabs ("+" adds one; "Terminal 2"…); default one
  instanceKey: (p) => …,        // multiple: same key = same tab (a file's path)
  availability: (ctx) => …,     // AVAILABLE | unavailable("One sentence.") | HIDDEN
  parseParams: (raw) => …,      // check stored / passed params; undefined = refuse
  component: lazy(() => import("./Terminal")),
  useTab: (ctx, params) => ({ title, hint, description, busy }),  // a React hook
  wantsWidth: 640,              // the pane widens to this the first time it ever shows
  keepMounted: true,            // stays mounted while another tab of the pane shows
  onClose: ({ context, params, backend }) => …,  // the person closed a tab: let go of what it holds
  holds: (params) => true,      // the tab holds something only onClose lets go of: never dropped
  confirmClose: (tab) => …,     // true, or a Promise<boolean>: false keeps the tab open
  launcher: false,              // only opened through openSurface with params; no shortcut needed
});
```

- `wantsWidth` raises the saved pane width the first time the surface shows in this
  browser, as far as the conversation's minimum allows. The layout store remembers that it
  did (`widened`), so when the person narrows the pane again with the resizer that sticks:
  across more tabs, other sessions and reloads. In a window too narrow for the saved
  width the pane renders narrower (`fitPane` in `src/app/layout.ts`) and the saved width
  waits for the window to widen.
- The pane docks, slides over the conversation, or covers it, by window width
  (`shellLayout` in `src/app/layout.ts`; docs/design/web-app.md §5.8). On a phone (below
  768px) it always covers the conversation, as if expanded; on a tablet (768–1023px), or
  wherever the conversation would get less than `CHAT_MIN`, it slides over it. Below
  1024px the sidebar is a drawer that closes on any navigation. A surface needs no code
  for any of this, but its small controls should take taps in 44 × 44 on touch: copy the
  `@media (pointer: coarse)` block at the end of `primitives.css` for its own classes.
- `keepMounted` holds only while the pane is mounted. Switching sessions, hiding the pane
  or reloading unmounts every surface, so a surface with something live behind it (a
  terminal's process) keeps its id in `params` and reattaches when it mounts again.
- `confirmClose` runs before a tab closes (its close button, Delete, middle-click,
  `close()`). Resolve false to keep it open; `tab.show()` selects it so the surface can ask
  in place. Files uses it for unsaved edits.
- `onClose` runs when the person closes one of the surface's tabs (✕, middle-click,
  Delete, or its own `close()`), after `confirmClose` agreed, not when the pane hides, the
  session changes or the page reloads. The terminal ends its shell there.
- `holds` marks tabs that hold something on a computer (every terminal tab). Like a tab
  `keepOpen` keeps (unsaved edits), a pane at its 16 tabs never drops one to make room; if
  every other tab is kept, nothing opens and a toast says why. Stored panes with holding
  tabs are also forgotten last. A tab dropped any other way would leave its shell running.
- Shift+Escape in a surface's panel collapses an expanded pane, else moves focus to the
  showing tab: the way out of a surface that keeps the keyboard, such as the terminal.

`availability` is pure: from the context only, so the launcher, open tabs and tests
agree. Hidden surfaces are not offered; unavailable ones are listed disabled with the
reason, and an open tab of one shows the reason and Close tab. `rules.ts` has the shared
ones (`gitSurface`, `hostOnline`).

### What a surface receives (`SurfaceProps`)

- `context`: `{ kind: "session", chatId, session, project, deviceId, device }` in a
  session's pane, or `{ kind: "computer", deviceId, device }` in a computer's pane on the
  Computers page (the pane's header and launcher name the computer). `session` is
  undefined until the workspace has its row.
- `params`: the tab's flat JSON params (strings, numbers, booleans, null), restored on
  reload. Nothing secret goes in them: they are in localStorage.
- `tab`: `{ key, active }`; `setParams(patch)` persists into the tab; `close()`.

The host wraps it in the tabpanel, an error boundary and Suspense; render a `.rp-panel`
root. Report failures with the primitives' `toastError`, or in place, as `Couldn’t …`.

### Opening it from elsewhere

```ts
import { openSurface } from "../surfaces/open";
openSurface("terminal");                                   // the terminal visited last, or a new one
openSurface("files", { params: { path: "src/a.ts" } });    // or focus that file's tab
openSurface("terminal", { newInstance: true });            // always another one
openSurface("pullRequest", { chatId });                    // another session (navigates)
openSurface("cloudDesktop", { computer: deviceId });       // a computer's pane, Computers page
openSurface("sideChat", { chatId, params: { chatId: sideChatId } });   // a side chat beside its session
openSurface("sideChat", { chatId, params: { list: true } });           // the session's side chats
openSurface("subagent", { params: { chatId, ref, title } });           // a subagent's transcript
openFile("/repo/src/a.ts", { cwd, line: 12 });             // Files: a path as a reply names it
```

### Its backend calls

UI code reaches data only through `Backend`. A surface's calls are an API of their own:

| File | What |
| --- | --- |
| `src/lib/backend/apis/<name>.ts` | the interface and its types, with "RPC:" doc comments |
| `src/lib/backend/live/apis/<name>.ts` | `export function <name>(deps: LiveApiDeps): <Name>Api` over `core.hostCall` / `homeCall` |
| `src/lib/backend/demo/apis/<name>.ts` | `export function <name>(deps: DemoApiDeps): <Name>Api` over fixtures |

and one line in each shared file: `readonly <name>: import("./apis/<name>").<Name>Api;` in
`SurfaceApis` (`backend.ts`), and `export { <name> } from "./<name>";` in
`live/apis/index.ts` and `demo/apis/index.ts`. Each planned API (terminal, files, screen,
sideChat, commit) has a `// slot: <name>` line in all three: replace yours and keep the
blank lines around it, so parallel additions merge cleanly. A new API adds its own line
the same way. The typecheck fails until both backends have it. Check the relay allows the RPC (`HostRelay::spawn` in `crates/engine/src/lib.rs`).

**The demo fixture rule.** Everything a surface shows must work in `?demo=1`, so
screenshots and UI tests need no engine: fixtures in `demo/apis/<name>.ts` (or a
`demo/fixtures/` file of its own), dated from `deps.t0`, paced with `deps.sleep` /
`deps.later` (so `demoSpeed=0` freezes them), and every method starting with
`deps.check(action, "<kind>")` so `?demoConn=none` and `?demoFail=<kind>` reach it.
List your kinds in the header comment of `demo/apis/<name>.ts`; no shared file lists them.

### Testing it

- Unit tests in the surface's own folder: its logic, its availability in the contexts it
  supports (`src/ui/surfaces/surfaces.test.ts` shows how for Changes and Pull request;
  do not add to that file), its demo API.
- `bun run typecheck && bun run typecheck:server && bun test src && bun run test:server && bun run build`.
- Look at it in a real browser, in `?demo=1` and against a rig, both themes, served by
  the app server from `dist/` (the real CSP). Use your own headless Playwright script, not
  a shared browser.

## The terminal

`src/ui/surfaces/terminal/` (docs/design/web-app.md §5.4): `controller.ts` is the tab's
life without the DOM (open, attach, input, resize, reconnect, flow control), tested with
a fake emulator; `xterm.ts` sets xterm.js up (CSP, theme, links); `links.ts` is what
counts as a link and which click opens one; `Terminal.tsx` wires them to the pane.
xterm.js is pinned (`@xterm/xterm` 6.0.0, `@xterm/addon-fit` 0.11.0) and only the
surface's lazy chunk loads it. When you bump it, check that it still makes its `<style>`
elements through `document.createElement` while it opens (`openUnderCsp`), and look at a
terminal under the app server's CSP: the console must show no violation. In `?demo=1`
the shell is scripted (try `help`, `top`, `seq 2000`, `gh pr view`).

## Words

UI text follows the desktop app: "session" (never thread or chat), "side chat",
"computer", "Cloud computer", "agent" (never harness), "Sign in". Sentence case, curly
apostrophes, a real ellipsis, and errors phrased "Couldn’t …".

## Credits

Icons are IBM's Carbon icons (Apache-2.0, `public/licenses/Carbon-Apache-2.0.txt`), copied from the desktop's
`crates/ui/assets/icons`; the agent marks are the providers' own. Hanken Grotesk and JetBrains Mono are under the
SIL Open Font License 1.1 (`public/licenses/HankenGrotesk-OFL.txt`, `JetBrainsMono-OFL.txt`).
