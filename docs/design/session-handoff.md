# Hand off a session to another computer

You work on one computer, want to turn it off, and the agent isn't done. **Hand off to
another computer…** in a session's menu (sidebar, right click) moves the session to
another of your computers, where it goes on. It stays the same session, in the same place
in every device's list; its row says where it runs ("Running on Studio").

Not to be confused with the *handoff brief* (`crates/engine/src/handoff_brief.rs`), which a
session's new provider gets when you switch providers. In code this feature is
`chat_handoff`.

## What moves

The session keeps its id, title, settings, pin and place. What changes is the computer its
row names (`Chat::device_id`), and with it the folder and branch. The conversation gets a
seam: "Handed off, Desk → Studio".

| Goes along | Stays |
|---|---|
| The conversation, as its document's snapshot | Images attached to messages (they are read from the first computer) |
| The branch, unpushed commits included | What is staged and what isn't, a rebase under way, stashes |
| Uncommitted and untracked files | Files git ignores: `.env`, `node_modules`, build output |
| Queued messages, a goal with what is left of its budget | Side chats, terminals, dev servers, background work |

The files on the first computer stay as they are. The agent's own session file isn't
portable, so its first turn there starts from the brief a fork uses (`mark_history_owed`),
with a note on top: which folder it is in now, which one it was in, and what didn't come
along.

## Steps

`HandOffChat` runs on the session's computer and is `forwardable`, so another device can
ask for it. `crates/engine/src/rpc/chat_handoff.rs`:

1. **`PrepareChatHandoff`** on the target. It has the agent installed and turned on, can
   hold the session's access level, and has the project: found by its `origin` among the
   projects and repositories there, else cloned into `<data dir>/repos`. It answers with
   the commits its branches are at. Nothing has stopped so far: every refusal costs nothing.
2. **Stop** the turn on the source and end the agent's process; its queue holds and its
   goal pauses.
3. **Pack** (`crates/engine/src/chat_handoff.rs`): a git bundle with the commits the target
   lacks and, on top of HEAD, a snapshot commit of the files as they are
   (`cloud_sandbox::git::snapshot`, which leaves worktree, index and branches alone). At
   most 1 GB.
4. **`PutChatHandoffChunk`**: the bundle, the conversation and the row, in 256 KiB pieces,
   each retried up to three times. They wait in `<data dir>/handoffs/<id>`; what was never
   finished is removed after a day.
5. **`ReceiveChatHandoff`** makes a new worktree at the source's commit, puts the snapshot's
   files into it as uncommitted changes and takes in the conversation, its queue held. The
   worktree's branch takes the source's name unless the target has a branch of that name.
   Nothing runs yet, and a failure leaves no worktree.
6. **The source writes the row**, naming the target. This is the one moment the session
   changes hands. Only a session's host runs it (`WorkspaceHost::is_host`), so it never
   works in both places, even when the target's messages reach the source first.
7. **`StartHandedOffChat`**: the target writes the seam and the row and goes on. Asked again
   because its answer got lost, it starts once.

If 3 to 5 fail, the session is where it was, stopped, and the dialog says so. If 7 fails
after four more tries, the source takes the row back. A target that did start and stays out
of reach for those 20 seconds loses the session again: the later write wins.

Computers of one account share the registry, so the row is one row. Computers that are only
paired each have their own: the source removes its row once the target's shows up here
(`let_go_of`), and the list shows that one.

## Refused

- Side chats, Hive bugs, sessions with nothing in them, archived ones (not offered).
- A folder outside git, a repository with no commit or no `origin`.
- To or from a Cloud computer.
- A queued message with files attached: they are on the source's disk.
- A session an automation or another agent started that is held to "Can edit": the hold
  lives in this engine's memory of it and wouldn't be enforced there. "Read only" is held
  everywhere, so it goes along.
- A target without the `chat-handoff-v1` capability, or offline.
- A target the session's computer can't reach itself. Computers of one account always can.
  A paired device can't use another computer's pairings, so with pairing only, handing a
  session back is asked on the computer it runs on.

An agent can't hand off a session: the methods aren't on the agents' allowlist.

## Trust

The target seals the queue and writes the goal as its own, so the source vouches for them.
It sends only what it would run itself:

- the folder must be one this computer gave the session, and full access that only the synced
  row claims goes down to "Can edit";
- queued messages pass the same seal check as before a send. A refused one stays behind, and
  the chat says why;
- a goal this computer didn’t write stays behind.

On the target, a handoff is for the one session it was started with. A paired computer can
only send a session it runs, and only it goes on with that handoff. One paired with a code
calls under an id its host made up, so its key says which computer it is. A clone address is
another computer’s: a folder or a command is refused.

A paired device that asks for a handoff can have the session sent to itself or to a device it
reaches through that computer. It needs both `drive` and `workspace`.

## Beside "Continue on another computer"

[Continue on another computer](continue-on-another-computer.md) makes a second session from
finished, pushed work and leaves the first as it is. A handoff moves the one session, also
while it works and with uncommitted files. The menu has both.

## Not there yet

- The button is on the desktop only; the phones and the web app show the result.
- Cloud computers as a target.
- Git LFS objects that were never pushed: the other computer gets their pointers.
- Handing a session back makes another worktree: the first checkout is left alone, and its
  branch name is taken, so the new one gets a name of its own.
- A project cloned by a handoff asks for trust before its own agent settings run, like any
  new project. The session waits there for that answer.

## Tests

`crates/engine/tests/chat_handoff.rs` moves sessions between two engines, paired only and
of one account. The git half has unit tests in `crates/engine/src/chat_handoff.rs`. The
dialog: `HALTERIO_HAND_OFF=working|idle|running|error|moved` with `new-project-fixture`
(`moved` shows the list after one).
