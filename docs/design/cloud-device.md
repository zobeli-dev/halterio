# Cloud device and credential vault

Status: v1 implementation (2026-10-01). Supersedes the "restricted runners are deferred"
note in the encrypted-sync RFC for the Cloud device only.

Since 2026-12-22 every new machine is made in the person's own account at the cloud provider
they connected, never on an account of Halterio's, and nothing is metered or sold:
[cloud-providers.md](cloud-providers.md). The vault keeps that provider credential too, as a
class of its own that no machine can be granted.

The vault holds **no sign-in sessions** (SI3, 0.5.0): the `codex` and `claude` providers,
their upload flows and the broker's grant writers are gone, and what an earlier vault stored
of them is deleted. A Claude or ChatGPT plan is signed in on the machine where the agent runs
([agent-sign-in.md](agent-sign-in.md)). The sections below describe the vault as it is now:
GitHub, the user's own API keys and, since SI8, a Claude plan token for Cloud machines
nobody can sign in to (agent-sign-in.md §3.6).

## Product shape

**Cloud is a place a session runs, and every Cloud session gets its own machine.** It is a
row of the composer's device menu ("Run on": Cloud, then this machine, then the other
machines holding the project in a "Remote machines" submenu): offered while Cloud
is on, for any project whose GitHub repository (the folder's `origin`) the Halterio GitHub App
reaches. Picked, the composer drops the checkout menu (the machine clones the picked branch
fresh), and the model menu offers only the agents Cloud has an active account for. A session started there runs in its own sandbox — which clones the repository, sleeps
when the session is idle and wakes when the chat is sent to — instead of on the computer the
project lives on, which may then be offline. Cloud has its own providers: a provider works there
only once an account has been connected *for Cloud* (Settings → Providers, with Cloud picked in
the device switcher). Cloud is listed there as one entry, never its session machines; no other
device list shows it.

- v1 providers on Cloud: **Codex** and **Claude Code** only.
- v1 repositories on Cloud: **GitHub repositories** the user installed the Halterio GitHub App on.
  Each session sandbox clones its project's repository from the branch picked in the composer;
  agents get a one-hour GitHub App installation token for `git push` and `gh pr create`, so
  pushes and pull requests act as the App (see "GitHub").
- Side chats an agent spawns (`parentChatId`) run in their parent session's sandbox: they work
  on the same files.
- Opt-in. Nothing is provisioned, and no credential leaves a device, until the user enables
  Cloud in Settings → Cloud. Local login stays the default everywhere.

## Topology

```
laptop engine ─┐                      ┌─ halterio-vault Worker (service binding only)
               │  WorkOS JWT          │    VaultAccount DO  per (user, provider)
               ├──────────────► edge ─┤    VaultDevices DO  per user (keys, parents, revokes)
session engine ┘  runner JWT   Worker │    secret KEK (rotatable), daily canary cron
 (one sandbox                         │
  per session)                        ├─ CloudAccount DO per (org, user): account,
                                      │    sessions (repo + sandbox + lifecycle each)
                                      ├─ CloudIndex DO: every Cloud user (hourly cron)
                                      └─ Workflows per session: provision / wake / sleep / delete
```

Each **session device** is an ordinary Halterio engine (`halterio headless`) running as a systemd
service inside one sandbox at the person's cloud provider ([Boat](https://docs.boat.dev) in what follows). It hosts its own DeviceRoom
and its chat, so transcripts, diffs, terminals, file browsing and side chats work unchanged. We
do not use Boat's integrated agents (`POST /prompt`): they would bypass the session doc, the
command plane and every existing UI surface. Every sandbox at Boat is created `noEnv: true` (nothing
of the Boat account's own environment reaches it).

### Devices and ids

| Device | Id | Registry row | Engine |
| --- | --- | --- | --- |
| Logical Cloud device | `cloud-{uuid}`, minted at enable | none — it is the vault parent provider connections are authorized for, and the runner JWT's `cld` | none — never dialed or forwarded to |
| Session device | `cloud-{uuid}`, minted per session | written by its engine: `platform: "cloud"`, capability `cloud-session` | `halterio headless` in the session's sandbox |

Projects stay where they are: a space on the computer whose folder it is, whose owner stamps
`githubRepo` (`owner/name` of the folder's `origin`) next to `gitDetected`, so every device can
offer Cloud without asking that computer. A Cloud session's chat row is `{spaceId: <the
project>, deviceId: <session device>, cwd: /home/user/{repo}}`. Device lists hide session
devices. Catalog requests aimed at a Cloud device (`ListHarnesses`, `ListModels`; the picker
aims at the logical device while Cloud is picked) are answered by the asking engine from its own
catalog restricted to Codex + Claude Code, so opening a composer never wakes a sandbox.

### Session lifecycle

1. **Create** (before HC11; a new chat with Cloud picked now runs on the person's Cloud
   computer, [cloud-computer.md](cloud-computer.md) section 2). When a chat was created with
   Cloud picked (`createChat {cloud: true}`), the
   creating engine looks the project's `githubRepo` up in the repositories Cloud reaches and
   calls `POST /cloud/{org}/sessions {chatId, spaceId, repo, branch?}` (idempotent per chat),
   which mints the session device id, claims its device room for the user and starts the
   ProvisionWorkflow; the chat row is written with that device as host and the machine's
   checkout as cwd. The first send queues in the chat doc as usual and is executed once the
   engine is up.
2. **Provision.** Sandbox created with the enrollment and the project
   (`HALTERIO_CLOUD_ACCOUNT`, `HALTERIO_CLOUD_CHAT`, `HALTERIO_CLOUD_REPO`, `HALTERIO_CLOUD_PATH`,
   `HALTERIO_CLOUD_BRANCH`) in its per-sandbox env; the engine installs, enrolls, clones the
   repository with its GitHub grant (public repositories need none) and only then drains the
   chat's commands. At Boat, with `BOAT_BASE_SHARE` set, it starts from the base image (engine
   pre-installed, no identity) instead of installing.
3. **Sleep.** After 15 minutes without activity (no turn running, no one doing anything on it; the person
   can set another time, or never) the session's sandbox is stopped. Archiving a chat lets it sleep.
4. **Wake.** A send to the chat nudges its host device; a nudge to a sleeping session device
   wakes it, and the queued command runs once the engine reconnects. Merely viewing a sleeping
   chat (or its sidebar row) does not wake it: client dials to a sleeping session device get
   the ordinary offline answer, and the UI offers an explicit Wake for files, terminals and
   diffs.
5. **Delete.** Deleting the chat (or Cloud) runs the DeleteWorkflow: revoke the
   session device, stop, delete the sandbox. The transcript stays.

There is no limit on awake sessions unless the person set how many machines agents may run at once
([cloud-providers.md §5](cloud-providers.md#5-no-limits-a-warning-and-a-setting)). At that maximum,
which counts Cloud sandboxes too, waking another puts the longest idle machine to sleep first, and
fails with a clear error (`409 sandbox_limit`, `code: "agent_maximum"`) when all are busy.

## Edge: Cloud control plane (main Worker)

### CloudAccount DO — `cloud1/{orgId}/{userId}`

Single source of truth for one user's Cloud: account state and logical device id; sessions
(`chatId → {deviceId, spaceId, repo {fullName, cloneUrl, defaultBranch, path}, baseBranch?,
sandbox {provider, id}, state, enrollHash, runnerKey, lastTokenTs, activeRuns, lastActiveAt,
error, failedAction, generation}`); the connected providers, without their credentials; the lifecycle ledger. Nothing is written
to the registry: Cloud is not a device.

### Runner identity — `POST /runner/enroll`, `POST /runner/token`

Each session machine's engine is its own device and never sees a WorkOS session (WorkOS
refresh tokens are single-use; sharing a laptop's `session.json` would race). Instead:

1. Provisioning passes `HALTERIO_RUNNER_ENROLL={orgId}.{userId}.{deviceId}.{code}` as per-sandbox
   env. On first boot the engine generates an Ed25519 key (`{data_dir}/runner-key`, 0600) and
   calls `POST /runner/enroll {orgId, userId, deviceId, code, publicKey}`. The DO checks the
   code hash, stores the key, and clears the code (single use). It also enrolls the same key
   with the vault as device kind `cloud`, with the account's logical device as `parentId`, so
   providers authorized for Cloud cover every session machine.
2. Every token refresh is `POST /runner/token {orgId, userId, deviceId, ts, sig}` with
   `sig = Ed25519("halterio-runner-token\n{orgId}\n{userId}\n{deviceId}\n{ts}")`, `ts` in Unix
   milliseconds within ±120 s and strictly greater than the last accepted `ts`. The Worker
   answers with a **runner JWT** (ES256, `RUNNER_JWT_PRIVATE_KEY` secret, 15 min lifetime, `aud` = the edge that minted it):
   `{iss: "halterio-edge", sub: userId, org_id, dev: deviceId, cld: accountDeviceId, kind: "runner"}`.
3. `authenticate()` accepts runner JWTs alongside WorkOS JWTs. `Verified` gains
   `deviceId?` and `kind: "user" | "runner"`. Runner tokens are refused on `/auth/*`,
   `/cloud/*` and the vault upload/admin routes, and may host only their own DeviceRoom
   (`/device/{dev}/ws?role=host`).

Deleting a session's machine (or turning Cloud off, or a vault revoke) clears its key, so the
next token refresh fails and that engine goes dark within one token lifetime.

#### Cloud computer API keys

A Cloud computer ([cloud-computer.md](cloud-computer.md)) is not a runner: it is a plain
Direct Link host with its own engine device id, paired with the person's app, and its
sign-ins are its own. It still gets one edge identity, for **vault grants only**, so the
`anthropic-key` and `openai-key` saved for Cloud reach it as they reach agent machines, and
so it can clone the person's repositories for Cloud chats (HC11, `github` grants per
repository):

1. **Enrollment.** At create, start and update (HC13), while the computer has no vault
   identity under the account's current logical Cloud device (none yet, or one under an
   earlier Cloud, whose turn-off revoked it), the CloudAccount mints a vault device
   `cloud-{uuid}` and a one-time code, keeping its hash on the computer record
   (`ComputerRecord.vault`). Cloud must be on (no logical device, nothing to enroll under);
   adding a computer turns it on, so one added from a browser before any desktop app did is
   reachable at once.
   After the installer, the computer workflow runs `halterio vault-enroll` on the machine
   with `HALTERIO_VAULT_ENROLL={orgId}.{userId}.{vaultDeviceId}.{code}` and
   `HALTERIO_VAULT_EDGE`. The command asks the running engine over local IPC
   (`CloudVaultEnroll`, never relayed): it makes a fresh Ed25519 key and calls `POST
   /runner/enroll` as that device, and the CloudAccount enrolls the key with the vault as
   kind `cloud` with `parentId` = the logical device. The engine keeps it as
   `{data_dir}/cloud-vault.json` + `cloud-vault-key` (0600); its `device-id` is untouched, so
   pairing, Direct Link and idle sleep don't change, and no restart is needed. The step is
   best effort: an engine too old for it, or one not up yet, runs on its own sign-ins, and
   the next start or update brings a new code for the same vault device.
2. **Token.** `POST /runner/token` signed with that key answers a runner JWT with
   `dev` = the vault device, `cld` = the logical device and **`scp: "vault"`**.
   `runner-policy.ts` refuses such a token everywhere except `POST /vault/{org}/grant` for
   its own device. The grant route gives it `github` for one repository at a time
   (`githubGrantAllowed` in `vault-routes.ts`, checked against
   `CloudAccount.isComputerVaultDevice`), and only for repositories the person's apps
   allowed that computer (`admitComputerRepo`): an app says so with `POST
   /cloud/{org}/computers/{id}/repos {repo}`, a person's token only, right before it asks
   the computer to clone or start a Cloud chat there. A repository the computer names
   itself is refused (`repository_not_allowed`), so an agent on it can't reach the rest of
   what the App sees (C-02). The vault mints an App installation token for that repository
   only, through the person's own installation, and refuses a repository the installation
   doesn't reach. Until the day in the edge's `OPEN_COMPUTER_REPOS_UNTIL`, for apps up to
   0.13.0, a computer may still name up to 20 new ones a day, and keeps those. It never heartbeats, hosts a room or syncs rows.
   - **The link token.** The same key asks `POST /runner/token {…, scope: "link"}` for a
     second token, minted for the computer's **Direct Link id** as pinned at its first
     pairing (D-06; refused with `not_paired` before that), with `scp: "link"`. It may only
     read `GET /account/devices` and host `/device/{that id}/ws?role=host`, nothing else
     (`runner-policy.ts`; the directory's RegistryRoom lets a runner header through for
     that one read). With it the engine mirrors the account device directory and serves
     Direct Link through the relay ([one-connection-model.md](one-connection-model.md) §8,
     `crates/engine/src/cloud_computer_link.rs`). Session runners and the `vault` token keep
     exactly what they had; a session runner asking for `link` gets 400.
3. **Delete.** Deleting the computer revokes its vault device first. Turning Cloud off
   revokes the logical device and with it every child, this one included.

On the machine, the engine attaches a credential broker in computer mode (below). A laptop
never has the identity files, so it never constructs a broker.

#### Trust boundary

The sandbox runs full-access agents on arbitrary repository code, so anything that can read
`runner-key` can mint runner tokens. A runner token therefore acts as **its session's device**
(the JWT's verified `dev` claim), never as the whole user — and never as a neighbouring
session. Enforced at the edge:

- **Paths** (`edge/src/runner-policy.ts`, 403): no `/auth/*` org routes, no `/cloud/*`, no
  `/vault/*` except `POST /vault/{org}/grant` for its own device. `/device/{id}/*` only for its
  own id; for any other device only `GET /device/{id}/status` (read-only liveness) — no
  client/host sockets, nudges or sidecars. No legacy loro rooms (`/session`, `/tail`,
  `/stats`, `/diff`, `/snapshot`, `/append`, `/workspace`). On `/registry/{org}` only row sync
  (`ws`, `GET rows`, `POST push`) — no `stats`, `push-target` (APNs titles) or `reset`.
- **Chat-scoped data** (`edge/src/runner-access.ts`): `/chat2/{chatId}/*` and
  `/blob/{chatId}/*` only while registry row `chats/{chatId}` is live and its
  `fields.deviceId` equals the runner's device; otherwise 403 `not_host`. Positive answers are
  cached per isolate for ≤5 min; refusals are never cached.
- **Registry** (`edge/src/registry-runner.ts`; the Worker stamps `x-halterio-runner-device`
  on runner forwards and strips any inbound value). Writes: `devices` only its own row;
  `chats`, `spaces`, `sessions` only when the existing live row is hosted by the runner AND
  the row after the op still is (no claiming, handing away or ownerless rows); deletes need a
  live owned row; tombstones are never revived; every other kind (`preferences`,
  `sidebarPins`, anything new) is refused. Refused ops are skipped individually (an
  `{t:"error", code:"not_owner"}` frame each, plus `rejected` in the ack); the rest of the
  batch applies. Reads (hello/backfill, live `rows` broadcasts, `GET /rows`): every `devices`
  row, the hosted rows the runner owns, the projects (spaces) of the chats it hosts, and
  tombstones of hosted kinds (they carry no fields); laptop chats, other projects and other
  sessions' chats and session rows — titles, previews, status — never reach it.
  Presence is unfiltered, but a runner socket's presence/attribution device is pinned to its
  verified id.

User bearers are unaffected by all of the above.

#### Delegation

Retired for new chats (HC11): `create_chat { cloud: true }` now runs on the user's Cloud
computer ([cloud-computer.md](cloud-computer.md) section 2), and an engine on a session
machine refuses it instead of asking for a delegate. What follows is the edge side, kept for
the session chats that exist.

The one widening: a session's machine may start and manage **delegates** of the chat it runs
(Halterio MCP `create_chat { cloud: true }`), one level deep. A delegate is a Cloud session of
its own, on its own machine, recorded with `parentChatId` = the parent's chat.

- **Start** (`POST /cloud/{org}/sessions {chatId, parentChatId, branch?, config?}` with a
  runner bearer → `CloudAccount.createChildSession`): `parentChatId` must be the chat the
  runner's device runs (`byDevice`), and that chat must not itself be a delegate (403
  `too_deep`). The delegate takes the parent's project and repository — a machine never names
  another repository — and `config.harness` must be Codex or Claude Code. The person's own
  maximum for agents holds, if they set one. A runner request without
  `parentChatId` is refused (a machine never acts as the user).
- **Its chat row** is written by the edge, as the user (`chats/{chatId}`: the new machine as
  host, `parentChatId`, the parent's `spaceId`, `roomGen: 2`, the asked-for `config`): a
  runner may write only rows it hosts, and only the edge knows which machine it just made.
- **Manage** (`DELETE /cloud/{org}/sessions/{chatId}`, `POST …/{wake|sleep}`): only sessions
  whose `parentChatId` is its chat. Retry, the session list, projects, cloud providers and Cloud
  on/off stay the user's.
- **See and reach**: the registry shows the runner its delegates' chat and session rows
  (`RunnerScope.children`), and lets it rename, archive or delete them — never re-home them.
  `/chat2/{chatId}/*` and `/blob/{chatId}/*` admit it when it hosts the chat's parent
  (`/chat-host` answers `parentHost`). `/device/{id}/*` admits a client socket (never the host
  role) and the command nudge for a device hosting one of its delegates
  (`runnerDeviceGate`, via the registry's `/device-parents`). No other main chat — on the
  laptop or another session — becomes visible.

A stolen runner key therefore reaches at most: starting machines on the repository its
session already has, and its own delegates. How many it can start is bounded by the person's own
maximum, if they set one, and by their provider.

### Workflows (Cloudflare Workflows)

Every provider call is a `step.do` with retries, and each step leases the provider credential
from the vault again. A credential the provider rejects, or one lacking an action, fails the step
at once with a message for the person. Secrets never appear in a workflow's parameters or step
outputs. Instance ids are deterministic per
(DO, generation), so a double click cannot run two provisions. Each state change is reported
back to the DO, which also re-checks state before and after every wait, so a lost workflow
event costs at most that wait's timeout.

All four run per session (one instance per session lifecycle, ids from the session device +
its generation).

**ProvisionWorkflow** — `create` (`Idempotency-Key: {sessionDeviceId}-g{generation}`,
`noEnv`, `ttlSeconds: CLOUD_TTL_SECONDS`, `machine: CLOUD_MACHINE`, Boat's base image when
`BOAT_BASE_SHARE` is set, per-sandbox env `HALTERIO_RUNNER_ENROLL`, `HALTERIO_EDGE_URL`, `HALTERIO_DEVICE_NAME="Cloud
session"`, `HALTERIO_DEVICE_PLATFORM=cloud`, `HALTERIO_CLOUD_{ACCOUNT,CHAT,REPO,PATH,BRANCH}`) → poll
until ready → `exec` the install script → `waitForEvent("enrolled", 10 min)` (sent by `/runner/enroll`) → `ready`. The
install script (`edge/src/cloud/install-script.ts`) is idempotent POSIX `sh`: it downloads the
Linux release from `{edge}/releases/`, writes `~/.halterio/env` (0600) from the per-sandbox env
(systemd services don't see it), and enables a **system** unit `halterio-cloud.service` running
`halterio headless` as the exec user with `Restart=always`. Enabled units restart on resume
(verified on Boat: a resumed sandbox lands on a new machine in ~4 s with the service up).

**WakeWorkflow** — `resume` → poll until ready → `waitForEvent("online", 5 min)` (the
runner's first token after resume); on timeout it runs one idempotent
`sudo systemctl restart halterio-cloud` before failing.

**SleepWorkflow** — `halterio quiesce` → `sudo systemctl stop halterio-cloud` → `stop` → poll until
stopped. A refused stop is retried; it is never forced.
- *Quiesce* (headless IPC `QuiesceForSleep`): the engine starts no new work from here on, so a
  send arriving now waits in its chat for the woken machine instead of starting a turn the stop
  would kill (the engine marks a command handled before running it, so a killed turn is never
  retried). A turn in flight or a message already waiting makes it exit 75: the sleep is
  declined and the session stays `ready` (idle sleep retries a full idle window later). A
  quiesce the stop never follows lifts itself after 3 minutes. An engine that can't answer
  (gone, or older than the handshake) doesn't block the sleep.
- *Stop the engine*: Boat reports a sandbox stopped once its disk snapshot is taken while the
  machine may run on a moment; an engine still connected then acknowledged a send's nudge and
  wrote changes the snapshot never saw. Stopped first, it has drained to disk and its device
  room has no host, so sends queue there until the woken engine joins.

**DeleteWorkflow** — revoke the runner and its vault enrollment → `stop` → wait until stopped →
`delete` → `off`. A refused stop leaves `error` + `failedAction: "delete"`; a
second DELETE resumes — and so does the DO on its own: a failed delete retries after 1, 5 and 15
minutes, then hourly (`deleteRetryAt`), and one stuck mid-way (a lost workflow) resumes after 5
minutes. Every 10 minutes the DO also checks each machine against its chat (`sweepOrphans`, via the
registry's `/chat-host`): a machine whose chat row is gone — deleted on any device, the client's
follow-up DELETE lost, or a row that never landed — is deleted once its session is 15 minutes old.
A registry it can't read skips the pass; it never deletes on doubt. The finished delete tombstones the session's device row in its user's
registry: no device lists it, and the dial gate (`WorkspaceHost::peer_liveness`) reads a deleted
device as dark, so nothing dials it again.

Idle policy: the runner posts `POST /runner/heartbeat {activeRuns, clients}` every 60 s, where
`clients` counts interactive relay requests it served since the previous heartbeat — sends, terminal
input, file writes, actions — never requests that only look (lists, reads, searches, watches, status:
`runner::passive`), and never open links or streams, so an app merely displaying a Cloud chat
doesn't keep its machine awake.
The DO alarm puts the device to sleep after the person's `sandboxIdleMinutes` (15) without activity.
With *never* it stays up, until its engine has been silent for 24 hours. When the provider requires
auto-stop (Boat trial: ≤2 h), the DO re-extends the TTL while the machine is to stay up, and a provider-initiated stop is detected and recorded as sleep.

### Portability

Everything goes through a provider-neutral `SandboxProvider` interface
(`edge/src/cloud/sandbox-provider.ts`): create (idempotent), get (normalized state), stop, resume,
delete, extend TTL, exec, list. Each provider is one file under `edge/src/cloud/providers/`, built
for one connection from a leased credential, and what it can't do is a capability, not a special
case ([cloud-providers.md §7](cloud-providers.md#7-the-provider-seam)). Everything above it
(workflows, the CloudAccount DO) and everything inside the sandbox (a POSIX install script, a
`halterio headless` runner configured purely by `HALTERIO_*` env) is provider-neutral. Sandbox
references are stored as `{provider, sandboxId}` with the `connectionId` they were made with, so
one person can hold machines at several providers.

A provider must guarantee: idempotent create, and a disk that persists across stop and resume.
Changing provider needs no migration step: new machines go to the new one, existing ones stay
where they are until deleted; transcripts live in sync rooms and repositories on GitHub, so only
unpushed work on an old machine is tied to the old provider.

### Lifecycle ledger

The CloudAccount DO keeps an append-only ledger of what it did to each machine (create, ready,
wake, sleep, stop, delete, TTL extensions, errors). It explains why a machine ran. What a machine
cost is on the provider's own billing page: Halterio reads no meter and keeps no usage. Until
2026-12-22 it did, to sell credits; that code, its routes and the monthly export are gone.

## Credential vault — `halterio-vault` Worker

A separate Worker (`edge/vault/`), with no routes, no `workers_dev`, and a minimal
dependency list (none at runtime; WebCrypto only). The only way in is the `VAULT` service
binding from the main Worker, which passes the **verified** identity. It has its own deploy job and CODEOWNERS entry.

### Durable Objects

- **VaultDevices** `dev1/{userId}` — enrolled device keys `{deviceId, kind: laptop|cloud,
  publicKey, enrolledAt, revokedAt?}`, an append-only audit log, and the per-user disable flag.
- **VaultAccount** `acct1/{userId}/{provider}` — the provider's accounts (up to 20 encrypted
  credentials, one row per slot), each with its `authorizedDevices`, `generation`, `status`
  (`connected` · `needs_reconnect`) and refresh bookkeeping, and which one is **active**.
  **Single-threaded per id, and refreshes are single-flighted per slot, so at most one refresh
  is ever in flight per account.** That is the property that fixes refresh-token races.

### Multiple accounts

A provider holds several accounts; grants always come from the active one, and every Cloud
machine uses it from its next turn (the engine re-checks a cached grant older than 30 s before
a run). Uploading the same login again replaces its own account instead of adding one —
identity is never secret material: an API key's key id (a hash), GitHub's login. A
new upload becomes active. Forgetting the active account leaves none active (grants answer
`no {provider} account is active`); the generation counter is per provider, so AADs stay
unique across accounts. The daily canary refreshes every account. A pre-accounts single
`record` row migrates into one active account with the same generation and envelope.

Settings → Providers shows the keys on each Cloud computer's Claude Code and Codex cards,
next to the machine's own accounts, as "All Cloud machines"; the card adds either kind. With
Cloud on and no computer yet, a "Cloud" entry shows the keys alone, with a line on adding a
computer for a ChatGPT plan. A Claude plan token is listed with the keys ("Claude plan
…abcd"), and the Claude Code card's **Use my Claude plan** adds one. The asking engine
answers for all of them from the vault (`cloud_accounts`). There is no usage meter: API
keys have none, and a plan token can't read its account's usage.

### Encryption

Records are AES-256-GCM encrypted under a KEK held as a secret on the vault Worker
(`VAULT_KEK`, 32 random bytes). Worker secrets are stored apart from Durable Object storage, so
a leaked storage dump alone decrypts nothing; a compromise of the Cloudflare account itself
could reach both (the trade-off for not running a separate key service). AAD =
`{userId}|{provider}|{generation}` binds a ciphertext to its slot and generation.

Envelopes carry the id of the key that sealed them (`v2.{kid}.{iv}.{ct}`, `kid` = a SHA-256
prefix of the key). Rotation: set a new `VAULT_KEK` and move the old one to
`VAULT_KEK_PREVIOUS`; records sealed under the previous key are re-sealed under the new one the
next time they are opened. Removing `VAULT_KEK_PREVIOUS` makes any record not yet migrated
unreadable (that user reconnects), which doubles as the emergency response to a leaked key.
The key source is pluggable (`KekProvider`), so an external key manager can replace the
secret later without touching records' format.

### Providers (v1)

| Provider id | Material | Refresh |
| --- | --- | --- |
| `github` | GitHub App user token + refresh token (never granted; see "GitHub") | `POST https://github.com/login/oauth/access_token` with `GITHUB_APP_CLIENT_ID/SECRET` (vault secrets) |
| `anthropic-key` | User's own Anthropic API key, or a Claude plan token (`sk-ant-oat…` from `claude setup-token`, kind `claude-plan`, with its plan) | none (static); a plan token stops being granted 360 days after its upload |
| `openai-key` | User's own OpenAI API key | none (static) |

**Sign-in sessions are not vault material.** Anthropic doesn't let third-party apps
"collect, store, or intermediate Claude.ai credentials or session tokens", and a ChatGPT
login is only Halterio's to keep through OpenAI's Sign in with ChatGPT program
([agent-sign-in.md](agent-sign-in.md) §1.1). An earlier version of this doc cited an
"arrangement with Anthropic"; it never covered Halterio, and the vault's
Claude and ChatGPT paths are removed. On Cloud, a plan is signed in on the Cloud computer by
the CLI itself (`claude auth login`, `codex login`); otherwise the user's own API key
(`anthropic-key`, `openai-key`) is used, on agent machines and Cloud computers alike.

**The Claude plan token is the exception** (SI8, 2026-11-09, agent-sign-in.md §3.6): the
one-year, inference-only token `claude setup-token` prints on the user's computer is kept
under `anthropic-key`, and a Cloud machine's broker passes it to Claude Code as
`CLAUDE_CODE_OAUTH_TOKEN`. Anthropic's sentence above covers it too and they haven't
confirmed it; it ships as the owner's decision, so that machines an agent starts can run on
a plan.

**Retired providers.** `codex` and `claude` are listed in `RETIRED_PROVIDERS`
(`edge/vault/src/api.ts`). Every call naming one is refused, and `purgeRetired` deletes a
user's two objects (`acct1/{userId}/codex`, `acct1/{userId}/claude`) whole: it runs on the
user's first `status` after the upgrade, and once for every Cloud user from the edge's hourly
cron (see `edge/vault/README.md`, "Deleting stored subscription logins"). A Cloud engine
deletes what an older broker wrote on its machine when it starts.

### Sign-in stays on the device

- **API keys**: pasted on a laptop (Settings → Providers, a Cloud computer's card) and
  uploaded once (`VaultPutApiKey`); the new key becomes the one Cloud uses.
- **GitHub**: device flow. The laptop asks the edge to start it; the user approves on
  github.com; the *vault* polls GitHub and stores the result, so the token never transits a
  device. Separately, the user installs the App on the accounts / repositories Cloud may reach
  (`githubInstallUrl` in the vault status → `github.com/apps/{slug}/installations/new`).
- **API keys**: pasted on the laptop, uploaded once.

The vault only refreshes. It owns each refresh token from upload on.

### Grants

`POST /vault/{orgId}/grant {provider, deviceId, ts, sig}` (sig by the device key, same scheme
as runner tokens with prefix `halterio-vault-grant`) → `{provider, accessToken, expiresAt,
accountId?, generation}`. A grant requires: the device is enrolled and not revoked, the device
is in the credential's `authorizedDevices`, the user is not disabled, and the global kill switch
(`VAULT_DISABLED=1`) is off. Grants are the provider's own access token, refreshed by the vault
when within 10 minutes of expiry (Codex: when `last_refresh` is older than 7 days or the JWT has
<1 h left). The consumer caches a grant until expiry (offline fallback) and never sees a
refresh token.

Failure semantics: a refresh that returns `invalid_grant` marks the account `needs_reconnect`
and stops issuing grants. An ambiguous failure (timeout/5xx) keeps the current generation and
retries on the next grant; the DO persists a new generation before returning it.

### GitHub

The standard GitHub App model: sessions act as the App, never as the user.

- The **user token** (device flow) stays in the vault. It lists the user's repositories for
  the device menu's Cloud row and proves which App installations the user can reach.
- A `github` grant names the session repository (`repo: "owner/name"`, required). The vault
  lists `/user/installations` with the user token, picks the installation on `owner` (not
  suspended), and mints `POST /app/installations/{id}/access_tokens` with an RS256 App JWT
  (`GITHUB_APP_PRIVATE_KEY`, `iss` = client id). The one-hour token reaches every repository
  of that installation — the usual reach of a GitHub App. Minted tokens are cached sealed per
  installation and reused while more than 15 minutes remain; the installation lookup runs on
  every grant, so a user who loses access to an account stops getting its tokens at once.
- Because installations are found through the user's own token, a caller can never name an
  installation it doesn't belong to (the GitHub-documented check; an `installation_id` from a
  setup redirect is never trusted).
- No installation on `owner` → `not_found` with a `github_app_not_installed:` message carrying
  the install link. A 401 on the lookup → `needs_reconnect`. A 401/403 on minting is our App's
  credentials, never the user's: `unavailable`, the connection stays connected.
- Commits keep the sandbox's git author; pushes and pull requests show as the App. The daily
  canary also checks the App credentials (`GET /app`).

### Admin

| Route (WorkOS bearer only) | Effect |
| --- | --- |
| `GET /vault/{orgId}` | Providers `{provider, status, authorizedDevices, updatedAt, account?}` + devices |
| `PUT /vault/{orgId}/credentials/{provider}` | Upload `{material, authorizedDevices}` |
| `PATCH /vault/{orgId}/credentials/{provider}` | Change `authorizedDevices` (Cloud device ids only) |
| `DELETE /vault/{orgId}/credentials/{provider}` | Disconnect (wipe every account) |
| `GET /vault/{orgId}/accounts/{provider}` | `{accounts}`: slot, status, active, kind, identity fields, devices |
| `POST /vault/{orgId}/accounts/{provider}/active` | `{slot \| null}` → pick the active account (null: none) |
| `DELETE /vault/{orgId}/accounts/{provider}/{slot}` | Forget one account |
| `POST /vault/{orgId}/devices/{deviceId}/revoke` | Per-device revoke |
| `POST /vault/{orgId}/github/device` | Start GitHub device flow → `{userCode, verificationUri, interval, flowId}` |
| `POST /vault/{orgId}/github/device/{flowId}` | Poll; on success the vault stores the token |

Kill switches: per device (revoke), per user (`POST /vault/{orgId}/disable`), and global
(`VAULT_DISABLED` var; or drop a leaked key via rotation).

### Daily canary

A cron trigger (`0 6 * * *`) refreshes one canary credential per refreshable provider (codex,
claude, github — the connections of the dedicated Halterio account named by `CANARY_USER_ID`) and
checks the GitHub App's own credentials, records `{provider, ok, status, at}` in a `canary` table and logs a
structured `vault.canary` line (Workers observability alert on `ok=false`). A provider whose
refresh contract changes is caught within a day, before users' grants start failing.

## Engine changes

- **Runner mode** (`HALTERIO_RUNNER_ENROLL` or an existing `{data_dir}/runner.json`): `Auth`
  gains a runner token source (enroll once, then signed `/runner/token`); scope is `Synced`
  for the runner's `{orgId, userId}`. Platform comes from `HALTERIO_DEVICE_PLATFORM` (`cloud`).
  The runner posts heartbeats and restricts its harness catalog to Codex + Claude Code.
- **Session machines** (`HALTERIO_CLOUD_*`, persisted to `cloud-session.json`): the device row
  carries `cloud-session`; at boot the engine clones the project into `HALTERIO_CLOUD_PATH` (with
  the GitHub grant's credential store; retried with backoff) and checks out
  `halterio/cloud-{12 alphanumerics of the chat id}` — one branch per session, so neighbours on one
  repository never push the same branch. A run dispatched meanwhile starts its harness only
  once the checkout is ready. A wake or restart keeps the existing checkout. A Cloud machine
  writes no viewport rows (sidebar pins) and no legacy diff sidecar. Every boot also schedules
  a reconcile of the chats it hosts (`DocHost::enqueue_wakeup("*")`): a machine stopped without
  warning (provider auto-stop, crash) after accepting a send still finds the message in its
  chat's room.
- **Setup steps, live**: the boot's steps ("Started a machine" / "Woke the machine", "Cloning
  owner/repo" → "Cloned owner/repo", "Checking out halterio/cloud-…") open the first answer after
  it as tool chips (`ToolCall::Unknown` tagged `cloudSetup`; the start/wake chip says how long
  the message waited), each spinning until its step finishes, grouped as "Set up the Cloud
  machine" / "Woke the Cloud machine". Before the machine can write anything, the sender shows
  the first chip itself ("Starting a Cloud machine" / "Waking the Cloud machine", an optimistic
  echo); the machine's entry (`{messageId}.cloud-setup`, chip `{messageId}.cloud-machine`)
  replaces it in place. The send is not "Not delivered" while the session is provisioning,
  starting or asleep.
- **No keychain on Cloud**: a Cloud device never calls macOS `security` (Providers-page
  account code), and git's helper list for github.com starts with an empty entry, so no system
  helper (Apple git's `osxkeychain`, libsecret) also stores the App token.
- **No login, no run**: a Cloud run of Codex or Claude Code with no credential at all (no
  API key, no login of the machine's own) fails at once with where to sign in, instead of the
  CLI retrying unauthenticated.
- **Credential broker on a Cloud computer** (`BrokerMode::Computer`, attached when it has a
  vault identity, see "Cloud computer API keys"): **the machine's own login wins**, for both
  agents, checked in the account home the run uses (the `CLAUDE_CONFIG_DIR` or `CODEX_HOME`
  Halterio's account switcher picked, else the CLI's default home); else the vault key
  (`ANTHROPIC_API_KEY`; a managed `CODEX_HOME` holding the OpenAI key); else the run fails,
  saying to add an account or a key on the computer's card. GitHub is per repository
  (`crates/engine/src/computer_github.rs`): before a `CloneRepo` or `FetchAll` the app asks
  for, and at every run start in a GitHub checkout, the broker gets a `github` grant for
  that repository and writes it as one line of `{data_dir}/cloud/github-repos` (0600), read
  by git's `store` helper with `useHttpPath`, added after any helper the person set up
  (never in its place). Tokens of repositories used in the last 8 hours are re-minted
  before they expire. The person's git identity is stamped from the grant's GitHub login
  unless they set one. `gh` gets the same token so agents can open pull requests: a
  `hosts.yml` per repository in `{data_dir}/cloud/gh/{owner}/{name}` (0700, refreshed with
  the store), handed to a run in that checkout as `GH_CONFIG_DIR` — only when the person
  hasn't signed `gh` in on the machine (`gh auth login`, `GH_TOKEN`) and the run didn't set
  one; theirs is then used as it is. Pull requests opened this way are by the App.
- **Credential broker** (runner only): before a harness spawn, the host resolves credentials:
  Codex from an `openai-key` grant (managed `CODEX_HOME` whose `auth.json` holds the key),
  else the machine's own `codex login`; Claude Code from the machine's own login (`claude auth
  login` on it), else `anthropic-key`. GitHub grants (App installation tokens for the session
  repository's owner, requested with `repo`) become `GH_TOKEN`/`GITHUB_TOKEN` at spawn and
  are kept fresh in a git credential store file (`{data_dir}/cloud/git-credentials`, 0600,
  wired as git's `credential.https://github.com.helper`) and `gh`'s `hosts.yml`, so `git`
  keeps working in sessions that outlive the spawn-time `GH_TOKEN`. Secrets ride a
  `#[serde(skip)]` field on `RunRequest`, so they are never persisted in the session doc, the
  journal or logs. On platform `cloud` only Codex and Claude Code are registered: nothing else
  is probed, update-checked or installable (some providers' images install a harness the first
  time its binary is invoked).
- **Projects' GitHub repositories**: SpacesSync stamps `githubRepo` (the `origin` remote's
  `owner/name`) on the spaces this device owns, with `gitDetected`. `ListGithubRepos` lists the
  repositories Cloud reaches through the edge (the vault calls GitHub with the user token:
  installed repositories only; a session machine lists its installation token's
  repositories); the UI keeps that list and offers Cloud for a project whose `githubRepo` is in
  it. `CloneRepo` on a session machine is credentialed and idempotent for an existing clone of
  the same remote.
- **Chats run on Cloud** (until HC11; new chats now go to a Cloud computer, see
  [cloud-computer.md](cloud-computer.md) section 2, and the engine never asks for a session
  any more): `createChat {cloud: true}` asked the edge for a session (`POST
  /cloud/{org}/sessions {chatId, spaceId, repo {fullName, cloneUrl, defaultBranch}, branch?}`,
  idempotent per chat; `branch` = the base branch picked in the composer, else the repository's
  default) and writes the chat with the returned session device as host and its checkout as
  cwd (the reply carries both). It refuses a project without a GitHub origin or whose
  repository Cloud doesn't reach. The edge claims the session device's room for the user when it
  mints the device, so the first send's nudge queues while the machine boots instead of
  404ing. `ListCloudBranches {repo, defaultBranch?}` lists the branches a session can start from
  (GitHub's, default first; `GET /vault/{org}/github/branches?repo=`). A side chat
  (`parentChatId`) whose parent runs on a session machine is hosted on that same machine. `ListHarnesses` / `ListModels` aimed at any Cloud
  device are answered by the asking engine (Codex + Claude Code), and anything else aimed at the
  logical device fails fast — it has no engine.
- **Laptop side**: `CloudStatus` / `CloudEnable` / `CloudDelete`, the `CloudProvider…` calls,
  `CloudSessions` / `CloudSessionWake` / `CloudSessionSleep` / `CloudSessionDelete`,
  `ListCloudBranches`, `VaultStatus`, `VaultPutApiKey`, `VaultAuthorize`, `VaultDisconnect`,
  `VaultRevokeDevice`, `GithubConnectStart` / `GithubConnectPoll` — RPCs that call the edge
  with the user's bearer and are never routed by `targetDeviceId`. The account calls
  (`ListAgentAccounts`, `ActivateAgentAccount`, `ForgetAgentAccount`) aimed at a Cloud
  computer with `cloudKeys: true` (its Providers card) are the machine's own accounts plus
  the vault's API keys, which the asking engine adds (rows `{provider}:{slot}`, "All Cloud
  machines"); a key's switch or removal goes to the vault, anything else to the machine. A
  key reads as in use only while the machine has no active account of its agent. Aimed at
  `targetDeviceId: "cloud"` (the fallback entry while there is no computer), they are the
  keys alone; `StartAgentLogin` and the login trio aimed there answer where to sign in
  instead.

## HTTP contract (main Worker)

JSON bodies; errors are `{error: <code>, message}` with the HTTP status. `{orgId}` must equal
the bearer's `org_id`.

| Route | Bearer | Body → reply |
| --- | --- | --- |
| `GET /cloud/{orgId}` | user | → `CloudStatus` (account) |
| `POST /cloud/{orgId}/enable` | user | `{}` → `CloudStatus` (instant; mints the logical device id) |
| `DELETE /cloud/{orgId}` | user | → `CloudStatus` (`deleting` → `off`; deletes every session sandbox) |
| `GET /cloud/{orgId}/sessions` | user | → `{sessions: CloudSession[]}` |
| `POST /cloud/{orgId}/sessions` | user | `{chatId, spaceId, repo {fullName, cloneUrl, defaultBranch}, branch?}` → `CloudSession` (idempotent per chat; starts provisioning) |
| `POST /cloud/{orgId}/sessions/{chatId}/wake` · `/sleep` | user | → `CloudSession` |
| `DELETE /cloud/{orgId}/sessions/{chatId}` | user | → `CloudSession` (`deleting` → removed) |
| `GET /cloud/{orgId}/providers`, and the routes to connect and disconnect one | user | [cloud-providers.md §6](cloud-providers.md#6-the-edges-http-contract) |
| `GET /vault/{orgId}/github/repos?q=` | user | → `{repos: GithubRepo[]}` (the vault calls GitHub) |
| `POST /runner/enroll` | none | `{orgId, userId, deviceId, code, publicKey}` → `{ok: true}` |
| `POST /runner/token` | none | `{orgId, userId, deviceId, ts, sig}` → `{accessToken, expiresAt}` |
| `POST /runner/heartbeat` | runner | `{activeRuns, clients}` → `{ok: true}` (per session device) |
| `GET /vault/{orgId}` | user | → `VaultStatusView` |
| `PUT /vault/{orgId}/credentials/{provider}` | user | `PutCredentialRequest` → `VaultStatusView` |
| `PATCH /vault/{orgId}/credentials/{provider}` | user | `{authorizedDevices}` → `VaultStatusView` |
| `DELETE /vault/{orgId}/credentials/{provider}` | user | → `VaultStatusView` |
| `POST /vault/{orgId}/devices/{deviceId}/revoke` | user | → `VaultStatusView` |
| `POST /vault/{orgId}/disable` | user | `{disabled}` → `VaultStatusView` |
| `POST /vault/{orgId}/grant` | runner (own Cloud device only) | `GrantRequest` → `Grant` |
| `POST /vault/{orgId}/github/device` | user | `{authorizedDevices}` → `GithubDeviceStart` |
| `POST /vault/{orgId}/github/device/{flowId}` | user | → `GithubDevicePoll` |

Types are in `edge/vault/src/api.ts` (TypeScript) and `crates/proto/src/cloud.rs` (Rust).
Signatures are base64url (no padding) Ed25519 over UTF-8:

- runner token: `halterio-runner-token\n{orgId}\n{userId}\n{deviceId}\n{ts}`
- vault grant: `halterio-vault-grant\n{userId}\n{deviceId}\n{provider}\n{ts}`; with a
  repository also `halterio-vault-grant-repo\n{userId}\n{deviceId}\n{provider}\n{ts}\n{repo}`
  (`repoSig`), required; until the day in `UNSIGNED_REPOS_UNTIL`, engines from before it
  may leave it out

`HALTERIO_RUNNER_ENROLL` = `{orgId}.{userId}.{deviceId}.{code}` (`code` is 32 random bytes,
base64url). After enrollment the engine persists `{data_dir}/runner.json`
(`{orgId, userId, deviceId, edgeUrl}`) and `{data_dir}/runner-key` (PKCS#8 Ed25519, 0600);
`runner.json` wins over the env var from then on.

## Prerequisites before real users store tokens

1. **Localhost IPC (P1, local-process vector).** The engine's IPC port accepted any local
   process. It now requires a per-install bearer (`{data_dir}/ipc-token`, 0600, rotated on each
   engine start) on the WebSocket handshake. Viewports, the CLI and `halterio mcp` read it at
   dial time; the engine passes the file's path (`HALTERIO_IPC_TOKEN_FILE`, never the token —
   Claude gets MCP env on its argv) to the MCP servers it injects. See `docs/mcp.md`.
2. Vault infrastructure secrets set (`VAULT_KEK`, GitHub App), canary
   credentials stored, and the vault deploy job approved.

## Operations

| Secret / var | Where | Purpose |
| --- | --- | --- |
| `BOAT_API_KEY` | main Worker | Only for the machines made on Halterio's own Boat account before 2026-12-22: start, stop, delete, pair, run. Nothing new is made with it. Unset once none are left; a new deployment never sets it |
| `CLOUD_PROVIDERS` | main Worker var | the cloud providers people may connect, ids separated by commas or spaces ([cloud-providers.md §2](cloud-providers.md#2-providers)) |
| `BOAT_BASE_SHARE` | main Worker (secret) | share code of the Boat base image (`bsh_…`); unset, a machine at Boat starts plain and installs Halterio |
| `CLOUD_RETURN_ORIGINS` | main Worker var | web origins a provider sign-in may return to |
| `RUNNER_JWT_PRIVATE_KEY` / `RUNNER_JWT_PUBLIC_KEY` | main Worker | ES256 runner tokens (JWK JSON; add a `kid` to rotate) |
| `BOAT_OAUTH_CLIENT_ID` / `BOAT_OAUTH_CLIENT_SECRET` | vault | "Sign in" for Boat; unset, Boat takes only an API key |
| `RAILWAY_OAUTH_CLIENT_ID` / `RAILWAY_OAUTH_CLIENT_SECRET` | vault | the same for Railway |
| `VAULT_KEK` / `VAULT_KEK_PREVIOUS` | vault | record-encryption key (base64, 32 bytes) and the one being rotated out; keep an offline backup — secrets can't be read back |
| `GITHUB_APP_CLIENT_ID` / `GITHUB_APP_CLIENT_SECRET` | vault | GitHub App user tokens (device flow enabled on the app); the client id is also the App JWT's `iss` |
| `GITHUB_APP_PRIVATE_KEY` | vault | the App's private key (PEM as downloaded): signs App JWTs that mint installation tokens |
| `GITHUB_APP_SLUG` | vault | `github.com/apps/{slug}` — the install link in Settings and the project picker |
| `CANARY_USER_ID` | vault | the dedicated account whose connections the daily canary refreshes |
| `VAULT_DISABLED` | vault | `1` = global kill switch. Machines can still be stopped and deleted, so nothing is left running on a person's bill |

Deploy order: the vault Worker before the main Worker (service binding); `deploy.yml` gates the
vault job on the `vault-production` GitHub environment (required reviewers), and the Cloudflare
API token also needs Workflows edit permission.
