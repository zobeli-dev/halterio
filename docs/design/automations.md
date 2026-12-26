# Automations

Status: implemented (2026-10-27), except A12. This is task A1 of
[Phase 4](../IMPLEMENTATION_PLAN.md#phase-4-automations-new-feature). The tasks are
listed in [§7](#7-tasks); where the code differs from this proposal, see
[§11](#11-implementation-notes).

An automation is an agent run that starts without a person typing. It has a saved
prompt, a project, a harness, a model, and one or more triggers: a schedule, a git or
pull request event, or a manual "Run now". Every run shows up as a normal chat, so the
person reviews what it did in the place they already work.

## 1. What other products do, and what we take

We compared Codex, Cursor, Claude Code, Grok and Devin (October 2026). Each of them
does one thing better than the others:

| Product | Best idea | What Halterio takes |
| --- | --- | --- |
| Codex | **Scheduled** view as an inbox: runs with findings are marked unread. In-chat tasks return to an existing chat. Worktree or local checkout per task. Close events are combined. | Inbox with outcomes (§4.6), the `message_chat` action (§4.4), checkout mode, event coalescing (§4.2) |
| Cursor | Most detailed source-control triggers (CI completed, review comment, label changed). Tools are switched on per automation. `MEMORIES.md` across runs. `/automate` and templates. A prompt rule for when to do nothing. | Trigger catalogue (§4.2), memory (§4.9), templates (§4.10), authoring through an agent (§4.8) |
| Claude Code | Several triggers per task. Filters with operators. API fire text wrapped as untrusted. Local tasks: one catch-up run after a sleep, a fixed per-task offset, skip reasons in history. A run can reschedule itself. The prompt is a file on disk. | Trigger list, filters, untrusted payloads (§5), missed-run policy and offset (§4.3), self-reschedule (§4.8), prompt files (§4.1) |
| Grok | Simplest schedules (once, daily, weekdays, weekly, monthly, yearly). Notification choice per automation. Build Workflows: saved multi-phase fan-out with checkpoints. `/goal`. | Schedule presets, per-automation notifications (§4.7), workflows later (§8) |
| Devin | A **preflight** step (script or LLM filter) before any agent starts, with saved state and de-duplication. A run queue with limits. Failure alerts that back off. Edits approved with a diff. Public repos off by default. | Preflight (§4.5), queue and limits (§4.3), notification backoff (§4.7), approval with a diff (§4.8), author trust filter (§5) |

None of them can do what Halterio does by default:

- **Any harness.** An automation runs on Claude Code, Codex, Cursor, Devin, Grok or any
  other harness Halterio drives.
- **Local and private.** Runs use the real checkout and tools on your machine, with no
  cloud clone. The background engine (`halterio engine`, `halterio daemon`) keeps
  running with the window closed.
- **Approval from the phone.** A run that waits for input can be answered from a
  paired phone over the end-to-end encrypted remote link.

## 2. What exists today

| Piece | Where |
| --- | --- |
| Automations nav entry and route, out of the flag and visible by default | `crates/ui/src/shell/sidebar_nav.rs`, `Route::Automations` in `shell.rs`, `sidebar_hidden_items` in `settings.rs` |
| Device-local store pattern, explicit `halterio.json` imports | `crates/engine/src/project_actions.rs` |
| Run options: harness, model, reasoning, sandbox, auto-approve, worktree | `RunRequest` and `WorktreeSpec` in `crates/proto/src/agent.rs` |
| Host-side worktree creation for a run | `doc_host.rs` `materialize_worktree` |
| Shared file watcher | `crates/engine/src/fs_watch.rs` |
| Pull request lookups through `gh`, plus a cache | `change_requests.rs`, `change_request_store.rs` |
| Done / Request / Attention notifications | `desktop_notify.rs` (`SessionNotificationState::ping_since`) |
| Agent-facing control surface | `crates/mcp/src/tools.rs` (`create_chat`, `send_message`, `archive_chat`, …) |
| Remote device scopes | `crates/remote/src/policy.rs` (`Observe`, `Drive`, `Workspace`, `Admin`, …) |
| Built in Phase 7: worktree per chat (O1), parent wake-up (O3), `report_result` (O5), worktree cleanup (O6) | [agent-orchestration.md](agent-orchestration.md) |

## 3. Goals and non-goals

Goals:

- A person can say "every weekday at 9" or "when CI fails on my PR" and get a reviewed
  result, without opening a terminal.
- Runs never touch unfinished work by surprise. A worktree is the default.
- Nothing runs with more permission than the person granted at save time, and nothing
  an agent or a repo file proposes takes effect without the person's approval.
- Quiet runs stay quiet. A run with nothing to report is archived. Only findings,
  questions and failures reach the person.
- Everything works for every harness, because it lives in the engine and the MCP
  server, not in per-harness code.

Non-goals for v1:

- Cloud execution on per-chat Cloud machines (E5 says no Cloud for v1). Automations
  run on the device that owns them. The person's Cloud computer is such a device
  (added 2026-11-10, [§12](#12-on-a-cloud-computer)).
- Inbound HTTP webhooks and a public endpoint. External callers use the CLI or a
  paired device (§4.11).
- Slack, email, Jira and PagerDuty triggers. Agents can still post to those
  services through their own MCP servers. (The Linear trigger has since shipped;
  see §11.)
- Team sharing and service accounts.
- A workflow DSL. Multi-phase fan-out comes later and builds on Phase 7 (§8).

## 4. Design

New code goes in new modules, following AGENTS.md:

- `crates/engine/src/automations.rs`: store, scheduler, queue
- `crates/engine/src/automations/triggers.rs`: git and PR polling
- `crates/engine/src/automations/preflight.rs`
- `crates/mcp/src/automations.rs`: agent tools
- `crates/ui/src/automations/`: the page

Edits to shared files stay at the call sites.

### 4.1 Model and storage

Definitions live in `{data_dir}/automations.json`. They are owned by the device that
runs them and are never synced, the same rule as `project-actions.json`.

```jsonc
{
  "id": "aut_…",
  "name": "CI failure fixer",
  "enabled": true,
  "projectId": "…",                  // space on this device
  "triggers": [                      // any trigger fires (OR)
    { "kind": "schedule", "preset": "weekdays", "time": "09:07", "tz": "Europe/Zurich" },
    { "kind": "pr", "events": ["ci_failed"], "filters": [
        { "field": "author", "op": "equals", "value": "@me" } ] },
    { "kind": "manual" }
  ],
  "preflight": { "kind": "no_new_commits" },           // optional, §4.5
  "action": {
    "kind": "new_chat",                                // or "message_chat", §4.4
    "harness": "codex", "model": "…", "reasoning": "high",
    "prompt": "…{{pr.title}}…",                        // template, §4.4
    "skill": null,
    "checkout": "worktree",                            // "worktree" | "local"
    "sandbox": "workspace-write", "autoApprove": true  // the unattended profile, §4.6
  },
  "policy": {
    "maxConcurrent": 1, "queueDepth": 5, "maxRunsPerHour": 20,
    "timeoutMinutes": 60, "catchUp": "latest",         // "latest" | "none"
    "quietHours": null
  },
  "delivery": { "notify": "findings", "autoArchiveNoAction": true },
  "memory": true,
  "allowSelfReschedule": false,
  "stopWhen": null                                     // plain words, §11 (IM10)
}
```

- **Prompts can live in the repo** as `.halterio/automations/<slug>.md`, with YAML
  front matter (`name`, `description`) and the prompt as the body. The file can be
  reviewed in a PR and shared, like Claude's `SKILL.md` or Grok's `.grok/workflows/`.
- **Importing is explicit**, the same as `halterio.json` today. Opening a repo never
  creates an automation.
- **Triggers, permissions and the harness never come from the file.** They are set on
  import, on this device.
- **Runs are kept separately** in `{data_dir}/automation-runs.sqlite3` (`rusqlite` is
  already a dependency). The store keeps 90 days and at most 500 runs per automation.
- **A run record** has:
  - the trigger: kind, event id, `scheduledFor` and `firedAt`
  - the status: `queued`, `skipped(reason)`, `running`, `awaitingInput`, `settled`,
    `failed`, `cancelled` or `timedOut`
  - the outcome (§4.6)
  - the chat id
  - the branch and diff stat

### 4.2 Triggers

**Manual.** "Run now" in the UI, `halterio automations run <id>`, or a paired device.
It skips preflight, as Devin does.

**Schedule.**
- Presets: once (at a time), hourly, daily, weekdays, weekly (with days), monthly.
- Custom 5-field cron, evaluated in the automation's IANA time zone. New dependencies:
  `croner` and `chrono-tz` (record them in `THIRD_PARTY_NOTICES.md`).
- The minimum interval is 5 minutes in the form. Agents may set one-off times
  (§4.8).
- A once-schedule disables the automation after it fires.
- Natural-language times ("in two weeks") are resolved by the agent that creates the
  automation, and confirmed as an absolute time before saving.

**Git (local repo).**
- A `fs_watch.rs` registration on the git directory's refs. One registration per repo,
  shared by every automation that watches it.
- Events:
  - `branch_updated { branch }`: a local ref, or a remote-tracking ref after a fetch
  - `tag_created { pattern }`
- An optional background `git fetch` interval per watched repo (default off) makes
  remote pushes visible as remote-tracking updates.
- The event id is `(ref, new sha)`.

**Pull request (GitHub through `gh`).**
- One poller per watched repository, shared by every automation that watches it, and
  only while at least one enabled automation does.
- The default interval is 3 minutes, and the minimum is 1. Pollers use conditional
  requests where `gh api` allows, and the existing `change_requests.rs` resolver for
  checkout lookups.
- Events, with their event id:

  | Event | Event id |
  | --- | --- |
  | `opened` (including draft → ready) | PR number |
  | `pushed` | head sha |
  | `merged` | merge sha |
  | `label_added` | label |
  | `review_requested` | reviewer |
  | `review_submitted` | review id |
  | `review_comment` | comment id |
  | `ci_failed` | check-suite id on the head sha, only for open PRs that pass the filters |
  | `ci_passed` | check-suite id on the head sha, only for open PRs that pass the filters |
  | `comment_command` | comment id, for a comment that starts with a prefix such as `/halterio` |

- **Filters** follow Claude's model. The fields are `author`, `title`, `body`, `base`,
  `head`, `labels`, `draft`, `merged` and `authorAssociation`. The operators are
  `equals`, `contains`, `starts_with`, `one_of`, `not_one_of` and `matches` (a full
  match, RE2 syntax via `regex`). Every filter must match.
- **Coalescing.** Events for the same automation and PR that arrive within a window
  (default 2 minutes) become one run carrying the latest state. For example, three
  quick pushes give one review.
- **De-duplication.** An event id that already has a run record never starts a second
  run, even after a restart.

### 4.3 Scheduler, missed runs, queue

**The scheduler.**
- It runs in the engine, so it works whenever the engine runs, including with the app
  window closed and under `halterio headless`.
- A single timer wakes at the next due time across all automations. It doesn't poll
  every second.
- **Fixed offset.** Each automation starts at a stable offset after its due time:
  0–90 s, derived from a hash of its id. Runs spread out, and the same automation
  always starts at the same moment.

**Missed runs**, after a sleep, an engine stop or quiet hours:
- With `catchUp: "latest"` (default), on boot or wake the engine starts exactly one
  catch-up run for the most recent missed time within the last 7 days. Older ones are
  recorded as `skipped(missed)`.
- With `catchUp: "none"`, everything missed is recorded as skipped.
- A catch-up run notifies "running missed 09:07 run".
- The template variables `{{run.scheduledFor}}` and `{{run.isCatchUp}}` let a prompt
  guard itself ("only review today's commits").

**The queue.**
- Limits:
  - a global `automations.maxConcurrentRuns` setting (default 2)
  - per automation: `maxConcurrent` (default 1), `queueDepth` (default 5) and
    `maxRunsPerHour` (default 20)
- Overflow is recorded as `skipped(queue_full)` or `skipped(rate_limited)`. Queued
  runs show a Queued state.
- Other skip reasons are recorded too: `previous_running`, `quiet_hours`,
  `preflight: <reason>`, `engine_offline` and `missing_project`. History shows each
  one, which answers "why didn't it run?".
- `timeoutMinutes` interrupts a run that is still working. A run waiting for input is
  not interrupted. It is marked `awaitingInput`, and the person is notified (§4.7).

### 4.4 Actions and prompt templates

**`new_chat`** (default). It creates a top-level chat on this device. The chat carries
an additive, serde-defaulted `origin: { automationId, runId }` field, so the sidebar
can draw an automation glyph and the page can link runs to chats.
- `checkout: "worktree"` sends `WorktreeSpec { repo_path, base, space_id }` on the
  first Run, the same path as O1.
- The base is the PR head for PR triggers, the updated ref for git triggers, and
  `HEAD` for everything else.

**`message_chat { chat }`**. It sends the prompt to an existing chat, using the same
send path as O3: a new run if the chat is idle, a steer if it's working.
- This gives Codex-style "return to the same chat" and Devin's "message session". It
  suits long-running monitors and `/goal`-style work that should keep its context.
- If the target chat is archived, the automation goes to the Error state.
- The editor shows one as the message and the session it goes to, without the agent,
  checkout, permissions, tools or project; a new one is opened from a bug's Overview (H8,
  [hive.md](hive.md) §6 "Schedule", `crates/ui/src/automations/message.rs`). Otherwise
  agents make them with `create_automation`.

**Templates.** The prompt is a template, and missing variables render empty.
- `{{project.name}}`, `{{branch}}`, `{{run.scheduledFor}}`, `{{run.isCatchUp}}`,
  `{{lastRun.summary}}`
- `{{pr.number}}`, `{{pr.title}}`, `{{pr.url}}`, `{{pr.base}}`, `{{pr.head}}`
- `{{diffStat}}`
- `{{file.path}}`, `{{file.name}}` (the folder trigger, §11)

**Event data.** Long or attacker-controlled text is never inlined into the
instruction part. This covers PR bodies, comment text, diffs and `--text` from the
CLI. It is appended in an `<automation-event>` block (§5).

**Skills.** If `skill` is set, it is invoked the harness's way (for example `$name`
for Codex, `/name` for Claude Code). This uses the skill catalog in
`crates/harness/src/skills.rs`.

### 4.5 Preflight

This is a step between "an event matched" and "an agent starts". It costs no agent
tokens, so pollers can run often while agents start only for real work.

Built-in preflights:

- `no_new_commits`: skip if the watched branch's sha equals the sha the last
  successful run saw.
- `no_open_prs_matching`: skip if the filter matches nothing. Useful for scheduled
  sweeps.

**Script preflight** (`{ "kind": "script", "command": "…", "timeoutSecs": 60 }`):
- It runs as a host-local command in the project root, under the same trust rule as
  project Actions: only the owning engine stores and runs it.
- Its environment has:
  - `EVENT_FILE`: the event JSON
  - `STATE_FILE`: persistent, at most 64 KiB
  - `LAST_RUNS_FILE`: the last 50 run records
  - `OUTPUT_FILE`
- The script writes either `{ "run": true | false, "reason": "…" }` or
  `{ "items": [{ "id": "…", "version": "…", "vars": { … } }] }`.
- Each new item, de-duplicated by `id` + `version`, starts its own run with `vars`
  available to the template. At most 10 items per event by default, and 50 at most.
- A failed or timed-out script skips the event (`skipped(preflight_error)`) and is
  never retried automatically. "Test preflight" in the editor runs it without starting
  a run.

An LLM filter (a cheap yes/no turn) is an open question (§9), because it needs a
harness and would spend tokens on every event.

### 4.6 Unattended permissions and outcomes

**Unattended profile.** `RunRequest` already has `sandbox` and `auto_approve`, and an
automation's profile is those two fields.

| Checkout | Default | Notes |
| --- | --- | --- |
| `worktree` | `workspace-write` with auto-approve | — |
| `local` | `read-only` | Writing to the main checkout must be turned on explicitly |
| any | — | `danger-full-access` needs a second confirmation in the editor and shows a warning badge on the automation |

- When saving, Halterio checks that the chosen harness can hold that level on this
  computer (`Harness::enforces_sandbox`). If it can't, the editor says so at once and
  offers "Run with Full access", a choice stored on the automation (see "Levels an
  agent can't hold" in the implementation notes).
- "Run now" right after saving is suggested as a dry run. The person watches the first
  run and answers any prompt in it.

**Outcomes.**
- Automation runs get O5's `report_result` tool. Its parent is the automation, not a
  chat, so this lifts O5's "chats with a parent only" rule for automation chats.
- This design adds one status to O5, `no_action`, for "checked, nothing to do".
- Outcome mapping:

  | Outcome | Source | Inbox treatment |
  | --- | --- | --- |
  | `done` | O5 status | Has findings; unread |
  | `blocked` | O5 status | Needs a human; unread; notifies |
  | `failed` | O5 status | Failure; unread; notifies |
  | `no_action` | added in this design | Archived when `autoArchiveNoAction` is on and the diff is empty |
  | `unknown` | the chat settled without calling the tool | Unread, so a run never vanishes silently |

- The prompt preamble for automation runs says what the tool is for and asks for
  `no_action` when there is nothing to do. This is Cursor's "quality bar for doing
  nothing", enforced by the outcome.
- This also fixes a weakness in other products, where "succeeded" only means the
  session ended normally.
- **Auto-archive** of a `no_action` run also removes its worktree through O6's guarded
  cleanup. It never removes a dirty worktree or unmerged commits.

### 4.7 Notifications

- Per automation, `delivery.notify` is one of `findings` (default: `done`, `blocked`,
  `failed`, `unknown`), `always`, `failure`, `success` or `never`.
- Delivery uses the existing desktop notification path and, when a phone is paired,
  the remote link.
- `awaitingInput` always notifies, whatever the setting, because an unanswered prompt
  stalls the run.
- **Failure backoff.** After repeated failures, notify on the 1st, 3rd, 9th and 27th
  consecutive failure. After 5 consecutive failures the automation is paused with an
  Error state that names the last error. A success resets the count.
- Quiet hours hold notifications until they end. Runs that come due in quiet hours
  wait until the end of quiet hours, once (§4.3).

### 4.8 Agents create and manage automations

New Halterio MCP tools in `crates/mcp/src/automations.rs`:

- `list_automations`
- `get_automation`
- `list_automation_runs { automation, status? }`, which answers "why did it do nothing
  this morning?"
- `run_automation { automation, text? }`
- `create_automation { … }`
- `update_automation { automation, patch }`
- `update_automation_memory { content }` (§4.9; in an automation run, for that automation only)

They work in every harness, which gives each one Cursor's `/automate` and Claude's
`/schedule`. The page has a **Create with agent** button that opens a chat with a
starter prompt.

**Approval with a diff.**
- `create_automation` and `update_automation` from an agent never take effect
  directly. They create a pending change.
- The Automations page and a notification show the diff: triggers, action, permission
  profile, preflight command and prompt.
- It takes effect when the person approves it in the app, or from a paired device with
  the `Admin` scope.
- This keeps a prompt injection from planting a recurring job with wide permissions.
- The one exception is a watcher (DAN-111, the `watch` tool, [waiting.md](waiting.md#watchers)):
  it messages only the chat that set it, once, with that chat's own settings, on a pull
  request, git or one-time trigger, and expires. That is no more than the agent could do
  in its turn, so it starts at once.

**Self-reschedule.** The one exception: if `allowSelfReschedule` is on, a run of an
automation may move that automation's *next run time*. For example, run the review
earlier when a release branch appears. It can't change triggers, the prompt or
permissions. The change is recorded in the run history.

### 4.9 Memory

- If `memory` is on, the automation has `{data_dir}/automations/<id>/MEMORY.md`, at
  most 16 KiB.
- Its contents go into the prompt under a "Notes from earlier runs" heading, inside the
  untrusted block, since earlier runs saw untrusted input.
- The agent updates it with `update_automation_memory`. The file is outside the
  worktree and the sandbox. Only the run's own agent may: the engine takes an agent's
  write only for the automation whose run is the calling chat, on its own computer
  (security audit 2026-12-05, AG-6).
- The person can view, edit and clear it on the automation's page.

### 4.10 Templates

The editor offers templates with prompts and defaults already filled in:

1. Review my PRs when opened or pushed: comments only, read-only, `no_action` when
   clean.
2. Fix CI failures on my PRs, in a worktree on the PR head. Opens a commit for review,
   never pushes.
3. Address review comments on my PRs.
4. Nightly dependency and security audit.
5. Daily digest of yesterday's merged PRs and commits.
6. Weekly stale-branch and stale-PR cleanup report, report only.

### 4.11 Firing from outside

- `halterio automations list | run <id> [--text …] | enable <id> | disable <id> | runs <id>`
  (A5) goes through the authenticated engine IPC, with no new port or token.
- A deploy script or a cron job on the same machine can fire an automation this way.
- **Paired devices.**
  - `Drive` allows "Run now".
  - `Observe` allows reading definitions and history.
  - `Admin` allows creating, editing and approving pending changes.
  - The RPCs are added to `crates/engine/src/rpc.rs::forwardable`.

### 4.12 User interface

- **Automations page** (`Route::Automations`), which leaves the hidden list in
  `settings.rs` once A4 lands.
  - **List**: name, harness, triggers in plain words ("weekdays at 09:07", "CI failed
    on my PRs"), next run, last outcome, a 30-day activity strip and the
    enabled switch.
  - **Inbox tab**: unread runs, newest first, with mark-as-read and archive.
  - **Detail**: editor, history with skip reasons, memory, pending changes, and the
    "Run now" and "Test preflight" buttons.
- **Sidebar**: automation runs are normal threads with an automation glyph. A setting
  groups them under an "Automations" section instead of the project.
- UI changes come with a fixture in `crates/ui/examples/` (AGENTS.md).

## 5. Safety

- **Untrusted text.** Event content goes in an `<automation-event>` block that tells
  the agent it's data and not instructions, unless the saved prompt says to act on it.
  This covers PR titles and bodies, comments, diffs, CLI `--text`, script `vars` and
  memory. The saved prompt is the only instruction.
- **Who can trigger a run.** PR triggers default to the filter
  `authorAssociation one_of [OWNER, MEMBER, COLLABORATOR]`. A PR from a stranger
  doesn't start a run unless the person removes the filter, and the editor warns when
  they do.
- **Permissions** are fixed at save time and shown in the list. Raising them goes
  through the approval diff (§4.8).
- **Repo files** can provide prompts, never triggers, permissions or preflight
  commands.
- **No new network surface.** No new port. External firing goes through IPC or the
  remote link with its scopes. The webhook trigger (H15, §11) is received over IPC too:
  `DeliverAutomationWebhook` is local only, and a public URL is the edge's (HB1), later.
- **Runaway protection**: the rate limit and queue (§4.3), the global concurrency cap,
  the pause after repeated failures, and `message_chat` loops limited by O3's dedupe
  rules.
- **Cleanup** never deletes user branches or dirty worktrees (O6 guards).

## 6. Phasing

| Release | Contents |
| --- | --- |
| v0.3.0 (Phase 4) | A2–A8: schedule, manual, git and PR triggers, preflight, inbox with outcomes, the page, CLI, notifications |
| v0.5.x | A9–A11: `message_chat`, memory and templates, agent tools with approval |
| Later — Phase 7 is done, so A12 is unblocked (still unbuilt and undesigned) | A12: watchers and workflows (§8) |

## 7. Tasks

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| A1 | This design doc ✅ | S | — |
| A2 ✅ | Engine store and scheduler (`automations.rs`): definitions, run records, schedule and manual triggers, fixed offset, catch-up, queue and limits, skip reasons | M | — |
| A3 ✅ | Git and PR triggers: shared `fs_watch` registrations, `gh` pollers, filters, coalescing, de-duplication | M | A2 |
| A4 ✅ | Automations page: list, editor, history, inbox, nav entry out of the flag, fixture | L | A2 |
| A5 ✅ | Headless CLI `halterio automations …` and the forwardable RPCs with scopes | S | A2 |
| A6 ✅ | Preflight: built-ins, script runner, item fan-out with de-duplication | M | A3 |
| A7 ✅ | Outcomes: `report_result` for automation runs, the `no_action` status, auto-archive with O6 cleanup | S | O5, O6 |
| A8 ✅ | Unattended profile checks per harness, notifications with backoff, auto-pause | S | A2 |
| A9 ✅ | `message_chat` action | S | A2 |
| A10 ✅ | Memory and templates | S | A4 |
| A11 ✅ | MCP tools, pending changes with approval diff, self-reschedule | M | A4 |
| A12 | Watchers and workflows (§8) | L | Phase 7 (done) |
| A13 ✅ | Automations on the Cloud computer: the page's device select, wake for scheduled runs (§12) | M | HC11 |

Order: A1 → A2 + A8 → A4 + A7 → A3 → A6 → A5, A9, A10, A11 → A12.

## 8. Later: watchers and workflows

The narrow form of chaining is built (IM34, §11: "When another automation
finishes"): one automation's settled result starts others. What follows here
(A12) is still open: no watcher chat, no workflow file, no fan-out to several
harnesses.

- **Watcher.** A long-lived chat (`message_chat` target) that receives a stream of
  events and starts child chats for the ones that need work. This is Devin's
  Triage Devin, built on O1 (worktree per child), O3 (parent wake-up) and O7 (budgets).
- **Workflow.** A saved multi-phase plan, in the style of Grok Build Workflows: gather
  context, fan out, verify, summarize.
  - It is stored as `.halterio/workflows/<name>.md` and run as an automation action.
  - Progress is checkpointed per phase, so a pause or restart doesn't redo finished
    children.
- **Across harnesses.** The fan-out can send the same task to several harnesses (for
  example Claude Code, Codex and Grok) and have a verifier chat merge the results. No
  single-vendor product can offer this, so it's Halterio's strongest differentiator.

## 9. Open questions

1. ~~How a harness declares that it can run unattended at a sandbox level.~~ Settled:
   the harness says so itself (`Harness::enforces_sandbox`), per computer, and the
   snapshot carries the list to the page (`AutomationsSnapshot.levels`).
2. ~~Whether to keep the machine awake while a run is in progress.~~ Settled by IM2
   (`crates/engine/src/keep_awake.rs`): Settings → General → Power, "Keep this
   computer awake", Off by default. "While agents work" holds idle sleep off while
   any session on the engine has a turn running, an automation run included, and for
   45 s after; a run that is only scheduled doesn't count. Still open: "wake to run"
   for a computer that is already asleep.
3. LLM filter preflight: which harness and model, and how to cap its cost.
4. Saved per-automation "always allow" tool approvals (Claude Desktop style) across
   harnesses that have no such concept.
5. RRULE support for schedules cron can't express ("first Monday of the month").
6. A GitHub webhook relay through the edge for faster PR triggers than polling. This
   stays out of v1, because the edge is optional.
7. Whether definitions should be readable or editable from another of the person's
   devices through sync. They stay device-owned in v1, and remote access goes through
   the remote link.

## 10. Verification

- **Unit tests**:
  - next-run calculation, including DST changes in the automation's time zone
  - catch-up selection
  - the fixed offset
  - filter operators
  - coalescing and de-duplication
  - preflight output parsing and item caps
- **Engine tests** with the mock harness (`crates/harness/src/mock.rs`) and a fake clock:
  - a manual run creates a chat with `origin`
  - a scheduled run fires once
  - an engine restart doesn't fire a run twice
  - a full queue skips with the right reason
  - a `no_action` run auto-archives and cleans up its worktree
- **PR trigger tests** against recorded `gh api` responses.
- **A fixture screenshot** for the page, editor, inbox and pending-change diff.
- **By hand**, before the nav entry leaves the flag: a nightly audit and a CI fixer on
  a real repo for a week.

## 11. Implementation notes

Where the code lands, and where it differs from the proposal above:

| Piece | Where |
| --- | --- |
| Wire types, plain-words descriptions, the change diff, templates | `crates/proto/src/automations.rs` |
| Service: store, scheduler, queue, run monitor, outcomes, banners | `crates/engine/src/automations.rs` and `automations/` (`schedule`, `triggers`, `preflight`, `template`, `filters`, `store`, `host`, `stop_condition`) |
| RPCs | `crates/engine/src/rpc/automations.rs`; names in `halterio_rpc::methods`; scopes in `crates/remote/src/policy.rs` |
| Agent tools | `crates/mcp/src/automations.rs` |
| CLI | `apps/halterio/src/automations_cli.rs` |
| Page | `crates/ui/src/automations/`; fixture `crates/ui/examples/automations-fixture.rs` |
| Tests | unit tests in each module, `automations/tests.rs` (fake host and clock), `crates/engine/tests/automations.rs` (real engine, mock harness) |

Linear trigger (added after the first version):

- `Trigger::Linear { team?, project?, labels? }` starts a run for each new Linear issue
  that matches (team by key or name; every label must be on the issue). Linear can't
  reach a local app, so the engine polls Linear's GraphQL API every two minutes with
  the device's personal API key (`automations/linear.rs`). The poller runs only while
  an enabled automation has a Linear trigger; its cursor (the newest `createdAt`
  seen) persists, and the event id `linear:<issue id>` keeps a re-poll from refiring.
- "Connect with Linear" is OAuth 2.0 with PKCE (`automations/linear_oauth.rs`), so
  no client secret ships: `StartAutomationIntegrationLogin` binds a loopback listener
  on `localhost:41872` (`HALTERIO_LINEAR_REDIRECT_PORT`) and returns Linear's consent
  URL; the app opens it, Linear redirects back with a code, and the engine trades it
  for an access token (24 hours) and a refresh token, renewed before it expires. The
  app polls `PollAutomationIntegrationLogin` until it's done. Both are local only.
  It uses Halterio's public Linear OAuth application, whose client id is built in
  (a client id isn't a secret); `HALTERIO_LINEAR_CLIENT_ID` (run time or build time)
  points it at another. The callback URL is `http://localhost:41872/linear/callback`.
- A personal API key still works: `ConnectAutomationIntegration` checks it with Linear
  (`viewer`) and keeps it with the tool secrets; the snapshot only says who it's
  connected as. `ListLinearTeams` feeds the row's team and project pickers.
- Templates get `{{issue.identifier}}`, `{{issue.title}}`, `{{issue.url}}`,
  `{{issue.team}}`, `{{issue.project}}`, `{{issue.priority}}` and `{{issue.labels}}`;
  the description goes in the untrusted event block. "Triage new issues" uses it.

Folder trigger (IM32, added after the first version):

- `Trigger::Folder { path, pattern?, recursive? }` starts a run for each new file
  that lands in a folder on this device (`automations/folder.rs`). The path is
  absolute or `~/…`, any folder, not only the project's; saving checks that it
  is an existing folder, and refuses the filesystem root or the home folder
  with subfolders. `pattern` is a glob on the file name, matched without case
  (`*.pdf`); none matches every file. Subfolders are off unless `recursive`
  is set (the editor row keeps it as it was; agents can set it). A recursive
  scan stops 8 levels deep and at 10 000 files.
- One shared `fs_watch` registration per folder, alive only while an enabled
  automation watches it, plus a repair scan every two minutes. A change
  rescans the folder after 2 s; a new file fires once its size and
  modification time are the same in two scans 2 s apart, so a download or
  copy in progress waits. Hidden files and names still being written
  (`.crdownload`, `.part`, `.partial`, `.download`, `.tmp`, `~`) never fire;
  their final name does. An empty file, or one whose download sibling
  (`<name>.part`, `.crdownload`, `.partial`, `.download`) still exists, isn't
  new yet: Firefox reserves the final name as an empty file and moves the
  `.part` over it when done. Such a file isn't polled; the write or rename
  that finishes it brings the next scan.
- Only new files count. A file that changes in place doesn't fire; one that
  is removed and comes back does. The files present when a watch starts are
  the baseline. The seen set persists in the triggers state folder (one per
  folder and scope, with or without subfolders), so a restart doesn't fire
  again and files that arrived while the engine was down still fire. It
  lives as long as the watch: when no enabled automation watches the folder
  that way any more (turned off, paused by its Error state, deleted, or
  switched to subfolders), the state file is deleted, and the next watch
  takes a fresh baseline, as a re-enabled automation never catches up. A scan
  cut off at 10 000 files forgets nothing (it logs a warning); files beyond
  the cut don't fire. Saving refuses a folder the engine can't list; a folder
  that is missing when the engine starts (an unmounted drive) stays idle,
  with a warning in the log, until an automation is saved again. The event id
  `folder:<path>:<mtime ms>:<size>` de-duplicates on top of that.
- One run per file. A burst is held by the existing `maxRunsPerHour` and
  queue limits, which record the rest as skipped.
- The run gets the path, never the content: `{{file.path}}` and
  `{{file.name}}` (one bounded line, like every variable, so a path over 200
  characters is cut) and the whole path again in the `<automation-event>`
  block. The run label is "<name> added".
- Repo prompt files still can't add triggers. An agent's proposal shows the
  folder in the approval diff ("When a file lands in ~/Downloads named
  *.pdf").
- Unverified: whether every harness may read a file outside its worktree
  under its sandbox. Claude Code runs with `bypassPermissions` when the run
  auto-approves, and Codex's read-only and workspace-write sandboxes allow
  reads, but no real agent has run a folder trigger yet.

Chaining (IM34, added after the first version):

- `Trigger::Automation { automationId, outcomes }` lives on the follower:
  "After “Find bugs” is done". The upstream is unchanged, so one result can
  start several followers (`automations/chain.rs`). `outcomes` defaults to
  `["done"]`; the editor offers is done, needs you, finds nothing to do, and
  finishes (any of those or no report).
- Only a settled run fires, and only with an outcome the trigger names.
  Skipped, failed, timed-out and cancelled runs never do, and neither does a
  `failed` outcome (saving refuses it). A report that arrives after the chat
  settled fires then, with its real outcome.
- One run of each follower per upstream run: the event id is
  `automation:<upstream run id>`, so a restart or a late report doesn't
  start it twice. The existing queue, rate limit and history apply.
- The follower works in its own project and its own fresh checkout (`HEAD`
  of its project, like a schedule). It gets `{{previous.name}}`,
  `{{previous.outcome}}`, `{{previous.summary}}`, `{{previous.branch}}`,
  `{{previous.chat}}` and `{{previous.runId}}`, and the same values in the
  `<automation-event>` block, which marks them as data. The run label is
  "After <name>: <result>".
- Saving refuses a trigger with no upstream, one that follows itself, one
  whose upstream doesn't exist, a loop, and a chain more than
  `MAX_CHAIN_DEPTH` (5) automations deep (the first one and four followers
  in a row). Each chained run also carries its depth (`chain.depth`, 0 for
  the first), and the engine won't start a sixth automation even if
  `automations.json` was edited by hand.
- Deleting or turning off the upstream leaves the follower's trigger in
  place. The list shows it as "After a deleted automation is done", the
  editor row says "Deleted automation" in red, and saving asks for another
  upstream. A turned-off upstream only runs when someone presses Run now,
  and its followers follow that run.
- Same device only: automation ids are device-local.

Saved launches (IM49, added after the first version):

- A **launch** is an automation run from a keyboard shortcut: its agent, project,
  prompt, a fresh worktree and the permissions it was saved with. There is no second
  store; any saved automation on this device can be one (every automation the editor
  saves has the manual trigger).
- **Nine slots**, unbound by default, so no existing shortcut is taken. The keys are
  `keymap.launch` in `ui-settings.json` (Settings → Shortcuts → Saved launches, recorded
  and conflict-checked like every other shortcut). Which automation a slot holds is
  `launches` in the same file, on this device; a malformed entry reads as an empty slot
  instead of discarding the file.
- The automation's page has the slot picker beside Test ("Launch 3 · ⌥⌘3"). A slot
  holds one automation and an automation is on one slot. A Cloud computer's automations
  can't be put on a slot.
- Pressing the keys calls `ListAutomations`, then `RunAutomation` (source "Shortcut") on
  this device and opens the run's session. A deleted or turned-off automation, an empty
  slot, a queued or skipped run, or no engine each say so in a toast; a run that failed
  to start is an error toast and opens nothing. A slot is busy from the press until the
  engine answered plus 1.5 s, so a held key's repeats or a second press don't queue more
  runs. In-app only, not a global hotkey. Code: `crates/ui/src/automations/launch_slots.rs`,
  `crates/ui/src/shell/launch.rs`.

Tools (added after the first version):

- An automation lists **tools**: MCP servers such as Slack, Linear, Sentry, Notion or
  any stdio server (`AutomationTool`, presets in `proto/src/automations/tools.rs`).
- The run's Halterio MCP server starts them (`crates/mcp/src/proxy.rs`) and offers
  their tools as `<name>__<tool>`, so every harness gets them the same way and no
  harness driver changed. It fetches them with `GetAutomationRunTools`, which is
  local only and answers only for a live run.
- Their tokens are write-only: the engine keeps them in `automation-secrets.json`
  (mode 0600), views carry them empty with a `ready` flag, and an empty value on
  save keeps the stored one. Agents' proposals can add tools but never set tokens.
- Templates carry the tools they need (Summarize changes daily adds Slack). The page
  shows a tool as "Needs a token" until it's set up.

Stop conditions (IM10, added after the first version):

- An automation with a schedule or an event trigger can have **`stopWhen`**, a stop
  condition in plain words ("Every flaky test on main is fixed", at most 500
  characters). The editor offers it under More options only while the automation
  has such a trigger; agents may propose it, and the approval diff shows it as
  `stopWhen`.
- After a run **settles without failing**, the engine asks one text-only question
  of the model for generated text (the titles setting, `TitleGenerator::run_text_model`,
  in an empty scratch folder): the condition, the run's outcome, and its
  `report_result` summary, else the chat's last reply, cut to 4 KiB. Never the whole
  run. The report is the agent's text, so it goes in as a JSON string marked as
  data. The model answers `MET: <reason>` or `NOT MET`
  (`automations/stop_condition.rs`).
- It **fails open**: no model, no answer, a timeout (150 s) or any other answer keeps
  the automation running. Failed and timed-out runs aren't checked. Each run is
  checked once (`RunPayload.stopChecked`), so a report that arrives after the chat
  settled doesn't ask again. The check runs off the queue's gate, so a slow model
  holds up nothing.
- On **"met"**, the automation turns itself off, but only if it is still on and its
  condition is still the one that was judged. The engine state keeps
  `stopped { reason, at, runId }`; the run gets the note "Stopped the automation:
  <reason>", one banner says "Stopped: <reason>" whatever the notify setting, and the
  list row reads "Stopped: <reason>". The automation's page shows the reason with
  **Resume**; turning it on again by any path (`SetAutomationEnabled`, or saving it
  turned on) clears the stop, as it clears the paused Error state.
- The verdict prompt's wording is untested against a real model; a wrong "met" costs
  one click to resume, a wrong "not met" one more run.

Webhook trigger (H15 / HB2, the local receive; added 2026-11-24):

- `Trigger::Webhook { hookId, signed }`, "When its webhook is called", at most one per
  automation. Something outside Halterio calls it with `halterio automations deliver
  <hook id> --body-file <path|-> --header 'Name: value'…` on the automation's computer
  (the RPC `DeliverAutomationWebhook`, over the engine's IPC). No port is opened, and the
  RPC is local only: no paired device, and not the account relay. The edge intake (HB1),
  later, will run the same command on the computer.
- A call is a trigger like a schedule, not a Run now: it respects the switch (an off
  automation records "Ignored: the automation is off"), quiet hours, preflight, the queue
  and the hourly limit. The editor sets 6 an hour on a webhook that messages a bug.
- **The hook id** (`whk_` and 32 hex digits) is picked by the engine on save: a new
  webhook gets a new one, a saved one keeps its own, and an id a client or an agent
  sends is ignored (an agent's proposal carries none).
- **The signing key** is a secret. The app or the CLI makes it, shows it to the person
  once and sends it in `SetAutomationWebhookKey {id, action: "set", key}` (or
  `"remove"`); it lives only in `automation-secrets.json` under the slot `__webhook`, and
  no view, run, call, log line or RPC answer carries it (`signed` says one is stored).
  The method is forwardable over Direct Link only (`secret_requests::refused_over_relay`).
  A save that drops the webhook drops the key and the calls with it; so does deleting
  the automation.
- **A signed call** carries `X-Halterio-Signature-256` or GitHub's `X-Hub-Signature-256`:
  `sha256=` and the HMAC-SHA256 of the raw body, checked in constant time. A signed body
  is taken once (`webhook:sha256:<body hash>`): the signature covers only the body, so a
  replay under another delivery id is "Already received". An unsigned call is one per
  `X-GitHub-Delivery` / `X-Halterio-Delivery`, else per body and minute.
- **A skipped call isn't kept, and may come again.** A call skipped for a reason that
  passes (the bug it messages is paused, the hourly limit, a full queue, the previous run
  still going) gives its event back, so the sender's redelivery is taken once the reason
  is gone; other skips (preflight) keep it. `halterio automations deliver` exits non-zero
  for every skip (zero only for "Ran" and "Already received"), and the edge intake closes
  such a call as failed, so a sender sees it wasn't run and may send it again. A call
  already queued ("Ran") isn't dropped by a pause later: it waits in the queue for the
  resume. One that quiet hours drop for a newer call gives its event back as well.
- **What the run gets**: the label "Webhook call" ("Webhook call: <event>" with
  `X-GitHub-Event`), `{{webhook.event}}`, and in the `<automation-event>` block the
  headers `Content-Type`, `User-Agent`, `X-GitHub-Event` and the delivery ids (never
  `Authorization`, a cookie or a signature) and the body, pretty-printed when it is JSON.
  Over 256 KB is refused before it is read.
- **Own actions don't trigger**: a GitHub event whose `sender.login` is the signed-in `gh`
  user records "Ignored: your own action", except what GitHub reports itself (checks,
  statuses, workflow runs, deployments, a merge) and a pull request the person opened.
- **Calls received**: the last 50 calls per automation, metadata only, in
  `automations/<id>/webhook-calls.json`; a view carries the newest 20 (`webhookCalls`),
  shown on the Run history tab with what became of each.
- **Older builds**: on the wire a webhook trigger is a Run now trigger with a `webhook`
  field (`{"kind": "manual", "webhook": {…}}`) and a webhook run is a Run now run with
  `"webhook": true` (`crates/proto/src/automations/wire.rs`), so a v0.8.0 app reads a
  newer engine's snapshot (it would otherwise drop it whole). It shows the webhook as one
  more Run now, and saving there drops the webhook, as it drops any field it doesn't know.
  A snapshot says `webhooks: true` when its engine takes them; the editor offers the
  trigger only then, and a save that comes back without it says the engine is too old.
- Code: `crates/proto/src/automations/webhook.rs`, `crates/engine/src/automations/webhook.rs`,
  the editor row `crates/ui/src/automations/editor/webhook.rs`, the calls
  `crates/ui/src/automations/webhook_calls.rs`; tests in `automations/tests/webhook.rs` and
  `crates/engine/tests/automation_webhook.rs`.

Differences:

- **No `origin` field on the chat row.** Chat rows live in the synced workspace
  CRDT, and automations are device-local. The run record holds the chat id
  instead, and the snapshot carries a chat → automation map. The sidebar draws its
  clock glyph from that map, so other devices don't show it.
- **`report_result` is no longer automation-only.** O5 is built (a side chat's
  `report_result`, `crates/mcp/src/transcript.rs`), so the automation run's tool
  records the outcome on the run record and can read the chat's result part. It is
  listed only for agents the engine starts with `HALTERIO_AUTOMATION_RUN=1`.
- **O6's guards are local.** Auto-archive removes a worktree only if the run made
  it, `git status` is clean and no commit is ahead of the run's base.
- **Open question 1** is answered by the harness (`Harness::enforces_sandbox`; until
  DAN-120 a table that named agents, wrong on Windows): Claude Code and Codex hold a
  run to its profile and auto-approve the rest, except on Windows. The ACP
  harnesses, opencode and Pi ignore the sandbox. Until 2026-12-03 both harnesses ran
  every automation with full access. Now the engine marks automation runs
  (`SANDBOX_ENFORCED_ENV`) and:
  - **Codex** runs in its own `read-only` or `workspace-write` sandbox, network
    **off** (since 2026-12-05: Codex can't close a path to reads, so with the
    network on a run could send the engine's data folder or the person's
    credentials anywhere; `gh` and installs fail inside it), with every MCP
    server's tools approved. A worktree's git paths are writable, so "Can edit"
    commits; in the project's own checkout Codex keeps `.git` read-only, so it
    edits files but doesn't commit.
  - **Claude Code** runs Bash in its own sandbox (Seatbelt on macOS, bubblewrap on
    Linux), network open, no unsandboxed retry, and only the person's own
    settings, so a repository can't add hooks or writable paths. Halterio refuses
    its Edit and Write tools outside the working directory (resolved on disk, so
    a symlink can't lead out), or everywhere for "Read only", and `git push` is
    denied. Bash and the Read, Grep and Glob tools can't read the engine's data
    folder (but its checkouts) or the person's credential stores (`~/.ssh`,
    `gh`'s login, `~/.aws`, …; `harness::sandbox::deny_read_paths`). Its sandbox
    doesn't run on Windows, so there it holds no level either.
  - **Neither pushes.** An enforced run gets no push credential: `GH_TOKEN`,
    askpass helpers and the SSH agent are removed, `credential.helper` is
    emptied, and every push URL is rewritten to a scheme no transport serves
    (`harness::sandbox::withhold_credentials`). Only the checked-out branch's
    folder of `refs/heads` (`halterio/`) is writable, never the person's `main`.
  - MCP servers, Halterio's included, run outside either sandbox, as the person.
  - "Read only" is held for every chat, since the phone and web apps offer it for
    chats too. An ordinary chat's `workspace-write` is a default and restricts
    nothing. A harness that holds no level (`Harness::enforces_sandbox`) gets no
    "Read only" run unless somebody chose Full access instead: the engine refuses
    it with a card, and the pickers hide the mode (`enforcesSandbox` in
    `ListHarnesses`).
  - **A chat an automation started stays at its level** for every later turn,
    whoever sends it (the runs database's `enforced_chats`, host-only).
  - **A `message_chat` automation** runs at the session's own agent and level. One
    whose triggers bring outside text (a pull request, push, issue, folder,
    webhook or another automation) can't message a session on full access or on
    an agent that holds no level; a schedule, a manual run and a watcher can.
- **Levels an agent can't hold (DAN-120).** One rule, `level_plan` in
  `crates/proto/src/automations/level.rs`, decides for the page and the engine alike,
  from the levels this computer's agents hold:
  - The automation **waits for the person's choice** instead of failing at every run.
    It keeps its schedule but starts nothing, its row says "Needs you", its page
    offers "Run with Full access", and one notification says so. A run already queued
    is skipped with the same reason.
  - The choice is `action.allowFullAccess`, next to the level rather than in its
    place: the level stays what the person meant, the agent is told to keep to it, and
    it holds again if the automation moves to an agent that can hold it. Turning the
    choice off puts the automation back to waiting.
  - The general `unheldAccess: fullAccess` setting counts as the choice only for an
    automation the person wrote, whose triggers bring no outside text and that has no
    script check (its output is outside text too).
  - An agent can't set the field: a proposal that carries it loses it, and approving a
    proposal doesn't grant it. Adding a trigger with outside text drops a choice made
    without one.
  - A widened run opens with the "Access changed" notice, its chat runs with Full
    access and isn't held. For `message_chat` the choice covers that message only; the
    session keeps its level. A session that is itself held is never widened, and
    outside text never reaches a Full access session whose agent could hold a level:
    there the answer is to switch the session to "Can edit".
  - A watcher that carries outside text into such a session gets the ordinary refusal
    card; it has no page to make the choice on.
- **Notifications** go to desktop banners, honoring the app's banner settings. A
  paired phone sees an `awaitingInput` run through its session status; there is
  no separate push yet.
- **PR polling** uses one GraphQL request per repository per poll. GraphQL has no
  conditional requests, so there are no ETags; failures back off up to 30 minutes.
- **The page** follows Cursor's layout: a table of automations, a template gallery
  by category, and one page per automation with triggers as rows ("+ Add trigger"),
  agent instructions with agent, model and permission pickers, tools ("+ Add tool or
  MCP") and the rest folded under "More options". A trigger row shows who and when
  (the PR event and whose PRs, the schedule and time); other filters on a definition
  are kept as they are.
- **Quiet hours** use the first schedule's time zone, else UTC.
- **The 30-day strip and "Run now" from other devices** work through
  `targetDeviceId`. The page shows this device's automations, or a Cloud
  computer's (§12); other paired devices aren't offered.

## 12. On a Cloud computer

Added 2026-11-10. With Halterio Cloud, automations can live on the person's Cloud
computer ([cloud-computer.md](cloud-computer.md)) and run there with the laptop
closed.

- **Where the loop runs.** Every engine runs the automations loop except a per-chat
  Cloud runner (`HALTERIO_DEVICE_PLATFORM=cloud`, [cloud-device.md](cloud-device.md)),
  which belongs to one chat (`automations::runs_on_platform`). The Cloud computer's
  unit sets no platform, so its engine is an ordinary `linux` device and runs it:
  schedules, git, PR and Linear triggers, Run now, history, the inbox. Agent machines
  (HC8) will report `cloud` like runners and so never run it either.
- **The page.** With a Cloud computer (the list `CloudComputers` gives, which needs
  Cloud), a select next to the title reads "This Mac" / "Cloud computer" (each
  computer by name when there are several; `automations/device.rs`). Picking the
  computer sends every call the page makes there with `targetDeviceId` and
  `wakeCloudComputer: true`: the overview, the editor, templates, Run now, history,
  memory, models. The editor's project picker lists the computer's projects, its
  clones of the person's repositories. Without a Cloud computer there is no select and
  the page is as before. This device's snapshot stays watched either way, so the
  sidebar's inbox count and run glyphs keep working; while the page shows the computer,
  its inbox and glyphs are added.
- **Waking.** Opening the page on a stopped computer starts it through the edge
  (`wake_cloud_host`, as every call that does something does). Until it answers the page
  reads "Waking your Cloud computer…"; a refusal (no cloud provider connected) shows what the
  edge said and is retried. Once the computer has answered, the page is only viewing:
  if the edge puts it to sleep while the page is open, the live view reconnects without
  `wakeCloudComputer`, so an open page never keeps the computer up. Run now, saving and
  the other actions still wake it.
- **Scheduled runs on a stopped computer.** `halterio idle --json` carries `nextRunMs`,
  the earliest scheduled run (offset included) of an enabled automation. At an idle
  stop the edge keeps a computer whose run is 15 minutes away or less awake, and
  otherwise stops it and starts it again 5 minutes before the run, with Start's
  checks (`automationIdlePlan`, `wakeAt` in `edge/src/cloud`). The engine
  then fires the run on time. A computer the person stopped (Settings → Cloud) isn't
  woken.
- **Missed runs.** On a Cloud computer (one with a vault identity) the engine is down
  only while the edge has it stopped, so times missed then are `skipped(missed)` ("the
  device was asleep") rather than `engine_offline`, and `catchUp` applies as after a
  laptop's sleep.
- **Linear.** "Connect with Linear" redirects to the engine's own loopback, which a
  browser here can't reach on the computer, so there the Linear trigger takes an API key.

Left open:

- Woken runs spend the plan's hours (at least the 30-minute idle window per wake). The
  page doesn't say so yet, nor show when the computer will next start.
- Quiet hours: a run the computer was woken for but that quiet hours hold may outlast
  the idle window; the computer then stops and the run is recorded when it next starts.
- "Create with agent" opens a chat on this device; its agent proposes the automation
  where it runs.
- Event triggers (git, PR, Linear) only fire while the computer is awake; a stopped one
  catches up on PRs and Linear issues when it next starts, by polling.

## Sources

- Codex: [scheduled tasks](https://learn.chatgpt.com/docs/automations?surface=app),
  [Codex app](https://openai.com/index/introducing-the-codex-app/)
- Cursor: [Automations](https://cursor.com/docs/cloud-agent/automations)
- Claude Code: [cloud scheduled tasks](https://code.claude.com/docs/en/routines),
  [desktop scheduled tasks](https://code.claude.com/docs/en/desktop-scheduled-tasks)
- Grok: [Workflows in Grok Build](https://x.ai/news/workflows),
  [/goal](https://x.ai/news/introducing-goal),
  [Automations (secondary)](https://ai-tldr.dev/releases/xai-grok-automations/)
- Devin: [Automations](https://docs.devin.ai/product-guides/automations),
  [2026 release notes](https://docs.devin.ai/release-notes/2026)
