# Bring your own cloud

Decided 2026-12-22. **Halterio is free**: no plans, no credits, no payments. **Cloud is optional and
runs in the person's own account** at a cloud provider they connect. The provider bills them;
Halterio never sells, resells or marks up compute, and no machine is made on an account of ours.

This replaces the paid product in [halterio-cloud.md](halterio-cloud.md) (§1, §4 and the Stripe
parts). What a Cloud computer and a sandbox are, how they pair, sleep and sync, is unchanged:
[cloud-computer.md](cloud-computer.md), [cloud-sandboxes.md](cloud-sandboxes.md).

## 1. What a person sees

- **Settings → Cloud → Cloud provider** is the first section. Nothing connected: one line on what
  Cloud is, and a row per provider with **Connect**. Connected: the provider, the account's name,
  what runs in it, **Disconnect**, and a link to the provider's own billing page.
- Connecting is either **Sign in** (the provider's page in the browser) or **an API key** pasted
  into a masked field, with a link to the page where the key is made. A provider offers one or both.
- Several providers can be connected at once. One is used for new Cloud computers and one for new
  sandboxes; the first connected provider that can do each is picked, and Settings changes it. A
  machine stays with the provider that made it.
- Before connecting, the page says what will be made and who bills it: “Halterio makes machines in
  your account and stops them when they’re idle. {Provider} bills you for them.”
- Sending to Cloud with nothing connected keeps the message in the composer and offers
  **Connect a cloud provider**.
- **Your own server** is a last row, not a provider: any Linux machine already works as a computer
  (`curl -fsSL https://halterio.com/install.sh | sh`, then pair it). The row explains that and
  opens the existing pairing screen.
- Where a server offers no provider and none is connected (production until §9 is done), the apps
  show none of this and invite nobody to connect; where they say anything, it is that Cloud isn't
  available for this account yet.
- Billing is gone everywhere: the desktop's Settings → Billing, the web app's plan cards, the
  website's plans and checkout, the phones' plan rows.

Words: “cloud provider”, “connect”, “sign in”, “your {Provider} account”. Never “plan”, “credits”,
“hours”, “subscription” for anything of Halterio's.

## 2. Providers

| id | Name | Cloud computers | Sandboxes | Connect | Notes |
| --- | --- | --- | --- | --- | --- |
| `boat` | Boat | yes | yes | sign in (OAuth), key | Screens. Stopped disk kept 14 days. |
| `sprites` | Fly.io Sprites | yes | yes | key | systemd; sleeps cheaply; US East only. |
| `freestyle` | Freestyle | yes | yes | key | systemd; has a free tier. |
| `railway` | Railway | no | yes | sign in (OAuth), key | No stop call (a sandbox sleeps once nothing runs in it), no systemd documented, ports fixed at create, no virtual desktops by its rules. An idle one is destroyed after 30 days. |
| `daytona` | Daytona | no | yes | key | No systemd at boot; its lifetime timer can't be turned off. |

`CLOUD_PROVIDERS` (an edge var: ids separated by commas or spaces) names the ones a deployment
offers. **Only a provider that passed the live check in §8 is listed in production**; everything
is offered under `AUTH_MODE=dev`. An id left out still serves the machines it already made.

Left out, and why: E2B (sizes above 512 MB need a template built in the user's account), Render
(a suspended machine is lost after 30 days; root and beta), exe.dev (one public port), Vercel (no
persistent machine), Modal (gRPC only), Cloudflare (no hosted create call), Hetzner, DigitalOcean
and other plain servers (no exec, no TLS address, a stopped one still bills: use “Your own
server”), Runloop, CodeSandbox and Koyeb (closing or moving). Checked 2026-12-22.

## 3. The credential

- It lives in the **vault** (`edge/vault`), one per person, provider and organization, in the same
  encrypted envelope as the others. Cloud is per organization: connecting an account in one must
  not swap the account another's machines run in. It is a class of its own (`ComputeProviderId`),
  never a `VaultProviderId`: no machine can be granted it, it is in no `connections` list, and it has no
  `authorizedDevices`.
- It leaves the vault only through `leaseCompute`, an RPC for the edge Worker acting for that
  person (their CloudAccount or one of its Workflows). A `runner` caller is refused. No HTTP route
  returns it. It is never in a Workflow's params or step result, a log line, an error message, a
  Durable Object's storage or a machine's environment. Each workflow step leases again.
- OAuth tokens refresh **inside the vault object only**, one at a time: Boat and Railway rotate
  refresh tokens and end the connection when an old one is used again. The new refresh token is
  stored before the access token is handed out. A lease returns a token good for at least 5
  minutes; a 401 leases once more with `fresh: true` and retries once.
- A new credential is a **candidate** first: the edge checks it with the provider, then commits it
  under the connection's id. A lease names that id, so a machine of another account gets nothing.
  A candidate nobody commits is deleted after 15 minutes.
- Replacing or disconnecting revokes a sign-in at the provider (Boat; Railway has no call for it),
  unless another credential the vault keeps may live on the same login: ending one can end both.
- OAuth client ids and secrets are the vault Worker's (`BOAT_OAUTH_CLIENT_ID`,
  `BOAT_OAUTH_CLIENT_SECRET`, `RAILWAY_OAUTH_CLIENT_ID`, `RAILWAY_OAUTH_CLIENT_SECRET`). Unset:
  that provider offers only a key.
- The vault's kill switch refuses `use` leases and still allows `cleanup` ones (stop, delete), so
  turning the vault off never leaves machines running up a bill.

### Signing in

`connect` makes a flow (random id, `state`, PKCE S256; 10 minutes; single use) in the vault and
returns the provider's page. The provider returns to
`GET /cloud/oauth/{provider}/callback?code&state` on the edge, which has no Halterio session. So
that nobody can be tricked into linking **their** provider account to **someone else's** Halterio
account, the callback shows a small page naming the Halterio account that asked and a **Connect**
button; only its POST, with that page's one-time token, exchanges the code. When the account can't
be named, no sign-in starts. A success page follows: it says the provider is connected and that the
page can be closed, or goes back to `returnTo` after a second, for web origins listed in
`CLOUD_RETURN_ORIGINS`. The app polls the flow meanwhile. It keeps asking when an answer doesn't
arrive or is a 5xx or 429; any other refusal ends the sign-in.

Boat's scopes: `account.read sandbox.create sandbox.read sandbox.update sandbox.stop
sandbox.resume sandbox.delete exec host desktop snapshot.read`. The person can untick any of
them; the granted list is checked and a missing one is named.

**Personal has to stay ticked at Boat.** Every Boat machine starts with an environment, also one
made with `noEnv`. When none is named, that is the person's default one, which is in Personal. With
only an organization ticked, Boat refuses the create (`403 api_key_sandbox_forbidden`; found live on
2026-12-23). An organization's own environment works only by a name no personal one has, and reading
the names takes `environment.read`, which also reads the secrets in them. So a sign-in without
Personal is refused with that sentence, and Boat's row says it beforehand. Machines still go to the
place that is active at Boat, the organization included.

### The person's own sign-ins

A provider may hold more than machines. At Boat a person signs in to their agents once (Claude,
ChatGPT and others), connects GitHub and keeps secrets, and Boat gives them to each machine. New
**Cloud computers** start with those, so nobody signs in again on each one (asked for by the owner,
2026-12-23).

- `capabilities.signIns` says a provider has them; its row carries `agentsUrl`, the page where the
  person signs in, and `agentsHint`, one sentence on what to mind there. `use.providerSignIns` (§5)
  turns it off; it is on by default and holds for computers made afterwards.
- **Only Cloud computers.** Sandboxes and session machines are always made with nothing of the
  person's: they run commands for agents, not agents of the person's choosing.
- **Agents.** Claude Code and Codex. Boat writes the logins of others (OpenCode, Pi, Kimi) only when
  its own prompt command runs them, and leaves the rest as keys in the shell, which their CLIs read
  in a terminal and Halterio doesn't pass on yet.
- **A run held to Read only or Can edit.** Claude Code can't read where Boat keeps them:
  `/run/ascii-secrets` and the machine's Boat key (also in plain text in `~/.bashrc`) are on its deny
  list (`crates/harness/src/sandbox.rs`), and its file tools are refused `/proc`, where other processes'
  environments are. Codex's shells read none of the person's startup files (no login
  shell, no snapshot, `SHLVL` set), so its commands don't start with them, but its sandbox can't exclude a path: a command that goes looking can read them, as it can any
  file, and has no network to send them with. What it reads still goes to the model and the transcript.
  Secret *files* a person keeps at Boat have any path they chose, so both can read those.
- **What passes is the person's to set at Boat**, in the switches of their default environment:
  agents, GitHub, secrets (variables, files, setup scripts) and a Boat key for the machine itself.
  An environment marked “Safe for third parties”, which Boat's own welcome suggests, passes nothing.
  Halterio can't read or change them: that takes `environment.read`, which reads the secrets too.
  It never copies any of it off the machine, to the edge or to its vault.
- Boat gives a machine the sign-ins of the person's **own** default profile. Those made under an
  organization reach only machines on an environment that names that profile.
- `noEnv` is for good at Boat, so a computer made without them never gets them. Add another one.
- **Never from the base image.** What is made from a `noEnv` machine's snapshot is `noEnv` too,
  whatever the create asks, and the base image is built `noEnv`. So a computer that starts with the
  person's sign-ins is made from Boat's plain image and runs the installer. Found live on 2026-12-29:
  computers made from the image had no Claude, Codex or GitHub sign-in and `holdsCreatorLogins:
  false`, one from the plain image had them all.
- **Which sign-in a run uses:** one made on the computer, then the provider's, then the plan or key
  in Halterio's vault. Boat puts Claude's in the variables of login shells and renews it while the
  machine runs, so the engine asks a clean login shell before each run
  (`crates/engine/src/shell_logins.rs`) and passes on only Claude's variables. Codex's is
  `~/.codex/auth.json`, which was the computer's own sign-in already.
- A person's first Cloud chat with Claude Code isn't refused for want of a Claude plan where new
  computers start with sign-ins: the computer is asked once it runs.

## 4. Records

- `CloudAccount` keeps, without secrets: the connections (`{id, provider, account, kind, status,
  connectedAt, capabilities}`) and the two defaults.
- Every machine record (session, computer, sandbox) gets `connectionId`. **Absent means it was
  made on Halterio's own Boat account** before this change. Those keep working through
  `BOAT_API_KEY` while it is set (start, stop, delete, pair, run), and nothing new is made there.
- Connecting Boat looks each such machine up with the new credential. One the account can see is
  adopted (it gets the `connectionId`), so the owner of that account keeps their computer.
- A connection keeps its id while the same account is connected again. An account is a login and,
  where one login opens several (a Boat organization, a Railway workspace), the place in it. A
  provider that can't say whose account it is: the one that has a machine of ours is the same one.
  Its key is the provider's own id wherever there is one, since people rename logins and
  organizations. Where there isn't, or the key changed all the same: the connection's own
  credential answering with another key is a rename, and the connection follows it.
- **Another account of the same provider is refused (`409 machines_left`) while machines are left
  in the old one**: its credential is the only way to stop them. When the provider can't be asked,
  the answer is 502 and nothing changes. The message says that the person signed in with a different
  account and names both, where the provider names them. It starts with “Halterio still has machines
  in your”, like the one of a refused disconnect: apps know it by that. A machine is never looked up with another account's
  credential, where “not found” would read as “deleted”.
- A provider this server stopped offering can still be connected again by a person who uses it.

### No machine runs for nobody

The person pays for every one, so the CloudAccount's alarm looks after what a failure leaves:

- A create, start, wake or stop that failed asks for a stop at once, and again (2 minutes to 1
  hour apart) until the provider says the machine is at rest. Until then it counts as running for
  the limits of §5. Failed deletes are tried again the same way. (`strays.ts`)
- A computer whose **update or idle stop** failed may be in use, so it isn't just stopped: it goes
  through the idle check and the engine's quiesce like a running one, and reads `ready` again once
  its engine answers. Only a stop the person asked for is tried again without a question.
- A create is written down before it starts (`create:{key}`) and crossed out once its machine is
  on a record or certainly isn't there. When the provider's answer was lost, the machine is looked
  up by its key: its record takes it, or it is deleted. While a create is at work, the provider
  can't be disconnected or switched (`409 busy`). A resize that replaces the machine writes its
  create down once the old machine is gone, and a workflow that fails ends its create. A machine
  found by its name isn't deleted while any record has it, or while another create of the same
  record is at work. (`creates.ts`)
- A rejected credential is asked about again after an hour, so one odd 401 doesn't end the idle
  stops. While the provider gives no answer about it at all: after 30 seconds, 2 minutes, 10
  minutes, then every hour.
- A computer whose engine leaves the idle check unanswered three windows in a row is stopped, if
  the stop itself could ask it. A check the provider didn't run (its API failed, or refuses
  commands) says nothing about the engine and doesn't count: an agent may be at work over Direct
  Link. After 24 hours of only those, the computer is stopped all the same.
- The idle check asks the provider whether the machine runs before it runs a command there: some
  wake for it.

## 5. No limits: a warning and a setting

Halterio sets no limit on how many machines a person has or runs (owner's decision, 2026-12-23).
It is their account and their bill; what the provider allows is answered in the provider's words
(`provider_refused`). Instead of limits there are three things: a warning, a setting, and savings
that a person can change.

**The setting**, one per person and organization, kept by the edge (`CloudUse`):

```jsonc
{
  "maxRunning": null,          // most machines AGENTS may run at once; null = no maximum (default)
  "warnAt": 8,                 // warn from this many machines running; null = never warn
  "computerIdleMinutes": 30,   // stop a Cloud computer after this long idle; null = never
  "sandboxIdleMinutes": 15,    // the same for sandboxes and session machines; null = never
  "deleteStoppedDays": 7,      // delete a stopped sandbox after this long; null = never
  "providerSignIns": true      // new Cloud computers start with the person's sign-ins at the
}                              // provider (§3); left out where no connected provider has any
```

Bounds: `maxRunning` and `warnAt` 1–1000, idle 5–1440 minutes, delete 1–365 days. In the apps it is
**How agents use Cloud**:

- *As many as they need* (default): agents start what the work asks for.
- *At most N at once*: the person's own number. It counts what agents start (sandboxes and session
  machines), never the Cloud computers a person adds. At N an idle one gives way; when all are busy
  the create or start answers 409 `agent_maximum` with `{maximum, running}` (`running` names at most
  20 of them, like `sandbox_limit` before: `{id, sessionTitle?, name?, hostName?}`), and the sentence says
  it is the person's own setting and where it lives, without “Settings →”.

Lowering the maximum stops nothing that runs. It holds under concurrent creates, starts, wakes and
resizes: the count and the state change happen with no await between them.

Nothing else in the edge needs a limit. One alarm does at most 15 of each kind of work, five
provider calls side by side, and comes again while more is due; a list asks the provider about at
most ten machines (`edge/src/cloud/pace.ts`). What an agent in a loop does use up is shared by all of
Halterio: each create, start, stop and delete is a Cloudflare Workflow, and the Cloudflare account
has its own limits on how many are made and run at once.

**The warning** never blocks. “Running” is every machine that may be billed as running: Cloud
computers, sandboxes and session machines, in every connected account, strays included. From
`warnAt` on, the edge says it in one sentence, made in one place: “9 machines are running in your
Boat account. Boat bills you for each one.” (several accounts: “9 machines are running in your Boat
and Freestyle accounts. Each provider bills you for its own.”). It appears:

- in `use.warning` of `GET /cloud/{org}`, `GET /computers` and `GET /sandboxes`;
- as `warning` in the answer to a create or a start that leaves the count at `warnAt` or more. The
  agent's tool result carries it, so the agent can tell the person or use fewer;
- in the apps: a line on the Cloud page and under Add; on the desktop also one toast when the
  count goes over `warnAt`, not again until it has been under it.

**Savings** are the last three fields. With *never*, the machine really stays: the edge keeps the
provider's own auto-stop pushed out, or turns it off where that is possible, and says so where a
provider can't (a trial's cap). A sandbox whose host has been silent for 24 hours is stopped even
with *never*, and so is a session machine whose engine has been: nothing can use it then. With
*never* the host's engine tells the edge once an hour that it is still here (`alive`), so an open
Halterio keeps its idle sandboxes for as long as the person said. The idle
stop of a Cloud computer with *never* is off altogether. A changed setting holds at once for what
runs, also what is overdue by it. A stopped sandbox kept longer than its provider keeps the disk
goes from the list once the provider no longer has it. The person's own Stop and Delete, deleting the machine of a
deleted chat, and the webhook wake cap (a public URL, not a person) stay as they are.

Only the person changes the setting: `PUT /use` refuses a runner, a Cloud computer's token and a
sandbox. In the engine it is a call of the local app like connecting a provider, not callable by an
agent, by MCP or by a paired device. Phones and the web change it at the edge with the person's own
sign-in.

Everything that gated on a plan or on credits is removed, including the reconcile that stopped
machines at a zero balance, metering, Stripe, `CLOUD_ACCESS` and the operator's credit routes.
The orphan scan runs on Halterio's own key only, never on a person's account.

## 6. The edge's HTTP contract

All under `/cloud/{org}`, people only (a runner is refused), errors `{error, message}`.
`message` is a full sentence for the person and never contains “Settings →” (released phones
replace such messages).

`GET /providers` → `CloudProviders`:

```jsonc
{
  "providers": [{
    "id": "boat", "name": "Boat",
    "uses": ["computers", "sandboxes"],
    "connect": ["browser", "key"],
    "about": "Linux machines that sleep when idle. …",    // short; it may wrap
    "costNote": "From $20 a month at Boat.",              // optional
    "keyUrl": "https://boat.dev/dashboard?tab=api-keys",  // where a key is made
    "keyHint": "Allow: create, read, …",                  // optional
    "keyPlaceholder": "boat_…",                           // optional
    "billingUrl": "https://boat.dev/dashboard?tab=billing",
    "agentsUrl": "https://boat.dev/dashboard?tab=agents",  // optional: where the person signs in to agents
    "agentsHint": "At Boat, sign in to them under Personal, …"  // optional
  }],                                                     // empty: none offered. One withdrawn stays while used
  "connections": [{
    "id": "cx-…", "provider": "boat", "account": "ada@example.com",
    "kind": "browser",                                    // or "key"
    "status": "connected",                                // or "needsReconnect"
    "connectedAt": 1766400000000,
    "problem": "…",                                       // optional: why it can't start machines now
    "computers": 1, "sandboxes": 2,                       // what Halterio has in it
    "machines": [{"id":"default","vcpu":4,"memoryGb":8,"rate":1,"price":"$0.036 an hour"}]
  }],
  "defaults": {"computers": "cx-…", "sandboxes": "cx-…"}
}
```

| Route | Body | Answer |
| --- | --- | --- |
| `PUT /providers/{provider}` | `{key}` | `CloudProviders`; `400 key_rejected` when the provider refuses it, with what is missing (and `billingUrl` when paying helps); `502 upstream` when it can't be asked; `409 machines_left` or `busy` when it is another account's (§4) |
| `POST /providers/{provider}/connect` | `{returnTo?}` | `{flowId, url, intervalSecs, expiresAt}`; `400 bad_request` for a `returnTo` that isn't listed; `503` when the Halterio account can't be named |
| `GET /providers/flows/{flowId}` | | `{state: "pending" \| "connected" \| "failed", error?}`; `404` for a flow that is over or somebody else's |
| `POST /providers/default` | `{use: "computers" \| "sandboxes", connectionId}` | `CloudProviders`; `400 not_supported` when it can't do that; `404 unknown_connection` |
| `PUT /use` | any fields of `CloudUse` (§5) | the whole `CloudUse`; `400 bad_request` naming the field that is out of bounds |
| `DELETE /providers/{provider}` | | `CloudProviders`; `409 machines_left` with `{computers, sandboxes}` while machines are in it; `409 busy` while one is being made |
| `DELETE /providers/{provider}?forget=1` | | disconnects and forgets those machines: they stay in the person's account, running ones running and billed; `409 busy` as above |

A provider the server doesn't know, or doesn't offer to this person: `404 unknown_provider`. A
sign-in with a scope unticked fails with a sentence that names it, on the provider's way back and
in the flow's `error`.

Changed answers:

- `GET /cloud/{org}`: `credits` is **omitted**. New `provider`: `"none" | "connected" |
  "needsReconnect"` (absent on an older edge). `available` is true when something is connected or
  a machine is left.
- `GET /cloud/{org}`, `GET /computers` and `GET /sandboxes` gain `use`: `CloudUse` with `running` and
  the optional `warning` (§5), and an optional `note`: a sentence saying that a connected provider
  stops every machine after a while, when an idle time is *never*, or deletes a stopped machine
  sooner than `deleteStoppedDays`. Every app shows it. An answer without `use` is an older edge, whose `limit` still counts.
- `GET /computers`: `limit` is 1000 (released apps hide Add at 0 or when full), `plan` is never sent, `machines` are the default connection's
  (`rate` always 1; released apps require it). Each computer gains `provider`, `screen` (bool) and
  `stoppedDiskDays` (absent = kept). `POST /computers` takes an optional `provider`.
- `GET /sandboxes`: `limit` is `maxRunning` or 1000, `sessionLimit` the same, `running` what that
  maximum counts, no `plan`; each sandbox gains `provider`.
- Nothing connected and no machine left: `/computers` and `/sandboxes` answer 503 `unavailable`,
  as an unconfigured server always did, so released apps hide Cloud. Newer apps read its extra
  field `reason: "provider_not_connected"`: a 503 without it is the edge in trouble, which says
  nothing about the providers. `available: true` is never paired with `limit: 0`.
- `GET /cloud/{org}` while Cloud is being turned off: `error` names the account whose machine is
  left, and the two ways out. `provider` is what a new chat or computer meets: the default for
  computers, or the one for sandboxes without it.
- `POST /device/{id}/nudge` for a sleeping session whose machine can't wake: the 402 below, or
  409 `agent_maximum` when the person's maximum is reached and every machine is busy. The nudge
  stays queued either way; at the maximum the edge wakes the session by itself once there is room,
  and until then the session's view carries `waiting`, the sentence for the person.
- `GET /billing` → `{"available": false}`. `GET /usage` → empty with `available: false`. Checkout
  and portal → 410 `gone`, “Halterio is free now. Cloud runs in your own provider account.”

New refusals, all **402** where they stop a create, a start or a wake (a 402 keeps a queued
message queued; a 403 drops it):

| Code | When |
| --- | --- |
| `provider_not_connected` | nothing connected for this use |
| `provider_needs_reconnect` | revoked, expired or rejected credential |
| `provider_refused` | the provider said no: billing, its plan, its limits. Its own words, and `billingUrl` |

Beside them, **409**: `not_supported` (the provider named in `POST /computers` can't run them),
`machine_unavailable` (its account has no machine of that size), `agent_maximum` (§5; released apps
know it as `sandbox_limit`, see below), and `port_fixed` (that provider opens only the ports declared at create).

`computer_limit`, `sandbox_session_limit` and `too_many_awake` are no longer sent. The maximum is sent
as `error: "sandbox_limit"` with `code: "agent_maximum"`, because released engines handle
`sandbox_limit` by name.

## 7. The provider seam

`edge/src/cloud/sandbox-provider.ts`. A provider is built per connection from a leased credential
(`providerWith(id, lease, env)`); nothing reads a global key except the legacy one. Differences are
capabilities, not `if (name === …)`:

- `supervisor`: `systemd`, or `none` (the installer starts the engine under its own restart loop,
  and every resume starts it again through `exec`).
- `linkBind`: `loopback`, or `all` where the provider's address reaches only 0.0.0.0. Direct Link
  authenticates every client (Noise), so the exposure is the same as its public URL.
- `ports`: `dynamic`, or `fixed` (declared at create; a sandbox then can't open another).
- `createEnv`: whether create takes env; else the script passes it on each `exec`.
- `ttlRequired`, `maxTtlSeconds`: per connection (a Boat trial needs 2 hours). A busy machine's
  timer is pushed out by the edge.
- `retentionDays`, `screen`, `gpu`, `resizeOnResume`, `signIns`, `sizes`.
- `pollSeconds`: how often it likes to be asked about one machine (absent: as often as needed).
- `usage` is gone.

Create must stay idempotent: an idempotency key where there is one, else a unique name derived
from it (`providerMachineName`: a long one is cut and ends in a hash of the whole key), where “name taken” means “get that one”. `lookup(key)` finds the machine of a create whose
answer was lost. `claim(id)` makes an adopted machine private to the person where a provider shares
it with an organization. A create or a `get` may say how long that one machine's stopped disk is
kept (`retentionDays`). `verify` may say whose login a credential is (`signIn`), so that the vault
doesn't revoke at the provider what another connection of the same login still uses. Every machine carries a Halterio label or name
prefix, and Halterio lists and touches only its own.

Base image: a Boat machine starts from the share code in `BOAT_BASE_SHARE` when it is set, and
from Boat's plain image plus the installer when it isn't, when Boat refuses the code, or when the
machine starts with the person's sign-ins (§3).

## 8. Live check, before a provider is offered in production

With a real account of that provider: connect; add a computer or sandbox; pair; run a turn or a
command with a non-zero exit; open a port; let it sit idle until it stops; start it (same address,
disk intact, engine back); disconnect refused while it exists; delete; nothing left at the
provider. Revoke the credential at the provider: Halterio says “Reconnect”.

## 9. Rollout

The website and the changelog say that Cloud works with Boat, by sign-in or key, in Settings →
Cloud. That must be true when people read it, so the website goes **last**. The old one still sells
plans whose checkout the new edge refuses: do steps 3 to 7 in one go.

1. **Boat's sign-in.** Register the OAuth app with the edge's callback and set
   `BOAT_OAUTH_CLIENT_ID` and `BOAT_OAUTH_CLIENT_SECRET` on the vault. Without them the site can't
   say "sign in to Boat", only "paste an API key".
2. **The live check of §8 for Boat, on staging**, which offers it. Staging's
   `CLOUD_RETURN_ORIGINS` lists the staging web app and `http://localhost:3000`. Nothing below
   happens before it has passed.
3. Cancel the live Stripe subscriptions and turn its webhook off.
4. **Vault, then edge**, with production's `CLOUD_PROVIDERS` still `""`: the machines there
   keep working, and nobody is offered a provider yet. Share the base image and set
   `BOAT_BASE_SHARE`.
5. Set `CLOUD_PROVIDERS` to `"boat"` and deploy the edge again. **From here on, never roll the edge
   back to a version older than 0.13.0**: that code looks for every machine on Halterio's own Boat
   account, takes the ones in people's accounts for deleted, and forgets them while they run and
   bill. To withdraw the offer, deploy the new code with `CLOUD_PROVIDERS` `""` and fix forward. The
   vault can't be rolled back past its v2 migration either.
6. **The desktop release** with the Cloud provider section. It deploys the **web app** as well; set
   `CLOUD_RETURN=1` on its service.
7. **The website**, once that release is out: the version it offers for download must have the
   section its text sends people to. Then the phone releases.
8. Each remaining person with a computer on Halterio's Boat account connects their own or deletes
   it; then delete `BOAT_API_KEY`.
