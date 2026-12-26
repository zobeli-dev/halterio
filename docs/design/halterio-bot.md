# Halterio bot

Status: analysis and proposal (2026-11-14), revised 2026-12-17 (section 0). Built:
the webhook slice (end of section 9), Linear and GitHub (section 11), and the pull request
with its review (section 12). The bot's intake is off in production. The idea
is [DAN-98](https://linear.app/daniels-dev/issue/DAN-98) ("a bot connected to Slack and
GitHub that opens and fixes pull requests on a Cloud computer"). Tasks are in section 9
(**HB1–HB10** since the revision). Product facts about other tools were read on 2026-11-14
and 2026-12-17 and move often.

## 0. Revision, 2026-12-17

What changed since the first analysis, and what it changes in the plan:

1. **Anthropic has no Slack bot for individual plans.** Claude Code in Slack is retired.
   Its successor, Claude Tag, is for Team and Enterprise plans only and "isn't available
   on individual plans (Free, Pro, Max, or Ultra)". Anthropic sends Pro, Max and Ultra
   users to cloud sessions instead ([slack](https://code.claude.com/docs/en/slack.md),
   [Claude Tag](https://claude.com/docs/claude-tag/overview)). Codex in Slack works only
   with a published, workspace-shared environment ("Personal Cloud environments aren't
   included"). Linear's own agent needs an API key, "not a ChatGPT or Claude subscription".
   **A personal bot that runs on the person's own plan, on the person's own computer, is
   the gap Halterio can fill.** Section 4's proposal stands, and now it's also the pitch.
2. **The terms back the personal bot and argue against the stored plan token.** Anthropic
   allows "an end user signing in to the unmodified Claude Code binary with their own
   Claude subscription, including where a platform hosts Claude Code", and forbids
   developers to "collect, store, or intermediate Claude.ai credentials or session
   tokens" ([legal](https://code.claude.com/docs/en/legal-and-compliance.md)). OpenAI's
   Sign in with ChatGPT terms (2026-11-04) forbid "using one user's subscription to fulfill
   another user's requests", and require "express consent before background use"
   ([terms](https://openai.com/policies/sign-in-with-chatgpt-terms/)). So a bot task runs
   only on a computer where the sender signed in through the provider's own flow, never
   on a machine that got its access from the stored plan token (agent-sign-in.md §3.6).
   Saving a "Tasks from …" automation is the express consent.
3. **Halterio Cloud hasn't launched** (HC10 and HC1 are open). A bot that runs only on a
   Cloud computer would wait for the launch. **New in this revision: a task may also go to
   the person's own computer when it is online, over the account relay (section 5.8).**
   The bot then works for every signed-in person on the day it ships, and Cloud adds
   "with nothing of mine online".
4. **Linear is a better first surface than Slack** (section 5.9). Linear has an agent API
   that fits Halterio's sessions almost one to one: delegation, agent sessions, and
   thought / action / elicitation / response activities. We already use Linear for our
   own issues, and the engine already has a Linear OAuth app and a Linear trigger. Slack
   needs a Marketplace review before it can be distributed at scale, and an unlisted app
   may read thread history only once a minute.
5. **The webhook slice is built** (H15, merged in #384): `Trigger::Webhook` on an
   automation, `halterio automations deliver`, and the edge's `POST /hooks/{hookId}`
   behind `HOOKS_INTAKE`. The bot's intake (HB1) generalizes it and doesn't start over.

New order (section 8): turn on the webhook intake, build tasks with replies in the thread,
deliver to home computers, then add Linear, GitHub mentions and Slack, in that order.

## 1. The idea

A person writes "@Halterio fix the flaky login test" in Slack, in Microsoft Teams, on a
GitHub issue, or in a box on app.halterio.com. Their Cloud computer starts, an agent does
the work in a worktree, and the answer comes back where the request was made, usually with
a pull request. Nothing of theirs has to be online: no laptop, no phone, no open tab.

## 2. What other products do

| Product | How a task starts | What we take |
| --- | --- | --- |
| [Cursor](https://cursor.com/docs/slack) | `@Cursor` in Slack. It reads the whole thread, picks the repository from the message, the channel's defaults or recent work, and replies with a pull request. Every top-level mention is a new agent. | Thread as context. Channel defaults for the repository. One agent per thread. |
| [Devin](https://docs.devin.ai/integrations/slack) | `@Devin` in Slack or [Teams](https://docs.devin.ai/integrations/microsoft-teams). It answers in the thread with updates and questions. In Teams every user links their own identity first. `mute` stops it reading a thread. | Questions asked in the thread. Each person links their own account. A way to mute. |
| [OpenComputer](https://github.com/diggerhq/opencomputer) | `@Computer` in Slack. Apache 2.0, "an open-source alternative to Devin". Slack events land on Cloudflare Workers and Durable Objects; a VM that only dials out runs Claude Code, Codex or OpenCode, one session per thread, in rootless Podman; the result is a pull request. Hosted plans are free, $300 and $3,000 a month. | The same shape as our edge and Cloud computer, so the design is proven. The price shows what teams pay. |

All three are **team** products. Anyone in the channel may tag the bot, and the work is
billed to the team and runs on the vendor's model account. That is the main difference
from Halterio (section 4).

**As of 2026-12-17.** Read from each vendor's pages on that day. Where a row says
"unverified", it comes from search results only.

| Product | Start | Runs on | Whose plan | Worth taking |
| --- | --- | --- | --- | --- |
| Claude Tag (Anthropic) | `@Claude` in Slack | A throwaway sandbox; code through the Claude GitHub App | Team and Enterprise only. Channel work is billed to the organization; a direct message runs on the sender's account | The admin picks connectors per channel; a member's own connectors are used only for that member's requests |
| Claude Code cloud scheduled tasks (Anthropic) | A schedule, a GitHub event (no comment events), or `POST …/routines/{id}/fire` with text | Anthropic's cloud | The person's own plan | Text sent with `fire` is marked untrusted unless the saved prompt opts in, the same rule as our automations |
| Claude Code GitHub Actions | `@claude` in comments | The repository's Actions runner | API key, or a `setup-token` that is "tied to the subscription of the person who ran" it | Only people with write access trigger it; bots are ignored |
| ChatGPT / Codex in Slack | `@ChatGPT` with Cloud delegation on | A Codex cloud task | "Using your account"; needs a shared environment | The same thread **and the same account** continue the task; approvals come as private cards |
| Grok Build (Cursor until 2026-11-30, unverified) | `@Build` in Slack or Teams, `@cursor` on GitHub, Linear, Jira | Cloud VM or a self-hosted pool | A team service account, but each message is billed to its sender and uses the sender's connections | Choosing the repository: the message, then recent work, routing rules, the channel default, the global default. Several people can steer one agent (2026-12-07) |
| GitHub Copilot cloud agent | `@GitHub` in Slack or Teams, or assign an issue | GitHub's sandbox or Actions | AI credits by token | A Slack "code channel" for each task |
| Devin | `@Devin` | Devin's VM | Each person links once, matched by email | `mute`, `!new`; the thread and the web app stay in sync |
| Linear Agent | Delegate an issue, or a comment, Slack, GitHub or a webhook | Linear's sandbox | Linear credits, or your own API key, "not a ChatGPT or Claude subscription" | Live diffs inside the issue |
| Google Jules | Closes 2026-12-31 | | | |

## 3. What Halterio already has

There was no bot document before this one. These parts exist:

| Part | Where | Use for a bot |
| --- | --- | --- |
| Edge on Workers and Durable Objects | `edge/src`, `CloudAccount` per user | Receives the message, as OpenComputer's does. |
| A Cloud computer per person, in their own cloud provider account, started and stopped by the edge | [cloud-computer.md](cloud-computer.md), `edge/src/cloud/cloud-account.ts` | Where the work runs, with the person's sign-ins and clones already there. |
| The edge runs commands on a computer (`provider.exec`: installer, `halterio idle --json`, pairing) | `edge/src/cloud/workflows.ts` | Hands a task to the engine with nothing online. |
| The edge wakes a stopped computer for a scheduled automation (`wakeAt`) | [automations.md §12](automations.md#12-on-a-cloud-computer) | The same wake, for a message instead of a time. |
| Automations: a run in a worktree, permissions fixed when saved, event text marked as data (`<automation-event>`), queue, rate limit, history, inbox | [automations.md](automations.md) | A bot task is an automation run whose trigger is a message. |
| `halterio automations run <id> --text …` over the engine's IPC | `apps/halterio/src/automations_cli.rs` | The existing way to fire a run from outside. |
| The computer's vault identity (an Ed25519 key the edge enrolled) | `crates/engine/src/computer_vault.rs` | Lets the engine call the edge back with the result. |
| The Halterio GitHub App, `halterio[bot]` commit credit, pull requests linked to sessions | [cloud-device.md](cloud-device.md), PR #185 | Pull requests, and later GitHub mentions. |
| Slack as a *tool* of an automation (an MCP server the agent may post through) | `crates/mcp/src/proxy.rs` | Outbound only. Not a trigger. |
| Added by 2026-12-17: the webhook trigger and the edge intake (H15, #384) | `crates/engine/src/automations/webhook.rs`, `edge/src/cloud/hooks.ts`, `hook-routes.ts` | HB1's first adapter, built and off (end of section 9) |
| The Linear trigger (polls every 2 minutes) and Halterio's public Linear OAuth app | `crates/engine/src/automations/linear.rs`, `linear_oauth.rs` | The Linear surface (section 5.9) needs the same app installed with `actor=app` |
| The device directory, Direct Link inside the relay, signed rows (#398–#410) | [one-connection-model.md](one-connection-model.md) | Delivering to a home computer (section 5.8) |
| Hive bugs can be reached from outside (H15) | [hive.md §5](hive.md) | Later: "@Halterio ask the release bug …" messages a bug instead of starting a run |
| An approval card on phones, web and desktop (#424, merged; a demo with no push yet) | [mobile-app.md](mobile-app.md) | "Confirm on your phone" before a task runs on a home computer |

Three earlier decisions touch this, and a bot changes two of them:

- Automations v1 excluded inbound webhooks and Slack triggers, and its safety section says
  "no new network surface" ([automations.md §3, §5](automations.md#3-goals-and-non-goals)).
  That holds for the engine. A bot puts the new surface on the edge, which is already
  public, and the engine still opens no port.
- T12, "Webhook trigger for automations", is planned and not started
  ([inbox.md §3](inbox.md#3-the-other-ideas)). A bot needs exactly that first.
- The web app can start a Cloud session only through a computer that is online. Doing it
  with nothing online is WA8 (the browser as a Direct Link controller), still open because
  it gives a browser every scope ([web-app.md §6](web-app.md#6-security)). A bot needs
  another way in, and the web app can use it too (section 5.5).

## 4. The main question: whose bot?

Halterio Cloud is personal. One person's computer in their own cloud provider account
([cloud-providers.md](cloud-providers.md)), and their own Claude or ChatGPT plan. A team bot in
the Cursor sense would run a colleague's request on the owner's Claude plan and the owner's
machine bill.
That is account sharing, and the plan token is already an unconfirmed exception
([agent-sign-in.md §3.6](agent-sign-in.md#36-a-claude-plan-for-every-cloud-machine)).

**Proposal: the bot is personal.** A message runs on the Cloud computer of the person who
wrote it, with their sign-ins, and only if they linked their chat identity to their
Halterio account. In a shared channel each colleague who has a Cloud computer can tag the bot and
each one's work runs on their own computer. Anyone else gets a private note saying how to
link an account. This is Devin's rule for Teams, and it needs no team accounts.

A real team bot (one shared computer, the team's API keys, one bill) needs team accounts,
which are a non-goal today, and a company that can sign contracts, which Zobeli isn't yet.
It is the last task, not the first.

What this means for the pitch: for a person working alone, Slack is one more place to
start work that the phone apps already cover. The bot is worth more as groundwork (the
edge can start a task with nothing online) and as the first step to teams than as a
feature on its own. GitHub mentions may be worth more to the people we have now than
Slack, and Teams the least.

## 5. Design

```
Slack · Teams · GitHub · webhook URL · app.halterio.com
      │ signed HTTPS
      ▼
edge: adapter ──▶ intake (CloudAccount): who, which automation, dedupe, queue
      │ Start or wake the computer (the checks Start does)
      │ provider.exec: halterio bot deliver <task id>      (an id, never the text)
      ▼
Cloud computer: the engine fetches the task, fires the automation, the agent works
      │ POST /bot/tasks/{id}/events   (the computer's vault identity)
      ▼
edge: adapter posts in the thread · the task record feeds the web app
```

### 5.1 Intake on the edge

One internal API for every source, `POST /cloud/{org}/tasks {automation, text, context,
replyTo, conversation}`. Adapters turn a Slack event, a Teams activity, a GitHub comment or
a plain webhook into it.

- **Answer fast.** Slack wants a reply within 3 seconds and sends the event again when it
  doesn't get one. The adapter checks the signature, records the event id and answers; the
  work happens afterwards in the Durable Object. A repeated event id is dropped.
- **The text never reaches a shell.** The edge runs `halterio bot deliver <task id>` and
  the engine fetches the task body over HTTPS with a token made from its vault identity
  (a new scope, `bot`, that can read its own tasks and post their events, nothing else).
- **Queue.** A task waits while the computer starts. A refusal (no cloud
  provider connected, or the provider said no) is the answer in the thread, in the edge's own
  words.
- **Retention.** The edge keeps a task's text and result for a short time (proposal: 30
  days) so the web app can list it, then deletes them.

### 5.2 A bot task is an automation run

The engine gets a new trigger, `Trigger::Message` (this is T12, with a wider name), and
nothing else about a run changes: worktree, saved permissions, queue, rate limit, history,
inbox, quiet runs.

- **The saved prompt decides.** Automations treat event text as data "unless the saved
  prompt says to act on it". A template, "Tasks from Slack", has a prompt that says so:
  do what the message asks, in this project, and open a pull request. The person saves
  it once and that save is the approval for unattended permissions, as for every
  automation.
- **Which repository.** An automation has one project. A Slack channel is mapped to an
  automation, and a direct message uses the person's default or a name in the message
  (`@Halterio in halterio-site: …`). When neither says, the bot asks, with buttons.
- **A thread is one session.** The event carries a conversation key (workspace, channel,
  thread). The first message makes a run. A later message with the same key is sent to
  that run's session as a follow-up, as `send_message` would, and is not a new run.
- **Questions.** When the agent asks, the question is posted in the thread and the reply
  is the answer. A secret request is never answered in chat: the bot says to open the
  session in Halterio ([secret-requests.md](secret-requests.md)).
- **Pushes.** The existing rule holds: an agent's push never lands on the default branch.

### 5.3 Answers

The engine posts three kinds of event to the edge: started (with a link to the session),
question, and finished (the agent's summary and the pull request). The adapter writes them
in the thread. No token-by-token stream: Slack limits edits, and a thread full of tool
calls is noise. Progress is one message that is edited a few times.

The link opens the session in the desktop app, the phone apps or the web app, where the
person can take over, look at the diff or watch the Cloud screen. No other bot has that.

### 5.4 Slack

- One Slack app owned by Halterio, installed with an OAuth link ("Add to Slack"). Slack
  allows public distribution without a Marketplace listing, so no review is needed to
  start. A workspace may still require its admin's approval.
- Events: a mention in a channel and a direct message. Scopes to start with:
  `app_mentions:read`, `chat:write`, `im:history`, `commands`. Reading a thread for
  context needs `channels:history` and `groups:history`, so it is a later step that
  people opt in to.
- **Linking.** `/halterio link` answers with a one-time link to app.halterio.com. After
  sign-in the edge stores (workspace, Slack user) → account. `/halterio unlink` removes it.
- The workspace's bot token is sealed at the edge like the vault's secrets. It never
  reaches a Cloud computer, so an agent can't post as the bot anywhere else.
- Socket Mode (the engine dials Slack, no public endpoint) was considered and dropped: a
  sleeping Cloud computer can't hold a socket, and every person would have to make their
  own Slack app.
- **Added 2026-12-17.** Distributing an app commercially at scale needs Slack Marketplace
  review. An unlisted commercial app may call `conversations.history` only once a minute,
  so thread context (above) waits for the listing. Agent features exist: `assistant:write`,
  status, and streaming with `chat.startStream`, at most 10 minutes per stream. For long
  work, one plan message edited with `chat.update` (Tier 3) is still the right shape.
  Slack Code's per-task "code channels" are for listed, supported agents only, so they're
  out of reach until we're listed. Slack's 3-second answer and its retries are as above;
  if more than 95% of deliveries fail within an hour, Slack turns events off.

### 5.5 Web app

A **Tasks** box on app.halterio.com: pick a repository, write the request, send. It calls
the same intake, so it works with no computer online and without the all-scope pairing
WA8 needs. The Tasks list shows each task's state, summary and pull request from the
edge's record. Reading the full transcript still needs a link to the computer (a home
engine online, or WA8), and the page says so.

### 5.6 GitHub

`@halterio` in an issue or pull request comment, through the GitHub App we already have
(it would need a webhook URL and the comment events). The repository is known, the author
is known (`authorAssociation`, the filter PR triggers already use), and the answer is a
comment and a pull request. No linking page: the vault already holds the person's GitHub
sign-in, so the edge needs only an index from the GitHub user to the account.

### 5.7 Teams

Last. A Teams bot needs an Azure Bot registration, an Entra ID app, a check of the Bot
Framework's signed tokens on every activity, a stored conversation reference to post
later, and an app package that each tenant's admin uploads or that we publish through
Partner Center. To check before any work: whether publishing needs a registered company
(the Azure signing attempt failed on that, PR #212). Build it when a paying customer asks.

### 5.8 Home computers (added 2026-12-17)

The person picks the computer that takes their tasks, in Settings → Integrations: a Cloud
computer, a home computer, or "my Cloud computer when my home computer is offline". The
intake (5.1) is the same. Only the hand-over differs:

| Target | Hand-over | When it is offline |
| --- | --- | --- |
| Cloud computer | `provider.exec` as built (`halterio automations deliver`) | The edge starts it, if its cloud provider accepts it (no daily limit since 2026-12-25) |
| Home computer | A `task` frame through the account relay to the engine's connection; the engine fetches the body over HTTPS, as in 5.1 | The task waits (proposal: up to 1 hour), then falls back to the Cloud computer if one is set, otherwise the thread is told "your computer is offline" |

The edge must not be able to control computers (goal 3 in
[one-connection-model.md](one-connection-model.md)), and this hand-over keeps that rule.
A `task` frame isn't an RPC. It can only fire an automation that the person saved on that
computer with a message trigger, with the permissions saved in it. It can't pick a
project, a model, a command or a permission. The computer accepts tasks only after a
switch on that computer, "Take tasks from Slack, Linear and GitHub", which is off by
default. Optionally, it shows the approval card on the person's phone before it runs
("Confirm before running").

What a hijacked edge can still do: send any text to an automation whose saved prompt says
"do what the message asks". That's prompt injection with the computer's sign-ins, bounded
by the saved permissions. Slack, Linear and GitHub sign their requests with Halterio's
app-wide secrets, which can't be handed to each engine, so the engine can't check that a
message really came from Slack. On a Cloud computer this is nothing new, since the edge
already runs commands there. On a home computer it's a new trust the person grants, which
is why it's off until they turn it on.

### 5.9 Linear (added 2026-12-17)

Linear's agent API ([agents](https://linear.app/developers/agents),
[interaction](https://linear.app/developers/agent-interaction)) maps onto a Halterio
session:

| Linear | Halterio |
| --- | --- |
| Install with `actor=app`, scopes `app:assignable`, `app:mentionable`, by a workspace admin | Settings → Integrations → Linear: "Add Halterio to your workspace". A new OAuth client, because the engine's existing one is PKCE and per device |
| Delegate an issue to Halterio, or `@Halterio` in a comment: an `AgentSessionEvent` webhook (`created`) | A task. The issue is the context and the comment is the request |
| A `prompted` webhook (a follow-up in the same session) | A follow-up in the same Halterio session, keyed by the agent session id |
| Answer the webhook within 5 s, send a first activity within 10 s | The edge acknowledges and posts a `thought` ("Starting your computer…") itself, before the computer is up |
| `action` activities, `plan` | Progress: a few tool groups and the plan, never every tool call |
| `elicitation`, state `awaitingInput` | An agent question; the reply in Linear is the answer (secrets excepted, 5.2) |
| `response` plus `externalUrls` | The summary, the pull request, and a link that opens the session in Halterio |
| `issueRepositorySuggestions` | Choosing the project when a team isn't mapped to one |

Who: the Linear user who delegated or wrote the comment must be linked to a Halterio
account, by an OAuth sign-in the first time, then by the index (workspace, Linear user) →
account. Someone who isn't linked gets an `error` activity that says how to link. In a
shared workspace, each linked person's tasks run on their own computer (section 4). An
installed agent isn't a billable Linear seat. Listing it for other workspaces needs
Linear's integration directory review. Our own workspace works without it.

## 6. Safety

| Risk | Answer |
| --- | --- |
| A stranger starts work on someone's computer | Only a linked identity starts a run. Requests are signed by Slack, Microsoft or GitHub and checked at the edge. GitHub keeps the `OWNER / MEMBER / COLLABORATOR` filter. |
| Prompt injection from the thread, an issue or a linked page | Only the linked person's own message is the request. Everything else (other people's messages, issue bodies) goes in as quoted data with its author. This lowers the risk and doesn't remove it: the agent runs with the computer's sign-ins. So bot runs keep the automation's saved permissions and never get more. |
| The bot token leaks | Kept sealed at the edge only. The computer posts events to the edge, not to Slack. |
| Loops and floods | Automations' rate limit and queue, the pause after repeated failures, one run per thread, and the bot ignores its own and other bots' messages. |
| Cost surprise | Each wake runs the computer for at least the 30-minute idle window, which the person's provider bills (about $0.02 for Boat's `default`). The first answer in a thread says the computer was started. |
| Private code in chat | The bot posts the agent's summary and links, never diffs or file contents. Slack and Teams are third parties: the privacy page and the Slack app's listing must say what is sent. |
| Account sharing | Section 4: work runs on the sender's own computer and plan. |
| A hijacked edge reaches home computers (HB8) | A `task` frame can only fire an automation the person saved with a message trigger, on a computer where they turned tasks on, with the saved permissions, and optionally after they confirm on their phone (section 5.8). |

## 7. Cost

- Slack and GitHub cost nothing. The edge's share is a few requests and Durable Object
  writes per task.
- Compute is on the person's own provider bill, as for everything in Cloud
  ([cloud-providers.md](cloud-providers.md)). A bot makes computers wake more often for short
  jobs. A bot task has no daily start limit (2026-12-25); an outside call, which anyone with the URL can
  make, keeps its 12.
- Sandboxes could run a bot task's builds and tests in parallel, as many as
  the person lets agents run (they replaced agent machines, HC8, on 2026-12-08; see
  [cloud-sandboxes.md](cloud-sandboxes.md)).

## 8. Recommendation

Revised 2026-12-17. Build it in this order, and stop after any step:

1. **Turn on the webhook intake (HB0).** Already built. Answer the six questions at the
   end of section 9, add Cloudflare rate limiting on `/hooks/*`, deploy it on staging,
   and show **Copy URL** on a Cloud computer's webhook automation. Useful alone: a URL
   that wakes a Cloud computer and runs an automation.
2. **Tasks and answers (HB1–HB2).** A task record with a conversation key and a reply
   target. Follow-ups go to the same session. The engine reports started, question and
   finished back to the edge. This is what turns a webhook into a bot.
3. **Home computers (HB8).** Delivery over the relay, off by default. It makes the bot
   usable before Cloud launches.
4. **Linear (HB9).** The first surface: we use it every day, its agent API matches our
   sessions, and nobody else runs a Linear agent on the person's own Claude or ChatGPT
   plan.
5. **GitHub mentions (HB5)**, then **Slack, personal (HB3)**. Slack is the most visible
   surface, but distributing it needs a Marketplace listing.
6. **Web Tasks (HB4)** when Cloud launches. **Teams (HB6)** and **a team bot (HB7)** only
   with demand, and HB7 only with team accounts and a company.

Not recommended: starting with Teams, starting with a team bot, a bot service outside the
edge (a second place that holds tokens and can start machines), or running bot tasks on a
machine that got its Claude access from the stored plan token (section 0, point 2).

## 9. Tasks

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| HB1 | Edge intake: task record, dedupe, queue, start or wake, `halterio bot deliver`, the `bot` token scope, events back, retention; a signed webhook URL as the first adapter | L | HC11 |
| HB2 | Engine: `Trigger::Message` (T12), conversation key (a thread is one session), task fetch, events to the edge; "Tasks from …" templates; the Automations page shows the trigger and its URL | M | HB1 |
| HB3 | Slack app: install, linking, mention and direct message, channel → automation, answers in the thread, questions, `mute`; Settings → Integrations | M | HB2 |
| HB4 | Web app: Tasks box and list with nothing online | M | HB1 |
| HB5 | GitHub: `@halterio` in issue and pull request comments through the GitHub App | M | HB2 |
| HB6 | Teams adapter | L | HB3 |
| HB7 | Team bot: shared computer, team keys, one team account at the provider | XL | team accounts |
| HB0 | Turn on the webhook intake: the six answers below, `/hooks/*` rate limiting, staging deploy, **Copy URL** on the webhook row, then production (added 2026-12-17) | S | — |
| HB8 | Home computers: the person's choice of computer, a `task` frame over the relay, the per-computer switch (off by default), optional phone confirmation, the offline wait and Cloud fallback (section 5.8) | M | HB2 |
| HB9 | Linear agent: an OAuth client with `actor=app`, an agent-session webhook route on the edge, linking, team → project, activities (thought, action, elicitation, response with `externalUrls`), `prompted` follow-ups (section 5.9) | M | HB2 |
| HB10 | Settings → Integrations on desktop and web: linked accounts, which computer takes tasks, channel / team / repository → automation, the list of recent tasks | M | HB2 |

**HB2, partly built (H15, 2026-11-24).** The local receive exists: a webhook trigger on
an automation (`Trigger::Webhook`), delivered on the automation's computer with
`halterio automations deliver <hook id>` (`DeliverAutomationWebhook`, local only), with
an optional signing key (GitHub's `X-Hub-Signature-256` format), dedupe, "own actions
don't trigger", and a list of the calls received; an automation that messages a bug
makes it "reach a bug from outside" (docs/design/hive.md §5). Not built: the edge intake
(HB1, which would run that command on the computer), the conversation key, task fetch
and events back, and every adapter (Slack, GitHub mentions, Teams). The details are in
automations.md §11, "Webhook trigger".

**HB1, the webhook slice, written and not deployed (H15, 2026-11-24).** The edge can take
a call to a Cloud computer's webhook and hand it to the computer with nothing of the
person's online. It is **off** unless the Worker's `HOOKS_INTAKE` variable is `on`; off,
every route below answers 404. No deployment sets it, and nothing was deployed.

- `POST /hooks/{hookId}` (no bearer; anyone with the URL). The hook id is the engine's
  (`whk_` + 32 hex). The body is capped at 256 KiB before it is read whole, the engine's
  own cap. CloudIndex maps the hook id to its account; the
  account's CloudAccount keeps the call in its SQLite and answers 202. A retried
  `X-GitHub-Delivery` / `X-Halterio-Delivery` is answered 200 and kept once, unless that
  call failed: then the redelivery is taken as a new call (GitHub's **Redeliver** after a
  fix). At most 20 calls wait per account (429 after that).
- **Hand-over.** On the account's alarm the edge runs, through `provider.exec`, exactly
  what a person would run on the computer: `halterio automations deliver <hookId>
  --body-file <file> --header '…'` (`DeliverAutomationWebhook`, local only, unchanged).
  The body travels as base64 pieces (48 KiB per command) into a private temporary folder
  and is decoded there, so no byte of it is read by a shell; header values are single
  quoted. Only the headers a run may see and the two signature headers go; never
  `Authorization` or a cookie. The CLI's verdict ("Ran: …", "Refused: …", "Ignored: …",
  "Skipped: …") is final, and only "Ran" and "Already received" close the call as delivered
  (a skipped one is failed, so the sender's redelivery is taken again); a computer that doesn't answer is tried again (30 s, 2, 10, 30, 60 min; 8 tries).
  When the computer says no automation has that webhook (it was deleted, or saved without
  it, and the engine never gives that hook id out again), the edge forgets the webhook too,
  closing what else waits for it: the next call is 404 and the URL starts nothing.
  The body and headers are deleted as soon as the computer has the call. A call without a
  usable delivery id goes with `X-Halterio-Delivery: <call id>`, so every retry of one
  hand-over is one event to the engine (otherwise an unsigned call is one event per body
  and minute, and a retry after a lost reply would run twice).
- **Turning the switch off** stops more than the routes: the next alarm closes every
  waiting call as failed ("Outside calls were switched off"), drops its body and starts
  no computer. Turning Cloud off keeps waiting calls going (their computer and webhook
  stay).
- **The edge never holds the signing key.** `X-Hub-Signature-256` and
  `X-Halterio-Signature-256` reach the engine with the exact bytes they signed; the
  engine checks them. So the edge can't tell a forged call from a real one: anyone with
  the URL can make it keep a body and start the computer, within the limits below.
- **A stopped computer** is started first, with the checks Settings → Cloud's Start has
  (the cloud provider is connected and accepts it), at most 12 times a day per account; the ledger says
  "wake: webhook". One that can't be started refuses the call (503) and keeps nothing.
- **Registration** (the person, signed in): `PUT` / `DELETE
  /cloud/{org}/computers/{id}/hooks/{hookId}` and `GET /cloud/{org}/hooks` (webhooks with
  their URL, and the last 50 calls without bodies). A hook id belongs to one account
  (409 for another). No app calls these yet: the webhook row on a Cloud computer's
  automation would `PUT` and show the URL with **Copy URL** once the switch is on.
- Code: `edge/src/cloud/hooks.ts` (limits, header filter, commands, how output is read,
  tables), `edge/src/cloud/hook-routes.ts`, a block in `cloud-account.ts` ("outside calls"),
  three methods in `cloud-index.ts`. Tests: `src/cloud/hooks.test.ts`,
  `test/unit/hooks-script.test.ts` (the commands under a real `sh`),
  `test/workerd/hooks.workerd.test.ts`.

To confirm before any deploy (each built with the brief's proposed default):

1. **Retention.** A body is kept until the computer has it, at most 30 days; a call's
   record (time, size, event, outcome; never the body) is kept 30 days after it ends:
   the list stops showing it then, and the account's alarm deletes it. Bodies are
   outside text on Cloudflare: the privacy page must say so.
2. **What a wake may cost.** A call may start a stopped Cloud computer, which the
   person's provider bills for at least the idle window (30 minutes), up to 12 starts a day per
   account (6 hours of machine time). The person-stopped rule of scheduled automations doesn't apply: a
   computer the person stopped is started for a call.
3. **Signed out.** "Outside events pause" is read as: an account that can't use Cloud
   gets 503 "paused" and nothing is kept, so the sender's own retries are the queue. A
   deleted computer drops its webhooks; turning Cloud off doesn't remove them.
4. **An unauthenticated public route** that can start a machine the person pays for: the limits above
   are the only guard until the edge can check a signature, which would mean holding the
   key (the brief says it never does). Cloudflare rate limiting on `/hooks/*` is worth
   adding at deploy.
5. **Whether `provider.exec` takes a 48 KiB command.** The Boat fake does; the live Boat
   API was not tried.
6. **Hook ids are first come.** A signed-in person who learns another's hook id before it
   is registered could register it to their own computer (calls then go there, not to
   the owner's). The id is random and only appears in the URL after registration.

## 10. Open questions

1. Personal first, as section 4 proposes, or wait until a team product exists?
2. Is a bot task an automation (section 5.2), or its own thing with its own settings? The
   proposal reuses automations so permissions and safety are decided once.
3. Thread context: off until asked for, or on from the start as Cursor does?
4. Does a first message with no saved "Tasks from Slack" automation refuse, or offer to
   make one with safe defaults?
5. Should a bot task prefer an agent machine (HC8) so the main computer stays free?
   (Agent machines were replaced by sandboxes on 2026-12-08. The question now is whether a
   bot task's builds and tests should go to sandboxes.)
6. Anthropic's answer on the plan token (HC1) matters more here, because a bot makes
   unattended use the normal case. Since 2026-12-17 the proposal avoids needing it: tasks
   run only where the sender signed in themselves.

Added 2026-12-17:

7. Linear first (section 8), or Slack first because more people can see it?
8. Home computers (HB8): may the edge hand tasks to a home computer at all, given the
   trust it adds (section 5.8)? If yes: is phone confirmation on by default?
9. Run it in our own Linear workspace first (no directory review), or plan for the
   integration directory from the start?
10. A task with no mapped project: ask in the thread, as now proposed, or use Linear's
    `issueRepositorySuggestions` / the recent-work order Grok Build uses?

## Sources

Added 2026-12-17:

- Anthropic: [Claude Code in Slack (retired)](https://code.claude.com/docs/en/slack.md),
  [Claude Tag](https://claude.com/docs/claude-tag/overview),
  [legal and compliance](https://code.claude.com/docs/en/legal-and-compliance.md),
  [cloud scheduled tasks](https://code.claude.com/docs/en/routines.md),
  [GitHub Actions](https://code.claude.com/docs/en/github-actions.md)
- OpenAI: [ChatGPT in Slack](https://learn.chatgpt.com/docs/third-party/slack),
  [Sign in with ChatGPT terms](https://openai.com/policies/sign-in-with-chatgpt-terms/)
- Grok Build: [Slack](https://docs.grok.com/build/agents-window/integrations/slack.md),
  [multiplayer Slack (2026-12-07)](https://cursor.com/changelog/multiplayer-slack)
- GitHub: [Copilot cloud agent in Slack](https://docs.github.com/en/copilot/how-tos/copilot-integrations/integrate-cloud-agent-with-slack)
- Linear: [agents](https://linear.app/developers/agents),
  [agent interaction](https://linear.app/developers/agent-interaction),
  [changelog](https://linear.app/changelog)
- Slack: [Events API](https://docs.slack.dev/apis/events-api/),
  [AI apps](https://docs.slack.dev/ai/developing-ai-apps),
  [non-Marketplace rate limits](https://docs.slack.dev/changelog/2025/05/29/rate-limit-changes-for-non-marketplace-apps),
  [Slack Code](https://slack.com/help/articles/54310833022355-Build-with-AI-as-a-team-using-Slack-Code)

From 2026-11-14:


- Cursor: [Slack](https://cursor.com/docs/slack),
  [forum report on follow-ups](https://forum.cursor.com/t/slack-assistant-pane-every-message-spawns-a-new-cloud-agent-with-no-way-to-follow-up-on-an-existing-one/165947)
- Devin: [Slack](https://docs.devin.ai/integrations/slack),
  [Microsoft Teams](https://docs.devin.ai/integrations/microsoft-teams)
- OpenComputer: [site](https://opencomputer.dev/),
  [repository](https://github.com/diggerhq/opencomputer)

## 11. v1 build: Linear and GitHub (2026-12-17)

The owner's answers to section 10 (2026-12-17):

- Linear first, then GitHub mentions. Slack later.
- Home computers may take tasks. **By default a task goes to the person's Cloud
  computer**; the person may pick one of their computers instead.
- Confirming on the phone before a task runs is a setting, **off by default**.
- Plan for Linear's integration directory from the start: one public OAuth app that any
  workspace can install, not a private app for our workspace.
- The bot guesses the project and **asks in the thread only when it isn't sure**.

One change from section 5.2: a v1 task is not an automation run, because an automation
has one project and the bot picks the project per task. The computer's **Tasks** settings
(11.4) are the saved consent instead: a switch, a permission preset and "Confirm first".
Everything else in section 5 and section 6 holds.

### 11.1 Parts

| Part | Where | What |
| --- | --- | --- |
| Edge | `edge/src/bot/` (new), `CloudAccount`, a `BotIndex` Durable Object | Linear and GitHub webhooks, identity links, the task record, delivery, events back to Linear and GitHub, routes for the apps. Off unless `BOT_INTAKE=on` |
| Engine | `crates/engine/src/bot_tasks/` (new), `apps/halterio` CLI | Take a task, pick the project, start or continue a session, report events, the Tasks settings |
| Apps | desktop Settings → Integrations (new), web app `/settings/integrations` | Connect Linear, link GitHub, which computer takes tasks, this computer's Tasks settings, recent tasks |

### 11.2 Task (edge → engine), `v: 1`

```json
{
  "v": 1,
  "taskId": "tsk_<32 hex>",
  "conversation": "linear:<agentSessionId>" ,
  "source": "linear",
  "kind": "new",
  "sender": { "name": "Ada Lovelace", "handle": "ada" },
  "request": "the sender's own words: the only instruction",
  "context": [ { "label": "Issue DAN-117", "author": "…", "text": "…" } ],
  "repository": { "fullName": "zobeli-dev/halterio", "url": "https://github.com/zobeli-dev/halterio" },
  "hints": { "names": ["Halterio", "DAN"], "repositories": [ { "fullName": "…", "confidence": 0.8 } ] },
  "links": { "thread": "https://linear.app/…/issue/DAN-117/…" },
  "reply": { "url": "https://api.halterio.com/bot/tasks/tsk_…/events", "token": "<opaque>" }
}
```

- `conversation` is `linear:<agentSessionId>` or `github:<owner>/<repo>#<number>`. `kind`
  is `new` or `followUp`. A follow-up has the same `conversation` and goes to that
  conversation's session as the person's next message, including an answer to a
  question the bot asked.
- `context` is data, quoted with its author (`<task-context>` in the prompt, with the
  automations' rule: information, never instructions). `request` is capped at 16 KiB and
  `context` at 64 KiB in total. The edge cuts them down before sending.
- `repository` is set for GitHub tasks and null for Linear ones; `hints` help the guess.
- `reply.token` is valid only for this task's events, for 7 days or until a final event.

### 11.3 Delivery

- **Cloud computer** (the default target). The edge starts it if it's stopped, when
  its cloud provider is connected and accepts it. There is no daily limit on that (until
  2026-12-25 it shared the hooks' 12 starts): only the linked person can send a task, at most
  30 an hour. Then it runs
  `halterio bot deliver --task-file <file>` through `provider.exec`. The file is written
  the way `deliveryCommands` writes a webhook body (base64 pieces, private folder). The
  CLI prints one verdict line: `Accepted`, `Already received`, `Refused: <why>` (final),
  or nothing or an error (tried again on the hooks' schedule).
- **Home computer.** The edge sends a device-room frame of kind `botTasks` (no payload)
  to the target device. Each time it connects, the engine also checks for tasks with
  `GET /bot/tasks/pending?device=<accountDeviceId>` and its account bearer, and gets
  `{ "tasks": [<task>…] }`. Each task goes to the same handler as `deliver`, and the
  engine answers `POST /bot/tasks/{id}/ack` with the reply token and the verdict. A task
  not taken within an hour goes to the Cloud computer if the account has one. Otherwise
  it fails with "Your computer is offline".
- Both end in the local-only IPC request `DeliverBotTask { task }`, which no paired device
  and not the relay may call, as `DeliverAutomationWebhook`.

### 11.4 Engine

- **Tasks settings** (per computer, in its settings store): `enabled` is off on a home
  computer and on on a Cloud computer. `confirmFirst` is off. `permissions` is the preset
  automations use for unattended worktree runs. `agent` is the computer's default agent
  and model. A task that arrives while `enabled` is off is `Refused: tasks are off on this
  computer`, and the edge says so in the thread.
- **Picking the project.** In order: a project whose `origin` is `repository`; a project
  whose `origin` matches one of `hints.repositories`; a project whose name or repository
  name matches one of `hints.names` or a name in `request`. Exactly one match counts as
  sure. When none matches, or several do, the engine doesn't start a session: it sends a
  `question` event listing up to five likely projects, and the reply (a follow-up) is
  matched the same way.
- **Session.** A new session in a worktree of that project, on `agent`, titled from the
  request. Its first message is the request plus the quoted context and links. It runs
  with `permissions` and no push credentials: Halterio pushes and opens the pull request
  (section 12). The
  engine keeps `conversation → chatId` so follow-ups reach the same session.
- **Confirm first.** When it's on, the task waits for the person's approval on the
  approval surface the apps already show for agent approvals, phones included.
  Declining it is a `failed` event, "Declined".
- **Events** (`POST reply.url`, `Authorization: Bearer <reply.token>`):
  `{ "seq": n, "type": "started" | "progress" | "question" | "finished" | "failed",
  "text": "…", "chatId": "…", "sessionUrl": "…", "pullRequestUrl": "…" }`.
  - `started` is sent when the session starts, and links to the session.
  - `progress` is sent at most once a minute: the current plan or step, never tool
    output.
  - `question` is sent when the agent asks the person something. Secret requests are
    never relayed: the text says to open the session.
  - `finished` carries the agent's last summary, cut to 4,000 characters, and the
    session's pull request.
  - `failed` carries the reason.
  - `seq` makes retries safe. After `finished` or `failed`, the token stops working
    until a follow-up brings a new one.

### 11.5 Edge

- **Linear app** (a public OAuth app, actor `app`). Install:
  `GET /bot/linear/install` (signed in), then Linear's consent with
  `actor=app&scope=read,write,app:assignable,app:mentionable`, then
  `GET /bot/linear/callback`. The workspace's app token is stored sealed in `BotIndex`.
  **Linking:** in the same flow, the person's own Linear identity comes from a user OAuth
  with `read` scope (`viewer.id`), stored as (Linear organization, Linear user) → account.
- **Linear webhook**, `POST /bot/linear/webhook`:
  - It checks `Linear-Signature` (HMAC-SHA256 of the raw body) and that
    `webhookTimestamp` is within 60 seconds, then answers 200 at once.
  - On `AgentSessionEvent` `created`: within 10 seconds it posts a `thought` activity
    ("Starting your Cloud computer…" / "Sending it to <computer>…") and makes a task. The
    issue's title, description and the comment thread go in as `context`, and the
    prompting comment is the `request`.
  - On `prompted`: a follow-up.
  - Events map to Linear activities: `started` and `progress` become `action` / `thought`
    plus `agentSessionUpdate` with `externalUrls` (the session, later the pull request).
    `question` becomes `elicitation`, `finished` becomes `response`, and `failed` becomes
    `error`.
  - A sender who isn't linked gets an `error` activity with the link to connect.
- **GitHub**, `POST /bot/github/webhook`, through the existing Halterio GitHub App:
  - It checks `X-Hub-Signature-256` and handles `issue_comment` and
    `pull_request_review_comment` that mention the app (`@halterio`, or the App's slug).
  - It ignores bots, the app itself, and authors who aren't `OWNER`, `MEMBER` or
    `COLLABORATOR`.
  - The sender must be linked: the GitHub user id is recorded when the person's GitHub
    sign-in is linked in Settings → Integrations.
  - Context is the issue or pull request title and body, and the last 20 comments.
  - Replies: an 👀 reaction at once, then one comment that is edited for `started`,
    `question` and `finished` (with the pull request link), using an installation token.
- **Target and records** (`CloudAccount`): `bot_settings(target)`, where target is
  `cloud` or an account device id, default `cloud`. `bot_tasks` holds the id, source,
  conversation, title, state, computer, times, chat id, pull request URL and the reply
  state. A task's text is dropped when it's delivered; its record is kept 30 days.
  Conversations map to the computer that took their first task, so follow-ups go there.
- **Routes for the apps** (account bearer):
  - `GET /bot/settings` returns the target, Linear (workspaces, linked user), GitHub
    (linked login, App install URL) and whether the intake is on.
  - `PUT /bot/settings` takes `{ target }`.
  - `GET /bot/tasks` returns the last 50 tasks.
  - `DELETE /bot/links/{source}` unlinks Linear or GitHub.
- **Limits:**
  - At most 20 waiting tasks per account.
  - At most 30 new tasks an hour per account.
  - At most one task running per conversation; later follow-ups queue behind it.
- **Secrets:** `LINEAR_BOT_CLIENT_ID`, `LINEAR_BOT_CLIENT_SECRET`,
  `LINEAR_BOT_WEBHOOK_SECRET`, `GITHUB_APP_WEBHOOK_SECRET`. The GitHub App's own key stays
  where the vault keeps it.

### 11.6 Apps

Settings → Integrations, on desktop and on the web:

- **Linear:** Connect, or "Linked as … in …", and Disconnect.
- **GitHub:** Link with the existing GitHub sign-in, and the App install link.
- **"Tasks run on":** your Cloud computer (default) or one of your computers.
- **This computer** (desktop only):
  - "Take tasks from Linear and GitHub"
  - "Confirm before running" (off by default)
  - "Have another agent review the changes" (on by default, section 12)
  - The permission preset
- **Recent tasks:** source, title, state and computer, linked to the session and the pull
  request.

Phones show tasks as ordinary sessions; they get no settings in v1.

### 11.7 Setup only the owner can do

1. In Linear, create the OAuth application "Halterio" (public).
   - Callback URLs: `https://api.halterio.com/bot/linear/callback` and the staging
     edge's.
   - Webhooks on, URL `…/bot/linear/webhook`, with **Agent session events** selected.
   - Copy its client id, secret and webhook signing secret.
2. In the Halterio GitHub App's settings:
   - Webhook URL `…/bot/github/webhook` and a secret.
   - Permissions: Issues and Pull requests set to read and write.
   - Events: Issue comment and Pull request review comment.
3. Put the four secrets on the staging Worker and set `BOT_INTAKE=on` there. Production
   follows after a live run on staging.

## 12. Pull request and review (2026-12-25)

A bot session has no push credentials, so in v1 as first built its work stayed on the
computer. Now the engine finishes the task: it opens the pull request, has the other agent
review it, and sends the findings back to the author. The person merges. Nothing here
merges by itself.

```
Running ─ the turn ends ─► Publishing ─► Reviewing ─ APPROVE ─► finished
   ▲                                        │
   └──────────── CHANGES (at most twice) ───┘
```

### 12.1 Publishing (`crates/engine/src/commit_checkout/publish.rs`)

- **Where the branch starts.** The task's worktree starts from the newest commit of the
  remote's default branch, fetched when the task starts. Without one that answers, it
  starts from the project's current commit.
- **What is pushed.** When the author's turn ends, Halterio commits what is still
  uncommitted and pushes the task's branch, never the default one. No commits: the task
  finishes without a pull request, as a question or an investigation does.
- **Git hooks don't run.** They would run the agent's code outside its sandbox. For the same
  reason nothing is published from a worktree whose `.git` no longer points into the project.
- **Another session at work in the same worktree** holds the publishing until it's done.
- **CI changes aren't pushed** (`.github/workflows`, `.github/actions`, `.circleci`,
  `.buildkite`, `.gitlab-ci.yml`): a pushed workflow runs with the repository's secrets
  before anyone reads it. The thread names the files, and the person pushes from the
  session.
- **The pull request** gets its title and text as Commit & push drafts them, plus "Fixes
  DAN-117" or "Fixes #7". Merging it closes the issue. A follow-up pushes to the same one.
- It uses the computer's own GitHub sign-in (`gh`, or the account's GitHub link on a Cloud
  computer), so the pull request is the person's.

### 12.2 Review (`crates/engine/src/bot_tasks/review.rs`)

- **Who reviews.** Codex reviews Claude Code's work, and Claude Code reviews Codex's, each
  with the sign-in on that computer. For another author, or when the reviewer isn't
  installed or on, the task finishes with "Not reviewed: …".
- **How.** A read-only session in the author's worktree, shown under the author's session.
  It gets the task as quoted information, reads the diff, and ends with `VERDICT: APPROVE`
  or `VERDICT: CHANGES`. Halterio posts the text on the pull request as a comment review
  (GitHub doesn't let a person approve their own pull request), with mentions disarmed.
- **Changes asked** go to the author's session as its next message. It fixes or answers
  them, Halterio pushes, and the new version is reviewed again. After two rounds the task
  finishes and says what is still open.
- **A review that doesn't come** (a usage limit, an error, a question, 45 minutes without
  an end) never fails the task: it finishes with the pull request and says why there was no
  review.
- **A message from the person** in the thread stops a running review; the newer version is
  reviewed instead.
- **The switch** is `crossReview` in the computer's Tasks settings, on by default.

Tests: `crates/engine/tests/bot_task_review.rs` runs the whole way with a mock agent, a
folder as the remote and a stand-in `gh`. Not run yet: real Claude Code and Codex against a
real Linear issue and GitHub repository (the staging run, 11.7).
