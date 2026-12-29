# Halterio Cloud

Status: the product and its pricing are superseded (2026-12-22) by
[cloud-providers.md](cloud-providers.md): Halterio is free, and Cloud runs in the person's own
account at a cloud provider they connect. Nothing is sold, so sections 1 and 4 are only a
record. The rest still holds and is kept up to date: repository environments and the base image
(section 5), how agents use machines (section 6), and sign-ins (section 7). Tasks **HC1–HC20**
are below and in [Phase 11 of the plan](../IMPLEMENTATION_PLAN.md#phase-11-halterio-cloud);
connecting a provider is
[Phase 17](../IMPLEMENTATION_PLAN.md#phase-17-bring-your-own-cloud).

How the first Cloud works is in [cloud-device.md](cloud-device.md).

## 1. Product

**Superseded by [cloud-providers.md](cloud-providers.md).** Until 2026-12-22 Halterio Cloud was a
paid subscription: agents ran on machines Halterio hosted at Boat, on an account of ours, and a
plan was a pool of machine hours. What a person gets is the same without the subscription:
agents that keep working when the laptop is closed, on machines in their own provider account.

One rule from then still holds: **Halterio never charges for AI usage.** Agents use the person's
own Claude or ChatGPT plan, or their own API key. Halterio doesn't pay for, resell or sit in the
middle of model calls.

## 2. What already exists

In use:

- Machines behind a provider-neutral `SandboxProvider` (`edge/src/cloud/`). It started with Boat
  alone; the other providers and what differs between them are in
  [cloud-providers.md §7](cloud-providers.md#7-the-provider-seam).
- Session lifecycle: provision, sleep, wake, delete.
- The credential vault (`edge/vault/`), GitHub App access and the runner trust boundary.
- Delegation: `create_chat { cloud: true }` gave a child agent its own machine. Replaced
  (HC11): it runs on the user's Cloud computer (section 6), as does a chat started with
  Cloud picked in the composer.

Removed on 2026-12-22 with the subscription: credits, metering and the reconciliation against
Boat's meter, Stripe (plans, checkout, the customer portal, the webhook and the catalog script).

Missing: per-repo environments (section 5).

## 3. Infrastructure

No server of ours runs machines: the Cloudflare edge is the control plane and the person's cloud
provider runs them. Which providers, and why the others were left out, is in
[cloud-providers.md §2](cloud-providers.md#2-providers).

A person who doesn't want a provider at all keeps the free option that was always there: any
Linux machine of their own, with Halterio installed and paired.

Idle stop matters more now that it is the person's bill: a machine waiting on a model costs the
same as a busy one, and the tail after each turn is the avoidable part.

## 4. Pricing

**Superseded.** There are no plans, prices, credits or trial. The plans sold until 2026-12-22 ($20,
$50 and $200 a month) and the reasoning behind them are in this file's history.

What was a plan's allowance is gone too: since 2026-12-23 Halterio sets no limit on how many
machines a person has or runs. It warns when many run, and the person may set the most their
agents run at once
([cloud-providers.md §5](cloud-providers.md#5-no-limits-a-warning-and-a-setting)). Sizes are the
ones the connected provider can make in that account.

## 5. Repository environments

A repository gets one **template**. A Cloud computer can start a project from it instead of
cloning and installing, and sandboxes could start warm from it too (section 6). Chats on one
Cloud computer share it, each in its own worktree; they can still collide on ports, and a
heavy run slows the others, which is what sandboxes are for: the run moves to a machine of
the session's own, the agent doesn't.

| Kept in | Contents | Why |
| --- | --- | --- |
| Repository snapshot | Clone, dependencies, build caches, the Halterio engine | Agents start ready, without a slow install |
| Added at each start | Env vars, GitHub token, other secrets | Never copied into a snapshot; a rotated secret applies on the next start |
| Run at each start | `git pull`, the repository's setup script | The snapshot can be a little old and still work |

- The provider already accepts a `from` snapshot per sandbox.
- Secrets live in our vault, not the provider's environments, so the provider stays
  replaceable. Machines at Boat keep `noEnv: true`
  (since 2026-12-23 not a person's Cloud computers: [cloud-providers.md §3](cloud-providers.md)).
- **AI logins never go in a snapshot.** Forks would share one refresh token, which is the
  race the vault exists to prevent.
- **Dev and staging secrets only.** Agents have full access to their machine, so a
  malicious repository or prompt injection can read every variable. Settings must say so next to the field.
- A template is saved in the person's own provider account, so its storage is on their bill. At
  Boat: 10 saved snapshots per $20 of its plan, then $0.056 a day each (about $1.70 a month).
  They don't expire. Boat's free trial can't save one.
- Templates are built on the base image below, so a template only adds the repository.

### Base image

Every Cloud machine at Boat (Cloud computers, templates, sandboxes) starts from one shared saved
snapshot, `halterio-base` (HC12), instead of installing Halterio at its first start.

**Shared since 2026-12-22.** The snapshot is on Halterio's own Boat account and the machines are on
other people's, so the edge starts them from the snapshot's **share code**, not its name:
`boat snapshot share halterio-base` prints it (`bsh_…`), and the edge's `BOAT_BASE_SHARE` holds
it. Saving the snapshot again under the same name keeps the code, so a release changes nothing
at the edge. A machine takes nothing of ours with it, because the image holds no sign-in and no
identity (the table below). Without `BOAT_BASE_SHARE`, or when Boat refuses the code, a machine
starts from Boat's plain image and runs the installer, which takes about a minute more. So does a
Cloud computer that starts with the person's sign-ins at Boat, which no machine made from this image
can get ([cloud-providers.md](cloud-providers.md) §3). The
other providers have no shared image: their machines always run the installer.

| In the image | Never in the image |
| --- | --- |
| Halterio's Linux release binary and its systemd unit, enabled but never started | A device id, Direct Link keys, pairings or an edge key: the engine makes its identity on a machine's first boot, so every machine has its own |
| Every supported harness at a pinned version: Claude Code, Codex, Cursor, Devin, Grok, Hermes, Pi, OpenCode, Antigravity (`HarnessId::ALL` minus the mock) | Any sign-in, AI or GitHub (above) |
| git, gh, build tools | Anything of a user |
| | Boat's own token for the builder: the build takes it off and saves nothing while it is there |

Boat's own image has harnesses behind lazy installers that start on first use
([cloud-computer.md](cloud-computer.md) section 4); the base image installs them for real so
nothing downloads while a person waits.

Each release rebuilds it, as a step of `scripts/publish-release.sh`: create a builder, install,
stop it, save it as `halterio-base` (saving under the same name replaces the old one, so
only one is ever kept), delete the builder. A machine is then `POST /sandboxes {from:
"<share code>", noEnv: true, …}`. Boat calls `from` "the same rules as forking", and its
`count` (up to 1,000) creates many machines from one saved snapshot in one request.

A machine made from an older image, or made before a release, moves to the latest release
at its next start, or when the person picks Update in Settings → Cloud (HC13,
[cloud-computer.md](cloud-computer.md) section 1, Updates).

**Tested on Boat's trial (2026-11-08).** The trial refuses saved snapshots
(`403 trial_saved_snapshots_not_allowed`), so the saved snapshot itself waits for the paid
account; `from` with a machine id or an unknown name answers `404 snapshot_not_found`, so it
takes saved-snapshot names (and share codes) only. Forks, the same mechanism, were tested
instead: a builder got a marker file, a config file and an apt package and was stopped;
two forks of it, the second made while the first was stopped, both had all three, the
second didn't see a file written on the first, and each had its own hostname and
`/etc/machine-id`. So one stopped disk seeds any number of machines.

| | Ready | First command answered |
| --- | --- | --- |
| Fresh machine | ~1 s | ~1 s, then ~8 min to build Halterio |
| Fork, 10 MB of changes | 2–3 s | 3.5 s |
| Fork, 2 GB of changes | 3 s | 3.4 s; all 2 GB read by 22 s, fully copied in by 26 s |

Files copy in lazily after a fork starts, so a large image costs a little speed for the first
half minute, not start time. Stopping the 2 GB machine took 42 s (7 s with 10 MB). A stopped
machine costs no machine time (the builder's meter stayed at 25 s while it sat stopped),
and a snapshot stores only what differs from Boat's own image. Each fork, like each create
and resume, counts as one start.

**Built and tested on the paid account (2026-11-09, HC12).** `scripts/build-base-image.sh`
builds it ([releasing.md](../guides/releasing.md#cloud-base-image)): a `default` builder
with `--no-env`, `scripts/base-image/provision.sh`, stop, save, delete, in about 200 s
(Hermes' install is half of it). On a machine, `/home/user` is 6.6 GB: Hermes 2.5 GB,
Halterio with the Antigravity archive 1.2 GB, the other harnesses most of the rest. A test
image built from 0.4.0 and two machines made `from` it with one `count: 2` request:

| | Machine A | Machine B |
| --- | --- | --- |
| `halterio.service` started (after the create request) | 3 s | 2 s |
| Engine answering (IPC up, identity made) | 17 s | 16 s |
| Engine restart once running | 1.1 s | |

A third machine, from a rebuild of the same image, was ready in 3 s and answered in 23 s,
and its engine listed all 9 harnesses installed.

- Each had its own `/etc/machine-id`, hostname, SSH host key, Boat token and Halterio
  device id; `~/.halterio` held only the release, the adapters and what the engine made at
  first boot. No credential files, no `gh` login, no git identity, no shell history, and
  `claude auth status` read `loggedIn: false`. All 9 harnesses at their pins.
- The first boot's extra ~12 s is the engine's first start on a lazily copied disk, not a
  wait in the image: a restart answers in about a second.
- On A, the edge's install command (`computerInstallCommand`) said `using
  /usr/local/bin/halterio`, took 0.5 s, and left the engine running (same PID, unit
  unchanged); Direct Link came up on 127.0.0.1:28655 and the edge's pair command opened an
  offer in 0.5 s. A second engine paired with it with every scope and connected, and a
  WebSocket handshake through Boat's public `wss://…-28655.on.boat.dev` URL reached A's
  listener (0.4.0 controllers can't dial a URL, so the full relay pairing waits for a
  0.5.0 image; the edge's earlier live test paired a 0.4.0 host through that URL).
- Boat recycles VMs: a machine's `/var/log/journal` can hold the journal of an earlier
  machine on the same VM (not ours, and not the builder's), including other sandboxes'
  command lines. Not raised with Boat yet.

The trial-time fallbacks (fork a stopped builder, or install at create) aren't needed.

## 6. Agents and machines

Agents use two kinds of Cloud machine, **always through Halterio, never over SSH.**

**Cloud computers** ([cloud-computer.md](cloud-computer.md)) are the person's
home in the cloud. They are Direct Link hosts, so agents reach them through Mesh:
`create_chat { device: "Cloud computer", prompt }` starts a chat on one, and
`send_message` gives work to a chat already there. `create_chat { cloud: true }` means the
same (HC11, done): run on the user's Cloud computer (the one named by `device`, else the
least busy, waking it through the edge if it's asleep), never create a machine. Parallel
children on one computer use `worktree: true`. The details are in cloud-computer.md
section 2. Only the person adds a Cloud computer.

### Sandboxes (replace agent machines)

**Agents control sandboxes instead of running inside them.** Decided 2026-12-08; design and
the apps' contract in [cloud-sandboxes.md](cloud-sandboxes.md) (HC15–HC20).

A **sandbox** is a short-lived Cloud machine of one session's own. It runs the Halterio
engine from the same base image as a Cloud computer, but no agent, no AI sign-in and no
credentials. The agent stays where it is (on the Cloud computer, or on the person's
computer), keeps editing its session's files with its own tools, and runs builds, tests and
servers in the sandbox with `sandbox_run`. Before each run the host syncs the session's files
there as a git snapshot; afterwards it brings the run's changes back as a patch. Ignored
files (build caches, `node_modules`) stay on the sandbox, so later builds are warm. A
session has one sandbox by default and may have several, by name, to split slow work;
each is made on its first run, stopped when idle, resized when a run needs more, deleted with
its session. How many run at once is up to the person: as many as the work asks for, or their
own maximum, where an idle one is stopped to make room and the edge refuses only when every
running one is busy. GPU is refused for now.

This solves what agent machines were for (eight Rust builds or two dev servers on one Cloud
computer) without a second agent, so it needs **no Claude token on a Cloud machine** and none
of the risks below that came with one.

**History.** Until 2026-11-10 HC8 was command-only helper machines (`create_machine` /
`machine_exec`). From then until 2026-12-08 it was **agent machines**: a child chat on a
machine of its own (`create_chat { cloud: true, machine: "own" }`), Claude Code on the plan
token (SI8), capped 2 / 4 / 8 by plan, its branch pushed and the machine deleted when the
chat ended. None of it was built. It depended on the plan token, which Anthropic hasn't
confirmed (HC1), and on every child signing in; sandboxes need neither.

What stays true from that plan:

- **A provider's start limits are per account.** At Boat every create, wake and resize is a
  start. `boat billing` on 2026-11-10:

  | Boat plan | Machines at once | Starts a day | Starts a minute |
  | --- | --- | --- | --- |
  | $20 | 100 | 200 | 12 |
  | $100 | 300 | 840 | 30 |
  | $500 | 1,000 | 1,680 | 65 |

  The account is now the person's own, so one person's agents no longer use up another's
  starts. When the provider refuses one, the person reads the provider's own words
  (`provider_refused`) and gets a link to its billing page. Which sizes an
  account may make depends on its plan at Boat too: on a new account `large` needs the $100 plan
  and `xlarge` the $250 one (read 2026-12-22).
- Sandboxes don't count as Cloud computers.
- **Network rules.** Boat now has per-sandbox network rules (`boat new --network`,
  `--inbound boat-only`). The edge doesn't use them yet; they are the next step for a
  sandbox's outbound traffic and for keeping its engine off the public URL
  ([cloud-sandboxes.md](cloud-sandboxes.md) §8).

### No SSH for agents

It would bypass the app:

- Commands wouldn't appear in the transcript, diffs or terminals. `cloud-device.md` rejects
  Boat's own agent API for the same reason.
- The idle check counts agent runs and requests through the relay, so a long SSH command
  doesn't count as activity and the machine can sleep underneath it.
- An agent would have to wake a sleeping machine itself.
- The agent would hold a key outside the runner trust boundary, which today limits a stolen
  machine credential to its own session.

SSH is still useful **for people**: `halterio ssh <session>` to open a machine in an editor,
on top of Boat's `POST /sandboxes/{id}/sshkey`.

## 7. Credentials

Proposed (2026-11-08): **the user signs in on the machine.** The full rules are in
[agent-sign-in.md](agent-sign-in.md) (tasks SI1–SI7), modelled on how T3 Code signs
agents in.

Anthropic's [terms](https://code.claude.com/docs/en/legal-and-compliance) allow a platform to
host the unmodified Claude Code with "an end user signing in to the unmodified Claude Code
binary with their own Claude subscription". They also say developers "may not collect,
store, or intermediate Claude.ai credentials or session tokens". So:

- **Claude.** A Cloud machine counts as "the environment's machine". Connect Claude runs
  `claude auth login` on it through the terminal Halterio already relays. The token stays
  on that machine's disk and only Claude Code uses it. One sign-in covers every agent on
  that machine, which favours a few long-lived machines per user over a fresh machine per chat. Proof of concept:
  [cloud-computer.md](cloud-computer.md).
- **Machines without a person behind them** (sandboxes, forks of a template) have nobody to
  sign them in. A sandbox needs no sign-in: it runs commands for an agent elsewhere and holds
  no credentials at all ([cloud-sandboxes.md](cloud-sandboxes.md) §8). Other such machines
  could run Claude Code on the user's plan token (next), or use an API key.
- **A Claude plan token** (decided 2026-11-09, SI8,
  [agent-sign-in.md §3.6](agent-sign-in.md#36-a-claude-plan-for-every-cloud-machine)): the
  person's own computer runs `claude setup-token`, the vault keeps the one-year token, and
  every Cloud machine without a sign-in of its own gives it to Claude Code. This is what
  lets Cloud machines without a sign-in run Claude Code on a plan. **Anthropic has not
  confirmed it** and their page reads against it (HC1); it ships as the owner's decision.
  The owner's decision, 2026-11-15: no Claude token on Halterio's servers, the plan token
  kept in the vault (SI8). Sandboxes (section 6, 2026-12-08) don't need it.
- **API keys** (the user's own) can stay in the vault and reach every Cloud machine.
- **The vault's sign-in paths are removed** (a Claude login with its refresh token, a
  ChatGPT `auth.json`; SI3, 0.5.0); what was stored is deleted. `cloud-device.md` and the vault's comments used
  to cite an "arrangement with Anthropic". No written confirmation is in this repository, so it
  never applied to Zobeli; the comments are gone.
- **Codex.** `codex login --device-auth` on the machine. OpenAI's
  [Sign in with ChatGPT](https://help.openai.com/en/articles/20001542) is the only route by
  which Halterio could keep a ChatGPT login for Cloud (SI6).

Cloudroom (`davidondrej/cloudroom`, read again at `2d0f828`) isn't a precedent, but SI8
follows its hosted Cloud: that refuses sign-in in the sandbox (`409
claude_auth_unsupported`), the user's computer runs `claude setup-token` in a hidden
pseudo-terminal, its website keeps the one-year token, and every sandbox receives it as
`CLAUDE_CODE_OAUTH_TOKEN` with `CLAUDE_CODE_SUBSCRIPTION_TYPE`. Its self-hosted core signs
in on the VM instead. Neither its repo nor its security page mentions an Anthropic
agreement. T3 Code hosts nothing, so it never
meets this case.

The new monthly API credits on Max, Ultra and Team plans don't help: Anthropic's
[docs](https://platform.claude.com/docs/en/about-claude/api-credits-for-subscribers) exclude
Claude Code from them.

Halterio runs Claude as `claude -p`. Anthropic [announced and paused](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan)
moving that off normal plan limits; on 2026-10-07 it still drew from them. If it changes,
subscriptions are worth less on Cloud and locally, which is the risk section 1 accepts.

## 8. Other risks

- **Lost work.** A provider may delete a stopped machine's disk (Boat: after 14 days), and the machine
  is gone with every session on it. Transcripts survive; unpushed work doesn't.
  `cloud-device.md` assumes the disk persists — and its one machine per session; here a
  Cloud computer is long-lived with many chats on it, and a sandbox holds nothing but a copy
  (the session's files stay with the agent), so the 14 days falls on a stopped Cloud
  computer. The edge says how long each provider keeps one (`stoppedDiskDays`).
- **Terms.** Hosting Claude Code requires accepting Anthropic's Commercial Terms, leaving the
  binary unmodified and keeping its sign-in methods. Say "runs Claude Code"; don't use the
  name or logo in product names.
- **Providers.** Boat's regions are EU only and Fly.io Sprites are in the US East only. Resale
  and people mining on free compute stopped being our risks with the subscription: every machine
  is made in the account of the person who uses it.

## 9. Tasks

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| HC1 | Confirm section 7 with Anthropic and OpenAI in writing (= SI7), the plan token (SI8) included: it shipped before the answer | S | — |
| HC2 | Closed 2026-12-22: resale, moot now that machines run in the person's own account. Boat answered the rest on 2026-11-08 (section 5, Base image): resumes and forks count as starts, a stopped machine costs no machine time, the trial can't save snapshots | — | — |
| HC3 | Removed 2026-12-22. Was credit grants and the Stripe catalog (done 2026-11-08) | — | — |
| HC4 | Done 2026-11-08 on the edge: Cloud computers, their limit and their sizes. The limits by plan became one set for everyone on 2026-12-22 and went on 2026-12-23 (section 4); repository template limits come with HC7 | S | — |
| HC5 | Push work to its session branch before sleep, and warn before the provider deletes a stopped disk (Boat: 14 days) | M | — |
| HC6 | Repository environments: settings, env vars and secrets in the vault, setup script, delivery at start | M | HC1 |
| HC7 | Per-repository templates: build, refresh and fork from a snapshot | L | HC6 |
| HC8 | Replaced by sandboxes (HC15–HC20, section 6, 2026-12-08). Was agent machines: a child chat on a Cloud machine of its own, on the plan token; never built | — | — |
| HC9 | `halterio ssh <session>` for people | S | HC12 |
| HC10 | Closed 2026-12-22: the paid launch is off. What is left before Cloud is offered on a provider is the live check in [cloud-providers.md §8](cloud-providers.md#8-live-check-before-a-provider-is-offered-in-production) | — | — |
| HC11 | Done 2026-11-09 (PR #167): `create_chat { cloud: true }` and the composer's Cloud row run on the user's Cloud computer: `device` or the least busy one, wake through the edge, `worktree` allowed, never a new machine | M | HC4 |
| HC12 | Base image (section 5): one saved snapshot `halterio-base` with the release binary and systemd unit installed but never started (identity made on first boot), every supported harness pinned, git, gh, build tools, no sign-ins; rebuilt by `publish-release.sh` (create builder, install, save, delete builder), one kept; Cloud computers, templates and sandboxes start `from` it. Since 2026-12-22 they start from its share code, with the installer as the fallback | M | — |
| HC13 | Done 2026-11-09: Cloud computers update their Halterio: the installer runs at start and on `POST …/{id}/update` (state `updating`), moves an image-made machine on too, never restarts a busy engine; the edge records the version, Settings → Cloud shows it and offers Update ([cloud-computer.md](cloud-computer.md) section 1) | S | HC12 |

Sandboxes (HC15–HC20, [cloud-sandboxes.md](cloud-sandboxes.md)) replace HC8; the plan's
table is in [IMPLEMENTATION_PLAN.md](../IMPLEMENTATION_PLAN.md). They work from the base
image alone; HC6, HC7 and HC9 can follow.

## 10. Sources

Read on 2026-10-30: [boat](https://boat.dev/), [Boat pricing](https://docs.boat.dev/pricing.md),
[Boat limits](https://docs.boat.dev/limits.md), [Boat environments](https://docs.boat.dev/environments.md),
[Boat API](https://docs.boat.dev/api/v1.md) and [Cloudroom](https://github.com/davidondrej/cloudroom).
