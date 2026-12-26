# Cloud sandboxes

Status: engine half (HC16) and edge half (HC15) built and joined, and run live on Boat
from a person's computer (HC20, 2026-12-08, §13); the review's fixes run live from a person's
computer and from a Cloud computer (2026-12-08, §14); apps next (HC17–HC19). Replaces the planned agent machines (HC8,
[halterio-cloud.md](halterio-cloud.md) §6).

Since 2026-12-22 a sandbox runs in the person's own account at the cloud provider they connected,
and the caps are the same for everyone: [cloud-providers.md](cloud-providers.md). §13 and §14 are
records of runs from before that, with a paid plan and Halterio's Boat key.

## 1. What it is, and why

A person with a cloud provider connected can have a **Cloud computer**: a persistent machine
where agents run ([cloud-computer.md](cloud-computer.md)). Every session on it shares its cores, memory and
ports. Eight Rust builds there run out of memory. Two dev servers fight over port 3000. The
same happens on the person's own laptop.

A **sandbox** fixes that without moving the agent. The agent stays where it is (on the Cloud
computer, or on the person's computer) and keeps editing its session's files with its own
tools. When it needs to **run** something heavy (a build, a test suite, a dev server), it
asks for it to run in its session's sandbox: a short-lived Cloud machine of its own.

The person's words for the goal: "It should figure out where to run it (does my request
need a GPU or not) and run it in a way it won't interfere with other running agents, nor
require manual setup, and scale up without me thinking about it."

A sandbox:

- runs the Halterio engine, from the same base image as a Cloud computer, but **no agent**;
- has **no AI sign-in and no credentials**: no GitHub token, no AI keys, no vault identity;
- belongs to **one session**, and is made, woken, resized and deleted for it automatically;
  a session may have a few (§3, "Several sandboxes"), to split slow work across machines;
- costs the person money at their provider while it is awake, and stops by itself when idle.

Words people read: "sandbox" (lowercase, like "session"), "Cloud computer", "session",
"agent". The code calls it `cloud_sandbox` everywhere, because "sandbox" alone already means
an agent's permission mode (`sandbox: read-only | workspace-write | …` on `create_chat`) and
Boat's word for a machine.

## 2. The parts

```
agent ── sandbox_run ──▶ halterio mcp ── CloudSandboxRun (IPC) ──▶ host engine
                                                                    │
            edge  ◀── /cloud/{org}/sandboxes… (create, start, pair, activity) ──┤
                                                                    │
            sandbox's engine ◀── Direct Link (Noise), scope terminal ┘
              CloudSandboxEngine* RPCs: put, checkout, exec, follow, kill, changes
```

- **The host engine** is the engine that hosts the session: the Cloud computer's, or the
  person's own. It owns the sandbox (`crates/engine/src/cloud_sandbox/`).
