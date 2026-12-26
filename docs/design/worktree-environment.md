# Worktree environment (IM17)

A new worktree holds the tracked files only. The `.env` an app needs to start stays in the
project's own checkout, so an agent in a worktree session can't run the project until
someone copies it. Three parts close that gap. The ideas come from bb (`.worktreeinclude`,
project environment variables, the teardown script); see [IMPROVEMENTS.md](../IMPROVEMENTS.md),
"From bb".

## `.worktreeinclude`

A file at the repository root with gitignore-style patterns, one per line, `#` comments,
`!` to negate. Claude Code's desktop app uses the same name and meaning.

When Halterio creates a worktree, by any path (a session's first send, `CreateWorktree`,
a fork into a worktree, an automation), it copies the matching files from the project's
checkout into the new worktree, before the setup Action runs.

- Git does the matching: `git ls-files --others --ignored --exclude-from=.worktreeinclude`
  lists the files Git doesn't track that a pattern matches. A tracked file is never a
  candidate, so the branch's version always wins.
- Nothing in the worktree is replaced (`create_new`), and no folder on the way may be a
  symlink: a skip, not a write through it.
- A symlink in the checkout is skipped, not followed, and a file whose folder resolves
  outside the checkout is skipped too.
- Limits: 10 MB a file, 100 MB and 1,000 files a copy. A file keeps its mode, so a
  `0600` `.env` stays `0600`.
- An empty file, or one that matches nothing, copies nothing and shows nothing.

The session shows a short note where the setup Action's result shows: "Copied .env and
.env.local into the new worktree.", plus the first skip and its reason. The report rides
`CreateWorktree`'s reply (`worktreeInclude`) and the setup handoff
(`TakeProjectActionSetup`).

Settings → Projects shows whether the project's checkout on this computer has a
`.worktreeinclude`, and **Create .worktreeinclude** writes one holding `.env*` (never over
an existing file).

## Variables per project

Name and value pairs set for the project's agent turns, terminals and Actions on this
computer.

- Stored like project Actions, outside the synced registry: the engine profile's
  `project-variables.json`, written whole through an owner-only temp file, `0600` on Unix.
  On Windows it gets the per-user ACL of `%LOCALAPPDATA%\Halterio`, like the secret
  request files. Not the OS keychain: `crates/engine/src/credentials.rs` is the Cloud
  runner's broker and has no general keychain store, and a file keeps the values with the
  profile they belong to.
- A value never goes into a session doc, a journal, a log line or the account relay. It
  follows [secret-requests.md](secret-requests.md)'s rule: `SetProjectVariables` is
  refused over the account relay (both when forwarding and in the service the relay
  serves), so it reaches another computer only over Direct Link. `RunRequest.env` is
  `serde(skip)` and its `Debug` prints names only.
- Which project: the process's cwd. The project whose checkout holds the cwd, or whose
  repository the cwd is a linked worktree of; the innermost project wins.
- Precedence: a project variable overrides the same name in the environment the engine
  started with. For an agent turn, what Halterio sets for the run (the account's config
  home, a Cloud run's credentials, commit credit) still wins. In a terminal or Action,
  Halterio's own `HALTERIO_*` values win. `PATH` and `HALTERIO_*` names can't be
  variables. A login shell's own profile may still set a name again.
- Changes apply to the next turn and the next terminal; a running process keeps what it
  started with.

### RPCs and the remote rule

| Method | Does | Paired device |
| --- | --- | --- |
| `GetProjectEnvironment {spaceId}` | names, whether there's a `.worktreeinclude` | Workspace |
| `SetProjectVariables {spaceId, set, remove}` | set and remove in one write; answers names | Admin, Direct Link only |
| `RevealProjectVariable {spaceId, name}` | the value | never (local only) |
| `CreateWorktreeInclude {spaceId}` | writes `.worktreeinclude` with `.env*` | Workspace |

A paired device can set a variable but never reads one back. Settings → Projects edits the
variables of the project's checkout on this computer only.

The editor: add, edit (an empty value keeps the old one, so a rename keeps it too),
remove with a confirm, values masked until **Show**, and **Import from a .env file**, which
reads the file on this computer (`NAME=value`, `export`, quotes, multi-line double-quoted
values; an error names the line, never its text) and sets every pair in one call.

## Teardown Action

A second flag on a project Action, `runOnWorktreeRemove`, mirroring `runOnWorktreeCreate`:
the Action runs before Halterio removes a worktree of the project. See
[project-actions.md](../reference/project-actions.md#worktree-teardown) for how it runs.

Where a worktree is really removed: `Repos::delete_worktree`, reached from
`DeleteWorktree`, `RemoveChatWorktree` (an agent's `archive_chat { remove_worktree }`) and
an automation's cleanup. Deleting a session never removed its worktree, and Recently
deleted (IM13) doesn't either, so the hook lives in `Repos`, not in the session trash.

## Code

| Piece | Where |
| --- | --- |
| Types, limits, `.env` parser, the note | `crates/proto/src/worktree_env.rs` |
| Hooks, the variable source | `crates/engine/src/worktree_env/mod.rs` |
| `.worktreeinclude` | `crates/engine/src/worktree_env/include.rs` |
| Variables store | `crates/engine/src/worktree_env/variables.rs` |
| Teardown run | `crates/engine/src/worktree_env/teardown.rs` |
| RPCs | `crates/engine/src/rpc/project_env.rs` |
| Hook points | `Repos::create_worktree` / `delete_worktree_reporting`, `HarnessRegistry::prepare_run`, `Terminals::open_session` |
| Settings → Projects | `crates/ui/src/settings/projects/environment.rs`; fixture `projects-settings-fixture` with `HALTERIO_PROJECTS_ENVIRONMENT` |
| Tests | `worktree_env::tests`, `tests/worktree_env.rs`, live: `tests/worktree_env_live.rs` |

## Not yet

- The editor for a project whose checkout is on another computer (the RPCs forward; the
  page shows this computer's checkout only).
- iOS, Android and the web app.
- On Windows, a timed-out teardown stops `cmd.exe` but not what it started.
