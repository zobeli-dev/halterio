# Quality of life

Status: proposed (2026-10-27). Tasks: [Phase 9 of the plan](../IMPLEMENTATION_PLAN.md#phase-9-quality-of-life).

This doc lists the small and medium changes that make Halterio pleasant to live in all
day, and the few larger gaps it can own. It is based on what users of the other agent
apps praise and complain about (t3code, Orca, MonoCode, Capy), checked against what
Halterio already ships.

## 1. What users reward

**How the app feels matters more than how many features it has.** In public comparisons,
t3code ranks highest for UX, and MonoCode is liked for being small and good-looking.
Orca has the most features, but its users call it bloated. Users report that Orca
uses about 1 GB of memory when idle and that MonoCode has a leak that reaches 3.3 GB.
These are user reports, not our measurements, but they show what people notice
first.

What users love, across all of these apps:

- **One app for every harness and every subscription.** Claude Code, Codex, Cursor and
  the rest side by side, each on the plan the user already pays for.
- **Agents running elsewhere.** A beefier machine or a server does the work; the user
  checks in from a laptop or a phone.
- **Small comforts.** Steering or queuing a message while an agent runs, an inbox of
  the agents waiting on you, a notification when a turn finishes, and a usage meter.

What they complain about:

- Memory bloat and leaks, and crashes.
- Being forced into a new worktree for every task.
- No way to resume a session started in the CLI.
- No multi-account support (one login per provider, globally).

The most-reacted requests on t3code's and Orca's trackers match this: conversation
branching and message editing (t3code #1404, #331), importing `codex resume` / Claude
sessions (#330, #207), quota visibility and reset times (#228, #5539), multiple
accounts (#229; Orca #9496, #5203, #11557), a shortcut to the next agent that needs
input (Orca #12577), multiple windows (Orca #6074, #9588), and multi-repo workspaces
(Orca #1099, #7568, #21118; t3code #1453).

Capy is a cloud tool where you delegate whole tasks and review the result later, not a
desktop app you supervise. Almost everything public about it is its own marketing, so it
informs this doc less than the others.

## 2. Where Halterio stands

Most of what users love is already here. It should stay, and the work below
builds on it rather than replacing it:

| Users want | Halterio today |
| --- | --- |
| Every harness in one app | Nine harnesses; the model and harness pickers; switching harness between turns of one chat (`harness_switchable`, `crates/ui/src/state.rs:3287`) |
| Agents on another machine | Headless engine, synced devices (Phase 3), Direct Link remote control (Phase 2) |
| Steer and queue | `crates/ui/src/queue.rs`, steer-now and send-now on queued messages |
| Inbox of agents waiting on you | The sidebar's **Needs you** group (Phase 1 S5) |
| Finish notifications | `crates/notify`, with a background-only option (`notifications_background_only`) and sounds |
| Usage meter | The footer usage card (`agent_usage.rs`) and the composer usage ring |
| Worktree optional | Each session picks a local folder or a git worktree |
| Reading without being yanked down | The transcript only follows new output while you're at the bottom (`transcript.rs`) |
| Side conversations | Side chats forked from the latest reply (`shell/side_chats.rs`), like `/btw` |
| Setup scripts | Project actions with "run on worktree create" (`project_actions.rs`) |
| Custom shortcuts | Settings → Shortcuts: record a combo, conflict detection, reset (`settings/shortcuts.rs`) |
| Lightweight | Measured: about 206 MiB idle RSS for UI + engine ([performance-resource-usage.md](../performance-resource-usage.md); Linux software Vulkan, not a macOS figure) |

The memory figure is the strongest point against Orca's reported footprint. Right now
nobody can see it, and nothing stops it from getting worse. Section 3.1 fixes that.

## 3. The work

Three tracks, in order of priority:

1. **Feel and trust.** A performance budget that is enforced in CI and visible in the app.
2. **Daily comforts.** Small and medium changes, from a day to a week of work each.
3. **Gaps to own.** Larger features that users of other apps ask for and don't have.

Everything goes in new modules (AGENTS.md). Every UI
change ships with a fixture in `crates/ui/examples/`.

### 3.1 Feel and trust: a visible performance budget (Q1, Q2)

**Problem.** Users judge these apps on memory and stability before features, and
the competition is losing on both. Halterio is light today, but nothing enforces it.

**Budget** (as proposed; Q1 kept these targets and measured the baseline against them, see
[performance-budget.md](../performance-budget.md) and
[performance/budget.json](../performance/budget.json)):

| Measure | Budget | How |
| --- | --- | --- |
| Idle RSS, UI + engine, 50 sessions in the sidebar | ≤ 250 MiB | `scripts/resource-profile.mjs` |
| RSS growth over an 8-hour soak with a mock harness streaming every 5 min | ≤ 5 % after the first hour | new soak mode in the same script |
| Idle CPU, window unfocused | ≤ 1 % of a core | same |
| Cold start to an interactive sidebar | ≤ 1.5 s | startup timestamp in the log |
| Sidebar frame time, 300 sessions | within 10 % of today (sidebar spec §7) | existing fixture timing |

Harness child processes (`claude`, `codex`, …) are reported separately and are not
counted against the budget, because we don't control them. Showing them still helps,
since the harnesses are usually what uses the most memory.

**Q1, the gate.** ✅ `scripts/perf-budget.mjs` runs the profile, the soak against the
bundled replay and the sidebar frame check, and fails when a budget is exceeded. It
runs on a Mac before each release ([releasing.md](../guides/releasing.md)), not in CI:
a GitHub-hosted macOS job can't run an 8-hour soak (6-hour limit), one run would use
more than the month's free macOS minutes, and the bench needs Accessibility access.
The baseline found two budgets over (cold start, engine memory growth); see the
report's Findings.

**Q2, in the app.** Settings → About gets a **Performance** section: live memory and CPU
of the UI, the engine and each running harness process, with the budget line drawn on
the memory chart. Nothing shows in the titlebar (a warning pill there was removed
2026-11-09; the numbers live on the About page only). The same data goes into the
diagnostics bundle for bug reports. This makes "small and fast" something users can
check for themselves.

As built ✅: the engine reports its own counters and those of every process tree it
started over a local-only `ProcessUsage` RPC (`halterio_engine::process_usage`, the same
`proc_pid_rusage` footprint as Q1 on macOS, `/proc` resident size on Linux, nothing yet
on Windows); the UI samples itself (`crates/ui/src/performance.rs`) and computes CPU
rates from two readings. Agent CLIs are recognized by executable name; terminals and
tool servers are summed as "Other processes". The page samples every 2 s and walks the
process table only while it is on screen in a window that's in front (left open behind
other apps, its own sampling would cost the idle CPU it measures); otherwise one cheap check every 15 s (the
UI's own counters plus one RPC, no process-table walk) feeds the warning. The warning
watches two budgets: memory (UI + engine over 250 MiB) and idle CPU (over 1% of a core
while the window is in the background and no session is working); a reading within
budget, or a gap of more than 45 s between readings, starts the minute again. The
diagnostics bundle is new: **Copy diagnostics** on the About page copies a JSON report
(version, platform, these numbers, the budget and whether it is breached).

### 3.2 Daily comforts

**Q3. Jump to the next agent that needs you, plus a dock badge.** ✅
Halterio had a **Needs you** group but no way to cycle through it from the keyboard.

- Shortcut `NextNeedsYou` (default `mod-shift-j`, rebindable in Settings → Shortcuts,
  also in the command palette). It opens the next session in Needs you after the open
  one, in sidebar order, wrapping around. It covers every project, ignoring the
  sidebar's project filter, and only top-level sessions. Opening a finished session
  marks it seen and takes it out of the group, so pressing it again works through the
  queue. When nothing is waiting, a toast says so.
- macOS: the Dock icon shows the number of sessions in Needs you (`NSDockTile`, up to
  "99+"). It bounces once (`requestUserAttention`, informational) when a session asks
  a question while Halterio is in the background. Each can be turned off under Settings
  → Notifications → Dock. The calls live in `crates/notify/src/dock.rs`.
- Linux: the launcher icon shows the same count through the
  `com.canonical.Unity.LauncherEntry` D-Bus signal for `halterio.desktop`
  (`crates/notify/src/linux.rs`). Only some launchers draw it: KDE Plasma, Unity,
  elementary's dock, and GNOME with Ubuntu Dock, Dash to Dock or Dash to Panel
  enabled. Settings → Notifications → Launcher appears only there, and only when
  the desktop entry is installed. There is no bounce on Linux.
- Windows: the taskbar button carries an overlay icon, a plain red dot like Teams'
  with no digits, the same for any count (DAN-104). The count is in the overlay's
  accessible description ("3 sessions need you"). Drawn in
  `crates/notify/src/windows_render.rs` and set with `ITaskbarList3::SetOverlayIcon`
  (`crates/notify/src/windows.rs`); Settings → Notifications → Taskbar. There is no
  bounce on Windows.
- Module: `shell/attention_nav.rs`.

**Q4. Bring back earlier prompts in the composer.** ✅
In an empty composer, ↑ fills in the last message you sent in that chat, and repeated ↑
and ↓ step through earlier ones, like a shell; ↓ past the newest clears the input. While
a recalled prompt is unedited, the arrows only recall from its first or last line, so a
multi-line prompt stays navigable. Once you edit it, the arrows move the cursor again.
History is the selected chat's own user messages (unconfirmed echoes included), without
attachment references and with repeats collapsed, so nothing new is stored. Side chats
and queued-message edits don't recall. Module: `composer/prompt_history.rs`.

**Q5. Open the checkout in another app.** ✅
The session card has an **Open in <app>** row under the device row. Clicking it opens
the session's checkout (worktree or folder) in the app used last; its chevron expands
the list inside the card: **Cursor, VS Code, Zed, Terminal, Finder** (File Explorer on
Windows, Files on Linux). `OpenCheckoutIn` (`mod-shift-o`) and a command palette row
per app do the same. Only for sessions on this device.

The file preview's ↗ button, which used to open the file in the system default app,
now opens a menu for that file: the editors, Finder (which reveals the file) and
**Default app**.

Only apps found on the machine are listed: app bundles in `/Applications` and
`~/Applications` on macOS, the CLIs (`cursor`, `code`, `zed`) on `PATH` elsewhere. On
macOS each row shows the app's own icon, read from its bundle (`NSWorkspace
iconForFile:`) and shrunk in the background once per run; until it lands, and on other
platforms, rows show a generic glyph. Detection, launching and icons:
`external_apps.rs`; the card row: `shell/open_in.rs`; the file menu:
`files/open_with.rs`.

**Over SSH (Phase 10 T13).** A session on another Mac or Linux computer gets
**Open in <editor> over SSH** in the same place, with the editors only (Cursor, VS Code,
Zed; Terminal and Finder stay local). It needs an SSH host for that computer, typed in
Settings → Devices → **SSH** (`me@studio`, or an alias from `~/.ssh/config`). The host is
this computer's own setting (`UiSettings::ssh_hosts`, by device id), never synced, and
Halterio sets up no keys and never runs `ssh` itself: the editor connects with the
person's own setup. Without a host the card shows **Set up SSH…**, which opens that
computer's SSH dialog.

The launch is `code|cursor --remote ssh-remote+<host> <path>` and
`zed ssh://<host>/<path>`, through the CLI on `PATH`, or on macOS the one inside the app
bundle (`Contents/Resources/app/bin/{code,cursor}`, `Contents/MacOS/cli`), because
`open -a` can't hand arguments to an app that is already running. Both the host and
the path end up on a command line, so both are checked first (`ssh_remote.rs`): the host
allows letters, digits, `.`, `-`, `_` and one `@`, never a leading `-` (a port goes in
`~/.ssh/config`); the path must be absolute POSIX without control characters or the
characters `cmd.exe` acts on (`" & | < > ^ % !`), since a Windows viewer launches the
editors through `.cmd` shims. A host edited by hand into the settings file that fails
the check is ignored. Not offered for Cloud computers (no SSH there, HC9), Windows
computers or phones. A WSL distro reads as a Linux computer and gets the same opt-in
row; there is no `wsl+` remote yet. `OpenCheckoutIn` (`mod-shift-o`) opens a remote
session over SSH too, in the editor used last when that app is local-only; the command
palette's per-app rows stay local-only.
Modules: `ssh_remote.rs`, `shell/open_in_remote.rs`, `settings/devices/ssh.rs`.

**Copy a project to another computer (Phase 10 T14).** A project's ⋯ menu in
Settings → Projects offers **Copy to another computer…**. It opens the New project
picker in copy mode (the root crumb reads "Copy <project>"): the computers listed leave
out the project's own, Cloud computers, the Cloud account, phones and WSL distros that
aren't set up, and the Folders step has no clone rows and ends in **Copy here**. A dialog
then shows the plan the project's computer sends (`GetProjectCopyPlan`): origin and
branch, a note when uncommitted changes stay behind, or the reason it can't copy (no
origin; an origin that is a folder or an address only that computer can use; a branch that isn't on origin; commits `origin/<branch>` doesn't have; a
detached HEAD on a commit no origin branch holds). The origin URL in the plan carries
no credentials. Copy runs `CopyProject` on this computer's engine, which clones on the
target in one step (`git clone --branch`, into a folder that must not exist) and makes
the clone a project there. The target clones over git's network protocols only
(`https`, `http`, `ssh`, `git`), without the ones the person's git config turns off, as it does for
Continue on another computer and for a `CloneRepo` another device asks for.

Ignored files that `.worktreeinclude` names (often `.env`) come along only when the
person ticks **Also copy N ignored files**, which lists them. They are read on the
source and written on the target only when both are this computer or a Direct Link
host it paired with (Noise, end to end): the account relay's frames are readable by the
edge, so `ReadProjectCopyFile`, `WriteProjectCopyFile` and `CopyProject` are refused
over it, and the dialog's checkbox is off with the reason. At most 1 MB per file, 100
files and 10 MB in all; the target writes them as new files (mode 0600) inside the
clone, never in `.git`. A computer whose engine is older says so instead of the raw
unknown-method error. Never to or from a Cloud computer in this version.
Modules: `crates/engine/src/project_copy.rs`, `crates/engine/src/rpc/project_copy.rs`,
`crates/proto/src/project_copy.rs`, `crates/ui/src/shell/copy_project.rs`.

**Q6. Keyboard shortcut sheet.** ✅
Settings → Shortcuts (`settings/shortcuts.rs`) already listed the bindings you can
change and let you rebind them. What was missing was a way to look a shortcut up while
you work, and a list of the fixed ones. `mod-shift-/` (`ShowShortcuts`, rebindable) or
the command palette opens an overlay grouped into General, Sessions, Composer, Panels,
and Files and browser. It reads the live keymap, so custom bindings show and cleared
ones drop out, and the send keys follow the send setting. **Customize** opens Settings
→ Shortcuts (one button rather than a link per row). Esc or a click outside closes it.
Module: `shell/shortcut_sheet.rs`.

**Q7. Find in chat.** ✅
`mod-f` in a chat opens a find bar at the transcript's top right: every match washed,
the current one outlined, "3 of 12", `enter` / `shift-enter` (or `mod-g` /
`mod-shift-g` from anywhere in the window, the composer included) to move between them,
wrapping at the ends, and `esc` to close. It searches user messages, Markdown (prose,
lists, quotes, table cells, code blocks) and each tool call's full command and output or
thought, including a fetched full output. It does not search inline diffs, display math,
error and input chips, or a chip's one-line header. A match inside a collapsed tool
group, a closed chip, a closed compact work fold or the clipped part of a long prompt
opens it.

The transcript is virtualized, so the search runs over its row model (built from the
session doc), not over what is on screen. Each row's text is folded once and cached by
row id and version, so a streaming reply re-indexes only the rows that changed; each
keystroke is one substring scan over the cache. Highlights are paint-only, in the same
underlays as the selection wash, and find which match is current by key prefix and
order: a match is "the n-th occurrence in this row's (or this chip's) painted text".
Going to a match scrolls its row into view, then corrects by where the match painted,
so a match deep inside a tall row lands inside the viewport. Measured on a 400-turn
fixture (2,400 rows): indexing 4–5 ms, a search under 1 ms, the slowest keystroke
16–23 ms with its frame, in a debug build with software rendering. The unit tests time
14,000 rows and 3.2 MB of text: 21 ms to index, 10 ms for the slowest keystroke.
Switching chats closes the bar. In the terminal, `mod-f` and `mod-g` keep their shell
meaning: on Linux and Windows `mod` is Ctrl, and Ctrl-F and Ctrl-G belong to readline and
most TUIs. The terminal has its own find bar (IM19), on keys that leave the shell's alone:
Cmd-F on macOS (Cmd never reaches a shell; Cmd-G and Cmd-Shift-G step), Ctrl-Shift-F on
Linux and Windows (Enter and Shift-Enter step in the bar). It searches the whole
scrollback, not only the screen. Modules: `transcript/find.rs`,
`shell/find_in_chat.rs`, `terminal/search.rs`, `terminal/panel/find_bar.rs`. Fixtures:
`find-in-chat-fixture`, `terminal-comforts-fixture`.

**Q8. Resume automatically after a usage limit.** ✅
When a turn stops because a plan limit was hit, the chat shows *Resumes at 2:05 PM* with
**Cancel** and **Resume now**. At the reset time the engine sends the stopped turn again.
It is on by default, can be turned off per chat (session menu) and in Settings → General →
Usage limits, and only applies to turns that stopped on a limit, never to user interrupts.
Modules: engine `limit_resume.rs`, `crates/proto/src/limit_resume.rs`,
`crates/doc/src/registry/limit_resume.rs`, UI `limit_resume.rs` (the strip in the composer
dock), `settings/limit_resume.rs`, `shell/session_limit_resume.rs`. The session engine's hooks
are in `sessions/limit_wait.rs`. Fixture: `limit-resume-fixture`.

*What each harness gives.* The original spec assumed the account snapshots had the reset
time. They do for some accounts, but a snapshot can be minutes old and only says which
window is full, so the harnesses' own signals come first. A new `AgentEvent::LimitReached
{resets_at}` carries them to the engine's run loop, and goes no further: it never reaches
the journal, a doc or a watcher, so older peers never see it.

| Harness | How a limit stop shows | Reset time |
| --- | --- | --- |
| Claude Code | `rate_limit_event` with `status: rejected`, then an assistant frame with `error: rate_limit`, then a `success` result with `is_error` and status 429 | `rate_limit_info.resetsAt` (Unix seconds), on a claude.ai login. An API key gets no such event: text only, and usually no time |
| Codex | `turn.error` with `codexErrorInfo` `usageLimitExceeded` or `rateLimitExceeded`, or an HTTP 429 | `account/rateLimits/updated`, when a window is at 100%: the latest such window's `resetsAt` |
| Cursor, opencode, Pi, Grok, Devin, Hermes, Antigravity | No signal. Only the error text, read by `run_errors::provider_problem` (the same words the transcript's *Limit reached* chip uses). A provider whose error doesn't use those words isn't recognised, and ACP's `stopReason: error` has no text at all | None from the harness |

When the stop came with no time, the engine asks the active account's usage once, forcing
a probe (`exhausted_reset`): the latest reset of the windows at 99.5% or more. Claude,
Codex, Cursor, Grok, Devin and the keyed providers have usage windows; the rest don't. A
window names no model (it has a label such as *Session* or *Week*), so it can only be tied to
a stop through its account. Where an agent has several active logins, one per model
provider (OpenCode, Pi), nothing says which refused the turn, so there is no time to give.
With one active login, a full window is taken at its word: a per-minute 429 on an account
whose weekly window is also full waits for the weekly reset, which that account has to
reach anyway.

*No time means no time.* With no reset time, one already past, or one more than 35 days out
(seconds read as milliseconds, say), the strip says so, nothing is sent automatically, and
**Resume now** stays. The engine never guesses or backs off blindly: a blind resend spends
the person's quota on a guess.

*What goes out.* The stopped turn goes again under its own message id, so the transcript
gains no second copy, using the revival path crash recovery uses. A session that already
holds the turn (it streamed output for it, and the transcript kept that) gets a nudge
naming the limit with the request attached, because repeating the request redoes finished
work. Otherwise the original prompt goes. Native commands aren't resent. The resume is a
cold start: a turn that ended `Errored` has no runtime left, and the rare one that ended
`Completed` on a limit has its parked runtime replaced, along with any background work on
it. A runtime with a turn in flight isn't parked, and a resend never stops one: it stands
down and the wait ends. A parked runtime that won't stop gives *Couldn't resume*. The images that went with the message are recorded when it's sent, kept with the wait
and sent again, restart included; a steered message's images ride its text. If the request
itself has to go and one of those files is gone, the resend doesn't go: a harness skips an
image it can't read with only a log line, so the strip says *Couldn't resume* instead. That
includes a nudge that falls back to the request, because no session resumes or the provider
refuses the one it was given. In that last case the run has already started, so the
transcript shows the provider's refusal as well, and the fresh retry doesn't happen. The
one exception is a turn crash recovery revived first, because a revival drops its images,
as it always has: if that turn then stops on a limit, its resend has none either, and
nothing says so.
The resend uses the chat's settings as they are now, not as they were: a model, harness or
sandbox changed during the wait applies, because nobody is watching this turn. The
transcript shows the limit error and then the new reply; there's no separate "resumed"
marker.

*Decisions.*

- **What counts.** A harness signal counts on a turn that ended `Errored` or `Completed`
  (Claude's assistant-level errors can end `Completed`), unless output or a tool call
  followed it. Text counts only as a failed turn's last error, so a passing notice like
  Codex's image generation quota ends nothing, and never from a crash report, whose stderr
  tail can say anything. A turn with a Stop on it never counts, even when the Stop lands in
  the moment the limit does: the Stop count is compared under the book's lock.
- **Loop guard.** At most 3 automatic resumes of one message in a row
  (`MAX_RESUMES`, as many as crash revival). The next stop on a limit shows *Still limited*
  and waits for the person. The count follows the message and is saved with the wait, so an
  engine that dies during a resend, or a parked runtime continuing by itself, doesn't get
  three more. A turn that ends any other way clears it, and so does **Resume now**, since a
  person chose to try. A reset time at or before now is never scheduled, so a provider that
  refuses after its own reset can't cause a tight loop.
- **Calling a resend off.** Claiming a due wait is not the end of it: a send takes seconds,
  and the wait can still end until the run exists. Cancel, a Stop, a settle, a switch going
  off, a new message and a quit are all checked at the moment the run is created, under the
  run lock, so **Cancel answering `applied: true` means no turn runs**. Once the run exists,
  Cancel answers `applied: false` and stopping it is a Stop's job. A quit or a Cloud sleep
  (the send counts as dispatching for `quiesce_for_sleep`) puts the wait back as it was,
  uncounted, and each due chat is checked against the shutdown in turn. Each send holds a
  claim on the wait. Only the current claim can start a run or end the wait, so one so slow
  it was given up on can't erase *Couldn't resume* or get in the way of a later click, and a
  request can't be delivered twice. A Stop that finds a resend's run already exists goes on
  to stop that run, whatever the status says yet.
- **A resend that won't start.** Whatever way it failed (`NotSignedIn`, the CLI gone, a retry
  that couldn't dispatch, a request whose connection closed mid-send), a claimed resend with
  no run two minutes on turns into *Couldn't resume*, with **Resume now**. The check is in
  one place, because a start has many ways to fail and some happen after dispatch has
  already returned.
- **Engine off, or laptop asleep, at the reset.** The wall clock is read every 15 seconds,
  because a monotonic timer stops while a machine sleeps. Resumes go out 30 seconds after
  the reset, to allow for clock differences. After a boot or a wake (ticks more than 90
  seconds apart) they wait a further 30 seconds for the network, and nothing goes out until
  the replica has heard the account, as for T4: a settle or a switch from another device
  could still be on its way. Waits are saved in `{data_dir}/limit-resumes.json`, so a restart
  keeps them. A reset less than 12 hours ago still resumes on its own; older than that (the
  crash revival window) the strip says it wasn't resumed and offers **Resume now**. A turn
  being resent when the engine dies is left to crash recovery; if that doesn't bring it
  back, the strip says *Couldn't resume* two minutes after boot. The 12 hours is checked ahead
  of the sync hold: a device that can't reach the account can't resume, but it can still stop
  saying *Resuming…*.
- **Another machine.** The host's engine owns the wait. Controllers read it from the session
  row (`lastTurnOutcome.limit`), which `WatchSessions` and the synced `sessions` rows
  already carry, so Direct Link and synced devices needed no new stream. **Cancel** and
  **Resume now** are the `LimitResume` RPC: forwardable to the chat's host, and `drive`
  scope over a Direct Link, because it starts a turn. `setChatLimitResume` is `drive` too.
  `setLimitResume`, the account's switch, is local only, like `setSettleOnMerge`. A host
  that goes offline keeps its wait; a controller's strip goes away with its Direct Link
  rows, and a synced device keeps showing the last row. The session menu's switch isn't
  shown for a session on a paired host: that host's preferences don't reach this device,
  so the check could never answer.
- **A new message during the wait** replaces it: the person has decided what the chat does
  next. The strip goes at once. If that message hits the limit too, it's the one that waits.
  A Stop ends a wait as well, and pauses the queue as any Stop does. The old turn is never
  sent later.
- **Queued messages** stay queued during a wait, because each would only hit the limit and
  take the chat from the stopped turn. They go after the resumed turn, after a new message
  that took over (the hold lasts until that message's run exists, or its dispatch ends some
  other way, including its connection closing), or once the wait is cancelled. **Send now** on a queued row is a new message. A limit named only by an error's
  words holds the queue only with a time to wait for: those words were written for a chip,
  and they can be wrong, so with no time the strip stays and the queue carries on.
- **Device-local or synced.** The switches are synced, like T1 and T3: `preferences` rows
  `limitResume` and `limitResume:<chatId>`, LWW, published in `SidebarPreferencesState`. The
  wait itself is device-local, in the host's file, and only its display is synced: no other
  device can act on it, and a synced timer could fire twice.
- **Settled, snoozed, idle.** Settling a session ends its wait. A snooze doesn't: it hides a
  row, and the work is still wanted, so the turn resumes while the session stays on the
  shelf. The T4 sweep skips a session with a wait, however long it is, because a weekly limit
  outlasts the default 3 days. Turning a switch off ends the wait at once. Signing out ends
  every wait, like a Stop. Moving a session to another device ends its wait.

**Q9. Commit and pull request from the app.**
Today the agent does all git work, and the PR page only hands review tasks to
agents (`pull_request_handoff.rs`). Add a **Commit** button to the Changes pane's working
tree scope:

- The message is generated from the diff by the chat's own harness, following the
  repo's convention: Conventional Commits if recent history uses them (t3code #656).
  The user can edit it before committing.
- **Commit**, **Commit and push**, and **Commit, push and open PR**. The PR title and
  body are generated the same way, then created with `gh`, the same tool the PR views
  already use.

This is the per-session version of Phase 5's batch actions (C3). The two share one
engine RPC (`CommitCheckout`), so whichever lands first builds it.

As built (engine `commit_checkout.rs` and `commit_checkout/writing.rs`, UI
`shell/commit_dialog.rs` and `settings/commit_writing.rs`). The text generation
follows t3code's source control writer (`textGenerationPrompts.ts`,
`TextGenerationPresets.ts`, `GitManager.resolveStylePolicy`,
`SourceControlWritingSettings.tsx`):

- **Settings → General → Commit and PR writing** (per device, `harness-prefs.json`,
  `Get/SetWritingSettings`, forwardable like the title settings):
  - *Writing style*: **Repository conventions** (default) adds the repo's last 20
    subjects, its AGENTS.md and, when Claude writes, its CLAUDE.md unless that
    repeats AGENTS.md (each at most 20 KB, a regular file inside the checkout).
    **Conventional Commits** and **Custom instructions** use t3code's preset
    wording and the person's own text. The policy goes in the prompt as
    "Additional instructions".
  - *Follow pull request templates* (default on): GitHub's template paths, then a
    template directory holding exactly one `.md`/`.txt`, read as committed regular
    blobs at the base branch, at most 8 KB.
  - *Writer model*: off follows the Thread naming model (whose own default is the
    session's harness, cheapest model). On starts from the Thread naming model.
- `DraftCommitMessage` runs the writer through its text-only path
  (`Harness::run_text`, the restricted mode titles already used, now with its own
  instructions): no tools, no MCP, no project files, an empty scratch folder. The
  prompt asks for JSON `{subject, body}` (imperative subject, at most 72
  characters, no trailing period; body empty or short bullets) from the branch,
  the file list and up to 40 KB of the patch. A plain-text reply is still parsed.
  A draft never replaces what the person typed meanwhile.
- `CommitCheckout` refuses while an agent works in the checkout (the same check as
  Discard) and when the working tree's checksum is not the one the dialog showed.
  It runs `git add --all` and `git commit --file=-` with the person's hooks and
  signing, on the login shell's PATH with prompts off.
- Push always names the branch: `git push <remote> refs/heads/<b>:refs/heads/<b>`,
  with `--set-upstream` when the branch tracked anything else. A worktree branch
  made from `origin/main` can never push to `main`, whatever `push.default` says.
  The remote is the one git would pick (pushRemote, `remote.pushDefault`, the
  branch's remote), else `origin`, else the only remote. Never forced.
- Open PR reuses the branch's open pull request when there is one. Otherwise the
  writer returns JSON `{title, body}` from the branch's commits, diff stat and
  patch since the default branch, the template (or `## Summary` and `## Testing`
  sections without one), and the session's requests as a quoted reference. `gh pr
  create` opens it. If the model fails, the latest commit's subject and body are
  used instead. The PR is linked to the session.
- Once the commit lands, a failed push or PR is reported in the reply and the
  commit stays. The dialog says what landed. A dismissed dialog still finishes,
  and its result arrives as a toast.
- Live check: `crates/mcp/examples/commit-live.rs` (custom instructions followed,
  default draft in the repo's style, stale checksum refused, push to a bare
  `origin` under the branch's own name). Fixtures on `sidebar-fixture`:
  `HALTERIO_SIDEBAR_COMMIT=<state>` for the dialog, `HALTERIO_OPEN_QOL=general
  HALTERIO_FIXTURE_WRITING=custom` for the settings.

#### C3. Batch actions

Phase 5's batch version of Q9 (docs/IMPLEMENTATION_PLAN.md, C3). As built (engine
`checkout_batch.rs`, UI `shell/review_batch.rs`, selection in `shell/sidebar_nav.rs`):

- **Selection.** Each row of the Code review page has a checkbox, and the bar above
  the list selects all and holds the actions: **Commit**, **Push**, **Open PRs**,
  **Discard**. A session that leaves the queue (committed, discarded, archived, out of
  the project filter) leaves the selection, and so does leaving the page. Sessions on
  the same checkout of the same host are one working tree.
- **Confirmation.** Every working tree gets a row saying exactly what will happen:
  "Commits 3 files as “fix(session): …”, then pushes halterio/x and opens a pull
  request", "Pushes the commits on halterio/x to pull request #12" (a clean tree with
  an open pull request), or for Discard the new files it deletes and the files it
  restores to the last commit, by name (four of each, then "and N more"). Rows that
  won't run say why: an agent working or waiting in it, nothing to commit or discard,
  `main`/`master` for a push, a diff too large to verify for Discard, or a commit
  message that couldn't be written. Messages are drafted for every row at once with
  `DraftCommitMessage`; the run button waits for them. They can't be edited here (use
  the Changes pane's dialog for that). Discard's button is the destructive one and
  stays off until the person ticks "I understand that uncommitted changes in these N
  working trees can't be recovered".
- **Running.** One item after another, each through its own host's `CommitCheckout`
  or `DiscardWorkingTree` (with `targetDeviceId` for a paired or synced device), the
  same RPCs as the Changes pane, so every host checks again: the checksum the person
  confirmed, no agent active, never the default branch. A failure is that row's
  result and the rest carry on. A row shows Waiting, Running…, a check with what
  landed and an **Open PR** link, or Failed with the error; a commit whose push or pull
  request failed says what landed, "but:", then the error. **Hide** leaves a run going;
  the selection bar then offers **Show batch progress**, and a toast with **Show**
  reports the end. What landed leaves the selection, what failed stays for a retry.
- **Push without a commit.** `CommitCheckoutRequest.pushCommitted` (sent only by C3):
  with a push follow-up and a clean tree that still matches the checksum, the commit is
  skipped and the branch's commits are pushed (`commitSkipped` in the reply). A dirty
  tree is committed first, as before. Hosts from before C3 ignore the field and answer
  "there is nothing to commit".
- **Never the default branch.** For Q9 and C3 alike, `CommitCheckout` with a push now
  refuses before committing when HEAD is detached or on `main`, `master` or the push
  remote's own default (`refs/remotes/<remote>/HEAD`), and the push itself checks
  again. Q9's dialog no longer offers push buttons on `main` or `master`.
- **Discard** stays `DiscardWorkingTree`: tracked paths restored to HEAD and exactly
  the untracked paths git reported removed, inside the chat's own checkout only;
  ignored files, nested repositories and other worktrees of the same repository are
  never touched.
- Tests: `crates/engine/tests/checkout_batch.rs` runs every action through
  `run_batch` against temporary repos with bare origins and a fake `gh` (partial
  failures, stale checksums, `main` and detached HEAD refused before committing, a
  sibling worktree and an unselected repo untouched by Discard). Fixture:
  `HALTERIO_SIDEBAR_REVIEW_BATCH=select|commit|push|pr|discard|discard-ack|running|done`
  on `sidebar-fixture`.

### 3.3 Gaps to own

**Q10. Import CLI sessions and hand a thread to another harness.**
Users start work in the terminal and want to continue it in the app; no competitor
handles this well.

- **Import.** The engine finds existing sessions: Claude Code's
  `~/.claude/projects/*/*.jsonl` (respecting `CLAUDE_CONFIG_DIR`), Codex's
  `~/.codex/sessions` and `archived_sessions` (respecting `CODEX_HOME`), and opencode's
  store. New session → **Import from CLI** lists them by project, newest first, with the
  first prompt as the title. Importing creates a chat that resumes the same native
  session (`--resume <id>` / `codex resume <id>`), so the CLI and the app stay
  interchangeable. The past transcript is converted into the doc model so it shows
  up in the app.
- **Handoff.** Switching harness between turns already works when the host supports
  `PROVIDER_SWITCH_V1`. What's missing is what the new harness gets to see. A handoff
  sends a compact brief: the goal, the files touched, the last diff, and open
  questions, written by the outgoing harness. It is stored as a visible
  handoff card in the transcript, so the user can read what was carried over.
  The picker states clearly that switching is a handoff, not a shared memory.
- Modules: engine `session_import/` (one file per harness), `shell/import_sessions.rs`.

Built (Q10). The store formats were read from files the real CLIs wrote on a
throwaway Linux machine, each pointed at a local fake model server (no sign-in),
including a second turn through each CLI's own resume; those recordings are the
parser fixtures in `crates/engine/tests/fixtures/session_import/`.

| CLI | Store | Resume |
|---|---|---|
| Claude Code 2.1.319 | `<config>/projects/<cwd-slug>/<id>.jsonl` (`CLAUDE_CONFIG_DIR`, else `~/.claude`): `user`/`assistant` records, one per content block; `tool_result` rides the next `user` record; `isSidechain`/`isMeta` skipped | `--resume=<id>` from the same folder |
| Codex 0.167.0 | `<home>/sessions/YYYY/MM/DD/rollout-*-<id>.jsonl` and `archived_sessions/` (`CODEX_HOME`, else `~/.codex`): `session_meta`, then `response_item` messages, `function_call` (`exec_command`) / `function_call_output`, `custom_tool_call` (`apply_patch`); injected `<environment_context>` and AGENTS.md messages skipped | `thread/resume` with the thread id |
| opencode 1.19.5 | SQLite `<data>/opencode/opencode.db` (`XDG_DATA_HOME`, else `~/.local/share`), read-only: `session` (top-level, not archived), `message` (role), `part` (`text`, `reasoning`, `tool`) | the session id (`/session/{id}`) |

opencode's older JSON `storage/` tree (before its SQLite store) isn't read.
Claude accounts' own config homes (SI2) share `projects/` with the default home,
so an imported Claude Code session resumes whichever account runs the chat
(on Windows, where homes don't share it, only the default account's).
`ListCliSessions` reads only each file's head (a long session runs to hundreds of
MB) and the 200 newest per CLI; `ImportCliSession` writes the transcript, then
publishes a chat row naming the native session (`harnessSessionId`, its cwd and
harness), so the chat's first run resumes it through the engine's ordinary resume
path, with no history replay. Both are device-addressable. The chat joins the
deepest local project holding the session's folder.

Handoff: the first run after a switch writes a `handoff` part into the switch
seam's entry (`halterio_doc::HandoffBrief`, `engine/src/handoff_brief.rs`). The
facts come from the transcript before the seam (first request, files written,
questions the last reply asked) and the checkout (`git diff --stat HEAD`, the
diff's head). The outgoing harness adds a summary through its text-only path
(no tools, cheapest model, 45 s cap) when it has one (Claude Code, Codex);
otherwise the card says it was built from the transcript. The incoming harness
gets the brief ahead of the replayed history when it takes over without native
history; a provider switching back resumes its own session and gets only what
it missed, without a brief. The model picker shows "Switching is a handoff: X
gets a brief, not Y's memory." when a saved chat is set to another harness.
Q12 reuses `handoff_brief::facts` and `summary_prompt` for a fork that can't
resume mid-history.

**Q11. Multiple accounts, and one usage view.** Done.
Users pay for more than one plan and want to use them all, sometimes at the same
time.

- **Several accounts per agent at once.** Claude Code and Codex keep each account
  in a config home of its own, signed in by the CLI itself
  ([agent-sign-in.md](agent-sign-in.md) §3.1, §3.2): Claude's under
  `agent-accounts/claude-code/homes/<id>` (SI2), Codex's under
  `agent-accounts/codex/homes/<id>`. Every run gets its account's home as
  `CLAUDE_CONFIG_DIR` / `CODEX_HOME` (`HarnessRegistry::prepare_run`), so two
  chats on two accounts of one agent run at the same time. The device's own
  login is the CLI's default home and gets no variable. Other agents keep one
  login per device and switch as before.
- **Which account a run uses** (`agent_accounts/run_accounts.rs`, resolved on the
  host in `SessionsEngine::stamp_account`): the session's pick (`ChatConfig::account`,
  or the first run's `RunRequest::account` while a new chat's row is on its way),
  else the project's pin on that device (`agent-accounts/projects.json`, keyed by
  `view::project_key`, set with `SetProjectAccount`), else the account in use. A pick
  naming an account the device no longer has falls through. A session parked
  between turns whose account changes is replaced before its next turn, the same
  way a changed CLI binary is; mid-turn, the change waits.
- **Account per project**: Settings → Projects → Accounts, one row per agent with
  accounts to choose from on each device the project has a checkout on. **Per
  session**: the model picker's Account row ("Default · …" follows the project, then
  the account in use). The composer's usage ring follows the session's account.
- **No automatic failover.** A run stays on the account it resolved to; nothing
  switches between subscription accounts on a limit
  ([agent-sign-in.md](agent-sign-in.md) §2, rule 6).
- **One usage view.** The footer usage card stays (now with **All usage**), and
  Settings → Usage lists every account of every agent, in use or not, on this
  computer and every other one online: usage per window, reset time and pace ("At
  this rate, out by Thursday"; "Used up until 4:30 PM"; "On pace to last until it
  resets"). Pace carries the window's use so far forward over the time it has run
  (Session 5 h, Week 7 d, Month 30 d), and says nothing in a window's first 5%. It
  reads the same `AccountsSnapshotCache`, so the card, the ring and Settings agree.
  This is also T22.

**Q12. Edit a message, or fork from any message.**
Side chats can fork only from the latest completed reply. Add two actions on every
user message:

- **Edit and resend** replaces the message and drops everything after it. The dropped
  turns stay reachable as a fork, not deleted (t3code #331).
- **Fork from here** starts a new chat with the history up to that message
  (t3code #1404), on the same checkout or a new worktree.

How much context a fork really keeps depends on the harness: some can resume at a given
message, others only from the latest turn. When the harness can't, the fork starts a
fresh native session with a summary up to the fork point, built the same way as a Q10
handoff, and the UI says so.

Built (Q12). A user message's hover strip has **Edit and resend**, **Fork from here**
and **Fork into a new worktree** (engine `chat_fork.rs`, RPCs `ForkChatAt` and
`EditChatMessage`, both device-addressable; ui `shell/message_forks.rs`,
`composer/message_edit.rs`, `fork_marker.rs`).

- **Fork from here** cuts the transcript after that message's turn (its reply
  included; a switch seam ahead of the next message stays with that message) and
  copies it into a side chat of the source (a sibling when forking from a side chat),
  closed by a `Fork` seam whose `ForkSeam` records the message, the harness and how it
  resumed. With **new worktree** the fork runs in a worktree made from the source
  checkout's HEAD; uncommitted changes stay behind. A reply still streaming can't be
  forked from.
- **Edit and resend** loads the message into the composer ("Editing a message",
  Esc cancels). Sending first copies the whole chat into a side chat titled
  "… (before edit)", which takes over the chat's harness session (it continues
  natively, nothing replayed), then removes the message and everything after it
  (`SessionDoc::truncate_from`), writes an `Edited` seam linking to the copy, retires
  the chat's warm runtime and sends the new text. Refused while a reply or background
  work is running. Attachments of the edited message aren't re-staged; only its text
  comes back.
- **The native session.** The chat's harness forks its own session at the cut
  (`Harness::fork_session`) when the session holds every turn from the cut on and one
  before it: no provider switch, side-chat seam or summary fork between them. The cut
  is counted in user messages from the end, and each driver checks that its native
  message at the cut contains the transcript's text; when anything doesn't line up it
  declines.
- **The summary fallback.** Otherwise the chat starts a fresh session. The seam says
  "<harness> can't resume a conversation mid-history, so this started a new session
  with a summary of everything above", the first run after it writes a Q10 handoff
  card into the seam (`handoff_brief::pending` treats a summary seam like a switch;
  the summary comes from the same harness's text-only path when it has one), and that
  run gets the brief ahead of the replayed transcript (`historyOwed` in the doc's
  meta).
- **Answer a question two ways (IM40).** The question panel offers **Answer two
  ways** for one question with two or more options to pick one from
  (`halterio_proto::question_fork::offers_second_answer`), in a main session only.
  Armed, a pick waits: the person picks this session's answer and a second option
  with its **Fork** button, then **Answer both**. The composer forks first
  (`ForkChatAt` at the turn's user message, in a new worktree). Arming asks the
  host once for the checkout's diff (`GetCheckoutDiff`): with uncommitted changes,
  or while the answer isn't known, or after a worktree fork failed, the panel says
  what stays behind and offers **Fork in this checkout instead**; a folder that
  isn't a git checkout (no diff, no checkout id) forks in place. Only a host that
  advertises `question-fork-v1` is offered the toggle. While the fork is being made
  the session's pick is fixed. Only then does it send the session its answer through
  the ordinary `RespondInput`: answered, the turn streams again and couldn't be cut.
  A turn parked on an unanswered question is the one streaming turn `cut` accepts;
  the copy closes that segment as complete and the question as resolved. The fork is
  always a summary fork (a run is in flight, so no native session copy). The shell
  opens it beside the session and sends its first message from the fork's own
  composer: the question quoted and the second answer
  (`question_fork::fork_prompt`). A fork that fails keeps the panel up, unanswered,
  with the reason. Code: ui `composer/question_fork.rs`, `shell/question_forks.rs`;
  engine test `tests/question_fork.rs`.

Support per harness, as checked on a Linux machine with each CLI pointed at
`scripts/fake-model-server.py` (`crates/engine/tests/chat_fork_live.rs`: three
turns, a fork at the second message must see two turns plus its own, the resent edit
one plus its own, the kept copy all four):

| Harness | Fork at a message | How | Checked |
|---|---|---|---|
| Claude Code 2.1.319 | Native | A new `<config>/projects/<cwd-slug>/<new-id>.jsonl`: the session's active `uuid`/`parentUuid` chain cut before the prompt, `sessionId` re-stamped (what `--fork-session` does, without running a turn). Into a worktree it is written under that folder's slug. | Live: fork, worktree fork, edit, kept copy |
| Codex 0.167.0 | Native | App-server `thread/read` (turns), then `thread/fork` with `lastTurnId` = the turn before the cut and the fork's `cwd`. A message steered into a running turn isn't a turn boundary: summary. | Live: fork, worktree fork, edit, kept copy |
| opencode 1.19.5 | Native, same folder | `GET /session/{id}/message`, then `POST /session/{id}/fork` with the cut's `messageID`. Sessions belong to their folder, so a fork into a new worktree uses the summary. | Live: fork, edit, kept copy; worktree fork falls back |
| Pi 1.5.0 | Summary | Its RPC has `get_fork_messages` and `fork {entryId}` (read in its `docs/rpc-commands.md`), not driven yet. | Docs only |
| Cursor (SDK shim) | Summary | The shim resumes an agent id, with no way to cut it. | Code only |
| Devin, Grok, Hermes, Antigravity (ACP) | Summary | Halterio's ACP driver only speaks `session/load` / `session/resume`. | Code only |

The summary fallback ran live too: a chat moved from Claude Code to Codex, forked at a
message before the switch (Codex's thread doesn't hold it). The fork's first Codex
turn was a fresh session whose prompt carried the brief (Codex's own summary) and the
history up to the fork point, and nothing after it.

**Q13. Multi-repo tasks.**
The most-requested feature on Orca's tracker. A **task** groups checkouts from several
repos (for example the app, its API and the shared types) into one session:

- The agent's working directory is a task folder with one worktree per repo, created
  together on one branch name and cleaned up together.
- The Changes pane and the sidebar's diff stats show each repo as a section.
- Commit and PR (Q9) work per repo; the PRs link to each other in their bodies.
- Remote: each repo must live on the same device. Spreading one task across devices is
  out of scope.

This needs its own design doc before any code (Q13a). The open questions are how the
harnesses handle a working folder that isn't a git repo, and how sync represents a
chat with several checkouts.

**Q14. Multiple windows.**
Open a session or a project in its own window (`mod-alt-n`, since `mod-shift-n` is
New project, or drag a sidebar row out). Each window has its own selection and panes, and all of them share one engine
connection and state. This goes last: gpui supports several windows, but the shell assumes
one, and that assumption is spread through `shell.rs`.

## 4. Not doing

To avoid ending up bloated like Orca, these stay out:

- A built-in code editor with LSP, Git graph or blame (Orca #961, #3035, #9948). Q5
  opens the user's own editor instead.
- Issue tracker integrations (Jira, Linear, ClickUp, …). An automation (Phase 4) with
  a prompt template covers the common case.
- Embedding VS Code.

## 5. Sources

- [t3code issues](https://github.com/pingdotgg/t3code/issues) and
  [Orca issues](https://github.com/stablyai/orca/issues), sorted by reactions, 2026-10-27.
- [Orca overview](https://landscape.jimmysong.io/projects/orca/).
- [Capy](https://capy.ai/) and its comparison
  [Amp Code vs Capy](https://capy.ai/articles/amp-code-vs-capy).
- [t3code user posts on Digg](https://digg.com/tech/5vvigo44).
- A separate review of public tier lists and user threads (memory figures, MonoCode,
  what users love and complain about), 2026-10-27.
