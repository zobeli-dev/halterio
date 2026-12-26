# Cloud sandboxes: the edge half

A Cloud sandbox is a short-lived Cloud machine that an agent controls from where it already
runs. The agent stays on its host: a Cloud computer, or the person's own computer. The
sandbox runs the Halterio engine and no agent. It has no AI sign-in and no credentials of
any kind. Only its host engine reaches it, over Direct Link.

This document is the edge side as built: the routes, every error code, the lifecycle and its
timers, what the edge runs on the machine, and the exact request a Cloud
computer's engine makes for its credential. The engine half builds to it.

Since 2026-12-22 a sandbox is made in the person's own account at the cloud provider they
connected ([cloud-providers.md](cloud-providers.md)). Plans, hours and metering are gone, and the
caps are the same for everyone. Boat is the provider described below; what differs elsewhere is
a capability of the provider ([cloud-providers.md §7](cloud-providers.md#7-the-provider-seam)).

Code: `edge/src/cloud/sandboxes.ts` (record, view, pure rules), `sandbox-book.ts` (the
records inside the CloudAccount DO), `sandbox-workflow.ts` (`SandboxWorkflow`),
`sandbox-routes.ts` (HTTP). Tests: `sandboxes.test.ts`, `test/workerd/cloud-sandboxes.workerd.test.ts`.

Sandboxes replace the planned "agent machines" (HC8) of
[halterio-cloud.md](halterio-cloud.md) §6. They are not the earlier Cloud "sessions" of
[cloud-device.md](cloud-device.md) (per-chat runner machines); those are untouched. The
records here are "sandboxes", with ids `sb-…`.

## Deviations from the brief

1. **`POST …/port` answers `{port, url, public: true}`.** `public` is new. It is there so the
   answer says what the provider guarantees (see "Ports").
2. **A second create for the same session and name answers the sandbox it has.** A create
   with a new key, for a session that already has a sandbox of that `name` on the same host
   (no name: its first), answers that sandbox (unless it is being deleted). A session may
   have as many as it names. The same key always
   answers the same sandbox, as the brief says. (One sandbox per session until 2026-12-09.)
3. **There are no caps** (since 2026-12-23): only the person's own setting, How agents use
   Cloud ([cloud-providers.md §5](cloud-providers.md#5-no-limits-a-warning-and-a-setting)). Before
   that it was 16 running at once per account and 8 for one session.
4. **`resize` needs `needs` or `machine`.** A body with neither is `400 bad_request`.
5. **A resize always ends running.** Resizing a stopped sandbox starts it on the new size, so
   it counts against the person's maximum like a start. While a resize runs, the state is `starting`.
6. **A Cloud computer host pairs without account-lock approval.** Its directory entry is the
   edge's own (`kind: "cloud"`), which the lock never approves. A person's computer
   (`kind: "computer"`) needs the lock's approval while the lock is on, as for Cloud
   computers. Settled in HC20: this weakens nothing the lock promises, and the offer
   approves only the key the computer pinned (cloud-sandboxes.md §8, "Account lock").
7. **A computer's token sees only its own sandboxes' titles.** In `409 sandbox_limit`,
   `running` names what agents run in the whole account (at most 20 of them), but for a
   Cloud computer caller, other hosts' entries and session machines carry only `id`.
8. **`DELETE` of another host's sandbox, with a computer's token, is `404`.** An id nobody
   has is `204` (idempotent).
9. **`activity.ports` replaces the shown list.** It is the latest the host reported. `[]`
   clears it.

## Routes

All under `https://{edge}/cloud/{orgId}/sandboxes`. JSON in and out. Errors are
`{error, message}` (the edge's `jsonError`), plus extra fields where stated.

| Route | Body | Answer |
| --- | --- | --- |
| `GET /cloud/{org}/sandboxes` | | `{sandboxes: SandboxView[], limit, running, sessionLimit, use, machines: MachineSize[], gpu}` |
| `POST /cloud/{org}/sandboxes` | `{key, sessionId, hostDeviceId, name?, sessionTitle?, hostName?, needs?, machine?}` | `SandboxView` |
| `POST …/{id}/start` | none | `SandboxView` |
| `POST …/{id}/stop` | none | `SandboxView` |
| `POST …/{id}/resize` | `{needs?, machine?}` | `SandboxView & {fresh: boolean}` |
| `POST …/{id}/pair` | `{deviceId}` | `{link, address, name}` |
| `POST …/{id}/activity` | `{run?, sessionTitle?, ports?, busy?, alive?}` | `204` |
| `POST …/{id}/port` | `{port}` | `{port, url, public: true}` |
| `POST …/{id}/screen` | `{view: "desktop" \| "browser", theme?: "light" \| "dark"}` | `{view, url, expiresAt}` or `{view, pending: true}` |
| `DELETE …/{id}` | none | `204` |

`SandboxView`, `SandboxRun` and `SandboxPort` are exactly the brief's contract, and
`SandboxView` carries `name` for a sandbox its session added beside its first, and `provider`, the
cloud provider it runs at. Notes:

- `GET` lists the caller's sandboxes. A Cloud computer's token lists only the ones it hosts.
  `use` is How agents use Cloud with what runs now. `limit` and `sessionLimit` are its
  `maxRunning`, or 1000 without one; `running` is what that maximum counts: the sandboxes and
  session machines running in the whole account. `machines` is the sizes the provider used for new sandboxes can make, smallest
  first. `gpu` is `false` until a provider has GPU machines. With no provider connected and no
  sandbox left the route answers `503 unavailable`, so apps hide sandboxes.
- `GET` also asks the provider about running sandboxes, so one the provider stopped on its
  own reads `stopped`: about ten of them for one `GET`, those not asked about for longest first.
- A create, a start and a resize that leave the person's `warnAt` machines or more running
  answer with `warning`, a sentence for the person. It blocks nothing.
- Every route but `GET` and `activity` answers at once. Lifecycles (create, start, stop,
  resize, delete) run in the background. Poll `GET` for the state.
- Field limits: `key`, `sessionId` and `run.id` are 1–128 of `A–Z a–z 0–9 _ . : -`.
  `hostDeviceId` and `deviceId` are 1–128 of `A–Z a–z 0–9 _ -`. `sessionTitle` is cut to 200
  characters and `hostName` to 100; control characters become spaces. `name` is 1–24 of
  `a–z 0–9 -`, starting with a letter or digit; the session's first sandbox has none. `needs.vcpu` and
  `needs.memoryGb` are numbers above 0. Bodies are at most 8 KB.
- `activity`: `busy` is the host saying it is at work on the sandbox (syncing, a run
  alive: `true`) or done with it (`false`); every start forgets it. It decides when the
  sandbox may give way (below). `alive: true` alone says the host is still here and nothing else:
  it counts against the silent host's time, not as use, so an idle sandbox still gives way. `run.command` is cut to 1,000 characters. `run.startedAt` and `run.endedAt`
  are Unix ms. `run.exitCode` is an integer or `null`. Each `ports` entry must be one the
  edge minted for this sandbox, `port` and `url` both; at most 8 are kept.
- `screen` answers exactly as the computer route does: the page URL carries a short-lived
  secret, `pending` means "ask again".

### Placement

The caller sends `needs: {vcpu?, memoryGb?, gpu?}` or `machine`. An explicit `machine` wins.

At Boat the sizes are:

| Size | Cores | Memory |
| --- | --- | --- |
| `small` | 2 | 4 GB |
| `default` | 4 | 8 GB |
| `large` | 8 | 16 GB |
| `xlarge` | 16 | 32 GB |

- The allowed sizes are the ones the connection can make: the provider's own, less what that
  account's plan at the provider refuses (on a new Boat account `large` needs its $100 plan
  and `xlarge` its $250 one).
- With needs: the smallest allowed size with at least that many cores and that much memory.
  Needs above the largest allowed size get the largest, and the view says `clamped: true`.
- With nothing asked: `default` (or the largest allowed, if that is smaller).
- `needs.gpu: true` is `422 gpu_unavailable`, "No GPU machines are available yet.", whatever
  else was asked. A provider with `capabilities.gpu: true` lifts it.
- An explicit `machine` the person's account at the provider can't make is
  `409 machine_unavailable`, saying how big its machines go.

### The person's maximum

Halterio sets no limit. The person may set how many machines **agents** run at once
(`maxRunning`, 1–1000; none by default). It counts sandboxes and session machines together:
`provisioning`, `starting` and `ready` ones, and those whose stop hasn't got through
yet. `stopping`, `stopped` and `deleting` ones don't count, nor do the Cloud computers a person
adds. A create, a start and a resize of a stopped sandbox check it, and so do a session
machine's create, wake and retry. Lowering it stops nothing that runs.

**An idle one gives way.** At the maximum, the edge stops as many idle machines as
the new one needs, sandboxes and session machines alike, the longest idle first, and the new one
starts (`makeRoom` in `cloud-use.ts`, `room` in `cloud-account.ts`). The one that gave way keeps its
disk; its host starts a sandbox again on its session's next run, a send wakes a session machine,
and the ledger says "made room for another machine". A running sandbox counts as idle (`sandboxIdleSince` in `sandboxes.ts`) when it is `ready` and:

- its host last said `busy: false` and has posted nothing for 15 seconds
  (`SANDBOX_YIELD_QUIET_MS`, time for the reply to reach the agent and its next run to
  start), or
- its host said `busy: true`, or nothing since the start (an older engine), and has posted
  nothing for 150 seconds (`SANDBOX_YIELD_SILENT_MS`): the host posts once a minute while it
  works, so that host is gone.

`provisioning` and `starting` ones never give way. Only when too few are idle is the answer (`409`; `error` and `limit` are
what released engines know it by):

```json
{ "error": "sandbox_limit", "code": "agent_maximum",
  "message": "Agents may run 4 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, on the Cloud page of Settings.",
  "maximum": 4, "limit": 4, "running": [{ "id": "sb-…", "sessionTitle": "Fix the tests", "name": "shard-2", "hostName": "Studio" }] }
```

### Idempotent create

- The same `key` answers the same sandbox, in any state, without checking the provider
  or the maximum again. If that sandbox belongs to another `sessionId` or `hostDeviceId`,
  the answer is `409 key_conflict`.
- A new `key` for a `sessionId` that already has a sandbox of the same `name` (or none, for
  its first) on the same `hostDeviceId` answers that sandbox, unless it is `deleting`. A new
  name makes another, within the session's number.
- Once a sandbox is deleted and gone, its key is free again: the same key makes a new one.

### Resize

Up only. A size no bigger than the current one (in cores and memory) changes nothing and
answers the view with `fresh: false`.

Boat can bring a stopped sandbox back on another size with its disk (`POST
/sandboxes/{id}/resume {"type": "large"}`, docs.boat.dev/machines/change-size; a running one
must stop first, or Boat answers `409 sandbox_running_stop_first`). So with Boat a resize
**keeps the disk** and answers `fresh: false`: the workflow stops the machine if it runs,
resumes it on the new size, and starts the engine. The sandbox keeps its id, its address,
its engine identity, its pairing and its ports. Expect about as long as a stop plus a start.

A provider without that (`capabilities.resizeOnResume: false`) gets a new machine: the
workflow deletes the old one and creates a new one from the image.
The answer is `fresh: true`. The sandbox keeps its id, but its address, engine identity and
ports are new: the host must pair again and sync everything.

### Pairing

`POST …/{id}/pair {deviceId}` opens a one-time pairing offer on the sandbox engine and
answers `{link, address, name: "Cloud sandbox"}`. The host connects with
`RemoteConnect`, as an app connects to a Cloud computer.

- `deviceId` must be the sandbox's `hostDeviceId` (`403 not_host` otherwise).
- The offer is bound to the Direct Link key the account directory lists for `deviceId`
  (`--approve-key`, rule D-05 in cloud-computer.md). So `deviceId` must be listed and not
  revoked (`409 not_in_directory`), and must be a computer (`kind: "computer"`) or a Cloud
  computer of this account (`kind: "cloud"`); anything else is `409 use_account`. While the
  account lock is on, a `computer` the lock hasn't approved is `403 not_approved`.
- The offer grants `observe,terminal` (`SANDBOX_SCOPES`), what the sandbox engine's
  `CloudSandboxEngine*` RPCs need; the host asks for the same. (Before HC20 it granted every
  scope, as for Cloud computers.)
- For a Cloud computer host, the directory entry's key must also be the key the computer
  pinned at its first pairing (`liveComputer(deviceId, key)`).
- The sandbox engine's device id and Direct Link key are pinned from its first offer (D-06).
  A later offer naming another id or key is `409 identity_changed`. A first offer whose id or
  key another device already has (a Cloud computer, another sandbox, the directory, the
  registry) is `409 identity_taken` (EC-4).
- The sandbox gets no directory entry, no device room and no link token. Phones and the web
  app can't reach it; only the paired host can.
- A pairing counts as activity.

### Ports

`POST …/{id}/port {port}` publishes a port and answers `{port, url, public: true}`. What the
provider (Boat) guarantees:

- `url` is a public HTTPS URL. **Anyone who has it reaches the port.** There is no token in
  it. Whatever serves there must check its own clients if that matters.
- It relays to `127.0.0.1:{port}` on the sandbox (Boat's `localhost` relay). A server that
  already holds the port on every interface (`0.0.0.0`, as `python3 -m http.server` and
  Next.js do) makes that relay fail with `EADDRINUSE`; the edge then asks for Boat's direct
  relay to the machine's address (`hostSandboxPort`, found live in HC20). A port published
  before anything listens takes the loopback relay, and a server started later on `0.0.0.0`
  can't bind it: start the server first.
- It is stable: the same port always answers the same URL, across stops and starts, without
  asking the provider again.

Limits: 1–65535, never `28655` (the engine's own Direct Link, `400 reserved_port`), at most 8
per sandbox (`409 port_limit`). The sandbox must be `ready` the first time a port is
published.

## Who may call

1. **A person**: `Authorization: Bearer <WorkOS access token>`, the token the apps and a
   desktop engine hold for the signed-in person. Any of their sandboxes, any host.
2. **A Cloud computer's engine**, with its `sandbox` token (below). Only its own user's
   account (the token names it), and only sandboxes whose `hostDeviceId` is the computer's
   Direct Link device id. It can't create one for another host (`403 forbidden`), and
   another host's sandbox reads as `404 unknown_sandbox`. The token is useless everywhere
   else: Cloud computers, cloud providers, the vault, the directory, device rooms, registry, chats
   all answer `403`. The CloudAccount also checks, on every call, that the computer is still
   live here (not being deleted, its edge identity intact); deleting the computer ends its
   access at once, before its token expires.
3. **Nobody else.** A session runner's token, a computer's `vault` token and its `link` token
   are all refused (`403`).

### A Cloud computer's engine: getting the `sandbox` token

This extends the computer's existing vault identity ([cloud-device.md](cloud-device.md),
"Cloud computer API keys"; [one-connection-model.md](one-connection-model.md) §8). It is the
same request as the `link` token, with `scope: "sandbox"`.

**Before:** the engine has its vault identity, which `halterio vault-enroll` made
(`{data_dir}/cloud-vault.json` with `{orgId, userId, deviceId, edgeUrl}`, and its Ed25519
key `{data_dir}/cloud-vault-key`). The edge gives one only while Cloud is on for the account
and the vault is bound. And the computer must have been paired once, so the edge has pinned
its Direct Link id; before that the answer is `409 not_paired`.

**Request:** no bearer.

```
POST {edgeUrl}/runner/token
Content-Type: application/json

{
  "orgId":    "<orgId from cloud-vault.json>",
  "userId":   "<userId from cloud-vault.json>",
  "deviceId": "<the VAULT device id, cloud-…, from cloud-vault.json>",
  "ts":       <now, Unix ms, integer>,
  "sig":      "<base64url, no padding, Ed25519 signature>",
  "scope":    "sandbox"
}
```

- `sig` signs this UTF-8 message, exactly: `halterio-runner-token\n{orgId}\n{userId}\n{deviceId}\n{ts}`
  with `deviceId` the vault device id and `ts` in decimal. Same as every runner token.
- **Replay fence:** `ts` must be within ±120 s of the edge's clock and strictly greater than
  the last `ts` this vault device used for **any** token. The `vault`, `link` and `sandbox`
  tokens share one fence. Two requests in the same millisecond: one gets `401 replay`. Use a
  counter that only goes up (`max(now, last + 1)`) across all three, and on `401 replay`
  retry once with a fresh `ts`.
- The body is at most 4,096 bytes.

**Answer:** `200 {accessToken, expiresAt}`. `expiresAt` is Unix ms, one hour out. Refresh
before it. The token is an ES256 JWT with `sub` = userId, `org_id`, `dev` = **the computer's
Direct Link device id** (not the vault device), `cld` = the logical Cloud device, `scp:
"sandbox"`, `kind: "runner"`.

**Errors:** `400 bad_request` (a malformed body or an unknown scope), `401 stale` (`ts`
outside ±120 s), `401 replay`, `401 bad_signature`, `403 revoked` (no enrolled key, the
computer is being deleted, or the wrong user), `409 not_paired`, `503 unavailable` (runner
tokens not configured).

**Use:** `Authorization: Bearer {accessToken}` on the sandbox routes. Send
`hostDeviceId` = the computer's own device id (the token's `dev`) on create, and `deviceId` =
the same on `pair`.

## Error codes

Every code a sandbox route can answer. A failed lifecycle is not an HTTP error: the sandbox
reads `state: "error"` with `error` (a message for a person) and `failedAction`.

| Status | Code | When |
| --- | --- | --- |
| 400 | `bad_request` | A body or field that doesn't parse (see the limits above); `resize` with neither `needs` nor `machine`. |
| 400 | `unknown_port` | `activity.ports` names a port or URL the edge didn't mint for this sandbox. |
| 400 | `reserved_port` | `port` 28655. |
| 401 | `unauthenticated` | No bearer, or one that doesn't verify (`{error}` only). |
| 402 | `provider_not_connected` | No cloud provider that runs sandboxes is connected (create, start, resize). Same as Cloud computers. |
| 402 | `provider_needs_reconnect` | The provider no longer accepts the credential (create, start, resize). |
| 402 | `provider_refused` | The provider said no: its billing, its plan or its limits, in its own words. Adds `billingUrl`. |
| 403 | `forbidden` | Wrong org in the path; a token that may not manage sandboxes; a computer that is no longer live; a computer creating for another host; the DO bound to another user. |
| 403 | `not_host` | `pair` for a device that isn't the sandbox's host. |
| 403 | `not_approved` | `pair` while the account lock hasn't approved the host computer. |
| 404 | `not_found` | An unknown path or a malformed id. |
| 404 | `unknown_sandbox` | No such sandbox for this caller (a computer's token: not one it hosts). |
| 409 | `busy` | A lifecycle is in flight (`provisioning`, `starting`, `stopping`, `deleting`); try again when it's done. Same as Cloud computers. A `DELETE` while `deleting` answers `204`. |
| 409 | `machine_unavailable` | An explicit `machine` the account at the provider can't make. |
| 409 | `sandbox_limit` | With `code: "agent_maximum"`: at the person's own maximum with too few idle machines to give way. Adds `{maximum, limit, running}`. |
| 409 | `key_conflict` | The key belongs to another session's or host's sandbox. |
| 409 | `no_machine` | Its create failed before a machine existed; delete it. |
| 409 | `not_ready` | `pair`, `port` (first time) or `screen` while not `ready`. |
| 409 | `port_limit` | Already 8 ports. |
| 409 | `port_fixed` | That provider opens only the ports declared at create. |
| 409 | `not_in_directory` | `pair`: the host isn't in the account directory yet (or is revoked). |
| 409 | `use_account` | `pair`: the host is a phone or a browser. |
| 409 | `identity_changed` | `pair`: the engine reports another id or key than it did first. Delete the sandbox. |
| 409 | `identity_taken` | `pair`: its first report names another device's id or key. Delete the sandbox. |
| 422 | `gpu_unavailable` | `needs.gpu: true`; "No GPU machines are available yet." |
| 500 | `misconfigured` | Bad `CLOUD_RELEASES_URL` on the server. |
| 501 | `no_screen` | The provider can't show screens. |
| 502 | `pair_failed` | The engine didn't open an offer. Try again in a minute. |
| 502 | `port_failed` | The provider didn't publish the port. |
| 502 | `screen_failed` | The provider refused the screen. |
| 503 | `directory_unavailable` | `pair`: the account directory couldn't be read. |
| 503 | `unavailable` | No provider connected and no sandbox left, sandboxes not set up on this server, or the DO call failed; try again. |
| 503 | `workflow_failed` | The lifecycle couldn't start; the sandbox reads `error`. |

When the provider is busy (Boat's "at once" or per-minute start limits), the workflow waits
and retries under its backoff (about 5 minutes) before giving up. Then the sandbox reads
`state: "error"` with Boat's own words, "Boat refused the start: …; try again later", as a
Cloud computer does. Boat's daily start limit is not retried.

## Lifecycle

```
create → provisioning → ready ⇄ stopping → stopped → starting → ready
                         │                      └── (kept 7 days) → deleting → gone
                         └── resize → starting → ready
any → error (failedAction) ; DELETE → deleting → gone
```

Each lifecycle runs under a fresh generation. A workflow's report for an older generation is
ignored, so a late report never moves a newer state. While one runs, other actions answer
`409 busy`.

- **create**: Boat creates the machine from the share code in `BOAT_BASE_SHARE` (the Cloud
  computer base image; without it, from its plain image), `noEnv`, with the size picked and an auto-stop (below). The workflow waits until it
  runs, publishes Direct Link's port (28655), runs the installer, and marks it `ready` with
  `address`, `version`. A machine made after its record was deleted is deleted at once.
- **start**: resumes the machine, runs the installer (falling back to starting the installed
  engine if the release can't be had), `ready`.
- **stop**: stops the machine (Boat keeps the disk), `stopped` with `stoppedAt` and
  `stopReason`, which the view carries while it is stopping or stopped and every start
  clears: `person` (a stop with the person's own sign-in: an app's Stop, or a desktop host's
  release), `host` (a Cloud computer's engine), `idle` (the idle rule, or a silent host),
  `room` (it gave way at the maximum), `provider` (the
  provider's own auto-stop). A host that finds its sandbox stopped under a run tells its
  agent why (cloud-sandboxes.md §5).
- **delete**: stops it, deletes it, drops the record.
- **A failure** in create, start or resize asks the provider, once, to stop a machine that
  may be left running, then reads `error`. `start` again, or `DELETE`.

### Timers

| What | When | Setting |
| --- | --- | --- |
| Idle stop | The engine says idle (`halterio idle --json`) **and** no activity post, start or pairing for the idle window. An engine that can't say: the host's posts alone. | The person's `sandboxIdleMinutes`: 15, or 5–1440, or never |
| Silent host | No activity post, `alive` included (nor start, pairing, port or screen) for 6 hours: stopped, busy or not. As long as the idle window where that is longer; 24 hours with *never*, where the host posts `alive` every hour, so only a host that is away gets there. | fixed, `silenceCapMs` |
| Provider auto-stop | The machine starts with one as long as its host may be silent (less where the provider account forces a shorter one: 2 hours on a Boat trial). An activity post pushes it out, at most every 30 minutes. Where the provider takes less than a host may be silent, the alarm pushes it out too, each third of it, and once after the person lets machines run longer. Otherwise it only matters if the edge's own check never runs. | |
| Busy recheck | A busy engine is asked again every 5 minutes; with more than 150 machines run by agents, less often (`busyRecheckMs`). With *never*, engines aren't asked at all. | |
| Give way | At the person's maximum, a create, a start or a resize of a stopped one stops the longest-idle machine. A sandbox counts as idle 15 s after its host said `busy: false`, or 150 s with no post otherwise (see "The person's maximum"). | fixed, `SANDBOX_YIELD_QUIET_MS`, `SANDBOX_YIELD_SILENT_MS` |
| Delete when left alone | Stopped (or in `error`) for the keep time: deleted. One kept longer than its provider keeps a stopped disk (Boat: 14 days) is looked at once a day, and its record goes when the machine is gone. | The person's `deleteStoppedDays`: 7, or 1–365, or never |
| Failed delete | Runs again an hour later. | |
| Host computer deleted | Every sandbox it hosted is deleted: 15 at once, the rest right after. | |

The idle check runs on the CloudAccount's alarm, at `ready + idle window`, then whenever the
plan says. A changed setting moves it at once for every running sandbox. One alarm does at most
15 of each kind of work (idle checks, stops, deletes, …), five provider calls side by side, and
comes again at once while more is due (`pace.ts`), so hundreds of machines don't storm their
provider. An activity post never changes the alarm (it stays cheap: one write); the check
reads the last post when it's due.

**Starts.** Every Boat create and resume is a "start", and Boat limits starts per minute,
hour and day for an account: the person's own. The edge never starts a
sandbox on its own: not after an idle stop, not on an activity post, not for a port. Only a
create, start or resize does. The idle window is at least 5 minutes after a start. A host
that stops and starts in a loop spends the account's daily starts; the engine half should
start a sandbox only when it has work for it.

**Awake time.** `seconds` in the view is how long the sandbox has been awake in all, its present
run included. It is for showing; what it cost is on the provider's bill.

## What runs on the machine

Only what a Cloud computer gets, minus its edge identity:

- The base image (`BOAT_BASE_SHARE`), with the engine in place and no identity, or the provider's
  plain image.
- The create's env is `HALTERIO_CLOUD_SANDBOX={id}` and nothing else (`noEnv`: nothing of
  the provider account).
- The Cloud computer installer (`computerInstallCommand`, computer-script.ts) at create,
  start and resize, with the device name **"Cloud sandbox"**: the latest signed release,
  `halterio.service` (`halterio headless`), Direct Link on `127.0.0.1:28655`, which the
  provider relays at `address`.
- `halterio idle --json` for the idle check (read only).
- `halterio remote pair --json --approve --approve-key {host key} --name {hostName or
  "Halterio"} --scopes …` for a pairing.
- No `vault-enroll`, no `link` token, no runner enrollment, no AI sign-in, no directory entry.

## Notes for the engine half

How the engine does each of these: [cloud-sandboxes.md](cloud-sandboxes.md) §9.

- Ask with the person's bearer when the host is the person's computer; with the computer's
  `sandbox` token when the host is a Cloud computer (above).
- `hostDeviceId` is the host engine's own device id (a Cloud computer's is its Direct Link
  id). `pair` must name the same id, and the host must be in the account directory with the
  key it will connect with.
- After create, poll `GET` until `ready`, then `pair`, then `RemoteConnect` with `link` and
  `address`. A first boot from the image plus the install takes about as long as a Cloud
  computer's.
- Post `activity` at a run's start and end and at most once a minute during a long run,
  with `busy: true` while syncing or running and `busy: false` when done. Without posts for
  the idle window, an idle engine is stopped; without any for 6 hours, anything is (longer where
  the person set that). At their maximum, a sandbox done for 15 seconds (or silent for 150) may be stopped to make room
  for another; start it again on the next run.
- To split work, create more sandboxes for the session with a `name` each. Show a `warning` in
  an answer to the agent.
- A stopped sandbox must be started (`start`) before use; the edge never wakes it. Its disk,
  address, identity, pairing and ports survive a stop.
- `resize` with Boat answers `fresh: false`: the same disk, the connection drops while it
  moves; reconnect when it's `ready` again. `fresh: true` means a new machine: pair again and
  sync everything.
- Publish a port with `port`; only URLs it answered may go in `activity.ports`.
- `DELETE` while a lifecycle runs is `409 busy`: try again when it's done.

## Settings

The idle window, the keep time and the maximum are the person's
([cloud-providers.md §5](cloud-providers.md#5-no-limits-a-warning-and-a-setting)), not vars.

| Name | Default | Where |
| --- | --- | --- |
| `CLOUD_SANDBOX` | | Workflow binding `halterio-cloud-sandbox` (`halterio-staging-cloud-sandbox`), class `SandboxWorkflow` |
| `BOAT_BASE_SHARE`, `CLOUD_PROVIDERS`, `CLOUD_RELEASES_URL` | | shared with Cloud computers |

What the person's Boat connection must allow is in
[cloud-providers.md §3](cloud-providers.md#signing-in): ports and Direct Link's address need
`host`, screens need `desktop`. Without `sandbox.create` every create fails (seen in HC20 with a
narrower key).

The provider seam gained `capabilities.gpu` and `capabilities.resizeOnResume`, and `resume`
takes an optional `machine`. A GPU provider sets `gpu: true` in its one file and sandboxes
offer it.
