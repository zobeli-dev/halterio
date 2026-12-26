# Multi-repo tasks (Q13)

Design for Q13 in [IMPLEMENTATION_PLAN.md](../IMPLEMENTATION_PLAN.md) Phase 9, written as
Q13a. The feature is sketched in [quality-of-life.md](quality-of-life.md) §3 ("Q13.
Multi-repo tasks"), which left two questions open: how each agent behaves in a working
folder that isn't a git repository, and how sync represents a session with several
checkouts. This doc answers both and recommends one design. Nothing here is built yet;
the owner reviews it before Q13 starts.

## 1. What the person gets

A **task** is one session that works in several repositories at once, for example the
app, its API and the shared types:

- When starting a session in a project, the person adds other projects of the same
  computer ("Add a repository"). Each gets a fresh worktree, all on one branch name.
- The agent sees one folder holding the worktrees side by side and can edit, build and
  test across them in one turn.
- The Changes pane shows one section per repository. Commit, push and pull request
  (Q9) work per repository, and the task's pull requests link to each other.
- Archiving the session removes all its worktrees together, with the same guards as
  `archive_chat { remove_worktree }` (O6).

Out of scope for Q13: repositories on different computers, Cloud computers, projectless
sessions, and forking a task into new worktrees (a fork of a task stays in its folder; §7).

## 2. Recommendation in one paragraph

Run every agent in a **task folder** that Halterio owns: a plain folder (not a git
repository) holding one linked worktree per repository, all created on one branch
`halterio/<name>`, plus a generated `AGENTS.md` and `CLAUDE.md` that name the
repositories. The task folder is the agent's working directory for every harness, so no
harness needs an "additional directories" feature and the resume key never changes when
a repository is added. The chat row gains a host-written `checkouts` list and a
`taskRoot`; the first checkout is also written to the legacy `cwd`, `branch` and
`checkoutId`, so older desktop, web and phone builds keep showing that repository as
they do today. Diffs, commit and pull requests stay per checkout, keyed by `checkoutId`
as now. Clients only offer the feature to a host that advertises it.

## 3. Two ways to give an agent several repositories

**A. Task folder.** The agent's cwd is `<worktrees root>/tasks/<name>/`, which holds
`app/`, `api/`, `types/` (worktrees) and Halterio's instruction files. Everything the
agent touches is under its cwd.

**B. Primary checkout plus added directories.** The agent's cwd is the first
repository's worktree, and the others are passed as extra roots: Claude Code
`--add-dir`, Codex `--add-dir` (CLI) or `writableRoots` (app-server sandbox policy),
Cursor `--add-dir`, ACP `additionalDirectories`.

### 3.1 How each agent handles them

"Ran" means checked on this Mac on 2026-11-20 with the installed CLI (the scratch folder
`task/` with sibling folders `app/` and `api/`; no git in it, because this unit's sandbox
rules forbade creating repositories outside its worktree). "Docs" means read in the
agent's own documentation or schema. "Code" means read in Halterio's driver. Nothing was
run on Linux or through Halterio's engine.

| Agent (version seen) | A: non-git task folder as cwd | B: extra roots | Instruction files of each repo | Resume is keyed by |
|---|---|---|---|---|
| Claude Code 2.1.325 | **Ran.** `claude -p` in `task/` wrote `app/a.txt` and `api/a.txt` with `acceptEdits`, no denials. Session stored under `~/.claude/projects/<slug of task>/`. | **Ran.** From `app/`, a write to `../api/` was denied without `--add-dir` (`permission_denials: [Write]`) and allowed with `--add-dir ../api`. **Docs:** added folders "follow the same permission rules as the original working directory". | **Docs:** CLAUDE.md above cwd loads at launch; a subfolder's CLAUDE.md, or its AGENTS.md when it has no CLAUDE.md, loads when Claude reads a file there. For `--add-dir` folders CLAUDE.md loads only with `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1`, and their AGENTS.md never does. | cwd slug (Halterio's `harness_session_cwd`) |
| Codex 0.162.1 | **Ran.** App-server `thread/start` with the non-git `task/` as `cwd` (ephemeral, `dangerFullAccess`) succeeded, `gitInfo: null`. No turn was run. `codex exec` refuses the same folder without `--skip-git-repo-check` (ran); Halterio uses the app-server, not `exec`. | **Docs:** CLI `--add-dir` ("writable alongside the primary workspace"); app-server schema (generated with `codex app-server generate-json-schema`) has `writableRoots` only inside the `workspaceWrite` sandbox policy, and `thread/start` has no roots field. Halterio runs Codex at `dangerFullAccess` (`codex/mod.rs`), so writes are not limited either way. | **Docs:** AGENTS.md is read from the project root down to cwd; "If Codex cannot find a project root, it only checks the current directory", and files below cwd are not discovered. | thread id; the thread records its cwd |
| opencode 2.2.6 | **Code:** Halterio creates sessions with `location.directory` and scopes requests with `x-opencode-directory`; any folder works as far as the driver goes. Not run. | **Docs:** no roots list. `external_directory` governs paths outside the project; "the default policy allows `external_directory`, so external paths are not prompted". | Not checked. | the session's directory (forks can't move folders, quality-of-life.md Q12 table) |
| Cursor (CLI 2026.11.05, SDK shim) | **Code:** the shim passes `cwd` to the SDK. Not run. | **Docs (`--help`):** CLI `--add-dir` ("additional workspace root directory"). Whether the SDK the shim uses takes extra roots: not checked. | Not checked. | agent id |
| Pi | **Code:** spawned with `current_dir(cwd)`; no permission layer in the driver. Not run, not installed here. | None in the driver. | Not checked. | session file |
| Devin, Grok, Hermes, Antigravity (ACP) | **Code:** `session/new {cwd, mcpServers}`. Not run. | **Docs (ACP spec):** `additionalDirectories` on `session/new`, sendable only when the agent advertises `sessionCapabilities.additionalDirectories`. Halterio's driver doesn't send it. | Agent-specific; not checked. | `session/load` id |

