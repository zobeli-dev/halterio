# Agent orchestration

Status: in progress (started 2026-11-03; proposed 2026-10-24). Tasks are tracked as
**O1–O9** in [IMPLEMENTATION_PLAN.md](../IMPLEMENTATION_PLAN.md#phase-7-agent-orchestration);
the order of work is in [§9](#9-execution-plan).

Halterio already lets one agent delegate to others through the Halterio MCP server
([mcp.md](../mcp.md)). This document covers what that layer is missing and how to add
it without changing what already works.

## 1. What exists today

| Capability | Where |
| --- | --- |
| A chat creates children on any connected harness, whatever provider it runs on | `crates/mcp/src/tools.rs` `create_chat` |
| Parallel fan-out: `create_chats` / `send_messages` start up to 32 requests concurrently, with per-request results | `tools.rs` `batch`, `MAX_BATCH` |
| Steering a running child through its live mailbox, without interrupting tools | `send_message` mode `auto`; live tests `steering_live`, `steer_now_live` |
| Control loop: `wait_for_turn`, `read_chat`, `respond_to_input`, `interrupt_chat`, `archive_chat` | `tools.rs` |
| Honest status: `awaitingInput`, `errored`, `interrupted`, `timedOut`, stale ≠ done | [program-status.md](../program-status.md) |
| Native subagents (Codex, Devin, OpenCode, …) as spawn chips with nested transcripts | `crates/harness/src/codex/subagents.rs`, `acp/subagent.rs` |
| Background subagents survive their parent's turn | `crates/engine/tests/subagent_idle_reap.rs` |
| Cloud children on the user's Cloud computer (HC11) | `create_chat { cloud: true }`, [cloud-computer.md](cloud-computer.md#agents-on-a-cloud-computer) |
| Children listed under the open chat | `crates/ui/src/shell/session_lanes.rs` (lanes card) |
| Host-side worktree creation for a run | `RunRequest.worktree` → `doc_host.rs` `materialize_worktree`; `tests/worktree_on_run.rs` |

## 2. Gaps

1. **Children can't get their own worktree.** `create_chat` only takes `cwd` (an
   *existing* path), and the MCP run path sends `worktree: None`. Children started in
   parallel on the same device all edit one checkout.
2. **No wait-for-any.** `wait_for_turn` watches one chat. A parent with N children
   waits on them one after another, or blocks on the whole batch. It can't react to
   whichever finishes first.
3. **Parents are never woken.** If a parent starts children with `wait=false` and ends
   its turn, nothing tells it when they finish. The work sits there until a human
   comes back.
4. **Side chats never trigger notifications.** `desktop_notify.rs` skips any chat that
   isn't top level (`Chat::is_top_level`), including `AwaitingInput` and `Errored`.
   The sidebar hides children too. A child blocked on a question is invisible unless
   someone opens its parent.
5. **No structured results.** A child's outcome is prose in its transcript. The parent
   re-reads it with `read_chat` and decides on its own whether "done" means done.
6. **No hand-back.** `get_chat` returns `cwd` and `branch`, but not what changed. It
   doesn't say whether the child's checkout is a Halterio worktree, how it diverges
   from its base, or how to clean it up.
7. **Delegation is fixed at one level**, and there's no cap on how many children a
   chat runs at once. `MAX_BATCH` limits one call, not the total.

Scheduled and event-triggered runs are out of scope here. They belong to
[Automations](../IMPLEMENTATION_PLAN.md#phase-4-automations-new-feature) (A1–A5),
which should reuse O1's worktree option for its checkout mode.

## 3. Goals and non-goals

Goals:

- A parent can safely fan out N coding children on one machine.
- Results get back to the parent without polling, and without a human babysitting.
- A human can always see a child that is blocked, and can always stop it.
- Every change works for every harness, because it lives in the MCP server and the
  engine, not in per-harness code.

Non-goals:

- A workflow DSL or DAG engine. The orchestrating agent is the planner.
- Automatic merging of child branches. Merging stays an explicit act by the parent
  agent or the human.
- Changing the Cloud edge's `too_deep` rule (Cloud delegates stay one level deep).

## 4. Design

New code goes in new modules, following AGENTS.md: `crates/mcp/src/orchestration.rs`
for tools and `crates/engine/src/parent_wake.rs` for the engine watcher. Edits to
the large shared files stay at the call sites.

### O1. Worktree per child

Add `worktree` to `create_chat` (and so to each `create_chats` request):

```jsonc
"worktree": {
  "oneOf": [
    { "type": "boolean" },                       // true → base "HEAD"
    { "type": "object", "properties": { "base": { "type": "string" } } }
  ],
  "description": "Run the child in a fresh halterio/<name> worktree off base (default HEAD)."
}
```

- The first `Run` the child receives carries
  `WorktreeSpec { repo_path: space.path, base, space_id }`. The host materializes it
  at drain time (`doc_host.rs`), exactly as the composer's **New worktree** does.
  Later runs reuse the checkout (`worktree_on_run.rs` already covers this).
- `worktree` requires a `project` that is a git repo, and a `prompt`. Without a prompt
  there's no first Run to carry the spec. Refuse before any writes, in the same way
  `kind` validation does.
- `worktree` and `cwd` are mutually exclusive. With `cloud: true` the worktree is made in
  the Cloud computer's clone of the project, and `true` branches off what GitHub has
  (`origin/HEAD` after a fetch).
- Default `HEAD`, not the parent's branch name. This mirrors the composer's 2026-08-19
  fix, where a missing base must not silently drop isolation.
- Note in the tool description: children that share the parent's checkout must not
  edit the same files. Prefer `worktree` for parallel writers.

### O2. `wait_for_chats`

```jsonc
wait_for_chats {
  "chats": ["id-or-title", …],    // 1..=MAX_BATCH
  "until": "any" | "all",         // default "any"
  "timeout_secs": 600
}
→ { "settled": [{ chatId, title, turn }], "pending": [chatId, …], "timedOut": bool }
```

- Built on the existing per-chat `await_turn` / `await_pending_turn`. `any` is a
  `select_all` over the futures, and `all` is `join_all` with the shared deadline.
- `any` returns *every* chat that has settled by the time the first one does, so a
  parent looping on `wait_for_chats` never misses a turn that finished at the same
  moment.
- `awaitingInput` counts as settled. That's the moment the parent needs to act
  (`respond_to_input`).
- Keep `wait_for_turn` unchanged.
- As built after step 4: a `rejected` outcome counts as settled too. Every wait
  on a turn this connection sent also polls the send's command
  (`GetCommandStatus`), so a first Run the host rejects (a worktree it couldn't
  make) settles at once with the host's `reason`. See Step 4 results.

### O3. Parent wake-up ("report back")

A new `create_chat` option, `report: true`, which is the default for `kind: "side"`
chats created by an agent:

- An engine watcher (`parent_wake.rs`) follows session transitions with the same
  baseline logic as `desktop_notify.rs` (`SessionNotificationState::ping_since`):
  `Done`, `Request` (awaitingInput) and `Attention` (errored).
- On a transition for a reporting child, the engine delivers a message to the parent
  through the existing send path: `run` if the parent is idle, `steer` if it's working.
  The routing header follows the agent-to-agent format:

  ```
  [Side chat <title> (<id8>) finished: completed]
  <result summary (O5) or the last reply, truncated to ~1 KB>
  Use read_chat / get_chat for details.
  ```

- Guards:
  - **Once per turn.** The key is `(child id, lastCompletedTurn)`, persisted, so an
    engine restart doesn't replay old reports.
  - **Only for parent-driven turns.** A human typing directly into a child doesn't wake
    the parent agent.
  - **Coalescing.** Reports arriving within ~2 s of each other go into one message, so
    a 10-way fan-out doesn't trigger 10 parent turns.
  - **Suppressed while the parent is blocked waiting.** If the parent is inside a
    `wait_for_*` call on that child, the wait already returns the result.
  - **Never for archived parents.** Unarchiving on send (`tests/unarchive_on_send.rs`)
    must not resurrect a chat the human put away.
- Off switch: Settings → Agents → "Let side chats report back to their parent" (default
  on), and `report: false` per chat.

### O4. Children reach the human

- `desktop_notify.rs`: side chats still don't ping for `Done`, but **do** ping for
  `Request` and `Attention`. The title reads "<parent> › <child>", and clicking it opens
  the child in the right pane.
- Sidebar parent row (`shell/spaces.rs`): a compact rollup such as `3 side · 1 needs
  you`. The parent row moves into the **Needs you** attention group (S5) whenever any
  child is `awaitingInput`.
- Lanes card (`session_lanes.rs`): show each side chat's harness badge, worktree branch
  (O1) and status pill, plus a "Stop all" action that interrupts every running child.
- Fixture: extend `crates/ui/examples/sidebar-fixture.rs` with a parent that has
  running, blocked and finished children.

As built (2026-11-04, step 5):

- **Banners and chimes.** `desktop_notify::chat_ping` is the one rule: a top-level chat
  rings for everything, a side chat only for `Request` and `Attention`; its `Done` goes
  to the parent agent (O3). The app's chimes and Dock bounce use the same rule
  (`ping_for`), so sound and banner agree. `banner_title` gives "<parent> › <child>",
  or the child's own title when its parent isn't listed. A click opens the parent and
  the side chat in its right pane (`Shell::open_chat_for_attention`); with no window,
  the parent is selected. "Background only" still holds banners while an app window is
  focused.
- **Needs you.** A parent that is working or idle while a live side chat waits on an
  answer is grouped as if it were waiting itself (`side_chat_attention::escalate`).
  That covers the By attention group, Next needs you (⌘⇧J), the app icon's count and the
  opt-in Working shelf (such a parent leaves the shelf). Only grouping escalates: the
  row's own dot and word stay the parent's. Next needs you on such a parent opens its
  blocked side chat beside it, and brings it back if it was closed.
- **Rollup.** The parent row's corner leads with `3 side · 1 needs you` (live side chats;
  the count in the waiting color). Compact rows show only the "needs you" part, and only
  when there is one. The row's accessible label carries it too.
- **Lanes card.** Side chats waiting on an answer lead, then failed ones, then the rest
  by activity. Each row has its harness mark, its branch under the title when it isn't
  the parent's (an O1 worktree), and a status pill (Running, Needs you, Failed, Done;
  idle rows keep their time). **Stop all** in the heading interrupts every side chat
  that is working or waiting on an answer, through the composer's own Stop path, so it
  works for side chats on other devices too. No new RPC.
