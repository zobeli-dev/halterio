# The `halterio` command line

Besides opening the app, `halterio` has commands for a terminal or a script. The ones
that talk to Halterio (`sessions`, `automations`, `remote`, `sync`) reach the
running engine over its local IPC, with the token in the data folder: nothing listens on
the network, and they work only on the computer the engine runs on. `HALTERIO_DATA_DIR`
and `HALTERIO_IPC_PORT` pick another engine (a `halterio headless` started with the
same two variables).

`halterio --help` and `halterio <command> --help` list every option.

## Sessions (experimental)

```sh
halterio sessions list [--project P] [--device D] [--state working|awaiting-input|completed|errored|idle] [--archived] [--limit N]
halterio sessions new [--project P] [--device D] [--agent A] [--model M] [--worktree [--base B]] [--title T] [--wait] <prompt>
halterio sessions send <session> [--wait] <text>
halterio sessions log <session> [--limit N] [--follow] [--reasoning]
```

- A session is named by its id, a unique id prefix (the eight characters `list` prints)
  or its exact title. A project by its id, path or name; a computer by its id or name.
- `new` starts a standalone session, the way an agent does with the Halterio MCP tool
  `create_chat`, and sends the prompt. Without `--project` it gets a scratch folder of
  its own. `--agent` takes `claude-code` (or `claude`), `codex`, `cursor` and the other
  agents the app shows; without it the first signed-in agent is used, Claude Code first.
  `--worktree` starts it in a new git worktree on a branch of its own.
- `send` delivers a message the way the composer would: it starts a turn on an idle
  session and goes into a running one when the agent can take it.
- `--wait` (on `new` and `send`) waits for the turn and prints the reply. The exit status
  is 0 when the turn finished or the agent asked a question, 1 when it errored, was
  stopped or was refused, and 124 when `--timeout` (seconds, 600 by default) ran out.
- `log --follow` prints each new message once it is finished, until Ctrl-C.
- A prompt or text of `-` is read from stdin: `git diff | halterio sessions send fix -`.

Every command takes `--json`, and its JSON is the contract for scripts: the result of
the matching MCP tool (`list_chats`, `create_chat`, `send_message`, `read_chat`), so its
keys say `chat` where the app says session. `log --follow --json` prints one message per
line. The text output is for people and may change.

Run from inside a session (an agent's shell, where `HALTERIO_CHAT_ID` is set), `send` is
attributed to that session as over MCP, and a session can't send to itself.

Not in this first version: archiving or deleting sessions, terminals, pull requests and
running commands on another computer.

## Starting without resuming

```sh
halterio --no-resume            # the app
halterio headless --no-resume
halterio resume
```

Halterio picks work back up when it starts: turns that were cut off, retries, scheduled
messages, goals and automations. `--no-resume`, or `HALTERIO_NO_RESUME=1`, leaves all of it
waiting: cut-off sessions show as interrupted, and nothing runs until you send a message
or start the waiting work. Use it to look into a copy of a data folder. Halterio notices a
copied or moved folder by itself, but not one that 0.14.0 or older last ran, nor a clone
of a whole disk. The flag doesn’t change an engine that is already running: quit it
first, or use Settings → General → Restart without resuming.

`halterio resume` is “Start waiting work” in the app. It also makes a copied or moved
data folder this computer’s own. `halterio status` says when work is waiting, and which
workspace the next start opens.

## Triage

```sh
halterio triage [--agent claude|codex] [--bundle-only] [--lines N] [--out DIR]
```

When something is wrong with Halterio itself, `halterio triage` gathers what it takes to
find out into a new folder, private to you. It goes in the temp folder, or at `--out`:
that path when nothing is there yet, else a new `halterio-triage-…` folder inside it, so
nothing already in a folder you name is overwritten. The bundle holds:

- `about.txt`: the version, the OS, how Halterio was installed and where its data is;
- `status.txt`: what `halterio status` prints;
- `agents.txt`: the Claude Code and Codex versions;
- `logs/`: the last 500 lines (`--lines`) of each log in the data folder's `logs/`, and of
  `daemon.log` when the background service writes one.

Tokens, keys, sign-in codes and secrets in urls are replaced in what other programs
wrote (the logs, the versions), and email addresses and your home folder (as `~`) in
everything. The command lists what it wrote, then starts Claude Code, or Codex when only
that is installed (`--agent` picks one), in that folder. It asks the agent to read the
bundle, tell you what is wrong, change nothing outside the folder, ask before running
commands, and write a draft bug report to `issue-draft.md`; Codex runs in its
workspace-write sandbox, so it can write only there. When the agent ends, the command
prints where the draft is.

Nothing is uploaded and no issue is filed: the draft is yours to read, edit and send.
`--bundle-only` makes the folder and starts no agent. It works with the engine stopped,
which is when it is needed most.

## Automations

`halterio automations list|run|enable|disable|runs`: see
[automations](../design/automations.md) §4.11.

## Direct Link

`halterio remote …`: see [remote control](../design/remote-control.md).