### 3.2 Why the task folder

- **One mechanism for every agent.** With A, each worktree is inside cwd, which is
  already the agent's whole scope; nothing per harness is needed. With B, Halterio would
  need a roots feature in six drivers, two of which (opencode, Pi) have none and two
  (Cursor's SDK, ACP agents) only maybe.
- **The resume key stays put.** Claude Code and opencode tie a session to its folder.
  With A, adding or removing a repository mid-session leaves cwd unchanged and the
  session resumes natively. With B the primary repository can't be removed without
  losing the native session.
- **Each repository's own instructions reach the agent.** With A, Halterio's generated
  instruction file in the task folder lists the repositories and tells the agent to read
  each one's `AGENTS.md` / `CLAUDE.md` before working there. Claude Code also loads them
  on its own when it touches the folder. With B, an added folder's `AGENTS.md` is never
  read by Claude Code and below-cwd files are never read by Codex.
- **The cost of A** is that cwd is not a git repository. Halterio code that treats
  `chat.cwd` as a checkout (diffs, commit, O6, Q12, file search) must read `checkouts`
  instead; §5 lists each place. Old clients are covered by keeping the first checkout in
  the legacy fields, not by the cwd.

Not chosen: B as a fallback per harness. If a harness turns out to misbehave in a
non-git cwd (opencode and Pi are not checked), the first fix is a driver change for that
harness, not a second layout.

## 4. The task folder

```
<worktrees root>/tasks/<name>/
  AGENTS.md            generated, rewritten when the repo list changes
  CLAUDE.md            generated: "@AGENTS.md" (one import line)
  .halterio-task.json  {"version":1,"chatId":…,"branch":"halterio/<name>"}
  app/                 git worktree of the app repo, branch halterio/<name>
  api/                 git worktree of the api repo, branch halterio/<name>
```

- **Where.** Under the worktree location from Settings, in `tasks/`, next to the
  per-repo folders `create_worktree` makes today. The existing guard against nesting
  worktrees inside a repository (`repos.rs::create_worktree`) applies to the task folder
  too.
- **Names.** One `<name>` from the same adjective-noun generator
  (`free_worktree_name`), but it must be free in every repository of the task and as a
  folder under `tasks/`. A repository's subfolder is its folder name; a second repository
  with the same folder name gets `-2`.
- **Branch and base.** One branch name `halterio/<name>` in every repository. Each
  repository has its own base ref, chosen per row in the picker, defaulting to what a
  single-repo worktree would use.
- **Creation is all or nothing.** The host creates the worktrees in order with a new
  `Repos::create_worktree_at(repo, base, branch, path)` (the folder and branch are
  given, not picked). If one fails, the ones already made are removed with
  `delete_worktree` (which deletes only `halterio/…` branches) and the run fails with
  "Couldn’t create the worktree for <repo>: …".
- **Per-repo setup.** Each worktree gets its own `.worktreeinclude` copy (the
  `worktree_hooks.created` hook already runs per worktree) and its project's setup
  Action, run in that worktree. Project variables
  ([worktree-environment.md](worktree-environment.md)) resolve per process cwd as today:
  an agent turn runs in the task folder, which is in no project, so the host resolves
  the turn's variables from the **first** repository's worktree instead of the cwd; a
  terminal or Action opened in a repository's
  subfolder gets that repository's.
- **The generated `AGENTS.md`** is short and plain: the task's repositories with their
  subfolder, project name and base; that all share the branch `halterio/<name>`; that
  each repository's own `AGENTS.md` / `CLAUDE.md` applies inside it and should be read
  before working there; that commits and pull requests are per repository. It is
  rewritten when a repository is added or removed, and the next run's prompt says so in
  one line. It is Halterio's file in Halterio's folder, never inside a repository.
- **The marker file** lets cleanup prove a folder is a task folder before removing
  anything (§8).

## 5. Data model and sync

### 5.1 The chat row

`Chat` (crates/proto `entities.rs`) gains two serde-defaulted fields, written only by
the host:

```rust
/// Where the agent runs when this session is a multi-repo task (Q13).
#[serde(default, skip_serializing_if = "Option::is_none")]
pub task_root: Option<String>,
/// Every checkout of a multi-repo task, the first being the primary.
/// Empty for an ordinary session, which keeps using `cwd`.
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub checkouts: Vec<ChatCheckout>,

pub struct ChatCheckout {
    pub space_id: String,      // the project this repository belongs to
    pub path: String,          // the worktree folder
    pub branch: String,        // halterio/<name>
    pub base: String,          // the ref it was created from
    pub checkout_id: Option<String>,
}
```

- **Legacy fields.** The host writes the first checkout's `path`, `branch` and
  `checkout_id` to `cwd`, `branch` and `checkoutId`, in the same write as `checkouts`,
  the way `set_chat_source_context` already writes `branch` and `checkoutId` "alongside
  it for older synced clients" (`crates/doc/src/workspace.rs`). An old desktop, web or
  phone build sees an ordinary worktree session in the first repository: its Changes,
  diff stat, commit and pull request all work for that repository. It doesn't see the
  others.
- **Storage.** `checkouts` is one atomic JSON value in the row (last writer wins), in
  both the registry (`registry.rs`) and the workspace doc, like `sourceContext`. Only the
  host writes it, so there are no concurrent edits to merge. Old readers ignore it:
  proto types don't deny unknown fields.
- **`space_id`** stays the first repository's project, so the session lists under that
  project in the sidebar, as today.
- **Same computer only.** Every `ChatCheckout.space_id` must name a project whose
  `device_id` is the chat's host. The host refuses the run otherwise ("Couldn’t start the
  task: <project> is on another computer").

### 5.2 The run

- `WorktreeSpec` gains `extra: Vec<TaskRepoSpec { repo_path, base, space_id }>`. With
  `extra` non-empty, the host makes a task folder instead of a single worktree,
  stamps `taskRoot` and `checkouts`, and runs in `taskRoot`.
- An old host ignores `extra` and would make a single worktree, so clients offer
  "Add a repository" only when the host advertises `multi-repo-v1`, a new constant in
  `halterio_proto::workspace::capabilities` next to `send-later-v1` and `hive-v1`.
- Old clients send `RunRequest.cwd` = the legacy `cwd` (the first worktree). For a chat
  with a `taskRoot`, the host replaces it with `taskRoot`, the way it already replaces
  `~` with a projectless chat's scratch folder in `doc_host.rs`.
- `harness_session_cwd` is the task folder, so resume works across repository changes.
- `source_context` stays the first repository's (it is one conversation-level stamp);
  per-repo branch identity is in `checkouts`.

### 5.3 New RPCs

| Method | Does | Paired device |
|---|---|---|
| `AddTaskRepository {chatId, spaceId, base}` | adds a worktree to an idle task, rewrites `AGENTS.md`, updates `checkouts` | Workspace, like `CreateWorktree` |
| `RemoveTaskRepository {chatId, checkoutId, force}` | §8 guards, then removes one worktree; never the first | Workspace |

Both are device-addressable (on the chat's host), refused while the session is working,
and added to `methods::ALL`, `forwardable` and the remote policy.

An ordinary session becomes a task only before its first run. After that, "Add a
repository" is offered only on sessions that are already tasks: turning a running
single-repo session into a task would move its cwd (losing the native session) or need a
symlink into the task folder, which agents resolve inconsistently.

## 6. Changes pane, sidebar and commit

- **Diff production.** `diff_sync.rs` groups chats by `chat.cwd` → checkout identity.
  It changes to iterate `chat.checkouts` (falling back to `cwd`), so each worktree of a
  task is its own entry with its own watcher and snapshot. `CheckoutDiff` and
  `CheckoutDiffStat` are unchanged: they are per checkout already.
- **Changes pane (desktop and web).** `changes.rs::resolve_diff` (and the web's
  equivalent) returns every diff whose `checkout_id` is in the chat's `checkouts`, in
  task order. The pane shows one section per repository, headed by the project name and
  branch, each with its own scope (working tree, branch changes, latest turn), viewed
  marks and Discard. A single-repo session looks exactly as today.
- **Sidebar.** The row's `+adds −dels` is the sum over the task's checkouts. The row's
  secondary line names the repositories ("app, api, types"); no new pill.
- **Commit and pull request (Q9).** `CommitCheckoutRequest` already names a
  `checkout_id`. `CommitContext::chat_checkout` checks it against the chat's `cwd` only;
  it changes to accept any checkout in `checkouts`. The Commit menu sits in each
  repository's section header. `agent_active` already matches other chats by checkout
  identity and needs no change.
- **Linked pull requests.** When the person opens a pull request in one repository of a
  task and others of the task already have open ones, the host adds a "Related pull
  requests" list to each of them (`gh pr edit --body` with the list appended, or
  replaced between markers on later runs). "Open pull requests" on the task header runs
  Commit + push + PR for every repository with changes, in task order, then writes the
  list once.
- **Phones.** The iOS and Android apps read `checkoutId` and the diff stats; until they
  learn `checkouts` they show the first repository (legacy fields). Their per-repo
  sections are a follow-up to Q13, as the web app's was to Q9.

## 7. What else reads `chat.cwd` as a checkout

Each of these must read `checkouts` (or `taskRoot`) for a task. Listed so Q13's pull
request can tick them off:

| Place | For a task |
|---|---|
| `doc_host.rs::materialize_worktree` | makes the task folder; "reuse the chat's existing worktree" checks `taskRoot` |
| `diff_sync.rs` reconcile | one entry per checkout (§6) |
| `commit_checkout.rs::chat_checkout` | any checkout of the task (§6) |
| `chat_checkout.rs` (`GetChatCheckout`, O6) | answers a list, one object per checkout; MCP `get_chat`'s `checkout` stays the first, plus `checkouts` |
| Q12 fork at a message | fork in place (same task folder, native fork works); "fork into a new worktree" is disabled for tasks |
| File search, `@` mentions, file preview | rooted in `taskRoot`, so all repositories are searchable |
| Open in editor (Q5) | opens `taskRoot`; each section header can open its repository |
| Terminal | opens in `taskRoot` |
| `WatchCheckoutChangeRequest` (the checkout's pull request) | one watch per checkout, one pull request status per repository section |
| Hive, automations | not offered for tasks in Q13 |

## 8. Cleanup

Archiving a task with "remove worktrees" (the sidebar's archive, or the MCP
`archive_chat { remove_worktree }`) reuses O6's guards from `chat_checkout.rs` for every
checkout **before** removing any:

1. For each checkout: refuse if it has uncommitted changes, commits on no other branch
   (less those `git cherry` finds on the base), or another unarchived chat working in
   it. One refusal refuses the whole archive, unless `force`, and the message names the
   repository ("api has uncommitted changes").
2. Remove each worktree with `delete_worktree` (only `halterio/…` branches are deleted).
3. Remove the task folder only if `.halterio-task.json` names this chat and nothing is
   left in it but Halterio's three files. Otherwise leave it and log why.

`RemoveTaskRepository` runs the same guards on one checkout. The project checkouts are
never touched, as today.

## 9. Order of work for Q13

1. Proto and doc: `ChatCheckout`, `task_root`, `checkouts`, legacy-field writes, tests
   that an old `Chat` JSON round-trips and that a reader without the fields sees the
   first repository.
2. Engine: `create_worktree_at`, task folder creation and rollback, `WorktreeSpec.extra`,
   `taskRoot` override, `multi-repo-v1` capability, the two RPCs, O6 guards over the
   list. Engine tests with the mock harness for creation, rollback, resume across an
   added repository and refusal on another computer.
3. Diffs and commit: `diff_sync` per checkout, `chat_checkout` over the list, linked
   pull request bodies.
4. Desktop UI: the picker's "Add a repository", per-repo sections in Changes, sidebar
   sums, fixture.
5. Web app sections. Phones afterwards.
6. Live checks this doc couldn't make: a real turn of Codex, opencode, Cursor, Pi and one
   ACP agent in a task folder (that the agent edits in two repositories and resumes after
   a repository is added).

## 10. Open for the owner

- The task folder lives under the worktree location. If the person changes that
  location, existing tasks stay where they were (as worktrees do today). Fine?
- A task's agent turns get the first repository's project variables (§4). The other
  choice is merging all repositories' variables, which can clash. First-only is
  recommended.
- Linked pull request bodies are edited after creation (§6). If editing someone's
  pull request body is unwelcome, the alternative is a comment on each.