- **The edge** makes, starts, stops, resizes and deletes machines, opens pairing offers, and
  keeps the caps (HC15, another agent's work; the contract is §9).
- **The sandbox's engine** answers seven `CloudSandboxEngine*` RPCs for the host that
  paired with it (`cloud_sandbox/side.rs`).
- **The apps** read a synced record per session and call the host for detail (§10).

## 3. The life of a run

`sandbox_run { command: "cargo test", needs: { cores: 8 } }` in a session that has never
used a sandbox:

1. **Checks.** The host checks its switches (§6), that the session's folder is a git
   checkout (else: "Sandboxes work with git checkouts only…"), and that `cwd` stays inside
   it. An agent's call names only its own session (§8, "Who can ask").
2. **Its turn.** A sandbox's runs take turns to start. A blocking run holds the turn until
   it ends, so a second blocking run in the same sandbox waits (it says "Waited 12 s for
   this session’s other run to finish" in its `steps`). A background run lets go of the
   turn once it started. Runs in different sandboxes of one session go at once.
3. **A sandbox.** No sandbox yet: `POST /cloud/{org}/sandboxes` with the key
   `<host device id>:<chat id>` (same key, same sandbox; `<host device id>:<chat id>:<name>`
   and `name` for a named one), the session's title, this computer's name and `needs`. The
   edge picks the size. The record reads `creating`.
   - A sandbox the host knows is read back (`GET …/sandboxes`). Stopped: started
     (`…/start`, record `starting`). Gone: a new one is made.
   - `needs` more than its size: `…/resize`. When the answer says `fresh: true`, the disk is
     new and everything is synced again. Needs the edge already clamped to the provider's biggest
     aren't asked again.
   - The host polls every 2 s until `ready`, up to 5 minutes.
   - Once it is ready the host posts `activity {busy: true}`, before it connects and syncs,
     so the edge doesn't stop it to make room for another (§7).
4. **Connect.** The host pairs with the sandbox's engine the way an app pairs with a Cloud
   computer: `POST …/{id}/pair {deviceId}` opens a one-time offer there, and the host pairs
   over the `wss://` address with Noise, asking for scopes observe, workspace and terminal.
   It keeps the pinned key in `cloud-sandbox/host/links.json` and resumes with it from then
   on. Sandboxes never join the host's paired computers, device list or sidebar. Record
   `syncing`. If the sandbox doesn't answer and the edge says it stopped meanwhile (it made
   room for another between `ready` and here), the host starts it again and dials once more.
5. **Sync** (§4). Record `syncing`.
6. **Run.** `CloudSandboxEngineExec` starts `bash -lc "<command>"` in the checkout (or
   `cwd`), in its own process group, with `env` added for this command only, and a deadline
   (`timeout_secs`, default 600, at most 3,600; a background run up to 12 hours). Record
   `running`. The host posts `activity` with the run and `busy: true` to the edge.
7. **Follow.** The host follows the run's output (`CloudSandboxEngineFollow`), mirrors it to
   `cloud-sandbox/host/runs/<chat>/<run>.log` (up to 64 MiB a run; past it bytes are
   counted, not kept), and posts `activity` (`busy: true`) at most once a minute while it
   runs. A dropped
   link is redialled with backoff (2 s doubling to 30 s) for up to 15 minutes, and followed
   again from the last byte: a laptop's sleep or a Wi-Fi switch doesn't lose the run. Past
   that the run reads stopped with "Lost touch with the sandbox…"; if the sandbox still runs
   it, the next run finds it in the sandbox's own list of live runs
   (`CloudSandboxEngineHead`'s `live`) and follows it again, and a run the host doesn't know
   at all is stopped. `sandbox_stop_run` sends its kill whatever the record says.
8. **Back.** When a blocking run ends, the host reads what changed (`CloudSandboxEngineChanges`)
   and applies it to the session's folder, or holds it (§4). Record `idle`, with the run's
   exit code, duration and changed files. A last `activity` post says it ended, with
   `busy: false` when it was the sandbox's last live run. A run that fails before it started
   (it couldn't connect, sync or start the command) also says `busy: false`.

**When a run ends.** A blocking run ends with its shell. Whatever it left in its process group
(`sleep 600 &`, `npm run dev &`) gets 2 seconds to let go of the output, then the group is
killed, the result says so ("It left processes running…; start servers with background:
true") and the run's `stoppedLeftovers` is true. A **background** run *is* its process group:
it lives while any process in the group does (a shell that starts a server with `&` and exits
leaves a live run), and a stop or its deadline kills the whole group. The deadline and a stop
hold through the whole run, not only while the shell lives. A process that leaves the group
(`setsid`, a double fork into a new session) is out of reach of any group kill: it isn't part
of the run, doesn't keep it alive, and runs until the sandbox stops. The output readers are
dropped at the end either way, so such a process holding the pipe can't keep a run open.
9. **The result** goes back to the agent (§10.6): exit code, the end of the output (16 KB),
   the size and state of the sandbox, the changed files, what became of them, and `steps`
   ("Created a sandbox (8 cores, 16 GB)", "Sent the session’s files and history (38 MB)").

A background run (`background: true`) returns after step 6 with its run id. The host keeps
following it in the background and records how it ended.

### Several sandboxes

A session's agent may add sandboxes by name, to split slow work across machines (test
shards, builds for several targets): `sandbox_run {command, sandbox: "shard-2"}`. A name is
1 to 24 of `a-z 0-9 -`, starting with a letter or digit (the edge's `SANDBOX_NAME_RE`; the
host checks it too). Left out, a call means the session's **first** sandbox, exactly as
before several.

- Each named sandbox is a machine of its own, made on its first run, with its own copy of
  the session's files and its own ignored files and caches. Everything above holds for each.
- One session may have as many as its work asks for. Until 2026-12-23 it was 8 (`409
  sandbox_session_limit`); the edge no longer sends that, and `sessionLimit` is the person's
  maximum (§7), or 1000.
- Runs in **different** sandboxes go at once; runs in the **same** one take turns (step 2).
  What touches the session's folder on the host (building a snapshot and its bundle,
  checking and applying a patch) takes the session's folder lock, briefly, so two sandboxes
  can't step on each other; sending files and the command running don't hold it.
- `sandbox_output` and `sandbox_stop_run` take a run id and find it in whichever of the
  session's sandboxes ran it.
- The host keeps everything of one sandbox under its **slot key**: the chat id for the first
  (as before several, so an older `state.json`, its run logs, held patch and snapshot ref
  stay as they are), `<chat id>~<name>` for a named one. Its run logs, held patch, snapshot
  ref (`refs/halterio/sandbox/<chat id>_<name>`) and its folder on the sandbox
  (`side/<chat id>_<name>/`) go by that key. The session's folder, title, permission and the
  synced record go by the chat id.

## 4. Sync

**The session's folder on the host is the truth.** The sandbox only ever gets a copy.

### To the sandbox

1. **Snapshot.** The host builds the folder's current state in a temporary index: a copy of
   the real index (for its stat cache), then `git add -A`. That is tracked changes plus
   untracked files that aren't ignored. `git commit-tree` makes a commit of it on top of
   HEAD (none on an unborn branch), with a fixed author and date, so the same files make the
   same commit. It is kept under `refs/halterio/sandbox/<chat>`. **The worktree, the index,
   HEAD and every branch stay as they are.**
   Each sandbox of a session has its own ref.
2. **What the sandbox has.** `CloudSandboxEngineHead` answers the commit checked out there.
   The same commit: nothing to send.
3. **Bundle.** `git bundle create` of the snapshot ref, leaving out everything the sandbox's
   commit reaches when the host knows that commit. The first bundle carries the history;
   later ones only what is new. It is sent in 4 MiB chunks (`CloudSandboxEnginePut`, base64,
   each chunk at the offset the last one ended).
4. **Checkout.** `CloudSandboxEngineCheckout` writes the host's own excludes (its
   `core.excludesFile`, or git's default `~/.config/git/ignore`, and its `.git/info/exclude`)
   to the checkout's `.git/info/exclude`, fetches the bundle's refs, checks the snapshot out
   with `--force --detach`, and runs `git clean -fd`: untracked files that aren't ignored go;
   **ignored files stay** (`node_modules`, `target/`, build caches). That is the point: the
   second build is warm. With the host's excludes, a file only the person's computer ignores
   (`.env` in their global ignore) is ignored on the sandbox too and never comes back as a new
   file.

Git LFS: smudging is off on both sides (no credentials to fetch with), so LFS files travel as
pointers.

### Back to the host

After a **blocking** run that synced, the sandbox builds the same kind of tree from its
checkout and diffs it against the snapshot: a binary-safe patch (`git diff --binary
--full-index --no-renames`) and its own file list. Ignored files never count. The patch comes
back in 4 MiB chunks (`CloudSandboxEngineChanges {offset, limit}`, with the whole patch's
SHA-256 in the first reply, checked at the end), so it isn't bound by Direct Link's 16 MiB
envelope; past **64 MiB** the files are listed and nothing comes back (the record's `message`
says so).

**Everything the sandbox sends back is the repository's code's to choose** (§8), so the host
reads the patch itself before anything touches the folder (`git::review_patch`): it applies
it to a scratch index seeded from the snapshot's tree, with new objects in a scratch object
folder (the worktree, the index and the object store stay as they are), and diffs the two
trees. That reading is the file list every UI shows, never the sandbox's claim. The patch is
**held for safety** when it:

- makes or changes a symbolic link (mode 120000; `a.txt -> /etc/hosts` would send the agent's
  next write, or a read, outside the folder), or a submodule (160000), or changes a file's
  type;
- writes inside `.git` (git refuses that anyway);
- writes a file this computer's git ignores (`node_modules/.bin/tsc`), by the rules as they
  are, and, when it changes a `.gitignore`, as they would be after it (a file that hides
  itself): such files never show in `git status` or the Changes pane;
- on a case-insensitive file system (`core.ignorecase`), has two files whose names differ
  only in case;
- doesn't match the sandbox's own list of files, or doesn't apply to its own snapshot.

A held-for-safety patch is never applied, not even by the person: the reason says why in plain
words ("Held for safety: it makes or changes a symbolic link (a.txt), which could lead outside
the folder; it writes files git ignores on this computer (node_modules/.bin/x), … Nothing was
applied."), the honest part of a mixed patch stays out too, and Apply (`CloudSandboxPatch`)
runs the same checks again and refuses. Drop works. Files it makes **executable** (new ones,
or the bit set) are allowed and listed (`executables`, and the agent's `next`).

Otherwise the host:

- **applies** it to the worktree (`git apply --binary`, never the index) when every file it
  touches is, in the folder, still what the snapshot had (the same bytes and mode, or absent
  in both): `patch: "applied"`. A file the person edited, or another sandbox's patch
  changed, that the run didn't touch doesn't stop it; the check and the apply are under the
  session's folder lock, and the apply is all or nothing;
- else **holds** it: the patch goes to `cloud-sandbox/host/held/<slot>.patch`, the record
  gets `heldPatch`, the run gets `heldReason` ("The folder changed while it ran."), and
  `patch: "held"`. One held patch per sandbox: a newer one replaces only its own. So of two
  sandboxes that changed the same file, the second to finish is held.
- A **Can edit** session's patch that touches files outside the session's own folder (the
  session works in a subfolder of the checkout) is held too: the person may apply it.
- A **Read only** session's run brings nothing back: `patch: "skipped"`, `heldReason` "This
  session is Read only, so the run’s changes stayed in the sandbox…".
- A blocking run the host's engine **restarted** under (an update restarts engines) is
  followed again after the restart and its changes come back **held**, against the snapshot
  it ran on ("The engine restarted while it ran…"): nobody waits for them, and the folder may
  have changed meanwhile.

`CloudSandboxPatch {action: "apply"}` applies a held patch (all or nothing, the safety
checks again, then `git apply --check`); `"drop"` deletes it.

**`git apply` on the host** runs with `core.hooksPath=/dev/null`, `core.fsmonitor=false` and
LFS's filters off; `git apply` has no hooks anyway. The only other programs it could start are
smudge filters the person's own config names for files their `.gitattributes` mark: a patch
never reaches `.git/config`, so it can't add a filter command, only content for one the person
set up.

### Background runs

While a background run is alive, **nothing is synced and nothing comes back**: a new run
uses the files the sandbox already has, its `steps` says "Didn’t sync: background run r-… is
still going", and its `patch` is `skipped`. So a server's files never change under it, and a
build beside it can't be mixed up with what the server writes. To get new edits to a
server, stop it (`sandbox_stop_run`) and start it again. The sandbox's engine also refuses a
checkout while one of the session's runs is alive.

A background run's own changes never come back.

### Git only

A session whose folder isn't a git checkout is refused with a clear message, and nothing is
asked of the edge.

## 5. Lifecycle

| When | What happens | Who |
| --- | --- | --- |
| First run of a session (or of a named sandbox) | Created (`POST …/sandboxes`) | host |
| A run while it is stopped | Started (`…/start`), waited for | host |
| A run needs more | Resized (`…/resize`); `fresh` disk → full sync | host |
| Idle | Stopped | edge (§7) |
| Idle, at the cap, another sandbox needs to start | Stopped to make room (the host said `busy: false` 15 s ago, or posted nothing for 150 s) | edge (§7) |
| `sandbox_release` / Stop in an app | Stopped now (`…/stop`); background runs end | host |
| Stopped, deleted or broken **under a run** by someone else (Stop on another device or on the Cloud page, the provider) | The run ends within 10 s as `stopped`, with `sandboxStopped` (the edge's `stopReason`, or `deleted` / `error`); nothing comes back; the agent's answer says who stopped it and what to do | host, by asking the edge |
| `sandbox_release {delete: true}` / Delete in an app | Deleted (`DELETE …/{id}`) | host |
| `sandbox_release {all: true}` | Every sandbox of the session, stopped or deleted | host |
| The session is archived or deleted | All of its sandboxes deleted, the record cleared | host |
| Its machine is gone (the provider deleted or broke it) | Deleted and made again, full sync | host, on the next run |
| Abandoned (the host is gone) | Deleted | edge |

**A sandbox stopped under a run** (2026-12-09). A stop keeps the machine's memory, so
neither end of the link closes it and the run's follower would wait in silence (and then
redial for 15 minutes). So while it follows a run the host asks the edge for the sandbox's
state every 10 seconds (`Timing::state_every`) and whenever the link fails. When the sandbox
is stopping, stopped, deleting, gone or in error, the run ends at once: `stopped: true`,
`sandboxStopped: "<why>"`, no patch, and the record reads stopped with a `message` ("The user
stopped the sandbox while a command ran, so it was cut off."). A blocking `sandbox_run`
returns with `next` saying what happened and what to do: after a person's stop, "They stopped
it on purpose: don’t run it again unless they ask. Tell them what was cut off, and ask what
they want next."; else that running it again wakes the sandbox. The command itself is still
alive in the stopped
machine's memory: on the next wake `reconcile` ends it there instead of following it again.

**A deleted sandbox's record** stays for 24 hours reading `state: "deleted"` with a `message`
("The sandbox was deleted. The next run makes a new one."), then goes, so a device can tell
"deleted" from "never had one". The host deletes the session's run logs, held patch and
snapshot ref (`refs/halterio/sandbox/<chat>`) at once; the next run makes a new sandbox and
the record reads as usual again. A session that is archived or deleted loses its record at
once.

**A lost machine.** When the edge says the sandbox's machine is gone (its error ends "Delete it
and make a new one.", after a start or a resize; `MACHINE_GONE_HINT` here,
`SANDBOX_MACHINE_GONE_HINT` at the edge), the next run deletes it and makes a new one, syncs
everything, and tells the agent ("The sandbox’s machine was gone, so this is a new one: what
earlier runs left in ignored files … is gone too").

**Resizing beside a background run** is refused: a resize stops the machine, and the server
with it. The error names the run and says to stop it with `sandbox_stop_run` first, or to run
without `needs`.

The agent has no create tool (a named sandbox is made by its first run). The host watches
the workspace's chats and deletes a session's sandboxes when the session is archived or gone
(`wiring::spawn_sweeper`).

**Stopped to make room** looks exactly like an idle stop: the record reads `stopped` within a
minute (`refresh_idle`), and the next run starts it again, disk and caches kept.

**After an engine restart** the host reads `cloud-sandbox/host/state.json` (slot →
sandbox, the last synced commit, the runs) and follows every run that was live from where its
mirror ends; a run the sandbox lost reads as stopped.

## 6. Who gets the tools

Two switches in the host engine's data folder, `cloud-sandbox.json`
(`GetCloudSandboxSettings` / `SetCloudSandboxSettings`, scope admin to change):

| Setting | Default | Meaning |
| --- | --- | --- |
| `enabled` | `true` | Off: no session on this engine gets sandboxes. |
| `localSessions` | `false` | Sessions on the person's own computer get them (needs a sign-in and a cloud provider). A Cloud computer ignores it. |

A session's agent sees the `sandbox_*` tools when:

- **on a Cloud computer** (it has a vault identity): `enabled`, and a provider that
  runs sandboxes is connected (the edge answers the list, with a `limit` above 0);
- **on the person's computer:** `enabled`, `localSessions`, signed in to Halterio, and
  such a provider connected.

The MCP server asks the host at each `tools/list` (`CloudSandboxTools`); the host reads the
edge's `limit` at most every ten minutes. When the tools aren't available they aren't listed.
Every call is checked again on the host.

## 7. Limits and cost

- **No limit of Halterio's** on how many sandboxes run
  ([cloud-providers.md §5](cloud-providers.md#5-no-limits-a-warning-and-a-setting)). The person may set
  one for their agents, **How agents use Cloud → At most N at once** (`use.maxRunning`; also sent as
  `limit`, which is 1000 without one). At that maximum an **idle** sandbox gives way: the edge stops the one idle longest (its disk stays; its host wakes it on its next run) and the new one starts. Idle is what the
  host says: `activity {busy: false}` 15 s ago, or no post at all for 150 s. The host says
  `busy: true` from the moment a run begins work on a ready sandbox (before connecting and
  syncing) and with every run post while a run on it is alive (once a minute, and during a
  long send of files), and `busy: false` when the last live run on it ended, or a run failed
  before it started. Every start clears what the host said.
- Only when every running one is busy does the edge answer 409, `error: "sandbox_limit"` with
  `code: "agent_maximum"` and `{maximum, running}`. Its sentence says that it is the person's own
  setting; the tool passes it on and tells the agent to use what it has, wait, run the command on
  its own computer, or ask the person to raise the number.
- **The warning.** From `use.warnAt` running machines on (8 by default), the answer to a create or
  a start carries `warning`, one sentence for a person. The tool's result has it too, so the agent
  can tell the person or use fewer. It blocks nothing.
- **GPU**: `needs.gpu` goes to the edge, which refuses it today (`422 gpu_unavailable`, "No
  GPU machines are available yet."). The tool says so; the parameter stays.
- **Sizes** come from the provider (`machines`); the edge clamps needs to the biggest and says
  `clamped`.
- **Cost**: the person's provider bills them for a sandbox while it is awake. The record carries
  `seconds`, how long it has been awake; a size may say the provider's `price`.
- **Idle**: the edge stops a sandbox that has been idle for `use.sandboxIdleMinutes` (15; the
  person may choose another time, or never; with never the host tells the edge once an hour that
  it is still here, so only a host away for 24 hours loses its sandbox). A run keeps it busy two ways: the
  host's `activity` posts (start, end, once a minute between), and the sandbox engine's own
  `halterio idle --json`, which answers `busy` while any sandbox run is alive ("a sandbox run
  is going") and counts the last run's end as activity.
- Output kept per run: 256 MiB on the sandbox, the first 64 MiB of it mirrored on the host
  (past that bytes are counted, `outputBytes`, not kept); the agent gets the last 16 KB of
  what is kept and reads the rest by offset. A run that drops off the host's list (20 per
  sandbox) takes its log with it, and a deleted sandbox all of its own.

## 8. Security

**What a sandbox can reach.** Whatever the command does, on a machine of its own: the
network (Boat gives no outbound rules the edge uses yet), its own disk, its own engine.
It holds **no credentials**: no GitHub token, no AI keys, no vault identity. A run's `env` is
for that command only; the host never stores or logs it (it isn't in the run record, the
state file or the synced row), and the synced transcript keeps a `sandbox_run` call's
`command`, `cwd`, `background` and `needs`, never its `env`. The tool's description tells
agents that private dependencies won't install without a token they pass.

**What reaches the sandbox.** The session's files: tracked and untracked-but-not-ignored,
with the repository's history. Ignored files never travel, so `.env` files that are ignored
stay on the host. A non-ignored secret in the folder does travel, as it would to a
collaborator's clone.

**Who can ask.** An agent reaches the host through `halterio mcp` with the agent-scoped IPC
token, held to `agent_scope`'s list: `CloudSandboxTools`, `Run`, `Runs`, `Output`, `StopRun`,
`Expose` and `Release`; never `CloudSandboxPatch` (held changes are the person's), the
switches or the account's list. The engine's gate (`rpc/agent_gate.rs`) pins every one of
those calls to the caller's own session, as `PullRequestTool` does (F2-2): a call without
`agentOrigin.chatId` is refused, one naming another chat or device is refused ("An agent can
only use its own session’s sandbox"). The origin is what `halterio mcp` stamps; an agent that
read the token file could stamp another, but a Read only or Can edit run can't read it (its
OS sandbox denies the IPC folder), and a Full access run could do anything on the host
anyway. **The session's permission holds:** the patch is applied by the engine, outside the
agent's OS sandbox, so a Read only session's runs bring nothing back and a Can edit session's
changes outside its own folder are held (§4).

**Who can drive it.** Only the host that paired through the edge's offer. The sandbox's
engine serves Direct Link (Noise; Boat's URL is public, Noise is the gate). Its
`CloudSandboxEngine*` RPCs need scope `terminal`, only ever touch
`{data}/cloud-sandbox/side/<session>/`, and answer only on an engine that is a sandbox: the
edge creates the machine with `HALTERIO_CLOUD_SANDBOX=<id>` and the installer writes it into
the engine's systemd unit (so it survives restarts, starts and resizes). On a person's own
computer they refuse ("this engine isn’t a Cloud sandbox"), so a device with `terminal` there
can't run headless commands through them. The offer grants the host `observe` and `terminal`
and nothing else (`SANDBOX_SCOPES` in `edge/src/cloud/computer-script.ts`; the host asks for
the same in `link.rs`). The sandbox's engine isn't signed in to Halterio and has no vault
identity, so it has no account relay either: its pairing is the only way in.

**Account lock** (decided in HC20). A Cloud computer host pairs with its sandbox without the
lock's approval step; a person's computer needs it while the lock is on
([cloud-sandboxes-edge.md](cloud-sandboxes-edge.md), deviation 6). This weakens nothing the
lock promises:

- **The lock protects hosts from keys the edge introduces**
  ([one-connection-model.md](one-connection-model.md) §6): a locked computer takes no
  controller the person's devices didn't sign. Here no key reaches any of the person's
  hosts. The Cloud computer is the *client*; the sandbox is the host, and the sandbox is the
  edge's own machine, which the edge can run any command on anyway (it opens the offer with
  `provider.exec`). The lock can't protect a machine from its operator, and the sandbox has
  nothing of the person's until the host sends it.
- **The offer approves one key only**: the Direct Link key the Cloud computer pinned at its
  first pairing (D-06), which the edge publishes as the computer's directory entry and
  checks against the computer's own record (`liveComputer(deviceId, key)`, added in HC20).
  That first pairing followed the lock (EC-1). So only that computer's engine, holding the
  Noise private key, can use the offer; a bearer can't publish a `kind: "cloud"` entry.
- **A stolen computer credential.** The vault key lives on the Cloud computer's own disk
  (0600), next to every session's files, so whoever has it already has more than any
  sandbox of that computer can hold (a sandbox only gets copies of that computer's session
  files). The `sandbox` token it mints (one hour) can make, start, stop and delete that
  computer's sandboxes, run up the person's bill at their provider up to
  the cap, publish ports and open a
  sandbox's screen; it can't pair (no Noise key), reach any other host's sandbox, or
  anything else at the edge. A leaked token alone (without the key) is the narrow case:
  for up to an hour it can see a sandbox's screen or expose a port a run is serving. The
  same holds for the person's own bearer on their own computers' sandboxes, and the lock
  never covered bearers (one-connection-model.md §8, "Not covered").
- **The direction the data flows is the host's choice.** A compromised edge could point a
  host at an engine of its own (it names the address and the key in the offer), and the
  session's files would go there. The lock doesn't change that for either kind of host;
  it is the same trust a host gives the edge when it asks it for a sandbox at all.

**Public port URLs.** `sandbox_expose` asks the edge for a public URL for a port. Anyone with
the URL reaches the port while the sandbox is awake. The tool says so, and tells the agent
not to expose anything that holds secrets.

**A hostile repository** (or a hostile sandbox: the run is arbitrary code, so everything the
sandbox sends back is attacker-controlled) can do anything on its sandbox. Against the host,
after the 2026-12-08 review:

- *It can* change any tracked or untracked, non-ignored file inside the checkout, delete
  files and set the executable bit, as a patch to the worktree (never the index, never
  committed). Every change shows in `git status`, the Changes pane and the run's file list,
  which the host reads from the patch itself; executable files are named. A hook file such as
  `.husky/pre-commit` is such a change: it lands (shown, executable named) and would run at
  the person's next commit if their hooks point there. That is the same trust as accepting
  any edit an agent makes; review before committing.
- *It can* write output: up to 64 MiB a run is mirrored on the host, 20 runs a session.
- *It can* keep its sandbox busy (and costing money) only while a run lives: the run's
  deadline (at most 1 hour blocking, 12 background) and a stop end its process group, and the
  edge's 6-hour awake cap stops the machine whatever it says.
- *It can't* make the host write outside the checkout or through a link (symbolic links,
  submodules, type changes and `.git` are held, and git refuses to write through a link),
  plant files the person can't see (host-ignored paths are held, as are files that ignore
  themselves through a changed `.gitignore`, or collide by case on a case-insensitive disk),
  smuggle a change past the file list (a list that doesn't match the patch is held), or
  apply anything while the folder changed under the run. A held-for-safety patch can only be
  dropped.
- *It can't* run anything on the host: `git apply` runs no hooks and no filter it could name
  (§4), and the host never executes what comes back.
- *It can't* reach the host's other sessions: the host's sandbox RPCs are per session, and the
  sandbox's engine answers only its paired host.

What stays: a patch below every check is still the repository's choice of edits, and a
non-ignored secret in the session's folder does reach the sandbox (§8, "What reaches the
sandbox").

**Boat's network rules.** Boat now has per-sandbox network rules (`boat new --network`,
`--inbound boat-only`). The edge doesn't use them yet; they are the obvious next step for a
sandbox's outbound traffic and for keeping its engine's port off the public URL.

## 9. The edge (HC15)

The edge's half is [cloud-sandboxes-edge.md](cloud-sandboxes-edge.md): the routes, every
error code, the lifecycle and its timers, placement and the cap, metering, and what runs on
the machine. This section only says how the host uses it.

- **Who it calls as.** A desktop engine calls with the person's edge session. A Cloud
  computer's engine has no person's session: it calls with its `sandbox` token, a
  `/runner/token` signed with its vault key (`scope: "sandbox"`, the edge doc's "A Cloud
  computer's engine"), cached until shortly before it expires
  (`computer_vault::sandbox_tokens`, `edge::cloud_computer_bearer`). The `vault`, `link`
  and `sandbox` tokens share one replay fence, so the process holds one identity per data
  dir (`computer_vault::load`) and a `401 replay` is retried once. Until the computer has
  been paired once the edge answers `409 not_paired`, and the tool says to open it from an
  app first. The token's `dev` is the computer's Direct Link id, which is the
  `hostDeviceId` it creates with and the `deviceId` it pairs with.
- **Waiting.** Every lifecycle runs in the background at the edge: after a create, start or
  resize the host polls `GET` every 2 s until `ready` (up to 5 minutes). A stopped sandbox
  is started by the host before a run; the edge never wakes one. A call that meets a
  lifecycle in flight (`409 busy`: an idle stop, a start) is asked again every 2 s for up to
  5 minutes; that covers `DELETE` too, and the sweeper of archived sessions also looks again
  every 10 minutes. A sandbox whose create failed before it ran (`state: "error"`,
  `failedAction: "create"`, no address) is never started: the run says the edge's reason
  ("The sandbox couldn’t be created: …"), and the next run deletes it and makes a new one.
  A sandbox the host waited for (made, woken, resized) is dialled again: the connection it
  had was to the machine as it was.
- **Resize** always ends running at the edge (a stopped one is started on the new size);
  with Boat it keeps the disk (`fresh: false`).
- **Ports.** `activity.ports` replaces the shown list, so the host always posts its whole
  list.
- **Messages.** The edge's `message` is written for people and is shown as it is, in the
  tool's error and in the record's `message`. `409 sandbox_limit` adds what
  the agent can do instead (§7);
  `422 gpu_unavailable` adds "Run it without `gpu`, or on this computer."
- **Awake time.** `seconds` is how long the sandbox has been awake in all, whatever its size.
  It isn't a price: that is on the provider's bill.

## 10. For the apps

This section is the contract the desktop (HC17), web (HC18) and phone (HC19) work builds
from. Names are exact; JSON is camelCase; times are Unix milliseconds.

### 10.1 Where to call what

| What | Where | How |
| --- | --- | --- |
| A session's sandbox at a glance | every device | the synced record (§10.2), no call |
| A session's runs, output, stop, held changes, release | the session's **host engine** | RPCs of §10.4, forwardable: pass `targetDeviceId` = the session's device |
| The sandbox switches of a computer | that computer's engine | `GetCloudSandboxSettings` / `SetCloudSandboxSettings` |
| The account's sandboxes (list, start, stop, delete, screen) | desktop: its **own engine** (IPC); web and phones: the **edge** | §10.5 on desktop; §9's routes with the person's session elsewhere |

Phones and the web app reach the host the way they reach any session's host (Direct Link,
or the account relay to the device).

### 10.2 The synced record

A `preferences` row in the account's registry, id `cloud-sandbox:<chatId>`, written only by
the session's host on state changes (never on output). The desktop gets it parsed on
`WatchSidebarPreferences` as `cloudSandboxes: SessionSandbox[]` (sessions that no longer
exist left out). Phones and the web read the row: its fields are the object below without
`sessionId` (the row id carries it), and a `null` field means absent. No row: the session has
no sandbox. A row without `sandboxId` is a session whose first sandbox is being asked for, or
was refused (the cap, no cloud provider, no GPU): its `state` is `error` and `message` says why. Nothing
acts on a row; it is for showing.

**Several sandboxes.** The top level is the session's first sandbox (when it has none, or
only a deleted one beside live named ones: its oldest named one, with `name`). The others are
in `others`, oldest first (the first one ahead), each the same object with its `name`, never
nested further. A session with one sandbox writes neither `name` nor `others`, so an app that
doesn't know them reads the first sandbox as before.

A live one (HC20; `runs` cut to three, and `heldPatch` added from the same session a minute
earlier, as it read then):

```json
{
  "sessionId": "de524049-60ed-43e7-9842-18156c6a986e",
  "sandboxId": "sb-d45dc0c9-df71-4e28-a23e-0dca4160cff5",
  "hostDeviceId": "9257ef5f-3a8f-4f12-a604-504562af0b3c",
  "state": "running",
  "machine": "default",
  "cores": 4,
  "memoryGb": 8,
  "run": {
    "background": true,
    "command": "python3 -m http.server 8000",
    "cores": 4,
    "id": "r-7cf96d92",
    "startedAt": 1796704003153
  },
  "runs": [
    {
      "background": true,
      "command": "python3 -m http.server 8000",
      "cores": 4,
      "id": "r-7cf96d92",
      "startedAt": 1796704003153
    },
    {
      "changedFiles": 1,
      "command": "sleep 15; echo \"from the long run\" >> notes.txt",
      "cores": 2,
      "durationMs": 15006,
      "endedAt": 1796701975726,
      "exitCode": 0,
      "id": "r-61021a36",
      "patch": "held",
      "startedAt": 1796701960359
    },
    {
      "changedFiles": 2,
      "command": "echo \"changed in the sandbox\" >> notes.txt && printf \"new file\\n\" > made-there.txt && chmod +x made-there.txt && git status --short",
      "cores": 2,
      "durationMs": 17,
      "endedAt": 1796701937979,
      "exitCode": 0,
      "id": "r-d087307d",
      "patch": "applied",
      "startedAt": 1796701937596
    }
  ],
  "liveRuns": 1,
  "ports": [
    {
      "port": 8000,
      "url": "https://box-node-982dcf1c2436f2b6-8000.on.boat.dev"
    },
    {
      "port": 8001,
      "url": "https://box-node-982dcf1c2436f2b6-8001.on.boat.dev"
    }
  ],
  "seconds": 1561,
  "heldPatch": {
    "runId": "r-61021a36",
    "files": [
      {
        "path": "notes.txt",
        "change": "modified"
      }
    ],
    "at": 1796701975713
  },
  "updatedAt": 1796704004092
}
```

| Field | Meaning |
| --- | --- |
| `sandboxId` | The edge's id; missing while the first one is asked for. |
| `hostDeviceId` | The engine that owns it: send §10.4 calls there. |
| `state` | §10.3. |
| `message` | One line: progress ("Sending the session’s files") or what failed (the edge's words, e.g. the cap). Show it under the state. |
| `machine`, `cores`, `memoryGb` | Its size now. Show "8 cores, 16 GB". |
| `run` | The run going now (a blocking one first), else the last one. |
| `runs` | The last 10 runs, newest first, commands cut at 500 characters. What transcript command cards read (§10.6). |
| `liveRuns` | Background runs still going. |
| `ports` | Public URLs from `sandbox_expose`. Say they are public. |
| `seconds` | How long it has been awake, as of the host's last call. Hours awake = `seconds / 3600`. |
| `heldPatch` | `{runId, files: ChangedFile[], at}`: changes not applied. The run with that `runId` in `runs` says why (`heldReason`) and whether only Drop works (`heldForSafety`). Offer **Apply** (unless `heldForSafety`) and **Drop** (`CloudSandboxPatch`). `files` is the host's own reading of the patch; `moreFiles` counts the ones left out (below). |
| `updatedAt` | When the host wrote it. |
| `name` | Set for a sandbox the session added by name (in `others`, or at the top when the session has no first). |
| `others` | The session's other sandboxes, each a record like this one with its `name`. Absent with one. |
| `moreSandboxes`, `moreAtWork` | The named sandboxes left out of `others`, and how many of those are at work. Absent when all are listed. |

A record always fits one change of the registry (about 12 KB). With many sandboxes the host
first shortens runs, commands and lists of files, then leaves out whole sandboxes, those that do
nothing first, and counts the files and sandboxes it left out in `moreFiles`, `moreSandboxes` and `moreAtWork`: show “3 more”, and count them in any total.
`CloudSandboxRuns` still has all of them.

A run summary (`run`, `runs[]`): `id`, `command`, `background?`, `startedAt`, `endedAt?`
(missing: still running), `exitCode?` (missing when stopped, timed out or running),
`timedOut?`, `stopped?`, `durationMs?`, `changedFiles?` (a count), `patch?` (§10.6),
`cores?` (its size when it ran), `heldReason?` (why its changes weren't put in the folder,
in plain words: held, or skipped for a Read only session) and `heldForSafety?` (true: Apply
refuses them). Both added after HC20; absent on older hosts.

**Ports** are listed while the sandbox is awake. When it stops (the host's Stop, or the edge's
idle stop), the record and the edge both drop them from the list; they stay minted at the
edge, so a `sandbox_expose` of the same port after the next run answers the same URL.

### 10.3 States

| `state` | Read as | Notes |
| --- | --- | --- |
| `creating` | Creating sandbox… | Asked for one, or it is booting. A spinner. |
| `starting` | Starting… | Waking a stopped one, or resizing. |
| `syncing` | Syncing files… | Connecting, or sending the session's files. |
| `running` | Running | A run is going (`run`); `liveRuns` for background ones. |
| `idle` | Ready | Awake, nothing running. Costs money until it stops. |
| `stopping` | Stopping… | |
| `stopped` | Stopped | Asleep, wakes on the next run. |
| `error` | Couldn’t run | `message` says why. The next run tries again. |
| `deleted` | Deleted | The sandbox was deleted (here, on another device, or by the edge). The row stays 24 hours with `message` and the old `sandboxId`, then goes. The next run makes a new one. |

### 10.4 The host's RPCs

Forwardable (send to `hostDeviceId` with `targetDeviceId`), with the Direct Link scope each
needs. `chatId` is the session's id. The calls that act on one sandbox take `sandbox?` (its
name; absent: the session's first): `CloudSandboxRuns`, `CloudSandboxPatch`,
`CloudSandboxRelease` and the agent's `CloudSandboxExpose`. The calls that name a run
(`CloudSandboxOutput`, `WatchCloudSandboxRun`, `CloudSandboxStopRun`) find it in whichever
sandbox ran it, and take `sandbox` without needing it. A bad name is refused (`BadParams`).

**`CloudSandboxRuns`** (observe) `{chatId}` →

```json
{ "sandbox": { …SessionSandbox, as §10.2 } | null,
  "hoursUsed": 1.5 | null,
  "runs": [ SandboxRun, … ] }
```

It refreshes the record from the edge first (state, size, seconds, ports). Without
`sandbox`, `sandbox` is the session's first (none: `null`) and the answer also has
`others` (the session's named sandboxes as records, without `runs`), and from the person's
setting `maximum` (the most that may run at once; `null`: no maximum), `running` (the machines
running now) and `warning` (present from `warnAt` machines on). With an edge from before
2026-12-23 those three are missing and `sessionLimit` is there instead, the limit one session
had then. With `sandbox`, that one alone.
A `SandboxRun` (newest first, up to 20):

```json
{
  "changedFiles": [
    {
      "change": "added",
      "path": "made-there.txt"
    },
    {
      "change": "modified",
      "path": "notes.txt"
    }
  ],
  "command": "echo \"changed in the sandbox\" >> notes.txt && printf \"new file\\n\" > made-there.txt && chmod +x made-there.txt && git status --short",
  "cores": 2,
  "cwd": "",
  "durationMs": 17,
  "endedAt": 1796701937979,
  "exitCode": 0,
  "id": "r-d087307d",
  "outputBytes": 31,
  "patch": "applied",
  "snapshot": "6cb06663b49d9f4fb7c9a4b9a01544525b8fd25f",
  "startedAt": 1796701937596,
  "tail": " M notes.txt\n?? made-there.txt\n"
}
```

Also `background`, `timedOut`, `stopped` when true, and (added after HC20) `heldReason`,
`heldForSafety`, `executables` (files its changes made executable) and `stoppedLeftovers`
(a blocking run left processes that were stopped with it). `change` is `added`, `modified`,
`deleted` or `mode` (only the executable bit).

**`CloudSandboxOutput`** (observe) `{chatId, runId, offset?: 0, limit?: 65536, fromEnd?: false}` →

```json
{ "runId": "r-…", "data": "text (lossy UTF-8)", "offset": 0, "nextOffset": 65536,
  "total": 48211, "outputBytes": 48211, "done": false, "exitCode": null, "live": true }
```

Read on with `offset = nextOffset` until `done`. From the host's mirror, so it never wakes
the sandbox. `fromEnd: true` (added after HC20) reads the last `limit` bytes instead of from
`offset`, and `offset` in the answer is where they really start. A UTF-8 character is never
cut: an answer starts after a character cut at its start (`fromEnd`) and stops before one
cut at its end (it comes in the next read), except at the end of an ended run.

**`WatchCloudSandboxRun`** (observe, a stream) `{chatId, runId, offset?: 0}` → items

```json
{"data": "04:01:45\n", "event": "output", "offset": 0}
{"data": "04:08:45\n", "event": "output", "offset": 9}
{"event": "end", "run": {"command": "date -u +%T; sleep 420; date -u +%T", "cores": 4, "cwd": "", "durationMs": 420018, "endedAt": 1796702926017, "exitCode": 0, "id": "r-0841dfac", "outputBytes": 18, "patch": "none", "snapshot": "45ba907858521d52447b0e63f21e2c887f297243", "startedAt": 1796702505660, "tail": "04:01:45\n04:08:45\n"}}
```

The backlog from `offset` first, then output as it comes, then one `end` and the stream
ends. A run that already ended gives its output and `end` at once. Each output item also has
`nextOffset` (added after HC20: bytes, where the next item starts; resume a dropped watch
from it), and an item never ends inside a UTF-8 character, so `data` is exact.

**`CloudSandboxStopRun`** (drive) `{chatId, runId}` → `SandboxRun` (as it ended, or still
`live` if the sandbox didn't answer in 15 s). Stops the run's whole process group, whichever
phase it is in; the kill goes to the sandbox even when the record already says the run ended.

**`CloudSandboxPatch`** (workspace) `{chatId, sandbox?, action: "apply" | "drop"}` →
`{"applied": true, "files": ChangedFile[]}`. Fails with a readable message when the patch no
longer applies, or was held for safety ("These changes can’t be applied. Held for safety:
…"); the held patch stays then.

**`CloudSandboxRelease`** (drive) `{chatId, sandbox?, all?: false, delete?: false}` →
`{"sandbox": SessionSandbox | null}`. Stop now (it wakes on the next run), or delete it;
`all: true` acts on every sandbox of the session. The answer is the session's record after
(`null` once its last sandbox was deleted).

**`GetCloudSandboxSettings`** (observe) `{}` → `{"enabled": true, "localSessions": false}`.
**`SetCloudSandboxSettings`** (admin) `{enabled?, localSessions?}` → the settings.

The agent's own, over IPC only (never from an app): `CloudSandboxTools {chatId}` →
`{available, reason?}`, `CloudSandboxRun` (§10.6, `sandbox?`), `CloudSandboxExpose {chatId,
port, sandbox?}` → `{port, url}`.

### 10.5 The account's sandboxes (desktop, its own engine)

IPC only, like `CloudComputers`, acting for the signed-in person:

- **`CloudSandboxes`** `{}` → `CloudSandboxList`:
  `{sandboxes: SandboxView[], limit, running, sessionLimit, machines: SandboxSize[],
  gpu, use?, available}`. `use` is how agents use Cloud with how many machines run and the
  warning ([cloud-providers.md §5](cloud-providers.md#5-no-limits-a-warning-and-a-setting)); without
  it (an older edge) `limit` is a real cap. `available: false` (signed out, an edge without the route): show nothing.
- **`CloudSandboxStart`** / **`CloudSandboxStop`** `{id}` → `SandboxView`.
- **`CloudSandboxDelete`** `{id}` → `{}`. A sandbox of this engine's own session also loses
  its record.
- **`CloudSandboxScreen`** `{id, view: "desktop" | "browser", theme?: "light" | "dark"}` →
  the edge's answer, as for `CloudComputerScreen` (`{url, expiresAt}` once it plays).

A `SandboxView` is the edge's (§9): `id`, `sessionId`, `sessionTitle?`, `name?` (a named
one), `hostDeviceId`,
`hostName?`, `state` (`provisioning`, `ready`, `stopping`, `stopped`, `starting`,
`deleting`, `error`), `machine`, `size {id, vcpu, memoryGb, price?}`, `provider?`,
`clamped?`, `createdAt`,
`error?`, `failedAction?`, `address?`, `deviceId?`, `version?`, `awakeSince?`,
`stoppedAt?`, `seconds`, `run?` (`{id, command, startedAt, endedAt?, exitCode?}`),
`ports?`. A list row reads "<session title> on <host name>", its size, its state, and the
hours it has been awake (`seconds / 3600`); a named one
has its name beside the session's title.

`CloudSandboxes` as it answered live (HC20, during a run; the limits are of that time, and fields
removed since are left out):

```json
{
  "available": true,
  "gpu": false,
  "limit": 2,
  "machines": [
    {
      "id": "small",
      "memoryGb": 4,
      "vcpu": 2
    },
    {
      "id": "default",
      "memoryGb": 8,
      "vcpu": 4
    }
  ],
  "running": 1,
  "sandboxes": [
    {
      "address": "wss://box-node-982dcf1c2436f2b6-28655.on.boat.dev",
      "awakeSince": 1796701873510,
      "createdAt": 1796701873510,
      "deviceId": "ec81552f-92ec-4f1a-a521-c007e99923fb",
      "hostDeviceId": "9257ef5f-3a8f-4f12-a604-504562af0b3c",
      "hostName": "cs-live-mac",
      "id": "sb-d45dc0c9-df71-4e28-a23e-0dca4160cff5",
      "machine": "default",
      "ports": [
        {
          "port": 8000,
          "url": "https://box-node-982dcf1c2436f2b6-8000.on.boat.dev"
        },
        {
          "port": 8001,
          "url": "https://box-node-982dcf1c2436f2b6-8001.on.boat.dev"
        }
      ],
      "run": {
        "command": "date -u +%T; sleep 420; date -u +%T",
        "id": "r-0841dfac",
        "startedAt": 1796702505660
      },
      "seconds": 531,
      "sessionId": "de524049-60ed-43e7-9842-18156c6a986e",
      "sessionTitle": "cs-live a",
      "size": {
        "id": "default",
        "memoryGb": 8,
        "vcpu": 4
      },
      "state": "ready",
      "version": "0.10.0"
    }
  ]
}
```

### 10.6 The transcript

An agent's `sandbox_run` is an MCP tool call to the `halterio` server (Claude Code names it
`mcp__halterio__sandbox_run`). In the **synced transcript** (every device) it is a `tool` part
with `call = {kind: "mcp", server: "halterio", tool: "sandbox_run", input}`, where `input`
keeps only:

```json
{ "command": "cargo test --workspace", "cwd": "crates/engine", "background": true,
  "needs": { "cores": 8, "memory_gb": 16, "gpu": false } }
```

(`cwd`, `background`, `needs` and `sandbox` only when given; `command` cut at 500
characters; never `env`). Tool **outputs never enter the synced transcript** (docs/chat2-sync.md): the part
has `isError` and nothing else. So a **command card** reads the call's `command` from the
part, and the run from the record's `runs` (§10.2): the newest run whose `command` equals
the part's `command` (both cut at 500 characters), in the `runs` of the sandbox the call
names (`sandbox`; none: the first), and whose `startedAt` is at or after the
message's `createdAt`; with several calls of one command in one message, match them in
order. Show the command, the exit code (green 0, red otherwise, "Timed out", "Stopped",
a spinner while `endedAt` is missing), the duration, "N files changed" with "applied" or
"held", and the size ("8 cores"). Expanding it calls `CloudSandboxRuns` on the host for the
file list and the output's end, and `WatchCloudSandboxRun` while it runs. An `isError` part
with no matching run is a run that never started (the cap, no cloud provider, no GPU, not a git
checkout): show "Couldn’t run in a sandbox".

The tool's **result**, as the agent gets it (and as `CloudSandboxRun` answers):

```json
{
  "runId": "r-77aa66bb",
  "command": "make build",
  "cwd": "",
  "exitCode": 0,
  "durationMs": 90000,
  "output": "…the last 16 KB…",
  "outputBytes": 48211,
  "outputComplete": false,
  "sandbox": { "id": "sb-5b0f…", "state": "idle", "machine": "default", "cores": 4,
               "memoryGb": 8 },
  "changedFiles": [ { "path": "dist/app.js", "change": "modified" } ],
  "patch": "applied",
  "steps": [ "Created a sandbox (4 cores, 8 GB)",
             "Sent the session’s files and history (38 MB)" ],
  "next": "Output was 47 KB; this is the end of it. Read the rest with sandbox_output {run: \"r-77aa66bb\", offset: 0}. Its changes to the session’s files are in your folder now (not committed)."
}
```

A live one (HC20, the second run of a session; `next` is `""` when there is nothing to add):

```json
{
  "runId": "r-d087307d",
  "command": "echo \"changed in the sandbox\" >> notes.txt && printf \"new file\\n\" > made-there.txt && chmod +x made-there.txt && git status --short",
  "cwd": "",
  "exitCode": 0,
  "durationMs": 17,
  "output": " M notes.txt\n?? made-there.txt\n",
  "outputBytes": 31,
  "outputComplete": true,
  "sandbox": {
    "id": "sb-d45dc0c9-df71-4e28-a23e-0dca4160cff5",
    "state": "idle",
    "machine": "small",
    "cores": 2,
    "memoryGb": 4.0
  },
  "changedFiles": [
    {
      "path": "made-there.txt",
      "change": "added"
    },
    {
      "path": "notes.txt",
      "change": "modified"
    }
  ],
  "patch": "applied",
  "steps": [
    "The sandbox already had these files"
  ],
  "next": "Its changes to the session’s files are in your folder now (not committed)."
}
```

Also `background: true` (then no `exitCode`, `patch: "skipped"`), `timedOut: true`,
`sandbox.clamped: true`, `sandbox.name` (a named sandbox), and (added after HC20)
`heldReason` and `executables`. `patch`:
`none` (changed nothing), `applied`, `held`, `skipped` (a background run, one that ran beside
one, or any run of a Read only session).

The other tools' results: `sandbox_status` is `CloudSandboxRuns`' answer (with `others`,
`maximum`, `running` and `warning`, or one named sandbox; `sessionLimit` only with an older
edge) with the five newest runs (and every live one) and 2 KB
tails; `sandbox_output` is `CloudSandboxOutput`'s;
`sandbox_stop_run` a `SandboxRun`; `sandbox_expose` `{port, url, public: true, next}`;
`sandbox_release` `{sandbox}`.

### 10.7 What a UI should offer

- A sandbox chip on a session that has a record: state, size, a spinner while
  `creating`/`starting`/`syncing`/`running`. With several, one chip that counts them ("3
  sandboxes · 2 running").
- With several, the detail has a switcher (the first is "Sandbox", the others by name, each
  with its state dot); every action acts on the one selected (pass its `sandbox`).
- Its detail: runs (live first), each with output (`WatchCloudSandboxRun`), Stop for live ones,
  ports with "Public link" and Copy, held changes with Apply/Drop, Stop sandbox and Delete
  sandbox (`CloudSandboxRelease`), hours awake.
- Settings → Cloud: the two switches of this computer (and of a Cloud computer, through its
  engine), and the account's sandboxes with Start, Stop, Delete.

## 11. Code

| Piece | Where |
| --- | --- |
| Types | `crates/proto/src/cloud_sandbox.rs` |
| The synced row | `crates/doc/src/registry/cloud_sandbox.rs`; `WorkspaceHost::put_cloud_sandbox` |
| The transcript's kept input | `sandbox_run_input` in `crates/doc/src/parts.rs` |
| RPC names | `crates/rpc/src/lib.rs` (`CLOUD_SANDBOX_*`); scopes in `crates/remote/src/policy.rs` |
| The manager | `crates/engine/src/cloud_sandbox/mod.rs`; RPCs `dispatch.rs`; wiring `wiring.rs` |
| Git | `cloud_sandbox/git.rs` |
| The sandbox side | `cloud_sandbox/side.rs` (RPCs), `exec.rs` (runs, idle) |
| The edge | `cloud_sandbox/edge.rs` |
| Direct Link to a sandbox | `cloud_sandbox/link.rs` |
| MCP tools | `crates/mcp/src/cloud_sandbox.rs` |
| Tests | `cloud_sandbox/tests.rs` (fake edge, in-process sandbox), `crates/engine/tests/cloud_sandbox_link.rs` (a second engine over Direct Link), and each module's own |

## 12. Not yet

- **A Cloud computer as the host** ran live once (§14, check e), against a local edge through
  `boat forward --reverse`, never against the deployed edge.
- **A process that leaves its run's process group** (`setsid`, a double fork) isn't stopped
  by `sandbox_stop_run` or a run's deadline; it runs until the sandbox stops (§3).
- **Several sandboxes** (2026-12-09) aren't run live: the busy/done posts, the edge making
  room, and two sandboxes of one session at once are tested against the fake edge and the
  in-process sandbox only. The web app and the phones don't read `others` or pass `sandbox`
  yet: they show a session's first sandbox, and its Apply/Drop/Stop/Delete act on it.
- **A named sandbox the edge refused** (the person's maximum) keeps an `error` entry in
  `others` until the session goes, or `sandbox_release {sandbox, delete: true}`.
- **The apps** (HC17–HC19): the desktop shows the record and calls these RPCs (several
  sandboxes included); the web and phones follow.
- **A port published before its server starts.** The edge asks Boat for its loopback relay
  first; when nothing listens yet, Boat takes the port on the machine's address, and a
  server started afterwards on every interface (`0.0.0.0`) can't bind it. Start the server,
  then `sandbox_expose` (the tool's description says so). A server on `127.0.0.1` is fine
  either way.
- **`409 busy` waits up to 5 minutes**, then fails with the edge's words; not seen live.
- **Boat names the machines** after the image (`halterio-base`), not the sandbox. The edge
  sends no name; `boat list` can't tell a sandbox from a Cloud computer by name.
- **Non-git sessions**, Windows hosts (the host side is portable; only Linux sandboxes run
  commands), LFS objects, submodule contents (they travel as gitlinks only).
- **Outbound network rules** for sandboxes (Boat's `--network`), and keeping the engine's
  public URL to Boat only (`--inbound boat-only`).

## 13. The live run (HC20, 2026-12-08)

A headless engine on a Mac (`localSessions` on, mock agent, a scratch git repository) as the
host; `wrangler dev` of this branch's edge with `AUTH_MODE=dev`, a Base plan from signed test
webhooks, `CLOUD_SANDBOX_IDLE_MINUTES=5`, and a Boat image built from this branch
(`halterio-sandbox-test`, deleted afterwards). The tools were called through `halterio mcp`
over stdio, the RPCs over IPC. Seven Boat starts in all, image build included.

| # | Check | Result |
| --- | --- | --- |
| 1 | First `sandbox_run` (`echo`, `uname -a`, `nproc`, `needs.cores: 2`) | Passed. 26.8 s to the result: create (`small`), boot and install (ready after 11 polls, ~22 s), pair through `wss://…-28655.on.boat.dev`, send 594 B, run 53 ms. The sandbox granted the host `observe, terminal` (`halterio remote list` there). |
| 2 | Change a tracked file, add an untracked executable one | Passed. `patch: "applied"`; `git status` ` M notes.txt`, `?? made-there.txt` (mode kept); HEAD, the index and the log untouched. |
| 3 | Ignored files survive | Passed. `build/stamp` written in one run was read by the next, and never came back to the host. |
| 4 | Host edits between and during runs | Passed. An edit between runs arrived; an edit during a 15 s run made the patch `held` (`heldPatch` on the record); `CloudSandboxPatch apply` applied it and cleared it. |
| 5 | Background server, expose, fetch, output, stop | Passed after a fix (below): `python3 -m http.server` on 8000 and 8001, both URLs 200 from the Mac in 0.2–0.3 s, `sandbox_output` read the access log, `sandbox_stop_run` stopped both (502 after). |
| 6 | `needs.cores: 4` on `small`; `needs.gpu` | Passed after a fix (below): resized to `default` with the disk kept (`build/stamp` unchanged, "already had these files"), ready in ~18 s. GPU: "No GPU machines are available yet. Run it without `gpu`, or on this computer." in the tool error and the record's `message`. |
| 7 | A 7-minute run with a 5-minute idle window; idle stop; wake | Passed. The run (04:01:45–04:08:45) wasn't stopped; the edge stopped the sandbox 5 min 7 s after the run's last activity post; the next run woke it in 6 s ("Woke the sandbox", same disk). |
| 8 | The cap (Base, 2 at once) | Passed. A third session got "The plan allows 2 sandboxes at a time, and they’re all running: “cs-live a” on cs-live-mac (sb-d45d…), “cs-live b” on cs-live-mac (sb-3777…). Run the command on this computer instead, or ask the user to stop one (Settings → Cloud)." |
| 9 | The record and the RPCs against §10 | Passed, field for field; the examples in §10 are now the live ones. Absent fields are left out, not `null`. |
| 10 | Archive the session; hours | Passed. Archived: `deleting` at once, gone at the edge in 11–26 s, gone from `boat list`; the record cleared. The edge's final `seconds` (1,599) equal `boat usage` (1,599 billable seconds, `small` at half rate included). |
| 11 | A Cloud computer as the host | Not run: no tunnel for the machine to reach the local edge; run in §14. |

Fixed on the way, each with a test: the host started a sandbox whose create had failed
(`409 no_machine`; now it says the edge's reason and the next run replaces it); the edge
published every port through Boat's loopback relay, which fails for a server bound to every
interface (`EADDRINUSE`; now it falls back to Boat's direct relay); after a resize or a wake
the host reused its connection to the machine as it was ("connection closed"; now it dials
again); `WatchCloudSandboxRun`'s `end` and `CloudSandboxStopRun` gave an empty `tail`.

Also found: the 2-day Boat key made for the run had no `sandbox.create`, `sandbox.resume` or
`sandbox.delete`. The edge's `BOAT_API_KEY` needs the actions listed in
`edge/wrangler.jsonc`, plus `host` (ports, Direct Link’s address) and `desktop` (screens).
The run used a 1-day key with those (and `snapshot.read`), revoked afterwards.

## 14. The review's fixes, live (2026-12-08)

The same setup as §13 (a `wrangler dev` edge with `AUTH_MODE=dev`, a Base plan from a signed
test webhook, `CLOUD_SANDBOX_IDLE_MINUTES=5`, an image built from the fixes' branch,
`halterio-sandbox-test-fix`, deleted afterwards), with a headless engine on a Mac as the
host. Every tool call went the way an agent's does: `halterio_mcp`'s tools over IPC with the
**agent-scoped token** (`HALTERIO_IPC_TOKEN_FILE={data}/ipc-token-agent`). Seven Boat starts,
image build included; a 1-day key with the edge's actions, revoked afterwards.

| # | Check | Result |
| --- | --- | --- |
| a | The agent's token | Passed. `tools/list` had the six `sandbox_*` tools; the first run (create, pair, sync 745 B, run) came back `applied` in 30 s. A call naming another session's chat: "An agent can only use its own session’s sandbox"; one without `agentOrigin`: refused; `CloudSandboxPatch` with the agent's token: "Only the person can do that…". A Read only session's run (`echo changed > a.txt`) printed `changed`, came back `patch: "skipped"` with its `heldReason`, and `a.txt` on the Mac was unchanged. |
| b | Leftovers, stop, idle | Passed. `sh -c 'sleep 600 & echo started'` returned in 3 s (2 s of it the leftover's grace) with `stoppedLeftovers`; a run that started two `python3 -m http.server`s with `&` and fetched one (200) returned in 5 s, and the next run found neither process. A background `python3 -m http.server 8124 & echo bg-started` stayed live after its shell exited; `sandbox_stop_run` stopped it at once, and no server was left. The edge stopped the idle sandbox 5 min 6 s after its last activity post; the record then read `stopped` with no ports. |
| c | A hostile patch | Passed. A run that emptied the sandbox's `.git/info/exclude`, turned `a.txt` into a link to `/etc/hosts`, added `.husky/pre-commit` (755), wrote `node_modules/.bin/x` (ignored only by the Mac's `.git/info/exclude`) and appended to `notes.txt`: `patch: "held"`, "Held for safety: it makes or changes a symbolic link (a.txt), which could lead outside the folder; it writes files git ignores on this computer (node_modules/.bin/x), …", `executables: [".husky/pre-commit"]`, the file list the host's own reading (four files). Nothing landed, `notes.txt` neither; `CloudSandboxPatch apply` refused with the same reason; drop worked. |
| d | A 20 MB tracked file | Passed. A run wrote 20,263,158 bytes of base64 into a tracked file: `applied` in 7 s, the same SHA-256 on both sides (about 27 MB of patch, in 4 MiB chunks). |
| e | A Cloud computer as the host | Passed. A Cloud computer made through the local edge from the same image, with `CLOUD_EDGE_URL=http://127.0.0.1:27699` and `boat forward --reverse` making that port on the Mac its own localhost; Cloud turned on, the computer stopped and started so it enrolled its vault identity, paired with the Mac's engine (`CloudComputerConnect`). On the computer, a session (`halterio sessions new`, its scratch folder made a git checkout) and `halterio mcp` with the computer's agent token: `sandbox_run` created a sandbox with the computer's `sandbox` token, synced 470 B, ran (`patch: "applied"`, `back.txt` in the computer's folder). The sandbox's unit read `Environment=HALTERIO_CLOUD_SANDBOX=sb-…`; the computer's had none. |
| f | A restart mid-run | Passed. The host engine was killed (`kill -9`) 5 s into `sleep 25; echo late > late.txt` and started again: it followed the run to its end and held the change ("The engine restarted while it ran, …"); nothing landed until `CloudSandboxPatch apply`, which put `late.txt` in the folder. |

Also seen: the Mac's own engine answered `CloudSandboxEngineExec` with "this engine isn’t a
Cloud sandbox". A first try at f killed the host while it was still sending a 20 MB snapshot,
before the run started: nothing to recover, as expected.