- **The O3 switch** is under Settings → General → Side chats ("Let side chats report back
  to their parent"), not Settings → Agents, which is now the Accounts page. It writes
  `sideChatsReportBack` in this device's `ui-settings.json`, which `parent_wake` reads.
  Until now the app dropped that key whenever it saved its settings.
- **On Android.** The rules are shared with the iOS app in `crates/mobile-link`
  (`side_chats.rs`, `chat_families`): side chats leave the Sessions list, a working or idle
  parent with a live side chat waiting on an answer groups as Needs you (and counts in the
  tab badge) while its own status stays its own, and the rollup, order, pills, own-branch
  rule and Stop all ids match the desktop's. The parent row carries the rollup and a strip
  ("Side chat needs you · <child>", its question, Open) for the side chat that has waited
  longest. The parent session has a side chats chip (and ⋯ → Side chats) opening a sheet
  with harness, branch, pill and Stop all (the Stop button's `interrupt`, per side chat). A
  side chat opens on top of its parent; its subtitle reads "Side chat of <parent>", and the
  existing request card answers its question. Left out: notifications. The app has none for
  any session state: Direct Link is only up while the app is open, so a banner would need a
  push service.
- **On iOS** (`apps/ios`): the same `chatFamilies` rules over the phone's own statuses,
  with the same screens as Android: the rollup and "Side chat needs you" strip on the
  parent row (and above the parent's composer), a header chip and ⋯ → Side chats opening
  a sheet with Stop all (the interrupt `QueueCommand`), and a side chat pushed on top of
  its parent so Back lands there. Also left out: notifications, a Next needs you
  shortcut and the O3 switch.

### O5. Structured results

- A new tool, available only to chats that have a parent:

  ```jsonc
  report_result {
    "status": "done" | "blocked" | "failed",
    "summary": "string (≤ 2 KB)",
    "artifacts": { "branch"?: "…", "files"?: ["…"], "prUrl"?: "…", "notes"?: "…" }
  }
  ```

- The tool stores a `result` message part in the child's doc, a system entry like the
  `fork` part, and the transcript renders it as a result card. The latest result is
  returned by `get_chat`, `wait_for_turn`, `wait_for_chats` and the O3 report.
- The tool description and the first-prompt preamble for agent-created children say:
  "When you finish, call `report_result`." It's optional. Without it, the parent falls
  back to the last reply, as it does today.

As built (2026-11-04, step 3):

- **One name, two tools.** Side chats and automation runs both call `report_result`,
  but a chat is offered exactly one of them: an automation run keeps its own (statuses
  `done | no_action | blocked | failed`, summary only, `ReportAutomationResult`), and a
  chat whose host stamped `HALTERIO_PARENT_CHAT_ID` on its MCP server gets the side
  chat's (`crates/mcp/src/tools/orchestration.rs`, `ReportSideChatResult`). A run has
  no parent, so the two never meet. One name means one habit for the model ("when you
  finish, call `report_result`") instead of two tools to tell apart.
- `ReportSideChatResult` runs on the child's host (`crates/engine/src/side_result.rs`),
  refuses chats without a parent and checks the limits again (summary and notes ≤ 2 KB,
  ≤ 200 files, an http(s) `prUrl`). It appends a system entry with one `result` part
  (`MessagePart::Result`, stored as `resultStatus`/`summary`/`artifacts`); it doesn't
  ride the live run, so it works for every harness. Too-long input is refused, not cut.
- **Which result counts:** the newest one since the last message sent to the chat
  (`halterio_doc::current_result`). The waits and the O3 report use that, so a result
  from an earlier task is never passed off as this one; `get_chat` shows the newest of
  any turn with `current: true|false`.
- **The prompt, not only the tool.** Claude defers MCP tools, so a child sees
  `report_result` only by name, and the first live round showed Haiku children ignoring
  the server instructions (0 of 2). Now a parent's messages to its side chat, the
  `create_chat` first prompt included, carry the routing header
  `[Message from Halterio chat <title> (<id8>), your parent. Before your final reply, call
  the Halterio report_result tool …]`. The transcript shows it as "Message from
  <title>", and the titler skips it. The server instructions say the same for side chats,
  though until O9 that paragraph came after Claude Code's 4,096-character cut (see O9
  results).

### O6. Hand-back and cleanup

- `get_chat` gains a `checkout` object:

  ```jsonc
  "checkout": {
    "kind": "project" | "worktree" | "cloud",
    "path": "…", "branch": "halterio/…", "base": { "ref": "main", "sha": "…" },
    "ahead": 3, "unmerged": 3, "dirty": true,
    "diffStat": { "files": 4, "insertions": 120, "deletions": 8 }
  }
  ```

  As built, one new RPC on the chat's host, `GetChatCheckout`
  (`crates/engine/src/chat_checkout.rs`), answers it: the existing diff RPCs take a
  cwd and know nothing of bases or other branches. `base` is the project checkout's
  branch and its merge base with the worktree; `diffStat` is the branch's changes
  since then plus what's uncommitted (the Changes pane's "Branch changes" capture);
  `unmerged` counts commits on no other local or remote branch, less those
  `git cherry` finds already applied to the base. A host that can't answer gives
  `{error}`, never a failed `get_chat`.
- `archive_chat { remove_worktree: true }` calls `RemoveChatWorktree` on the host
  first, which removes the worktree with `delete_worktree` (deleting only
  `halterio/…` branches), then archives. It refuses, and nothing is archived, when the
  checkout is dirty, has unmerged commits, or other unarchived chats work in it,
  unless `force: true`. The project checkout is never removed, and the MCP refuses
  while the chat is working.
- Merging stays out of the tools. The parent merges or cherry-picks with git in its own
  checkout, or opens a PR. The tool description says this.
- A finished worktree child's wait result (`handBack`) and its report say how to
  hand it back, ending with archive_chat. Claude defers MCP tools, so a parent that
  never loaded `archive_chat` learns it there (see the step 4 results).

### O7. Delegation depth and budgets

- Setting `orchestration.maxDepth`: 1 (default, today's behavior), up to 3. Enforced by
  walking `parent_chat_id` up to the root, in `tools.rs` and in the engine's
  `createChat` mutate. Today the guard exists only in the MCP server, so a raw `Mutate`
  can bypass it.
- Setting `orchestration.maxLiveChildren` (default 8) per root chat. Counts the root's
  whole subtree that is `working`. `create_chat(s)` refuses past the cap with a message
  that names the running children, so the agent can wait or archive them.
- Kinds and display for depth > 1: grandchildren are side chats of their parent, the
  lanes card shows one level at a time, and O3 reports go up one level only, never to
  the root directly.
- Cloud is unchanged: the edge still answers `too_deep` past one level, and the MCP
  error says so.

As built (2026-11-04, step 6):

- **The settings** live under `orchestration` in the device's `ui-settings.json`, next to
  `sideChatsReportBack`, as `{maxDepth, maxLiveChildren}` (1–3 and 1–64; defaults 1 and
  8), with two choices in Settings → General → Side chats ("How deep side chats go",
  "Side chats running at once"). `halterio_proto::orchestration` holds the type, the
  clamping, the tree walks (`depth`, `root_of`, `descendants`) and the refusal texts, so
  the engine, the MCP server and the app agree. The MCP server reads them with a new
  LocalOnly RPC, `GetOrchestrationSettings`. The per-device cap of §9 decision 3 would
  be a sibling key in the same object.
- **Depth** is enforced twice. The MCP server (`crates/mcp/src/tools/delegation.rs`)
  refuses before any write when the chat it speaks for is `maxDepth` levels down, or
  the new chat's parent is. The engine (`crates/engine/src/delegation.rs`) applies the
  same rule to every `Mutate createChat` (its `parentChatId`, plus `agentOrigin.chatId`
  when an agent asks), before it forwards one to a paired host, so a raw IPC call
  can't go around it. The person's own "new side chat" goes through the same mutate,
  so at the default it can't hang a side chat under a side chat either. `ForkSideChat`
  is left alone: it copies a transcript for the person and starts no run, and a fork
  of a side chat nesting under it is existing, tested behavior. A parent this engine doesn't know counts as top level.
- **The budget** is the MCP server's, as §4 says (`create_chat(s)` refuses). It counts
  the root's whole tree with a turn open: working, and also waiting on an answer,
  since that turn resumes. Archived chats count too: unlike the doc's "wait or archive
  them", archiving doesn't stop a turn, so it would free a place while the child keeps
  running; the refusal says to wait (`wait_for_chats`) or `interrupt_chat` instead. A
  chat counts from the moment it passes the check: this connection keeps the chats it
  created as "starting" until their session row appears (at most 2 minutes, which lets
  a rejected first Run go), and `create_chats` requests take their places one at a
  time, so a fan-out can't overshoot before any child has started. Chats created
  without a prompt, and standalone `kind: "chat"` sessions, aren't counted.
- **Deeper trees.** A grandchild is a side chat of its parent in every way: its
  parent's MCP server creates it, attributes its prompts (the O5 header), and alone
  hands back its worktree (O6). `parent_wake` already reported to `parentChatId`, so
  reports go one level up. Two changes keep the chain going: a report-driven turn
  still counts as driven by the parent (`driver` skips the watcher's own reports when
  it looks for who sent the latest prompt), so the middle chat's turn reports to the
  root when it ends; and a report to a parent that is itself a side chat ends by
  reminding it to call `report_result`. On the desktop, the lanes card and the
  rollup's "3 side" stay one level deep, while Needs you, the "1 needs you" count,
  Next needs you, Stop all and the Dock count cover the whole tree, and a
  grandchild's banner opens it beside the top-level chat
  (`side_chat_attention.rs`). The phones' shared rules in `crates/mobile-link` do the
  same.
- **Cloud**: a chat on a Cloud computer follows `maxDepth` like any device's. Only a
  delegated chat on an old per-chat Cloud machine is refused with `too_deep`.

## 5. Safety

- Every new capability goes through the authenticated IPC surface. No new port or
  token.
- O3 creates agent turns without a human typing. The guards above (once per turn,
  coalescing, no archived parents, off switch) plus O7's budgets prevent runaway loops.
  The engine also drops a report when the parent has received more than 20
  child-originated turns in 10 minutes, and shows a sidebar warning instead.
- `report_result` is refused for top-level chats, so a chat can't fake its own child
  report.
- O6 never deletes user branches or uncommitted work without `force`.

## 6. Tasks

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| O1 | `worktree` option on `create_chat` / `create_chats` → `WorktreeSpec` on the first Run; validation; docs in `mcp.md` | S | — |
| O2 | `wait_for_chats { until: any \| all }` | S | — |
| O3 | Engine `parent_wake.rs`: child settle → report message to parent, with guards, persisted dedupe and a setting | M | — |
| O4 | Side-chat Request/Attention notifications, sidebar child rollup + Needs-you placement, lanes card badges and "Stop all"; fixture | M | S4, S5 |
| O5 | `report_result` tool, `result` doc part + transcript card, surfaced in get/wait/report | M | O3 |
| O6 | `checkout` in `get_chat`; `archive_chat { remove_worktree }` with dirty/unmerged guards | S | O1 |
| O7 | `maxDepth` (engine-enforced) and `maxLiveChildren` settings; depth-aware kinds and reports | M | O3 |
| O8 | Live orchestration test: parent on Claude fans out 3 children (Codex, Cursor, Claude) in worktrees, waits for any, gets reports, cleans up | M | O1–O3, O6 |
| O9 | Update `mcp.md`, `PARITY.md`, and the tool descriptions' delegation guidance | S | O1–O7 |

Suggested order: O1 and O2 first, since they're independent quick wins. Then O3, then
O6 and O5, then O4 (it needs the sidebar rows), and O7 last because it changes a
safety rule.

## 7. Verification

- Unit tests in `crates/mcp` for argument validation (worktree with cwd, cloud or no
  prompt; depth and budget refusals), and for `wait_for_chats` ordering and timeouts
  against the mock harness.
- Engine tests next to `worktree_on_run.rs`: an MCP-created child lands in its own
  `halterio/<name>` worktree, and two parallel children get different worktrees.
- `parent_wake` tests with the mock harness: one report per turn, coalescing, no report
  for human-typed child turns, no report to archived parents, no replay after restart.
- O8 as an opt-in live test (`HALTERIO_TEST_HARNESS`-style gating, like
  `steering_live`). As built: `apps/halterio/tests/orchestration_live.rs`, an
  `#[ignore]`d test that names its children's harnesses in `HALTERIO_TEST_HARNESS`
  (see [Step 7 results](#step-7-results-2026-11-04)).
- Windows: `cargo check --workspace` and the `windows.yml` package lists.

## 8. Open questions

Decided 2026-11-03, see [§9](#9-execution-plan); the questions are kept as asked.

1. Should `report` default to on for agent-created `kind: "chat"` (standalone)
   sessions too, or only for side chats?
2. Should the O3 report steer a *working* parent, or always queue until its turn ends?
   Steering is faster but can derail a parent mid-plan.
3. Is a per-root budget enough, or do we also need a per-device cap across all roots
   (for example, laptop CPU when several parents fan out)?
4. Should O1's default base be the parent's current branch HEAD instead of the
   project's HEAD, when the parent itself runs in a worktree?

## 9. Execution plan

Agreed 2026-11-03: Phase 7 goes before Phase 10's T12–T22, because it changes how
working with agents feels and those don't. One PR per step, each verified with unit
tests **and a live run on real Claude** (an isolated `halterio headless` engine with its
own data dir and port, a real Claude parent driving the new tools) before it merges.

### Decisions on §8

1. `report` defaults on for agent-created side chats only. A standalone `kind: "chat"`
   belongs to the person, so it doesn't report unless asked (`report: true`). As built,
   it never reports: reports go to `parentChatId`, which a standalone session doesn't
   have, so `report: true` does nothing there (found in O9; `mcp.md` says so).
2. A report never steers a working parent. It waits for the parent's turn to end and
   then starts a turn, so a report can't derail a parent halfway through a plan. A
   parent inside `wait_for_chats` on that child gets the result from the wait, and the
   report is dropped (§4 O3).
3. A per-root budget is enough for now. A per-device cap waits until a person asks for
   one; O7 leaves room for it in the setting's shape.
4. The default base stays the project's `HEAD`. A parent working in its own worktree
   commits and passes its branch as `worktree.base`; the tool description says so. A
   guessed base that doesn't exist would fail the child's first turn, which is worse
   than an explicit argument.

### Steps

| Step | PR | Contents | Live check on real Claude |
| --- | --- | --- | --- |
| 1 | O1 + O2 | `worktree` on `create_chat(s)`, `wait_for_chats`, waits that run before the new row reaches `WatchChats` | A Claude parent fans out two children with `worktree: true`, each writes a file, the parent waits with `until: any` and then on the rest. Each child has its own `halterio/<name>` worktree, and the project checkout is untouched |
| 2 | O3 | `parent_wake.rs`: report on settle, once per turn, coalesced, never to archived parents, setting + `report` | A parent starts children with `wait=false` and ends its turn; it is woken once per child turn, and coalesced when they finish together |
| 3 ✅ | O5 | `report_result`, the result part and card, the result in get/wait/report | Children call `report_result` unprompted (from the routing header, see below); the parent's wake message carries the summary |
| 4 ✅ | O6 | `checkout` in `get_chat`, `archive_chat { remove_worktree }` with guards | The parent reads each child's diff stat, merges one branch, and archives both; the dirty one is refused without `force` |
| 5 ✅ | O4 | Side-chat Request/Attention notifications, sidebar rollup, lanes card badges, "Stop all", fixture | Look at the fixture and the isolated app with a blocked child |
| 6 ✅ | O7 | `maxDepth`, `maxLiveChildren`, engine-enforced | A parent asked to fan out past the budget is refused with the names of the running children |
| 7 ✅ | O8 + O9 | Opt-in live test across harnesses, docs (`mcp.md`, `PARITY.md`) | The whole flow, Claude parent with Claude, Codex and Cursor children |

### Step 1 results (2026-11-03)

Live on real Claude through `crates/mcp/examples/orchestration-live.rs`:

- **Scripted** (the prompt names the tools): Haiku parent, two Haiku children. Each
  child got its own worktree and branch and wrote its file there; the project checkout
  stayed clean; the first `wait_for_chats` returned one child with the other pending,
  and the second call collected it. About 25 s, passed on three runs.
- **Natural** (the prompt asks for parallel side chats and never names the tools),
  three children:
  - Before the description changes, a Haiku parent used `create_chats` with
    `wait=true` and no worktrees: all three wrote into the project checkout.
  - After telling `create_chats` and `worktree` to isolate children that may write
    in the same project, a Haiku parent chose `worktree: true` and `wait_for_chats`
    on its own.
  - A Sonnet 5.5 parent chose `wait_for_chats` but no worktrees, and said so: three
    distinct new files, so sharing the checkout was safe and left them where the
    person wanted them. That's a fair call. **Decided 2026-11-04: isolation stays
    the agent's choice**, with no default, also after O6.

### Step 2 results (2026-11-04)

O3 as built: `crates/engine/src/parent_wake.rs` on the parent's device, the
`ParentWake` RPC (`seen` from the MCP server's waits, `report` for
`create_chat { report: false }`), the `sideChatsReportBack` setting in
`ui-settings.json` (its switch comes with O4's settings). Departures from §4:

- A turn is keyed by its completed outcome's `finishedAt`, not
  `lastCompletedTurn`. The first live run missed a report because a fast Claude
  turn, closed after the session parked, finished with no `lastCompletedTurn`.
- "Suppressed while the parent waits" is exact rather than a guess: every MCP
  wait that settles a child for its parent sends `seen`, which drops the report.
- A report waits for the parent's turn to end; it never steers (§9 decision 2).

Live on real Claude, each round on a fresh isolated engine, two Haiku children
writing one file each in their own worktree:

| Scenario | Parent | Rounds | Result |
| --- | --- | --- | --- |
| `wake`: told to end its turn and rely on reports | Haiku | 3 of 3 | One combined report per round, answered once |
| `wake-busy`: runs `sleep 45` first, so the children finish while it works | Haiku | 2 of 2 | The report waited for the turn to end, then went out once |
| `wake-natural`: "don't block on them", reports not mentioned | Haiku | 2 of 2 | It waited with `wait_for_turn` anyway; 0 reports, as the waits had shown it the results |
| `wake-natural` | Sonnet 5.5 | 1 of 1 | Ended its turn in 8 s saying the side chats would report back; one combined report; summarized both and offered to merge the branches |

### Step 3 results (2026-11-04)

O5 as built is described under §4 O5. Live on real Claude, each round on a fresh
isolated engine, two Haiku children (`claude-haiku-4-5`) whose prompts ask them to
create and commit one file each in their own worktree and never mention
`report_result`. The driver checks the children's docs for a stored result and the
parent's transcript for the report, never an agent's account:

| Scenario | Parent | Rounds | Result |
| --- | --- | --- | --- |
| `result`, server instructions only | Haiku | 1 | Failed: 0 of 2 children reported; the parent got "Its last reply: DONE" |
| `result`, first prompt carries the header ("When you finish, …") | Haiku | 1 | Failed: 1 of 2 reported; the other followed "then reply DONE" |
| `result`, header says "Before your final reply, call …" | Haiku | 2 of 2 | Every child reported `done` with branch and files; each report read "Its result: done" in place of the last reply |
| `result` | Sonnet 5.5 | 1 of 1 | Same; the parent listed each child's status, branch and files from the reports |
| `result-wait`: collects with a wait | Haiku | 2 of 2 | Results stored before the turns ended, so the waits returned them; no reports (one parent used `wait_for_turn` though told `wait_for_chats`) |
| `result-natural`: no tools named | Haiku | 1 of 1 | Waited with `wait_for_turn`; both children reported, one adding the commit hash as notes |
| `result-natural` | Sonnet 5.5 | 1 of 1 | Waited with `wait_for_chats`; both children reported |

So with the final header, 14 of 14 children reported on their own.

### Step 4 results (2026-11-04)

O6 as built is described under §4 O6. Live on real Claude, each round on a fresh
isolated engine, rounds running five or six at a time. Children are Haiku
(`claude-haiku-4-5`). The driver checks the repo and the engine, never the parent's
account: what is on `main`, which `halterio/` branches and worktrees are left, and
which children are archived.

| Scenario | Parent | Rounds | Result |
| --- | --- | --- | --- |
| `handback`: one child commits, the other leaves its file uncommitted; merge the clean one, then `archive_chat { remove_worktree }` both without force | Haiku | 4 of 5 | The clean child was merged, removed and archived. The dirty one was refused ("it has uncommitted changes"), and kept with its worktree, branch and file. The 5th round hung (below) |
| `handback` | Sonnet 5.5 | 2 of 2 | Same |
| `handback-natural`: "merge their work and clean up after them", no tools named | Haiku, before the hint | 0 of 2 | Merged with git, then removed the worktrees with `git worktree remove` and `git branch -d`, leaving both chats behind, unarchived and pointing at deleted folders |
| `handback-natural` | Haiku, with the hint | 5 of 5 | After its wait, each parent loaded `archive_chat` and archived both children; no worktree or branch left |
| `handback-natural` | Sonnet 5.5 | 3 of 3 | Reviewed with `git diff`, merged, and used `archive_chat { remove_worktree }` unprompted, before the hint too |

The hung round was a bug in O1's worktree creation, not O6. The two children's
worktrees got the same name, and the second `git worktree add` failed with "a branch
named 'halterio/swift-meadow' already exists". The name was seeded from clock nanos,
which tick in microseconds on macOS, so only "swift" and "quiet" of the 16 adjectives
ever came up. Names now come from a random UUID, and a creation that loses the race
picks another (`concurrent_worktrees_get_distinct_names`). The parent's
`wait_for_chats` then sat out its whole timeout on a child whose first Run had
failed, because waits watched only the session rows, and a Run the host rejects
never makes one.

Fixed after step 4. A wait on a turn this connection sent (`wait_for_turn`,
`wait_for_chats`, `create_chat(s) { wait: true }`) races the session wait against
the send's command, read every 300 ms with `GetCommandStatus` from the local copy of
the chat doc. A rejected, expired or cancelled command settles the wait as
`outcome: "rejected"` with the host's resolution in `reason`: `any` returns it, `all`
counts it, and it never reads `completed`. A re-wait says rejected again until another
send replaces it, and that send still asks for the worktree. On the O3 side, the
watcher reads the commands of each child that has no session row and was created
since the engine started. It reports a rejected Run from the parent once, as a
failure with the reason, unless a wait already showed it (`ParentWake seen
{rejected}`).

Live on real Claude, each round on a fresh isolated engine, rounds running up to
seven at a time. Each bad child asks for `worktree: {base: "no-such-branch"}`. The
driver checks the engine: the bad child has no session row and no worktree. In
`rejected`, the other child sleeps 90 s first, so a wait that returns before it
finishes can only be returning the rejected one:

| Scenario | Parent | Rounds | Result |
| --- | --- | --- | --- |
| `rejected`: start a slow child and a bad one, `wait_for_chats { until: any }` once, report | Haiku | 5 of 5 | The parent's whole turn took 17–23 s, with the slow child still sleeping. Each parent reported "bad: rejected — git: fatal: invalid reference: no-such-branch" and listed the slow one as pending. No report about the bad child followed. The slow child later wrote and committed `alpha.txt` in its worktree |
| `rejected` | Sonnet 5.5 | 1 of 1 | Same, in 14 s: "the worktree couldn't be created and the chat never started" |
| `rejected-wake`: start the bad child and end the turn | Haiku | 3 of 3 | One "never started … Reason: git: fatal: invalid reference: no-such-branch" report within 3 s of the turn's end, answered in one line |
| `rejected-wake` | Sonnet 5.5 | 1 of 1 | Same |

### Step 5 results (2026-11-04)

O4 as built is described under §4 O4. Two kinds of live check on real Claude.

**Engine rounds** (`attention` scenario): each round runs on a fresh background engine
(`halterio engine`, the process that posts banners, with
`HALTERIO_DISABLE_NOTIFICATIONS=1` so nothing reaches the screen). The parent
starts two Haiku children in worktrees: one commits a file, the other must first ask
the person a question with `AskUserQuestion`. The parent is told to leave that question
to the person. The driver reads the banner decisions from the engine's log, checks the
parent's tools, then answers the question as the person would and checks the file the
child writes.

| Parent | Rounds | Result |
| --- | --- | --- |
| Haiku | 6 of 6 | One "Waiting on your input" banner for the asking child, none for the finished one; the parent's own turns still banner "Run finished". No parent called `respond_to_input`; each said the child was waiting on the person. After the answer, `beta.txt` held GAMMA in the child's worktree |
| Sonnet 5.5 | 2 of 2 | Same. One summed up: "The beta chat … is still waiting for the person to choose BETA or GAMMA … I'm not answering that." |

**The isolated app** (its own bundle id, data dir, port and worktrees, driven with
real clicks and keys and checked from screenshots). With the question pending, the
parent row sat in Needs you reading `2 side · 1 needs you`. From the new-session canvas,
⌘⇧J opened the parent with the blocked child's question panel in the right pane, and
clicking GAMMA answered it; the rollup went back to `2 side`. With two children running,
the lanes card showed them as Running with Stop all in the heading. One click stopped
both within 4 s of their 110 s waits, and the button went away. No banner showed in the
app run, as expected: the app window was focused, and "background only" holds banners
while it is.

Found on the way: the first ⌘⇧J press seemed to do nothing, because a stale capture
hid the repaint. A later Escape closed the side chat, and the next press only said "This
is the only session that needs you". Next needs you now brings a closed blocked side
chat back instead. Claude Code refuses a plain `sleep`, and backgrounds long commands
unless told not to. The Stop all round therefore used `python3 -c "time.sleep(110)"`.

### Step 6 results (2026-11-04)

O7 as built is described under §4 O7. Live on real Claude, each round on a fresh
isolated engine with its limits written to its own `ui-settings.json`, six rounds at a
time. `--model` sets parent and children alike. The driver checks the engine (which
chats exist, under which parent, their stored results, the reports in each
transcript) and samples every 250 ms how many side chats run at once:

| Scenario | Model | Rounds | Result |
| --- | --- | --- | --- |
| `budget`: `maxLiveChildren` 2; start three slow (40 s) children with `create_chats`, retry a refused one after a wait | Haiku | 4 of 4 | Two started, the third was refused with "Not started: this chat tree already has 2 side chats running … Running: "one" (chat …, starting); "two" (…)", which the parent copied; it called `wait_for_chats`, then `create_chats` again. Never more than two ran at once; all three wrote and committed their file in their own worktree |
| `budget` | Sonnet 5.5 | 2 of 2 | Same |
| `depth2`: `maxDepth` 2; the parent starts "middle", whose task is to start "leaf" and report what it did | Haiku | 4 of 4 | Leaf wrote `leaf.txt`; its report went to the middle chat only; the middle chat, woken by it, called `report_result done`, and the parent got "Its result: done" from the middle chat. No report about the leaf reached the parent |
| `depth2` | Sonnet 5.5 | 2 of 2 | Same |
| `depth-refused`: the same chain at the default `maxDepth` 1 | Haiku | 4 of 4 | The middle chat's `create_chat` was refused; it reported `blocked` with the refusal copied word for word, which the parent relayed. No grandchild row, no `leaf.txt` |
| `depth-refused` | Sonnet 5.5 | 2 of 2 | Same |

Three earlier `depth2` rounds on Haiku failed the driver's checks, not the feature. One
settled too early, in the 2 s coalescing gap before the leaf's report reached the middle
chat. In the other two, a wait took the place of a report, as O3 intends: once the
middle chat blocked on the leaf with `wait_for_turn`, and once the parent waited on the
middle chat after its first report. The leaf still never reported to the parent. The
check now takes a wait at either level as seeing the result.

Found on the way:

- A report starts a turn with no agent on its Run, so before O7 the watcher treated
  the middle chat's report-driven turn as the person's and never told the parent it
  ended. `driver` now skips the watcher's own reports.
- A middle chat woken by a report had no reminder to call `report_result`, and from O5
  that reminder has to be in the message. Reports to a parent that is itself a side
  chat now end with one. All six middle chats in the passing `depth2` rounds reported
  `done`.
- Archiving doesn't stop a turn, so it can't free a place in the budget, unlike §4's
  "wait or archive them". The refusal says to wait or `interrupt_chat`, and archived
  chats with an open turn still count.
- In a fan-out, the running side chats named in a refusal all read "starting": none of
  them has a session row yet. The ids are what the parent needs to wait on them, and
  every parent used them that way.
- Leaves sometimes still ended on "reply DONE" without calling `report_result`, as in
  the step 3 rounds. The middle chat got the last reply instead, and that was enough.

### O9 results (2026-11-04)

O9 made `docs/mcp.md` one guide ("Orchestrating side chats"), added the phase to
`PARITY.md`, and rewrote the delegation guidance so the server instructions and the
descriptions of `create_chat`, `create_chats`, `send_message`, `wait_for_turn`,
`wait_for_chats`, `archive_chat` and `report_result` say the same thing: fan out in
one call, a worktree each for parallel writers, wait or end the turn and rely on
reports, results come from `report_result`, merge with git and then `archive_chat {
remove_worktree }`, and the depth and budget limits.

Found on the way: **Claude Code 2.1.318 keeps only the first 4,096 characters of a stdio
server's instructions** (`CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH`). Ours were 6,228,
and O5's side chat paragraph was appended after them, so no Claude side chat ever read
it. That explains step 3's "server instructions only: 0 of 2". The side chat paragraph
now comes first (`Tools::instructions`), the delegation guidance is reordered and cut
down to fit, and `delegation_guidance_fits_claude_codes_instruction_cut` holds it there.
The paragraphs on inline pages, Computer Use, designs and simulators were already past
the cut and still are. Tool descriptions get 4,096 characters until loaded and 16,384
after; `show_visual`'s, the longest, is about 10,500, so a loaded tool's description is
whole (`every_tool_description_fits_claude_codes_loaded_cut`).

Live on real Claude with the new text, each round on a fresh isolated engine, five or
six at a time. Children are Haiku except in `budget` and `depth2`, where `--model` sets
both:

| Scenario | Parent | Rounds | Compared with earlier steps |
| --- | --- | --- | --- |
| `natural` | Haiku | 3 of 3 | All used `create_chats` with `worktree: true` and `wait_for_chats` (step 1: one round, after the `create_chats` change) |
| `natural` | Sonnet 5.5 | 2 of 2 | Now chose worktrees too (step 1: shared the checkout for distinct new files, which stays a fair choice) |
| `wake-natural` | Haiku | 3 of 3 | Two parents ended their turn and relied on reports; one waited with `wait_for_chats`. Step 2: both blocked with `wait_for_turn`. In one round the parent, woken by the first report, waited on the other child, which rightly dropped the second report; the driver only looks for waits in the first turn and flagged it |
| `wake-natural` | Sonnet 5.5 | 2 of 2 | Ended its turn; two reports each, as in step 2 |
| `result-natural` | Haiku | 3 of 3 | Waited with `wait_for_chats` (step 3: `wait_for_turn`); all six children called `report_result` with branch and files |
| `result-natural` | Sonnet 5.5 | 2 of 2 | Same as step 3 |
| `handback-natural` | Haiku | 3 of 3 | Merged with git, archived both with `remove_worktree` (step 4 with the hint: 5 of 5) |
| `handback-natural` | Sonnet 5.5 | 2 of 2 | Same as step 4 |
| `budget` | Haiku | 2 of 2 | Refused at 2, copied the refusal, waited and retried; never more than two at once |
| `budget` | Sonnet 5.5 | 1 of 1 | Same |
| `depth2` | Haiku | 3 of 3 | The leaf reported to the middle chat only; the middle chat reported `done` to the parent |
| `depth2` | Sonnet 5.5 | 2 of 2 | Same |

So 27 of 28 rounds passed the driver's checks, and the 28th passed by step 6's rule (a
wait at either level counts as seeing the result). No regression.

Also found: §9 decision 1 says a standalone `kind: "chat"` reports with `report: true`,
but reports go to `parentChatId`, which a standalone session doesn't have, so `report:
true` does nothing there. Left as it is; `mcp.md` says so.

### Step 7 results (2026-11-04)

O8 is a gated test, `apps/halterio/tests/orchestration_live.rs`, rather than another
scenario in the live driver. It is a test of the app crate so that it can start
`env!("CARGO_BIN_EXE_halterio") headless` itself, with its own data dir, port and
worktrees folder. That is the binary the engine re-execs as `halterio mcp` for every
agent, so cargo always builds it fresh: no stale engine, and no separate `-p halterio`
build. An in-process engine can't run the flow, because it would inject the test
binary as the agents' MCP server. The test kills its engine and every process under it
by PID when it ends, so rounds are parallel runs of the test binary. The driver keeps
its single-step scenarios for debugging one tool at a time.

```sh
HALTERIO_TEST_HARNESS=codex,cursor,claude HALTERIO_TEST_MODEL=claude-haiku-4-5 \
  cargo test -p halterio --test orchestration_live -- --ignored --nocapture
```

`HALTERIO_TEST_HARNESS` lists the children's harnesses, one side chat each.
`HALTERIO_TEST_SCENARIO=natural` swaps the step-by-step prompt for one that names no
tool. The cheap defaults for children are Haiku and `gpt-6-luna` at low reasoning
(`HALTERIO_TEST_CHILD_MODELS` overrides them). A harness that isn't connected stops the
test before any model runs. A Claude parent starts one side chat per harness with
`worktree: true`, each committing one file. It collects them, merges their branches,
and hands them back with `archive_chat { remove_worktree }`. The checks read the repo
and the engine:
- each harness ran one side chat in its own `halterio/` worktree;
- its file is on `main`;
- it is archived, with its worktree and branch gone;
- the project checkout is clean and still on `main`;
- the parent saw each side chat end, through a wait or a report.

The chat doc keeps no MCP tool input (`sanitize_tool_call`), so the test reads the
parent's `wait_for_chats` arguments from the host's run journal. A first wait on two
chats followed by one on the remaining chat shows that `until: "any"` came back early.

Live on real Claude and Codex, each round on its own engine, six rounds at a time. The
children are Codex (`gpt-6-luna`, low) and Claude Code (Haiku). Sixteen rounds ran
before O9 merged, and six more after rebasing onto it, against O9's tool descriptions
and server instructions:

| Scenario | Parent | Before O9 | On O9's text | Result |
| --- | --- | --- | --- | --- |
| scripted | Haiku | 5 of 6 | 2 of 2 | Every flow finished: both branches merged, both side chats archived, no worktree or branch left, `main` clean. Most parents waited `any` on two chats and then on the one left; some got both at once. The failure called `wait_for_chats` with `until: "all"` though told `any`. After O9, one parent called `create_chats` and `wait_for_chats` before loading them, got errors, loaded them and went on |
| scripted | Sonnet 5.5 | 2 of 2 | not rerun | Same; one waited `any` then on the rest, one got both at once |
| natural: "look at each one's work as soon as it finishes", no tools named | Haiku | 5 of 6 | 3 of 3 | Before O9, every parent chose worktrees and `archive_chat` but waited one child at a time with `wait_for_turn`, and the failure gave no worktrees: both children ran in the project checkout, each made its own branch there, and nothing was archived. On O9's text, all three used `wait_for_chats` `any` on both, then on the one left (once with `all`) |
| natural | Sonnet 5.5 | 2 of 2 | 1 of 1 | `wait_for_chats` `any` on both, reviewed the first branch with `git show` while the other ran, waited on the rest, merged and archived both |

Rounds took 58 to 112 s. Every Codex child committed in its worktree under the default
`workspace-write` sandbox, and every child on either harness called `report_result`
(all 44, in 22 rounds). No report reached a parent, because every parent waited, and a
wait drops the report (O3).

What this run couldn't cover:

- **Cursor wasn't signed in on this machine** on 2026-11-04. The Cursor harness runs on
  `@cursor/sdk`, whose login is separate from `cursor-agent login`: it needs
  `CURSOR_API_KEY` or the SDK's own `~/.cursor/sdk/auth.json` (Settings → Providers →
  Cursor → Add account writes it). Without it `list_harnesses` reports Cursor as not
  connected, and the test stops in about 10 s, before any quota. The three-harness
  rounds ran the next day; see below.
- Before O9, natural Haiku parents never used `wait_for_chats`, as in the earlier
  steps: `wait_for_turn` per child gets the same end state, just not wait-for-any. One
  of them shared the checkout, which §9 leaves to the agent; the test fails such a
  round because O8 is about worktrees. O9's guidance changed the first in all three
  rounds after it, which matches O9's own `natural` rounds.

**Three harnesses (2026-11-05).** With the Cursor SDK signed in,
`HALTERIO_TEST_HARNESS=codex,cursor,claude` passed 5 of 5 rounds: Haiku parent scripted
2/2 and natural 1/1, Sonnet 5.5 parent scripted 1/1 and natural 1/1. Children were
Codex `gpt-6-luna` low, Cursor on its default model, and Haiku. Every Cursor child
committed in its own worktree and called `report_result`; it was the slowest of the
three (39 to 90 s against 18 to 50 s). Every parent called `wait_for_chats` with
`until: any` three times, merged the three branches, and archived each child with
`remove_worktree`, leaving no `halterio/` branch or worktree. Rounds took 68 to 119 s.

Then close the loop with Q9 and C3 (commit, push and open a PR from the Changes pane),
so a fleet's branches have a quick path to review.

### How the live checks run

```sh
# isolated engine: its own data dir and port, the real Claude login
HALTERIO_DATA_DIR=<scratch>/data HALTERIO_IPC_PORT=49890 target/debug/halterio headless
```

A small Node script creates a git project and a parent chat over IPC, sends the parent
its prompt (cheap model), and watches `WatchChats` / `WatchSessions` until the parent
settles. The script then checks the result on disk (`git worktree list`, the files the
children wrote) instead of trusting the parent's own account of it.

