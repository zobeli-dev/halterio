# Improvements

Ideas for Halterio taken from other products. A candidate here is not scheduled. When an
idea is picked, it becomes a task in [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md).
Once it is built, it moves to its review's **Done** table.

Sizes are the plan's: **S** ≤ 2 days · **M** ≤ 1 week · **L** ≤ 3 weeks.

## Status

Checked against the code at `a599d0bb` on 2026-11-15. The built rows also reflect the
2026-11-20/21 push into `feat/open-work-2026-11` (PRs #307–#349, one per task; not
released yet).

| State | Ideas |
| --- | --- |
| Done (33) | IM1–IM4, IM6, IM7, IM12–IM21: Phase 15, merged as PR #257, shipped in v0.7.0 · IM5, IM9, IM10, IM22, IM23, IM25, IM31, IM32, IM34, IM37, IM38, IM40, IM42, IM43, IM46, IM47, IM49: the 2026-11-20/21 push, in `feat/open-work-2026-11`, not released yet |
| Already covered (1) | IM28: the engine revives cut-off turns at boot and tells the agent |
| Candidates (31) | IM8, IM11 from Synara · IM24, IM26, IM27 from bb · IM29, IM30, IM33, IM35, IM36, IM39, IM41, IM44, IM45, IM48 from Orca, diri, Emdash and Traycer · IM50–IM65 from pine |

## From Synara (reviewed 2026-11-13)

