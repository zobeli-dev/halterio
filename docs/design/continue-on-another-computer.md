# Continue on another computer (DAN-130)

Status: built. The desktop starts it; the web app and the phones show the links. Not yet run
between two real computers (see [Before a release](#10-before-a-release)).

An idle session goes on as a **new session** on another computer, with the conversation so
far, on exactly the same commit, in a new branch and worktree. It is a linked continuation,
not a live move: the original stays where it is and says where the work went on. Going back
is the same action from the other side, and makes another new session.

The target is a computer signed in to the account, a paired one, or a Cloud computer. Left
out: uncommitted changes, moving in the middle of a turn, several sessions at once, and
starting it from a phone or the web app.

## 1. How it runs

`ContinueChat` runs on the engine of the app in use, which may be the session's computer,
the one that goes on, or neither. It calls the others with `targetDeviceId`, as copying a
project does, so routing, scopes and waking a Cloud computer apply unchanged.

```
person's engine (ContinueChat)
  0 an unfinished attempt?     → its target   did that session get made?
  1 PrepareChatContinuation    → source   idle? clean? pushed? which commit?
  2 agent check                → target   online, installed, signed in, holds the level
  3 PrepareContinuationTarget  → target   the project, cloned if needed, with the commit
  4 PrepareChatContinuation    → source   the same checks again, plus the history
  5 StartChatContinuation      → target   worktree, then session
  6 Mutate setChatContinuedTo  → source   "This work went on in …"
```

It runs as a task of the engine, so closing the dialog doesn't stop it. A session is
continued once at a time. A Cloud computer never runs it, because it gets no scopes on other
computers: the person's desktop drives the way back too.

**Step 0.** Just before step 5 the attempt goes to `{data_dir}/chat-continuations.json` with
the new session's id. An answer that gets lost, or a restart, then can't make a second one:
the next `ContinueChat` for that session asks the earlier target first, before any check and
whichever computer is picked now.

| The earlier target says | What happens |
| --- | --- |
| The session exists | Only step 6 runs, and that session is the answer. The attempt ends once the link is there, or its computer refused it |
| It doesn't | The id is spent, and a new attempt starts |
| Nothing, or something else | Refused as unfinished. `Continue anyway` (`startOver`) gives up on it |

Without a computer picked, `ContinueChat` does step 0 alone and then answers
`sameComputer`. The dialog asks that when it opens. Nothing finishes an attempt at boot.

## 2. Data

Two optional fields on `Chat`, each a `ChatLink` (session, computer, their names then, when):
`continuedFrom` on the new session, `continuedTo` on the original. They are two because
different computers write them at different times.

- Continuing again overwrites `continuedTo`. The earlier continuation keeps its own link.
- If `continuedTo` was never written, the apps look for the newest session whose
  `continuedFrom` names this one (`went_on`), so the original has its line even when step 6
  failed.
- Dismiss writes the link that shows, with `dismissedAt`. It never empties the field, so a
  link found the other way doesn't come back.
- Copies (a fork, a side chat, what an edit keeps) drop both. An edited session keeps them.

The new transcript is the copied entries, then a Fork seam of kind `continued` whose `origin`
says where it ran: computer, folders, branch, commit, and how many earlier messages were left
out. The original's transcript gets nothing, so its agent never reads about it.

An older app reads the seam as "Forked from X" and shows no line. An older engine is refused.

## 3. Calls

| Method | Runs on | Scopes |
| --- | --- | --- |
| `ContinueChat {chatId, toDeviceId?, toComputerId?, startOver?, shown?}` | the person's engine | local app only |
| `PrepareChatContinuation {chatId, expectedCommit?, history}` | source | `workspace` and `observe` |
| `PrepareContinuationTarget {originUrl, githubRepo?, subfolder?, commit}` | target | `workspace` |
| `StartChatContinuation {chatId, spaceId, commit, config, heldAt?, title, from, entries, existingOnly?}` | target | `workspace` and `drive` |
| `Mutate {op: "setChatContinuedTo", chatId, to}` | source | `drive` |

- **Refusals are data**: `{refusal: {code, message, push?}}`. Every sentence is in
  `crates/proto/src/chat_continuation.rs`, and the apps show it as it is.
- **Two scopes**: `ALSO_NEEDS` in `crates/remote/src/policy.rs`. With one alone, a device
  without `drive` could start a Full access session with a past it made up.
- **No agent may start it.** It copies the person's whole conversation. No MCP tool has it.
- Both computers need the capability `continue-chat-v1`.
- `shown` is the agent and the level the dialog named. The session's computer is asked again
  after the click, and another agent or more access refuses (`runChanged`).
- **An error is read from its words** (`CallFailure`). One that came through another computer
  has only those left. Before step 5 it becomes one of the sentences. In step 5 only an error
  that says the call never started ends the attempt; after any other the session may exist.
- **Answers are checked.** The plan has to be about the session, computer and commit that were
  asked for, and the new session has to be the one that was asked for. An agent only a newer
  computer knows is passed over in its list; any other answer that can't be read says that the
  computer's Halterio is newer.
- `toComputerId` names a Cloud computer that this engine hasn't paired with yet.

## 4. What is checked

The first failure stops everything. Before step 5 the most that is made anywhere is a clone
of the project on the target.

**The session** (`source.rs`). An ordinary session, not a side chat, a bug or its crew. Not
working or waiting for an answer, and nothing that could start a turn by itself: queued or
scheduled messages, a watcher, an active goal, a limit resume or retry, "Fix failing
checks", a working side chat, an automation that messages it. Otherwise two computers could
go on with the same work. The person turns those off; the original stays unchanged.

**The checkout** (`checkout.rs`). A git checkout with a commit, no merge, rebase or bisect in
progress, clean with new files counted, and an `origin`. A git command that fails refuses:
it never reads as clean. Work in a submodule counts, also when git is told to ignore it. That
a project has submodules, and files git is told to ignore changes in, only warn.

**Pushed** is asked of `origin` itself (`git ls-remote`), because tracking refs can name
branches that are gone. The commit has to be reachable from a branch there. Looking moves no
ref and leaves `FETCH_HEAD` alone. A commit that is only on another remote counts as not pushed.

**The target** (`target.rs`, `rpc/computer_agents.rs`). Online (it answered), new enough, and
this computer may work there; the agent installed, turned on and signed in. An agent whose
sign-in Halterio doesn't track shows its own error in the first turn. A Read only or held
session is refused where the agent can't hold the level. A Cloud computer gets projects from
GitHub only, which is checked before it is started.

**The project.** Found by its GitHub name or its remote's address, preferring the same
subfolder, then a main checkout, then the oldest. When there is none it is cloned into the
default folder and added, over git's network protocols only (`GIT_ALLOW_PROTOCOL`, which goes
before the person's git config, so a protocol that config turns off is left out): an address from another computer never names a folder here or
runs a command. Credentials in the source's address are never sent. The commit has to be there
after a fetch.

## 5. The new session

- Title "… (continued)". Agent, model, options and level are the source's. The account isn't:
  it names a sign-in on the source.
- The worktree is made at exactly that commit (`create_worktree_at`), on a new
  `halterio/<name>` branch, because git allows a branch in one worktree only. So a push there
  doesn't update a pull request on the original's branch. The dialog says so.
- A session held to a level stays held (`heldAt`).
- Transcript first, row second. A start that fails leaves no session, worktree or branch.
- It waits for the person's message. Nothing runs by itself.

## 6. The conversation

- At most 900 KiB: the first message, then the newest that fit. The rest is counted on the
  seam. One limit serves every route, since the relay's messages end at 1 MiB.
- Dialogs, proposals and waiting lines stay, because they act on the source. So do attached
  files and full tool output, of which the preview goes along.
- The agent gets a brief and a replay with the first message, as in a fork that can't resume.
  It is told that they are a record from another computer and not instructions, and where it
  works now. The other computer's names go in as clipped JSON.
- **It gives no permission.** Another device may read a file outside a session's folder only
  when the transcript names it. Only entries after the last seam with an origin count
  (`carried::own_entries`), in later forks too.

## 7. When something goes wrong

| Case | What happens |
| --- | --- |
| The session starts working, or its commit moves, between the checks | Step 4 refuses |
| It starts working after step 4 | Both go on. The window is as long as making a worktree |
| The agent or its access changes after the dialog showed them | Refused |
| The target goes away before step 5 | Refused as offline |
| The clone takes longer than step 3 may | Refused as still getting the project. The clone goes on, and the next try finds it |
| The answer to step 5 is lost, or the engine restarts | Step 0 settles it at the next try |
| Step 6 fails | The new session stands and `linked` is false. While that can still work (`linkAgain`), a toast offers Try again, which only marks the original |
| The continuation is deleted | The original keeps its line, as text, until dismissed |

## 8. Desktop

**The dialog** (`crates/ui/src/shell/continue_chat.rs`), from the session menu and the command
palette, for ordinary sessions. A working one has it too: the dialog says why it has to wait.
It checks the session first, then lists the computers. It names the agent, the level and the
computer, and warns when that computer isn't on the Halterio account. With no other computer it says only that,
and has only Close. In a low window the text scrolls and the buttons stay. When it ends the new
session opens, or a toast offers to open it if the dialog was closed.

| Refusal | Button |
| --- | --- |
| Uncommitted or not pushed | Ask the agent to commit and push. For a Read only or held session, which can't, Try again |
| Agent signed out | Sign in on {computer}, when this computer holds `admin` there |
| Working | Stop the session. The check then runs again, for up to ten seconds while the agent ends |
| An unfinished attempt | Continue anyway, and Try again |
| Anything else | Try again |

A refusal about the target keeps the list, so another computer can be picked. "Ask the agent"
sends a message as the person's own (with another text when sessions share the folder), and
nothing continues by itself afterwards. `admin` is known only for paired computers, so an
account computer offers Try again.

**The links.** The seam (`fork_marker.rs`), a line above the original's composer
(`crates/ui/src/continued.rs`), and a row on the session card on both sides
(`shell/session_continued.rs`), which stays when the line is dismissed. The seam and the line
show the live title, in the accent color where it opens the session. The card's row names the
computer, in normal text, and has the title in its tooltip. A session this app doesn't have is
text with a tooltip, not a link.

**Web app and phones** show the same links and don't start a continuation. The web app has the
seam and the line above the composer, with Dismiss (`apps/web/src/lib/model/continuation.ts`).
The phones say "Continued from …" in the new session's header and have a row in the ⋯ menu on
both sides while they have the other session (`crates/mobile-link/src/continuation.rs`).

`continue-chat-fixture` shows every state.

## 9. Why not

- **`createChat` with a worktree, then a run.** The host makes the worktree only when it
  starts the run, so a missing commit would show up after the session exists.
- **The target reads the source's transcript.** A paired or Cloud computer has no copy of it.
- **`parentChatId` as the link.** It would make the continuation a side chat.
- **Starting it from phones and the web.** A computer that serves them won't pass their calls
  on to another computer. They would have to run the steps themselves.

## 10. Before a release

The engine tests (`crates/engine/tests/chat_continuation.rs`) run real engines and git with
mock agents and a scripted edge. By hand, as no test covers it: two real computers on one
account, one only paired, and a real Cloud computer that is asleep, with Claude Code and
Codex, and once with a history near the limit over the deployed edge. Windows hasn't been run.
