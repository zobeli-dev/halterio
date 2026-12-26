# Agent terminals (a session's programs)

An agent often starts something that keeps running: a dev server, `docker compose up`, a
watcher, an app or a test window. Started with its shell tool, it runs where nobody sees it.
The person can't tell it's there, can't read what it prints and can't stop it, and when the
turn ends the agent's own tool may kill it or leave it behind. On Windows it's worse: a plain
`Start-Process` or `start` opens a terminal window outside Halterio for every program.

`terminal_run` starts the program in a terminal of the agent's own session instead. It is an
ordinary Halterio terminal, so the person sees it as a tab in the session's terminal drawer,
types into it and stops it like any other. The agent reads its output as plain text with
`terminal_output` and stops it with `terminal_stop`. In the code it is a **program**: a managed
terminal that belongs to a chat and runs one command (Linear DAN-113).

## Flow

```
agent ── terminal_run {command, name?, cwd?, shell?, env?, wait_for?, wait_secs?} ──▶ halterio mcp
halterio mcp ── RunChatProgram {chatId, command, name, cwd, shell, env} ──▶ chat's host engine
host engine: checks, opens a managed terminal that runs the command → ChatProgram
halterio mcp ── ReadChatProgramOutput {terminalId, waitFor, timeoutMs} ──▶ host (waits there)
every app: WatchChatPrograms {chatId} → tabs; SubscribeTerminal {terminalId} → the screen
```

The tools are the agent's; the four RPC methods are everybody's. An app shows programs with
`WatchChatPrograms` and the terminal methods it already uses.

## The life of a program

1. **Start.** The host checks the chat and the caller (below), resolves `cwd`, builds the
   command line for the shell (below) and opens a managed terminal whose own process is that
   shell running the command: no prompt, no typing into a shell. The first line of the
   terminal and of the log is `$ <command>` (dimmed on screen; the first line only, cut at
   200 characters). The program's environment is the terminal's usual one, the project's
   variables, `HALTERIO_STARTED_BY_CHAT=<chat id>` (so the Servers list names the session),
   `HALTERIO_PROJECT_ROOT`, and `HALTERIO_WORKTREE_PATH` in a linked worktree (like Project
   Actions), and the call's `env` last. `env` is never logged, stored, put in a `ChatProgram`
   or in the session's doc.
2. **Running.** Output goes to the terminal's replay buffer (what the tab shows) and, made
   plain, to the program's text log (what `terminal_output` reads).
3. **End.** It is `exited` with its exit code when the command ends by itself, and `stopped`
   when someone stopped it (`StopChatProgram`, the person's Stop, archiving the session). A
   program that exits after a stop stays `stopped`. Stopping an ended program does nothing.
4. **Kept.** An ended program keeps its terminal, screen and log for the usual 30 minutes of
   an exited terminal, or until the tab is closed (`CloseTerminal`), whichever is first.
   Then it is gone from `WatchChatPrograms`.

Every change of state (started, ended, stopped, closed, swept) is a new `WatchChatPrograms`
snapshot. Output never is: the screen streams through `SubscribeTerminal`.

### The shell

The program runs in the person's terminal shell. On Unix it gets the `PATH` and login-shell
variables the agent's own shell tool has (`halterio_harness::agent_environment`, the
login-shell snapshot), so `node`, `pnpm`, `docker` and version managers resolve the same way.
The shell is not interactive: rc files can stop at a prompt nobody answers (oh-my-zsh's
"Would you like to update?" did, in the first live run) or start a multiplexer. So aliases and
shell functions from rc files are not there, as in the agent's shell tool.

| Shell | Command line |
|---|---|
| zsh, bash, fish, ksh | `<shell> -c <command>` with the agent's resolved environment; `<shell> -l -c <command>` when there is no login-shell snapshot (`HALTERIO_NO_LOGIN_SHELL=1`, or the shell never answered) |
| sh, dash, anything else | `<shell> -c <command>` |
| Command Prompt | `cmd.exe /d /s /c "<command>"` (one line; a multi-line command is refused with a hint) |
| PowerShell (`pwsh` or Windows PowerShell) | `<powershell> -NoLogo -Command <script>`, the profile loaded; the script runs the command and exits with `$LASTEXITCODE` when a native program set it, else 1 when the last command failed, else 0 |
| WSL | `wsl.exe --cd <cwd> --exec bash -lic <command>` (the default distribution) |

On Unix the shell is the person's (`$SHELL`, like any terminal) unless `shell` names one: an
absolute path to an existing file or a name on `PATH`. On Windows it is the shell chosen in
Settings → Terminal on that computer, unless `shell` is `commandPrompt`, `powerShell` or `wsl`
(the Settings ids; `cmd`, `pwsh` and `wsl.exe` work too). A shell that isn't installed is
refused with the ones that are.

