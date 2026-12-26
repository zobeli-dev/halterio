# Settings → Storage (IM25)

What Halterio keeps on each computer, and cleaning up. Built 2026-11-20.

## What the page shows

Per computer (the switcher lists the account's computers, not phones):

- **Halterio's data**: the session database (`docs.sqlite3` with its WAL), run
  journals, attachments (uploads) and logs, each with its folder and size.
- **Worktrees**: every linked worktree this computer's sessions work in, those
  of sessions in Recently deleted, those of sessions removed for good, and any
  other found in the worktree folder. Each row says whose it is (In use,
  Settled, In Recently deleted, Session removed, Not known here), its branch,
  its size, and whether a cleanup removes it or why it stays.
- **Agents' own files**: `~/.claude/projects` and `~/.codex/sessions`, sized,
  marked "Not managed by Halterio". Never touched.

Measuring happens when the page opens, when the computer changes and on
Measure again: `GetStorageUsage`, device-addressable (forwarded like the
worktree settings), on the measured computer's blocking pool. Nothing runs at
start or on a timer. Sizes are apparent file sizes; symlinks are not followed.

## Cleaning up

Clean up opens a confirmation that lists everything it removes (worktrees by
name and size, the rest as counts and sizes) and how many worktrees stay.
`CleanUpStorage` then removes only what the page listed, and checks each item
again first:

| What | Rule |
| --- | --- |
| A settled session's worktree | `RemoveChatWorktree`'s own path (`chat_checkout::remove`) without `force`: uncommitted changes, commits on no other branch or another session in it keep it; so does a turn or background work still running in it (settling doesn't stop a session), and so does this computer not being in sync with the account (a reopen from another computer may not have landed) |
| A worktree whose session is gone for good | The same guards (`chat_checkout::remove_orphan`, same `refusal`), and only once this computer is in sync with the account, and not if it changed in the last ten minutes |
| Run journals | Only of sessions with no session row and not in Recently deleted, once in sync, and not while a turn runs |
| Upload staging | The uploads sweep's own rule: abandoned for longer than its TTL |
| Session database | `DocsStore::reclaim_free_space`, by its own VACUUM thresholds |

Never offered: worktrees of sessions in use or in Recently deleted (Restore
must bring the session back whole), a project's own folder, a worktree
Halterio didn't make (not under its worktree folder and not on a `halterio/`
branch), and a worktree no session here knows.

"Gone for good" needs positive evidence. The worktree folder
(`~/.halterio/worktrees` or the custom one) is shared by every Halterio on the
computer: an installed app and a Dev app with its own data, or a local and a
signed-in profile, each with its own sessions. A worktree that no session of
this engine's profile names may be another one's, live. So the Recently
deleted sweep (`crate::session_trash`, every ten minutes while in sync) and
Delete now note the working folder of each of this computer's sessions they
see in the trash, in `<profile store>/deleted-worktrees.json`. A worktree in
that record whose session is neither a session nor in Recently deleted any
more is "Session removed"; every other unclaimed worktree in the folder is
"Not known here" and stays. The record forgets a worktree once it no longer
exists. A session purged by another computer before this one saw it in the
trash (this one offline for the whole 30 days) leaves its worktree "Not known
here": the cost of never guessing.

Attachments are shared files (`{id8}-{name}`), not per session, so they are
shown as a total and never removed. Nothing is removed automatically; there
are no per-project rules.

## Where it lives

- `crates/proto/src/storage.rs`: the wire types, `format_bytes`.
- `crates/engine/src/storage_usage.rs`: measuring, ownership, the cleanup.
- `crates/engine/src/rpc/storage.rs`: the two RPCs. Over Direct Link both need
  `workspace`, like `RemoveChatWorktree`.
- `crates/ui/src/settings/storage.rs`: the page; `crates/ui/examples/storage-fixture.rs`.
- `crates/engine/tests/storage.rs`: real git worktrees, sizes, refusals,
  journals and staging end to end.