[Synara](https://www.trysynara.com) is a free, MIT-licensed desktop app for coding
agents, created as a clone of T3 Code in March 2026. Its
[changelog](https://www.trysynara.com/changelog.md) has 94 releases, from 0.0.29
(April 18) to 1.5.3 (November 12). All of them were read and each feature was checked
against Halterio's code and plan at `83b83d44`.

Only the release notes were read, not Synara's source. "What Synara does" below is what
its notes say.

### Candidates

| # | Idea | Halterio today | Size |
| --- | --- | --- | --- |
| IM8 | Send feedback from anywhere | Absent | S |
| IM11 | Workspace snapshot and rollback on Edit and resend | The chat is copied, the files are not | L |

### Done

Picked on 2026-11-14 as Phase 15 of the plan and merged with PR #257 (shipped in
v0.7.0). Seven of the smaller items became IM12 and IM13. IM5, IM9 and IM10 were built
by the 2026-11-20/21 push into `feat/open-work-2026-11`, not released yet.

| # | Idea | State |
| --- | --- | --- |
| IM5 | Search message text across all chats | ✅ Done (PR #349): FTS5 index in its own `search.db`, Messages section in the palette; cost measured in [design/message-search.md](design/message-search.md) |
| IM9 | Connectors: set up a stdio MCP server once, every session gets it | ✅ Done for v1 (PR #331): Slack, Sentry, Notion presets or a custom stdio command, per computer with a per-project off list ([design/connectors.md](design/connectors.md)) |
| IM10 | Recurring automations that stop themselves when a condition is met | ✅ Done (PR #309): `stopWhen` checked after each settled run, fail-open; real-model wording unverified |
| IM1 | Ask before resuming a large, long-idle Claude Code session | ✅ Done (PR #253) |
| IM2 | Keep this computer awake | ✅ Done (PR #249) |
| IM3 | Persistent goal (`/goal`) | ✅ Done (PR #254) |
| IM4 | Auto-fix CI on a session's own pull request | ✅ Done (PR #252) |
| IM6 | What's-new dialog and release history | ✅ Done (PR #248) |
| IM7 | Export a session | ✅ Done (PR #250) |
| IM12 | Composer polish: paste cards, recall with attachments, send a selection, cycle models | ✅ Done (PR #256) |
| IM13 | Inbox polish: custom snooze time, Recently deleted, held notifications | ✅ Done (PR #255) |

IM1 and IM4 were not tried by hand before the merge. IM13 changed the edge, and that
deploy is still owed.

### Still open

Not picked yet, and why:

- IM8 needs a decision on where feedback goes.
- IM11 is the largest and the riskiest: it restores files.

### IM5: Search message text across all chats

**What Synara does** (1.0.1). The palette finds conversations by their saved message
text, including chats that aren't open.

✅ Built (PR #349, `feat/open-work-2026-11`). An FTS5 index in its own `search.db`
beside the session database — a cache, delete it and it rebuilds; no new dependency
(the bundled SQLite has FTS5). User and assistant text only, updated when a run goes
idle, backfilled once on the blocking pool, rows dropped with the chat. A Messages
section in the palette from two characters, with the match marked and kept in view.
Measured cost in [design/message-search.md](design/message-search.md): backfill of 300
seeded sessions 1.1–1.3 s once, cold start and idle memory unchanged, binary +175 KB.
v1 searches the snapshots this engine holds; `SearchMessages` is forwardable, so a
later version can ask another computer — nothing fans out today.

### IM8: Send feedback from anywhere

**What Synara does** (0.5.4). A feedback dialog opens from the command menu or
`/feedback` without leaving the current chat.

**Halterio today.** Absent. Settings → About → Performance has "Copy diagnostics" (Q2).

**Open questions.**
- Where feedback goes. The repository is private, so a GitHub issue link doesn't work.
  An edge endpoint or an email are the options.
- Whether the diagnostics bundle can be attached, and that it is opt-in.

### IM9: Connectors

**What Synara does** (1.0.9). Settings → Connectors: sign in to a remote MCP server once
and every compatible session gets its tools. New sessions get the current set; running
sessions keep theirs.

**Halterio today.** Automations can have Slack, Linear, Sentry, Notion or a custom MCP
server, proxied into automation runs only (`crates/ui/src/automations/editor.rs`,
`crates/mcp/src/proxy.rs`). Ordinary sessions use whatever each harness has configured
itself.

**Building blocks.** The proxy already keeps the credentials out of the harness's own
configuration. `halterio mcp` is already injected into every session.

✅ Built for v1 (PR #331, `feat/open-work-2026-11`;
[design/connectors.md](design/connectors.md)): stdio MCP servers with a token — the
Slack, Sentry and Notion presets or a custom command — apply per computer to every new
session and automation run, with an off switch and an off list per project. A slow
connector never holds a tools/list for more than 5 s. Tokens are write-only in a 0600
file and refused over the account relay, the rule `request_secret` already uses.

**Open questions.**
- OAuth to remote MCP servers (including the Linear preset).
- Setting up a paired or Cloud computer's connectors from this page, and a
  per-session switch.
- A live check with real agents.

### IM10: Recurring automations that stop themselves

**What Synara does** (0.3.0). A recurring automation can store a stop condition in plain
language. After each successful run a model checks it. When it is met, the automation
disables itself and records the reason.

**Halterio today.** Automations pause after 5 failures and archive runs that took no
action. Nothing stops one because its job is done.

**Building blocks.** The model setting for generated text (T9) can run the check. The
run history already records why a run was skipped or failed.

✅ Built (PR #309, `feat/open-work-2026-11`): `stopWhen` in plain words under More
options, checked by the generated-text model after each settled non-failed run,
fail-open. Met turns the automation off with the reason and run recorded; the list
shows "Stopped: <reason>" and Resume clears it. The check sees the whole run.
Real-model wording unverified.

### IM11: Workspace snapshot and rollback on Edit and resend

**What Synara does** (1.0.2, 1.0.7). Editing an earlier message can restore the
workspace to that point. Before it rolls back, it keeps a Git recovery snapshot of the
current state, and refuses the edit if the snapshot can't be taken. Undo refuses to run
while another chat is editing the same workspace. Ignored and external files aren't
covered.

**Halterio today.** Edit and resend and "Fork from here" copy the conversation and keep
a "(before edit)" copy of the chat (Q12, `crates/engine/src/chat_fork.rs`,
`crates/ui/src/shell/message_forks.rs`). Files stay as they are.

**Open questions.**
- It needs a snapshot per turn, taken without touching the user's index or working
  tree. A first version exists: `crates/engine/src/diff_sync/turn_snapshot.rs` takes
  such a snapshot for the Changes pane's latest-turn scope (latest turn only, in
  memory, no restore); what's missing is keeping more than the latest turn and
  restoring.
- Two sessions in one checkout. Worktree sessions are the simple case.
- Disk use of the snapshots, and when they are dropped.

### Smaller polish

Both built by the 2026-11-20/21 push into `feat/open-work-2026-11`:

- Stop and message controls for Claude's and Codex's own subagents ✅ (PR #316; M, not
  S: harness, engine, RPC and UI, plus a probe of the CLIs' wire calls). A Stop row on a
  live subagent's tab and a `StopSubagent` RPC; no message field — Claude has no call
  ([research/subagent-controls.md](research/subagent-controls.md)).
- A "Debug" composer mode that tells the agent to observe, reproduce, investigate, fix
  and verify ✅ (PR #315; S).

Favourites that remember the effort level are covered since the new model picker: the
effort is remembered per model (`reasoning_by_model` in
`crates/ui/src/settings/composer.rs`).

### Already covered

Halterio has the equivalent of these Synara features:

| Synara | Halterio |
| --- | --- |
| Remote connections (Alto) | Direct Link, Mesh, the phone and web apps |
| Hubs: a coordinator with workers | Agent orchestration (Phase 7) |
| Multiple accounts per provider | Q11 |
| Resume after usage limits | Q8 |
| Import Codex and Claude Code sessions | Q10 |
| Change provider in the same chat | Q10 handoff brief |
| Fork from a message | Q12 |
| Snooze | T1 |
| Dictation | Parakeet v3 on this computer |
| AppSnap window capture | Annotate (Appshots were removed in its favour) |
| Annotate a page in the browser | Comment mode ([design/browser-annotations.md](design/browser-annotations.md)) |
| Interactive visuals | `show_visual` |
| Local dev servers | Dev-server discovery in the Browser tab |
| Start from a GitHub repository | Clone in the add-project flow |
| Find in a conversation | Q7 |
| Commit and pull request writing style | Settings → Writing & review, "Writing style" |
| Create PR in one step | Q9 |

Already planned: several folders in one project (Q13) and two chats side by side
(Q14, multiple windows).

### Not taking

| Synara | Why not |
| --- | --- |
| Token and cost analytics, activity heatmap, public profile | Token usage display is excluded ([research/feature-inventory.md](research/feature-inventory.md) §8). Plan-limit meters stay |
| Blame, issue browser | On the "Not doing" list ([design/quality-of-life.md](design/quality-of-life.md) §4) |
| Kanban board and a Tasks backlog | A second large surface next to the inbox. Not without a clear ask from users |
| Agent-driven tools for the visible browser | Valuable but large. Computer Use covers part of it. Raised again as IM29 |
| Sound-reactive message trail, the soccer-ball playground | Decoration |

## From bb (reviewed 2026-11-14)

[bb](https://github.com/get-bb/bb) is an MIT-licensed "agent IDE that builds itself",
started in February 2026: a TypeScript server with an Electron desktop app, a web app, a
CLI and an HTTP API, and iOS and Android apps that wrap the web app. Its
[changelog](https://github.com/get-bb/bb/blob/main/CHANGELOG.md) was read from 0.0.29 to
0.49.0 (November 6), with its README, vision and docs, at `da3e60b`. Each feature was
checked against Halterio's code at `f0359715` (Phase 15's first eight tasks included).

Only the release notes and docs were read closely, not the source. "What bb does" below
is what its notes say.

### Strong points

- **Everything is a plugin, and agents write the plugins.** Automations, side chat, Git,
  pull request status, the composer and the sidebar navigation are bundled plugins that
  can be replaced or forked. A plugin can add agent tools, CLI commands, pages, panels,
  settings, background jobs and its own storage. There is a marketplace, a reviewed
  community list, and a skill that lets an agent scaffold, build and install a plugin
  inside a thread. Halterio's customizations (PR #226) are the small version of this.
- **Every surface drives the same core.** The `bb` CLI does what the app does
  (`bb thread spawn|tell|log`, `bb terminal run`, `bb automation`, `bb pull-request`),
  so agents and scripts operate bb the way a person does. Halterio gives agents an MCP
  server; its CLI (`halterio status`, `sync`, `idle`, `automations`, `remote`,
  `update`, `daemon`) covered the engine's own commands, and IM22 (PR #326) added the
  session commands for people.
- **Release notes about reliability and speed, with numbers.** Stuck turns that end,
  retries that don't pile up, reconnects that catch up, payload sizes and timings per
  release. It reads as a product that is used hard every day.
- **A dispatch queue.** Send later, edit a queued message's time and model, a limit on
  how many threads run at once.
- **Several accounts pooled behind a proxy** that rotates on usage limits.
- **Many machines**, with a permission limit per machine and a tunnel service.
- **Experiments.** New features ship behind switches, with an "early adopter" setting,
  and a separate Nightly app.

Where Halterio is ahead: a native app with a measured performance budget, end-to-end
encrypted remote control with no account, native phone apps, Cloud computers, Computer
Use, the design canvas and Annotate.

### Done

Picked on 2026-11-14 as Phase 15 of the plan and merged with PR #257.

| # | Idea | State |
| --- | --- | --- |
| IM14 | Send later | ✅ Done (PR #262) |
| IM15 | Notification level per session, and the NEW divider | ✅ Done (PR #264) |
| IM16 | Diff review comforts: viewed marks, hide whitespace, file filter | ✅ Done (PR #259) |
| IM17 | Worktree environment: `.worktreeinclude`, variables per project, an Action before removal | ✅ Done (PR #258) |
| IM18 | Search in Settings | ✅ Done (PR #263) |
| IM19 | Terminal comforts: scrollback search, modifier-click links, copy on select | ✅ Done (PR #261) |
| IM20 | Turn reliability: start timeout, retries with backoff | ✅ Done (PR #260) |
| IM21 | Prompt library | ✅ Done (PR #265) |
| IM22 | A `halterio` CLI for people and scripts | ✅ Done, reduced first version (PR #326): `sessions list/new/send/log` with `--json` and `--wait`; not in v1: exec on a device, terminals, pull requests, archive/delete |
| IM23 | Update when idle: restart into a new version once no session has run for 15 minutes | ✅ Done (PR #321): Settings → About, off by default; proven on a Linux managed install, macOS and Windows swaps not run |
| IM25 | Storage page: what sessions, worktrees and uploads use on each device, and cleaning up | ✅ Done (PR #323): Settings → Storage, `GetStorageUsage`/`CleanUpStorage`, cleanup through `RemoveChatWorktree`'s guards, nothing automatic |

### Candidates

Not picked yet, and why:

| # | Idea | Halterio today | Size | Why not now |
| --- | --- | --- | --- | --- |
| IM24 | Limit how many sessions run at once; the rest wait in the queue | Two narrower caps exist: side chats per tree (`max_live_children`, Settings → General) and automation runs (`max_concurrent_runs`) | S–M | No one has asked; on Cloud the person may set the most machines agents run. Dropped from the 2026-11-20 push for touching the central send path |
| IM26 | Experiments page: ship unfinished features behind switches, with an "early adopter" setting | Single switches such as Annotate | S | Worth doing with the next experimental feature, not by itself |
| IM27 | Plugins beyond customizations: agent tools, pages and background jobs, with a marketplace | Customizations are further along than "local, UI only": a headless service half with programs and network (`service.luau`), pages in the sidebar, drawing in place of Halterio's own, hiding parts, a versioned API. Of this row's three asks, pages are built and background work is half built (on call, not on a timer) | L | A product direction, not an improvement. Needs the owner's decision |

### Already covered

| bb | Halterio |
| --- | --- |
| Keep Awake | IM2 |
| Resume an interrupted session after a restart, telling the agent what was cut off | IM28: the engine revives cut-off turns at boot and tells the agent (`recover_stale`, `revival_prompt` in `crates/engine/src/sessions.rs`) |
| Compact before resuming a thread whose cache expired | IM1 |
| Release notes in Settings | IM6 |
| Goals | IM3 |
| Large pastes become attachments, ↑ history with attachments | IM12 |
| Skip notifications for the thread you're viewing | IM13 |
| Archive with undo, restore a cleaned-up workspace | Settle with undo (T2), Recently deleted (IM13) |
| Multi-select in the sidebar | T7 |
| Drafts | T8 |
| Regenerate title | T9 |
| Edit a sent message, fork | Q12 |
| Handoff to another provider | Q10 |
| Agent annotations in the browser | Comment mode |
| Inline visualizations | `show_visual`, inline HTML (T10) |
| Secrets requested by agents | `request_secret` |
| Side chat, child threads that report to their parent | Phase 7 |
| Provider usage | Settings → Usage, plan-limit meters |
| Retry after subscription limits | Q8 |
| Setup script for a new worktree | The project Action marked "run on worktree create" |
| Cloud sandboxes that pause when idle | Cloud computers |
| bb Connect, multiple machines | Direct Link, Mesh, the account relay |
| Dock badge, notification click | Q3 |
| Message times | The hover timestamp under a row |

### Not taking

| bb | Why not |
| --- | --- |
| Account Pooler: rotate accounts when one hits its limit | Decided against: no automatic failover between subscription accounts ([design/agent-sign-in.md](design/agent-sign-in.md) §2) |
| Tasks board, Docs, Memory | A second large surface next to the inbox; issue trackers are on the "Not doing" list |
| Monaco file editor | A built-in editor is on the "Not doing" list |
| Split views with up to eight chats | Multiple windows (Q14) is the planned answer |
| Anonymous usage telemetry | Halterio sends none |
| Browser cookie import | The browser pane keeps its own sign-ins; importing other browsers' cookies is a security surface |

## From Orca, diri, Emdash and Traycer (reviewed 2026-11-15)

Four desktop apps for running coding agents in parallel, each with a worktree per agent:

- [Orca](https://orca.dev): MIT, by Stably. Desktop app with iOS and Android apps. Its
  [changelog](https://orca.dev/changelog) was read from 1.4.218 (September 30) to 1.4.259
  (November 14), with its docs index and five docs pages.
- [diri](https://diri.sh): AGPL-3.0, native Rust, macOS with a Linux beta. No account and
  no hosted relay. Its [release notes](https://diri.sh/whats-new/) were read from 0.9.0
  (October 1) to 0.11.5 (November 9), with the first 100,000 characters of its docs and
  its roadmap.
- [Emdash Classic](https://emdash.com/classic): Apache-2.0, by General Action. New work
  has moved to a cloud product for teams; Classic still gets fixes. Its
  [changelog](https://emdash.com/changelog) was read from 1.0 (April 24) to 1.2.10
  (October 30), with its docs index.
- [Traycer](https://traycer.ai): open-source desktop app with a phone app. Free for one
  person, $16–20 per user per month for teams, credits for its own inference. Its docs
  index, artifacts page, review guide, roadmap and Software Factory page were read. Its
  changelog was not.

Each feature was checked against Halterio's code and plan at `a599d0bb`. Only public
pages were read, not source. "Who has it" below is what those pages say. Sizes are
estimates.

### Strong points

- **Agents drive the in-app browser.** Orca, diri and Traycer all let the agent open,
  click and read pages in the app's own browser, and the person watches. This is the one
  feature three of the four have and Halterio lacks.
- **Rollback at three levels (Traycer).** One file, one turn, or everything the agent
  changed, with the conversation kept.
- **Notes as the plan (diri, Traycer).** A spec is a note. It splits into to-dos, a to-do
  starts an agent, and the agent writes its result back. Traycer adds tickets, reviews,
  comments and version history.
- **Agents for anything (diri, Orca, Emdash).** 22 to 34 CLI agents each, and a new one
  is a short definition file.
- **Voice both ways (diri).** It reads a finished answer aloud and takes the reply by
  voice, on the computer.

Where Halterio is ahead: end-to-end encrypted remote control with no SSH setup, Cloud
computers, Mesh, the design canvas, Annotate, automations that agents propose and a
person approves, and a measured performance budget.

### Done

Built by the 2026-11-20/21 push into `feat/open-work-2026-11` (PRs #307–#349), not
released yet:

| # | Idea | State |
| --- | --- | --- |
| IM31 | Read a finished answer aloud and reply by voice, for any agent | ✅ Done (PR #340): the OS voice, a button beside Copy, opt-in auto-read and reply by voice into dictation; off by default; not heard on macOS or Windows yet |
| IM32 | Folder trigger: an automation runs when a file lands in a folder | ✅ Done (PR #308): settle, a wait for finished downloads, a per-watch baseline, a persisted seen set; macOS/Windows watch backends unverified |
| IM34 | Chaining: one automation's result starts another, or several | ✅ Done (PR #312): "After another automation" trigger, outcome filter, `{{previous.*}}` vars, chains capped at five; A12 (watchers, workflows, fan-out) stays open |
| IM37 | Skills manager: install a skill once for every agent | ✅ Done (PR #327): Settings → Skills, folder or Git address into `~/.agents/skills` after showing SKILL.md; changes need Direct Link ([design/skills-manager.md](design/skills-manager.md)) |
| IM38 | Run a script or call a URL when a notification fires | ✅ Done (PR #310): Settings → Notifications; local-only RPCs, no shell, 30 s timeout, https or loopback only |
| IM40 | Answer an agent's question two ways and compare the forks | ✅ Done (PR #322): "Answer two ways" in the question panel; the session keeps one answer, a summary fork gets the other; untested with a real agent |
| IM42 | Dictation vocabulary (personal and per repository) and filler-word removal | ✅ Done (PR #330): applied after transcription, in Settings → Voice |
| IM43 | PDF and CSV viewers | ✅ Done (CSV/TSV as a table, PR #319; PDFs open in the default app, PR #320 — a renderer was 4.4 MB of binary, over the 2 MB budget) |
| IM46 | An HTTP request tab for the endpoint the agent built | ✅ Done (PR #324): user-driven, session dev servers one click away, credentials dropped across origins, redacted Add to chat; a live remote/Cloud check still open |
| IM47 | Comment mode also sends the element's HTML, computed styles, a cropped screenshot and its source line | ✅ Text half done (PR #318): HTML outline, computed styles, dev-tool source line, local addresses only; the cropped screenshot (a Mac-only WKWebView snapshot) is still open |
| IM49 | Saved launches on a shortcut: agent, project, prompt, fresh worktree | ✅ Done (PR #317): nine launch slots in Settings → Shortcuts → Saved launches; an end-to-end key press is unverified |

### Candidates

| # | Idea | Who has it | Halterio today | Size |
| --- | --- | --- | --- | --- |
| IM29 | Agents drive the in-app browser: navigate, click, type, read the page and its console | Orca, diri, Traycer | Absent. Computer Use and the `design_*` tools cover part. Was "Not taking" in the Synara review as too large | L |
| IM30 | Notes and to-dos that start an agent, with the result written back | diri, Traycer | The Hive overlaps: each bug keeps NOTES.md, starts crew sessions and gets reports written back (`crates/engine/src/hive.rs`). What's missing is the split into to-dos and the result written into the note | L |
| IM33 | Wake the computer for a scheduled run | diri | Absent on the user's computer. Keep awake (IM2) holds it awake; the edge wakes Cloud computers | M |
| IM35 | Error and incident triggers (Sentry, PagerDuty, Datadog) | Traycer | The "Triage Sentry errors" automation template and the Sentry tool preset cover the polling case (`crates/proto/src/automations/templates.rs`); the webhook trigger (T12/HB1) would carry the push case | M |
| IM36 | Mark each diff line as written by an agent or by a person | Orca | Absent. The only per-turn record is an in-memory turn-start tree per chat (`crates/engine/src/diff_sync.rs`); this needs new persistent snapshot storage | L |
| IM39 | Share a session with teammates, who comment and steer | Traycer | Absent. No invite and no comments from another person | L |
| IM41 | Add any CLI agent with a short definition file | diri, Orca, Emdash | Nine built-in agents. Others run only in a terminal, with status over OSC 7501. The agent identity is the closed enum `HarnessId` (`crates/proto/src/agent.rs`), used in about 2,390 places and by the phone and web apps | L |
| IM44 | GitLab merge requests | Emdash | GitHub only — but a provider boundary already exists (`ChangeRequestProvider` in `crates/engine/src/source_control.rs`), with GitHub as its only implementation | L |
| IM45 | A drop-down terminal on a global hotkey | diri | A system-wide hot key already ships for Annotate on all three OSes, single-shortcut only (`crates/ui/src/annotate/hotkey.rs`). T19 (the double-⇧ snapshot) is an unscheduled row, not planned work | S–M |
| IM48 | Move one conversation between chat and the agent's own terminal UI | Orca, Emdash, Traycer | CLI sessions import (Q10) and terminals report agent status. No switch in place | L |

Suggested order: IM29, IM11 and IM30 are the large ones worth a design. IM33 stands
alone, but a scheduled wake needs root on macOS and Linux (a privileged helper or an
admin prompt), so it is neither small nor decision-free.

Notes on the larger ones:

- **IM29** needs the design that
  [research/diri-sidebar-browser-plan.md](research/diri-sidebar-browser-plan.md) deferred:
  agent control of a WebKit tab, and which pages an agent may touch. The browser pane
  shows arbitrary sites, so the trust boundary in
  [design/browser-annotations.md](design/browser-annotations.md) applies.
- **IM30** has to stay a note, not a board. Kanban boards and a task backlog are on the
  "Not taking" lists above.
- **IM35** depends on T12 and on a decision about the edge receiving third-party
  webhooks ([design/halterio-bot.md](design/halterio-bot.md) proposes an edge intake).
- **IM39** needs sessions shared between people and a rule for who may steer. Today a
  workspace syncs one person's devices in practice, but the edge already lets every
  member of a WorkOS organization read and write its workspace rooms
  (`edge/src/auth.ts`, `edge/src/session-room.ts`); what's missing is the invite and
  per-session access, not the membership check.

### Seen again

Earlier candidates that these products also have:

| # | Idea | Who has it now |
| --- | --- | --- |
| IM11 | Workspace rollback | Traycer: undo one file, one turn or everything |
| IM27 | Plugins | Orca (themes, editors, panels), diri (Lua in `init.lua`) |

### Already covered

| Their feature | Halterio |
| --- | --- |
| A worktree per agent | Worktree sessions, `create_chat { worktree }` (O1) |
| A coordinator agent with workers | Agent orchestration (Phase 7) |
| Agents message each other across tasks and machines | `send_message`, Mesh |
| iOS Simulator and Android Emulator beside the agent | The Simulators pane and the `simulator_*` tools |
| Computer use in the background, without taking the pointer | Computer Use app mode (macOS, Windows) |
| Phone app | The iOS and Android apps |
| Scheduled automations with history, templates and reruns | Automations (Phase 4) |
| Remote machines, cloud VMs | Direct Link, Mesh, Cloud computers |
| Open a remote dev server locally | Project previews ([preview-networking.md](preview-networking.md)) |
| Diff comments sent back to the agent | Code review (C2) |
| Changed files per turn | The "this turn" scope in Changes |
| Commit and pull request drafting, CI checks, fix a failing check in chat | Q9, the pull request pane, IM4 |
| Queue with reorder and edit | The message queue |
| Plan limits with reset times, several accounts | Settings → Usage, Q11 |
| Change model or agent mid-chat | Q10 handoff brief |
| Install and update agents from the app | Settings → Providers |
| Setup and teardown scripts, variables per project | Project Actions, IM17 |
| Session history of CLI chats | Q10 import |
| Dictation | Parakeet v3 on this computer |
| Element comments in the browser | Comment mode |
| Mermaid, Markdown and image previews | The file preview and the transcript |
| Prompt library | IM21 |
| Resource monitor | Settings → About → Performance (Q2) |
| Hibernate idle agents | The engine's idle reaper ends parked agent processes; the next message resumes them |
| Keep awake, goals, chat export, settings search, tray icon | IM2, IM3, IM7, IM18, the engine's tray icon |
| Interactive pages, canvases and wireframes | `show_visual`, inline HTML (T10), the design canvas |

Already planned: split panes are answered by multiple windows (Q14).

### Not taking

| Their feature | Why not |
| --- | --- |
| Built-in editor with language servers, Git graph (Orca, Emdash) | On the "Not doing" list ([design/quality-of-life.md](design/quality-of-life.md) §4) |
| Issue tracker panels: Linear, Jira and eight more (Orca, Emdash) | On the "Not doing" list. An automation with a Linear trigger covers the common case |
| Token cost estimates, a shareable usage image (diri, Orca) | Token usage display is excluded. Plan-limit meters stay |
| Move a chat to another account or model when a limit is hit (Traycer, diri, Orca) | Decided against ([design/agent-sign-in.md](design/agent-sign-in.md) §2) |
| Browser password manager, cookie and password import (Orca, Traycer) | A security surface, as in the bb review |
| Kanban board and workspace status columns (Traycer, Orca) | A second large surface next to the inbox |
| Sparse checkout explorer, editable CSV tables (Orca) | Editor features |

## From pine (reviewed 2026-12-03)

[pine](https://github.com/pmndre/pine) ([site](https://pine.pmnd.re)) is an MIT-licensed
daemon for agents that wake on events as well as on chat, built on the pi coding agent. It
has an Electron desktop app, a terminal UI, a phone app (Capacitor; it shows a computer's
pine and runs none itself), a web client and a Telegram bot. The repository was created on
2026-11-10 and ships several pre-releases a day. Models are the user's own: Claude, ChatGPT
or Copilot plans, API keys, local servers, or other agent CLIs over ACP with their own tools
turned off.

Unlike the earlier reviews, the source was read: its docs (about 8,000 lines) and the
modules behind each feature below, at commit `69c1545`. Each feature was checked against
Halterio's code at `25644bc1`. Sizes are estimates.

### Strong points

- **Events wake agents.** 25 source types: web pages and APIs (rendered, with a CSS
  selector and number parsing), feeds, calendars, IMAP mail, Slack, Telegram, Matrix,
  Discord, webhooks, SSE and WebSocket streams, MQTT, FTP and SMTP for cameras, syslog,
  devices joining the network, and the computer itself (sleep, lock, power, disks). A
  source type is one `.ts` file with a schema, and the main agent can write a new one.
- **Bursts become one turn.** A subscription throttles or debounces, and a burst arrives
  as one message with the last 20 events and a count. Nothing is dropped.
- **Trust by where text came from.** Once a conversation has read outside content (a web
  page, mail, an MCP server marked `taints`), sending anything out asks the person. No
  model judges tool calls.
- **Modes backed by the OS sandbox.** `safe`, `manual` and `plan` run in `sandbox-exec` on
  macOS and bubblewrap on Linux (WSL on Windows), for pine's own tools and for the
  third-party CLIs it runs.
- **Checked work.** `/goal` asks a separate model with no tools whether the goal is met
  (MET, CONTINUE or BLOCKED; anything else pauses). `/swarm` runs a lead over a shared
  board until a checker that did none of the work accepts the result.
- **Undo with files.** `/undo` takes back the last message and the files it changed, from
  git trees saved before and after each message, and the undo itself can be redone.

Where Halterio is ahead: what happens around a run (outcomes, run history with skip
reasons, failure back-off and auto-pause, chaining, `stopWhen`, preflight fan-out,
approval of agent-made automations as a diff), phones (notifications with Allow and Deny,
Live Activity, voice, app lock; pine's phone app has none of these), computer use
(agent-desktop, Wayland; pine needs X11), customizations that replace parts of the window
(pine's views draw one panel), native harnesses with their own tools, Hive leads that start
fresh sessions with a brief, the Q10 handoff brief, and Cloud computers.

### Found on the way

pine's sandboxed modes made us check our own. The unattended profiles "Read only" and
"Can edit" are not enforced for Claude Code or Codex, although the automation editor and
[design/automations.md](design/automations.md) say they are: the Claude adapter allows
every tool request (`handle_control_request` in `crates/harness/src/claude/mod.rs`) and
Codex is forced to `danger-full-access` (`crates/harness/src/codex/mod.rs`). This is a
bug, not an idea, fixed in PR #435.

### Improve what Halterio has

| # | Idea | pine | Halterio today | Size |
| --- | --- | --- | --- | --- |
| IM50 | An independent check before a goal counts as met | A tool-less judge after each round, on its own model if set (`src/goals.ts`) | The agent ends its own goal with `goal_update achieved`; "no second model judges" ([design/goals.md](design/goals.md)) | S |
| IM51 | A burst of trigger events becomes one run, not skipped runs | `throttle` / `debounce`, last 20 events plus a count, nothing dropped | One run per file; over `maxRunsPerHour` the rest are recorded as skipped and never handled ([design/automations.md](design/automations.md), folder trigger). Coalescing exists only for pull request events | S–M |
| IM52 | Recurring watches | `subscribe` keeps delivering until stopped; asks only when a source opens something new | `watch` fires once, pull request, git and one-time triggers only, five per chat (`crates/engine/src/automations/watchers.rs`) | M |
| IM53 | A `manual` tool: agents search Halterio's docs | BM25 over every heading and table row, with synonyms (`src/manual.ts`) | Claude Code keeps the first 4,096 characters of our MCP instructions; they are about 6,300 ([mcp.md](mcp.md)) | S–M |
| IM54 | Stop a dev server from its row, and tell the agent what is still running | A stop button; the agent's next message lists what it left running | Servers rows only open a tab (`crates/ui/src/shell/session_servers.rs`) | S |
| IM55 | Folder trigger: retry a missing folder, and pass images to the model | Retries a folder it can't watch about once a minute; attaches pictures to the event | A folder missing at engine start stays idle until the automation is saved again; the run gets the path only | S |

### New ideas

| # | Idea | pine | Halterio today | Size |
| --- | --- | --- | --- | --- |
| IM56 | Mark a session that read outside content, and ask before it sends anything out | `security.md` §4: after a web page, mail or a tainting MCP result, `git push`, network commands and sending tools ask | Absent at run time. Automation event text is wrapped as untrusted, nothing more | M |
| IM57 | More triggers: a web page or API changes, a feed, a calendar, IMAP mail, the computer sleeps or wakes | 25 source types with shared polling, back-off, ETag requests and a "failing since" line | Schedule, Git, PR, Linear, Folder, Automation, Manual, Webhook (`crates/proto/src/automations.rs`) | L |
| IM58 | An agent writes a new trigger type | One file exporting a schema and a `plan()` whose "does" lines the person approves; refused after outside content | Absent. The preflight script filters events from existing triggers only | L |
| IM59 | A local webhook address with a token or HMAC | `POST /hook/<name>`, 120 a minute | The webhook trigger needs a shell to run `halterio automations deliver` | S–M |
| IM60 | Set up by asking: an agent adds an MCP server, connector or skill, and the person approves | Checked tool calls that show what they will do, scoped to one conversation, one agent or all | Only automations can be proposed this way; connectors and skills are Settings-only | M |
| IM61 | A checked swarm: claimable tasks with dependencies, and a checker that did none of the work | Boards (`claim`, `after`, one answer for every blocked task), `/swarm`, `check`, `verify` | The Hive keeps `NOTES.md`, `CREW.md` and reports; side chats grade themselves through `report_result` | L |
| IM62 | An HTTP control API with an event stream, for scripts and other UIs | REST on localhost with `GET /events/stream`, prompts with `whenBusy: "steer"`, approvals | `halterio sessions …`, marked experimental | M |
| IM63 | A personal Telegram bot | Paired with a six-digit code confirmed on the computer; approvals and questions as buttons; polls, opens no port | Absent. [design/halterio-bot.md](design/halterio-bot.md) routes chat apps through the edge to a Cloud computer | M |
| IM64 | Fold abandoned worktrees after N days | Commits the work to its branch and removes the folder after 7 days ([cleanup](https://github.com/pmndre/pine/blob/main/docs/references/cleanup.md)) | "Nothing is removed automatically" ([design/storage.md](design/storage.md)) | M |
| IM65 | A "Try it" mock of the app on the landing page | A clickable app with six made-up agents and no model behind it | Screenshots and motion only | S–M |

Suggested order: the sandbox fix (PR #435) first, then IM50, IM51 and IM53 (small, and each closes a
gap in something already shipped), then IM11 with pine's snapshot design (below) and IM56.
IM57 and IM58 belong together: a few built-in sources first, written as the same kind of
file an agent would write.

Notes on the larger ones:

- **IM56** fits Claude Code well: the adapter already sees every tool request, so a chat
  can be marked when WebFetch, WebSearch, a browser tool or a page preview runs. Codex
  needs an approval policy other than `never` first, which ties it to the sandbox fix.
- **IM58** needs the trust rule pine uses: a new type is refused in a conversation that
  has read outside content, and its approval shows what it reads and where it connects.
- **IM60** has the pattern already: `create_automation` makes a pending change the person
  approves as a diff ([mcp.md](mcp.md)).
- **IM61** must not become a board UI. Kanban boards are on the "Not taking" list above;
  the tasks live in the Hive's files.

### Seen again

| # | Idea | What pine adds |
| --- | --- | --- |
| IM11 | Workspace snapshot and rollback | A design to copy (`src/snapshots.ts`): a git tree before and after each message in pine's own git folder (so non-repositories work), restore only the files that changed between the two through a separate index, the repository's hooks and filters off, the current state saved first so the undo can be redone, limits of 2 MB a file, 50,000 files and 512 MB. Halterio already has the costly half: `crates/engine/src/diff_sync/turn_snapshot.rs` writes objects to a private store. Missing: the end-of-turn tree, a saved history and the restore |
| IM29 | Agents drive the in-app browser | The person and the agent share one browser, so the person signs in or solves a captcha for it; a Chrome extension hands over the person's own tabs in a tab group |
| IM41 | Any CLI agent | Installs from the ACP Registry with checksums and npm install scripts off. A registry-driven installer may be a lighter route than a definition file |
| WA8 | The web app over Direct Link | The web client pairs with the desktop app by QR code, peer to peer, with four digits to compare; no account |

### Already covered

| Their feature | Halterio |
| --- | --- |
| Schedules, repeating and once | Automations |
| A worktree per conversation, diffs, a terminal, background commands | Worktree sessions, Changes, terminals, Servers rows |
| Delegation and parallel sub-agents | Agent orchestration (Phase 7), Mesh |
| Per-agent memory files | Hive bugs (`NOTES.md`, playbooks) |
| Secrets asked in a dialog, never through the model | Secret requests (`secretRef`) |
| Plan limits read from the provider | Settings → Usage, and the turn resumes after the limit (`limit_resume.rs`) |
| Phone app paired with the computer | The iOS and Android apps |
| Desktop computer use | agent-desktop, Computer Use |
| MCP servers, skills | Connectors (IM9), the skills manager (IM37) |
| VS Code color themes | The theme importer |
| Dictation | Parakeet v3, on the computer and from the phone |

### Not taking

| Their feature | Why not |
| --- | --- |
| A terminal UI | Halterio's surfaces are the desktop, phone and web apps |
| Views: a script that draws one panel | Customizations already add to or replace parts of the window. A fleet-wide state feed for the `#panel` slot is the part worth keeping in mind |
| Other vendors' CLIs as plain models over ACP, with their own tools off | Halterio runs each CLI with its own tools on purpose |
| Modbus, ONVIF, serial ports, FTP and SMTP servers as event sources | Home-automation sources, far from coding work |
| Routes that answer with one model call or a typed decision, without an agent | Interesting for cost, but a second automation language next to preflight scripts and `stopWhen` |