### Stop

On Unix the shell is a session leader (the terminal's), and the command's processes are in
that session, in one or more process groups (a command may start its own).
Stop sends SIGHUP, SIGTERM and SIGCONT to every process group of that session, waits up to
2 seconds, then SIGKILLs what's left. A process that left the session on purpose (`setsid`,
a daemon) is not reached. On Windows every terminal's processes are in one Job object, and
Stop terminates the job.

## Who gets the tools

The MCP server lists the four tools only when the session's host says so
(`ChatProgramTools {chatId, agentOrigin}` → `{available, reason?}`), asked at each listing,
and the host checks again on every call:

- The agent has a chat (`HALTERIO_CHAT_ID`): a session, a side chat, an automation run or a
  Hive crew, all alike. A person's `halterio mcp` with no chat gets none.
- The chat is on this computer (its programs run on its host), has a folder and isn't
  archived.
- The chat isn't held to a sandbox. A program runs as an ordinary process outside any agent
  sandbox, so a held chat would escape it. Held means: its live or most recent run is
  enforced (Read only, or an automation's Can edit, `RunRequest::enforced_sandbox`), or
  Halterio marked it (`agent_gate::Enforcement`, a chat an agent or automation started at a
  lower level), or its next run is Read only. A chat the host knows nothing about (no
  settings and no run) is refused too. The refusal tells the agent to use its shell tool,
  which stays in its sandbox.
- An agent's calls are pinned to its own chat (`agent_gate`): `chatId` is set to the agent's,
  a call naming another chat or computer is refused, and a program of another chat can't be
  read or stopped. A Halterio agent token reaches the methods (`agent_scope`).

### Approval

None of the harnesses asks the person before a shell command, in any mode: Claude Code runs
with `--permission-prompt-tool stdio` and Halterio allows every tool (or with
`bypassPermissions`), Codex with `approval_policy = never`, the ACP agents and OpenCode get
their allow option picked. Only enforced runs are held, by their sandbox, and those don't get
the tools. So `terminal_run` lets an agent do nothing its shell tool couldn't; it changes where
the program runs and who can see it.

### From another computer

The four methods are `Remote(Terminal)` in the remote policy, like `OpenTerminal`, and
forward to the chat's host with `targetDeviceId`. `ChatProgramTools` is local only: an agent
asks its own host.

## Limits

- 8 running programs per session; the 9th is refused, naming the running ones and saying to
  stop one with `terminal_stop` or reuse one.
- The computer's 32 managed terminals: when they're all open, the oldest ended program is
  closed to make room; with none ended, the start fails like any terminal.
- A command is at most 16 KiB and has no NUL; `env` at most 100 variables.
- The text log keeps the last 1 MiB. Offsets count bytes from the program's start, so they
  stay valid as the front is dropped; a read from a dropped offset starts at the oldest kept
  byte and says `truncated`.
- A read without `offset` returns the last 16 KiB (from a line start); with `offset`, up to
  64 KiB. A wait is at most 120 seconds.
- Names: the agent's `name` cleaned (whitespace folded, at most 40 characters), or one made
  from the command (`pnpm dev`, `docker compose up`); a name a running program of the session
  already has gets " 2", " 3".

### The text log

The log is what a person would read on screen, as lines: escape sequences go through a
terminal parser (`vte`) and only text stays. Colours, titles, hyperlinks (OSC 8) and
Halterio's activity reports (OSC 7501) are dropped. A carriage return or "erase line"
rewrites the current line, so a progress bar leaves its last state, not every frame. A line
is in the log once it ends (a newline); the unfinished last line is added to a read that
reaches the end.

## Cleanup

A program never outlives what it belongs to:

- **Stop / close.** `StopChatProgram` ends it and keeps its output; `CloseTerminal` ends it
  and removes it.
- **The session is archived, deleted or moved to the trash**, from any device, by an agent
  (`archive_chat`) or an automation: the host's chat watch closes its programs.
- **A worktree is removed** (`DeleteWorktree`, `archive_chat {remove_worktree}`, an automation's
  cleanup): every program running in it or under it is ended and closed first, before the
  project's teardown Action, so nothing holds the folder (on Windows a running process locks
  it). Only programs; the person's own terminals in it are left alone.
- **The engine shuts down**: all terminals end, programs with them.

The session's sidebar activity counts a running program like any running terminal, and an
ended one doesn't. A program that reports OSC 7501 activity shows it as usual.

## The tools

Descriptions are the agent's guidance (Claude Code cuts a server's instructions at 4,096
characters): use `terminal_run` for what keeps running and the shell tool for commands that
finish; on Windows never `Start-Process`, `start` or `wt`; name it; wait with `wait_for`
instead of sleeping; one program per call. `terminal` is the program's terminal id or its
name (a running one wins when names repeat).

`terminal_run {command, name?, cwd?, shell?, env?, wait_for?, wait_secs?}`: `wait_secs` is 5 by
default, at most 120. With `wait_for` it returns when that text shows (in the program's
output, never the `$` line), the program ends or the time passes; without it, after the time
or when the program ends, whichever is first, so a program that fails at once says so.

```json
{
  "terminal": "term-7f2c", "name": "web", "command": "pnpm dev", "cwd": "/Users/ana/app",
  "shell": "zsh", "state": "running",
  "output": "$ pnpm dev\n\n> app@0.1.0 dev\n> vite\n\n  VITE v6.0.1  ready in 412 ms\n  ➜  Local:   http://localhost:5173/\n",
  "nextOffset": 118, "matched": true,
  "next": "Still running in its tab. Read more with terminal_output {terminal: \"term-7f2c\", offset: 118}; stop it with terminal_stop when it's no longer needed."
}
```

`terminal_output {terminal, offset?, wait_for?, wait_secs?}`: without `offset`, the last 16 KB
(the result keeps at most 16 KB); with it, up to 64 KB from there. `wait_for` waits for the
text (30 s by default); `wait_secs` alone waits for new output or the end.

```json
{ "output": "12:04:51 [vite] page reload src/App.tsx\n", "nextOffset": 160,
  "truncated": false, "state": "running", "name": "web" }
```

`terminal_stop {terminal}` returns the program (`state: "stopped"`). `terminal_list {}` returns
`{programs: [{terminal, name, command, cwd, shell, state, exitCode?, age}]}`, `age` like
`"45s"`, `"12m"`, `"3h 5m"`.

An exited program has `"exitCode"` and a `next` that says so. An engine from before programs
answers "unknown method", which the tools turn into: Halterio's background service is older
than the app; ask the user to restart it.

In the session's doc, `terminal_run` keeps `command` (500 characters), `name` and `cwd`, and
`terminal_output` / `terminal_stop` keep `terminal` (`halterio_doc::parts`); `env` never.

## For the apps

The contract is `crates/proto/src/chat_programs.rs` and the methods in
`crates/rpc/src/lib.rs`. An engine that has them lists the capability `chat-programs-v1` in
`EngineInfo`.

- `WatchChatPrograms {chatId}` → a `ChatProgramsSnapshot {programs: [ChatProgram]}` at once and
  on every start, end, stop, close or sweep, oldest first. `ChatProgram` is `{terminalId,
  chatId, name, command, cwd, shell, state: "running" | "exited" | "stopped", exitCode?,
  startedAt, endedAt?}` (Unix ms).
- `RunChatProgram {chatId, command, name?, cwd?, shell?, env?, cols?, rows?}` → `ChatProgram`.
  An app may call it too (a "Run in terminal" action); the same checks apply.
- `ReadChatProgramOutput {terminalId, chatId?, offset?, waitFor?, timeoutMs?}` →
  `{output, nextOffset, truncated, matched?, program}`. With `chatId` the program must be
  that chat's.
- `StopChatProgram {terminalId, chatId?}` → `ChatProgram`.
- `ChatProgramTools {chatId, agentOrigin?}` → `{available, reason?}`: whether an agent of that
  chat gets the tools.
- The program's terminal is an ordinary managed terminal: `SubscribeTerminal`,
  `WriteTerminal`, `ResizeTerminal` and `CloseTerminal` take its `terminalId`, with the
  chat's host as `targetDeviceId`. Closing it removes the program.

How to show them:

- **A tab per program** in the session's terminal drawer, named by `name`, with a running /
  exited (code) / stopped mark and Stop while it runs. Its screen is the terminal's.
  Opening the drawer isn't needed for it to run.
- **A line above the composer** while programs run, like the Waiting on line: "2 programs
  running: web, api", each opening its tab, with Stop.
- **Transcript rows** for the tool calls from what the doc keeps: `terminal_run` as "Started
  web: `pnpm dev`" (with `cwd` when it isn't the session's folder), `terminal_stop` as
  "Stopped web", `terminal_output` folded or quiet. A row links to the tab while the program
  is kept.
- A failed program (`exited` with a non-zero code, `ChatProgram::failed`) deserves a red mark;
  `stopped` doesn't.

## Not yet

- The web app and the phones: nothing shows programs there yet (the methods forward, so they
  can).
- Programs don't survive an engine restart: they end with it, like terminals.
- The agent can't send input to its program (answer a prompt, press `q`). The person can,
  in the tab.
