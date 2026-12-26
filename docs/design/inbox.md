# Ideas from T3 Code

Status: T1–T9 implemented (2026-10-30). Tasks **T1–T22** below and in
[Phase 10 of the plan](../IMPLEMENTATION_PLAN.md#phase-10-ideas-from-t3-code).

On 2026-10-29 Theo published a 42-minute tour of T3 Code ("T3 Code broke me",
youtube.com/watch?v=uLGxb4F3SyI), the open-source agent app Halterio competes with most
directly. This doc lists the ideas from it that Halterio doesn't have yet, checked
against the code on 2026-10-30, and designs the first group.

## 1. Already in Halterio

Every harness in one app, subagents in other harnesses, chats talking to each other
over MCP, picking the machine per session (Mesh, with each device's `working` count),
headless and remote control (Direct Link), the iOS app, steer and queue, pins,
scheduled runs (Automations), pull requests linked to sessions and the Pull requests
page, comments on page elements, dragging a session into a chat as context, switching
harness between turns, rebindable shortcuts, themes, optional worktrees, project icons
from a favicon, harness updates, and Open in. Halterio also has Computer Use, which
the video lists as missing from T3 Code.

## 2. The idea behind the first group: the sidebar is an inbox

Theo's one opinionated rule: every session you open is something to close. You close
it by merging the change, by answering the question, or by deciding it isn't needed.
A session should be in front of you only while it needs you. Halterio already settles
sessions (the Settled shelf) and groups Needs you; T1–T7 add the rest.

### T1. Snooze ✅

The session menu gets **Snooze** (above Settle). It opens a page of presets in the
same menu: *In 1 hour*, *This evening* (18:00, offered before 17:00), *Tomorrow*
(9:00) and *Next week* (Monday 9:00, left out on Sundays, when it equals Tomorrow),
each with the time it ends. A snoozed session's menu says **Wake now** instead.

- Storage: one `preferences` row per session in the synced registry,
  `snooze:<chatId>` with `until` in epoch ms (0 = awake), written with
  `Mutate {op: "setChatSnooze", chatId, until}`. Every device hides the same rows, and
  any device may write them, like the Mesh switches. Remote scope: `drive`.
- The engine publishes snoozes with the sidebar preferences
  (`SidebarPreferencesState.snoozes`), so the UI needs no new watch.
- `AppState::overview_chats` leaves a session out while its snooze runs, so the
  session list, Needs you, ⇧⌘J and the Dock badge all skip it. A session that asks a
  question comes back early (`halterio_proto::snooze::hides`).
- The **Snoozed** shelf sits above Settled, closed by default, soonest first; each row's
  corner says when it comes back (`18:00`, `Tomorrow 9:00`, `Mon 9:00`).
- When a snooze ends, the session counts as active at that moment, so it comes back
  near the top of the list instead of where it was. A timer redraws the sidebar then.
- **Pick a time…** at the end of the presets opens a day and a time in the same menu,
  stepped with arrows: the day from today to a year ahead, the hour, and the minutes in
  quarter hours. It starts at tomorrow 9:00, the Tomorrow preset's time, says when the
  session comes back, and refuses a time that has passed (or one a daylight saving
  change skips) with the reason in place of the Snooze button. With several sessions
  selected it snoozes all of them. It writes the same `snooze:<chatId>` row as a preset,
  so other devices need nothing new. Module: `crates/ui/src/shell/snooze_pick.rs`.
- Modules: `crates/proto/src/snooze.rs`, `crates/doc/src/registry/snooze.rs`,
  `crates/ui/src/shell/sidebar_snooze.rs`.
- The phones snooze too (T21, [mobile-app.md](mobile-app.md) §4.1): the same presets and
  shelf. Not yet: a shortcut, a custom time on the phones.

### T2. Undo a settle (⌘Z) ✅

Settling (one session or a section's Settle all) and snoozing push an entry on a small
undo stack in the shell once the engine has taken them; T7's bulk actions push there
too. The action's toast has an Undo button, and ⌘Z or Edit → Undo reverts the
newest entry (reopen, wake). A failed settle or snooze offers no undo.

- ⌘Z belongs to the text field that has the focus. The message composer holds the
  focus most of the time, so it passes ⌘Z on once it has nothing of its own to undo.
  Other inputs keep it, and so does the terminal, where Ctrl-Z suspends a job.
- An entry drops out when there's nothing left to undo: another device reopened or
  deleted the session, or the snooze ran out or changed. A settled group undoes only
  the sessions still settled.
- Undoing a snooze restores the row it replaced, so a session that had woken keeps
  its place in the list.
- The stack holds the last 20 entries, per window, and doesn't survive a restart.
  Equal toasts stack instead of merging, so each button undoes its own action.
- Module: `crates/ui/src/shell/sidebar_undo.rs`.
- Not yet: redo, undoing Reopen or Wake now.

### Recently deleted ✅

Delete no longer removes a session at once. It goes to **Recently deleted** for 30 days,
and the engine removes it for good after that. Settings → Recently deleted (after
Settled sessions) lists them, newest first, each with the day it will be removed, and
offers Restore and Delete now; Empty removes them all. Delete now and Empty ask first.
The delete toast has Undo, and ⌘Z restores, as for a settle. Settled sessions' Delete all
moves them there too.

- **What a delete removed before, and when it goes now.** At once, on the engine that
  took the delete: the `chats` and `sessions` rows (everywhere, by sync), the session's
  doc and its local snapshot, voice and design state, the run (stopped), and a Cloud
  session's machine with its Cloud side chats and delegates. Later, on the host, through
  the missing row: turn snapshots, the pull request polling, a limit wait, pins. Never:
  the harness's own session files, run journals, uploads, worktrees, and the transcript
  on the edge. Now a delete still stops the run, ends voice and design state and tombstones
  the rows, but keeps the doc, and puts a Cloud machine to sleep instead of deleting it.
  The doc and the machine go when the session is removed for good. Turn snapshots still
  go as they do for a settled session, and a limit wait is forgotten. Pins stay: the pin
  sweep counts a session in the trash as known. A worktree was never asked about on
  delete and still isn't.
- **Storage.** The `chats` row is tombstoned as before, and a `trash` row with the same
  id keeps a copy of its fields (`row`), `deletedAt`, `deletedBy` and `withChatId` (a
  Cloud session's Cloud children go with it and come back with it). Restore upserts the
  copy, which revives the row on every device, and deletes the `trash` row. The edge
  takes any row kind, so this needed no registry change. Writes observe the clock of the
  row they replace, so a device whose clock runs ahead can't win against a restore.
- **Older apps.** They read `chats` rows and never `trash` ones, so to them the session
  is deleted, as it always was, and comes back when it's restored anywhere. Every list
  (sidebar, palette, counts, banners, the phones, the web app, MCP's `list_chats`) reads
  `chats` rows, so none shows a deleted session.
- **Removing for good.** A sweep every ten minutes on each desktop engine, only once the
  replica has heard the account, so a restore from another device is never undone by a
  stale copy. The device that deleted a session removes it; another one waits a week
  longer, or doesn't wait when that device has left the account. Removing drops the
  `trash` row and the local doc. The edge deletes a Cloud machine whose chat is gone and
  not in the trash (its orphan sweep, `chat-host` answers `trashed`); Delete now asks it
  at once.
- **Running sessions.** The engine that takes the delete stops a run it hosts, as before;
  the host now also stops one when it sees its session in the trash, so a delete from
  another device stops it too. A command queued for a deleted session doesn't run, and
  doesn't bring a bare row back.
- **Remove project.** Removing a project moves its sessions (settled ones and side chats
  too) to Recently deleted, then removes the project; the folder and its files stay. It
  used to delete them for good. The engine's `deleteSpace` trashes them first; the app
  sends `trashChat` for each before it, so a computer on an older engine (0.7+) keeps them
  restorable too. The toast's Undo creates the project again with the same id and
  restores its sessions. A session restored after its project is gone comes back without
  a project instead of hiding under the removed one (`restoreChat` clears a `spaceId` the
  registry no longer has). Module: `crates/ui/src/project_removal.rs`.
- Ops: `Mutate trashChat | restoreChat | purgeChat` (no `chatId` empties it).
  `deleteChat` stays the immediate delete, for older callers and for cleanups that were
  never a session to the person (a background send that failed). Remote scopes:
  `trashChat` and `purgeChat` need Admin, like `deleteChat`; `restoreChat` needs Drive.
- Modules: `crates/proto/src/session_trash.rs`, `crates/doc/src/registry/trash.rs`,
  `crates/engine/src/session_trash.rs`, `crates/engine/src/rpc/session_trash.rs`,
  `crates/ui/src/settings/recently_deleted.rs`, `crates/ui/src/shell/session_trash_ui.rs`.
  Fixture: `recently-deleted-fixture`.
- Not yet: Recently deleted on the phones and the web app (the web app's delete is still
  immediate), and a session on a computer paired over Direct Link keeps its Recently
  deleted on that computer.

### Notifications for the session you're looking at ✅

Settings → Notifications → "Not for the session you’re viewing" (the old "Only when in
the background", same setting) holds a session's banner only while a Halterio window has
focus *and* that session is open in it. A session finishing while you read another one
notifies. A side chat counts as open with its parent. Each window reports the session it
shows with its focus (`SetViewportFocus {openChatId}`), so with several windows (Q14)
each counts with its own. An app from before this sends no `openChatId` and holds every
banner while focused, as it used to. Connection and agent-update banners still wait while
any window is focused. Module: `crates/engine/src/notify_hold.rs`.

### A notification level per session (IM15) ✅

The session menu's **Notifications** row opens a page with three levels: **All activity**
(the default: finished runs, questions and failures), **Needs you only** (questions and
failures) and **Muted** (nothing). With several sessions selected (T7), the bulk menu has
the same row and sets them all in one write. Side chats have the row too.

- **Parents limit children.** A side chat or a child session rings at the stricter of its
  own level and every ancestor's, so muting a parent quiets what it started. Its page
  says so under the levels ("Its parent session is muted, so this one is too.").
- **What it covers.** The engine's desktop banners and the app's sounds and Dock bounce,
  through one rule (`halterio_engine::notify_level::rings`), applied after the
  "Not for the session you’re viewing" hold. It doesn't touch the sidebar, Needs you, the
  ⇧⌘J shortcut or the app icon's count: a muted session that needs you is still listed.
- **Where it shows.** The menu row's value and the session's hover card ("Notifications
  muted", "… with its parent"). Nothing is added to sidebar rows, whose hover is already
  over its frame budget.
- **Storage.** One `preferences` row per session, `notify:<chatId>` with `level`
  (`all`, `needsYou`, `muted`), published as `SidebarPreferencesState.notifyLevels`
  (levels other than `all`). `Mutate {op: "setChatNotifyLevel", chatIds, level}` writes
  every listed session or none; remote scope `drive`. "All activity" is written rather
  than deleted, and a write is stamped after the row it replaces (as Restore does), so a
  later change from another device wins even when clocks disagree. An unknown level
  from a newer app reads as All activity.
- **Phones.** Their push notifications are decided on the edge (`edge/src/push-notify.ts`
  in the registry room), which doesn't read these rows yet, so the level doesn't reach
  them.
- Modules: `crates/proto/src/notify_level.rs`, `crates/doc/src/registry/notify_level.rs`,
  `crates/engine/src/notify_level.rs`, `crates/ui/src/shell/notify_level_menu.rs`.
  Fixture: `notify-divider-fixture` (views `menu`, `side`, `bulk`, `hover`).

### The NEW divider (IM15) ✅

Opening a session with activity you haven't seen draws a **New** line before the first
entry that arrived after you last saw it, and opens where the new part starts.

- **Seen.** The chat row's synced `last_seen_at`, stamped when a session is selected and,
  while a window is active, as output arrives in the open one. `AppState::select_chat`
  reads it before stamping (`UnreadMarker::arm`), only when the session has unseen
  activity. A session that was never seen on any device has nothing to measure from and
  opens at the bottom as before.
- **Which entry.** The first whose arrival (its start plus its duration, so a reply that
  was still running when you left counts) is more than two seconds after the seen time;
  the slack covers a host clock that runs ahead. It's resolved once, from the first full
  transcript after selecting (a cached copy shown meanwhile can be older), and doesn't
  move while the session is open: what arrives while you read comes after it. A session
  watched live is never armed, so it never gets one, and the next visit has none.
- **Where it opens.** When the new part is one finished turn (no second user message in
  it, last entry a finished reply), at that turn's final answer: the first row after its
  last tool group, not its first tool call. Otherwise at the divider, left just under the
  titlebar. The list clamps a target whose rows don't fill the view, so when everything
  new fits it opens at the bottom as before and keeps following new output. The new part
  wins over a remembered scroll position.
- Only the main transcript does this; side chats in the right pane and subagent tabs
  open as before.
- Modules: `crates/ui/src/new_divider.rs` (rules, element), `crates/ui/src/transcript/unread.rs`
  (resolution and the opening scroll). Fixture: `notify-divider-fixture` (views `divider`,
  `answer`, `long`).

### Pull requests on a session ✅

A session's pull request used to be looked up from the branch it started on, so a session
that started on `main` and opened a pull request from a branch showed nothing, and a
session lost its pull request when its branch went away. The link now belongs to the
session, as in T3 Code: `crates/proto/src/session_pull_requests.rs`.

- **How a link is made.** An agent's `gh pr create` links itself from the URL it printed,
  on a line of its own, even if a later step of the script fails (`gh pr checks` does
  while checks run). Claude's and Codex's shell results now carry the end of their output
  for this, and only there: the run journal keeps it, the doc never does. With no URL, as
  from a harness that reports no output, a command that succeeded falls back to `gh pr
  view` where it ran: the session's folder, or the folder its `cd` names. It gives up when
  it can't tell that folder from the script's text (a variable, a subshell) or when the
  create aimed elsewhere (`--repo`, `--head`). The agent's `link_pull_request` tool covers
  a pull request it took over or pushed to, and the session card's **Link pull request**
  takes a pasted link.
- **Storage.** One synced `preferences` row per link,
  `pr:<chatId>:<owner>/<name>/<number>`, so the links outlive the branch and reach every
  device. Unlinking keeps the row marked dismissed, so the same `gh pr create` can't bring
  it back; linking on purpose can.
- **What a row shows.** The session's open link, the newest if there are several, else its
  newest link of any state, so a merged pull request stays on its row. A session with no
  link falls back to the pull request of its branch. The hover card and the session card
  list them all, and the session card opens or unlinks each one.
- **Staying current.** The device hosting the session rereads each link: open and touched
  in the last 30 minutes every minute, quiet ones every 5 minutes, closed ones every 15,
  merged ones never. Settled sessions are skipped, a failed read waits 5 minutes, and a
  read that changes nothing writes nothing. Module:
  `crates/engine/src/session_pull_requests.rs`.
- Not yet: stacked pull requests as one group, and GitHub Enterprise or GitLab links.
  Subagents' `gh pr create` doesn't link, and sessions from before this have no links
  until one is made. The iOS app still shows only the branch's pull request, and a session
  on a computer paired over Direct Link keeps its links on that computer, so its
  controller doesn't show them.

### T3. Settle when the pull request merges ✅

When a session's linked pull request merges, settle the session. On by default
(Settings → General → Sessions, the synced `settle` row), and **Settle on merge** in the
session menu gives one session its own answer either way (`settle:<chatId>`). The menu
row appears once the session has a link.

- **The trigger** is the sweep above seeing a read link change to merged, on the device
  hosting the session, so it follows the sweep's cadence: within a minute for a pull
  request touched lately, five for a quiet one. A merge found on the first sweep after a
  restart counts. Linking a
  pull request that had already merged doesn't, and neither does a merge that happened
  while the session was settled, so a session you reopen stays open.
- **What can hold it.** The session settles once no link is open or unread, so one pull
  request of a stack merging leaves it up, and once it isn't working, waiting for you or
  showing an error. A held session settles on a later sweep, within a minute of being free.
  Sessions held are kept in memory: one forgotten in a restart stays open.
- **What keeps it.** Pinned and snoozed sessions are left alone, as in T4. So is a session
  whose switch goes off, or whose merged link is unlinked, while it's held.
- **Undo.** A session that settles while it's on screen gets the usual toast, saying why,
  and ⌘Z. This covers any settle this window didn't ask for, such as one from another
  device. One out of sight has only its row in the Settled shelf. Module:
  `crates/engine/src/session_pull_requests.rs`.

### T4. Settle idle sessions ✅

Settle sessions untouched for N days (default 3, off / 1 / 3 / 7 / 14). Set in Settings →
General → Sessions, in the same synced `settle` row as T3 (`idleDays`, 0 for off). Runs in
the engine that owns the session, so it happens once per account. Module:
`crates/engine/src/session_idle.rs`.

- **Untouched.** The latest of the session's creation, its last message, the last time
  it was seen, and the end of its last snooze, or the same for a side chat or worker
  under it, since the person can be working there.
- **Reopening.** Reopening a session or waking it by hand marks it seen, so its period
  starts over instead of the sweep settling it straight back. An unread session stays
  unread.
- **What keeps it.** Pinned and snoozed sessions are left alone. So is anything the
  sidebar doesn't call Recent: a session working, waiting, failed, or finished and not
  read yet stays, however old. A status gone stale doesn't count, as in T3. A session
  waiting on a usage limit stays too (Q8), even once it's been seen.
- **When.** A sweep every five minutes, and at once when the setting changes, but only
  while connected and synced: before that, a pin or a reopen from another device could
  still be on its way. Lowering the period, or turning it on, settles everything already
  past it.
- **Undo.** As in T3: a session settling on screen gets the toast, which says why, and
  ⌘Z. One out of sight has only its row in the Settled shelf.

### T5. Working section ✅

Opt-in, from the sidebar's ⋯ menu: Show → **Working section**. Running sessions leave the
list for a **Working** shelf docked under it, above Snoozed, closed by default, and come
back to the top when they finish or need you. The setting is per device, like the rest of
that menu. Module: `crates/ui/src/shell/sidebar_working.rs`.

- **What stays.** Pinned sessions stay where they are, and so do sessions in a custom
  section: both were put there by hand.
- **The open session stays where it's drawn.** A prompt sent from the list keeps its row
  there until you leave it, and a row opened on the shelf stays on the shelf until it
  finishes. Either way the row doesn't move under the pointer.
- **Coming back.** `lastMessageAt` moves when a turn starts, so the sidebar remembers when
  a session left the shelf and sorts it as if it had activity then. This is held in memory
  and only moves the row under Sort → Last updated; under Created it keeps its place. Its
  group still applies: By attention it lands at the top of Needs you or Recent.
- **Only the sidebar changes.** Needs you, ⇧⌘J, the Dock badge and the search all see the
  session as before. Jump shortcuts and session cycling skip the shelf while it's closed;
  open, its rows are the end of the list. Shelf rows can't be dragged.

### T6. Send in background ✅

⌘↩ in the new-session composer starts the session and stays on the canvas with an
empty composer, ready for the next prompt. Enter keeps opening the new session. With
"Send messages with" set to ⌘ Enter, ⌘↩ is the ordinary send and opens the session, and
⇧⌘↩ sends in the background. ⇧⌘↩ works in both modes, so both chords are now reserved for
the composer (a shortcut on ⇧⌘↩ resets to its default). On an open chat either chord is an
ordinary send. Ctrl replaces ⌘ on Windows and Linux.

- **The session** appears in the sidebar as Running and rings like any other when it
  finishes. Nothing selects it. `/design-canvas` and `/computer-use` still open their
  session, because they exist to show a surface, and workspace commands run as usual.
- **Delivery.** A send used to be confirmed only by the selected chat's transcript, so a
  session off screen would read "Not delivered" after two minutes. The chat row's
  `lastMessageAt` moving past its value at the send now confirms it, once the chat has a
  session row, so a chat frame ahead of the status frame can't flash it as finished. The
  same check covers leaving a chat right after sending.
- **Several at once.** Each background send runs on its own task, so the next prompt can't
  cancel one still uploading or creating its chat. None of them mark the composer as
  sending or take over the upload label.
- **Failure.** The chat is removed, and the prompt, attachments and comments go back to the
  canvas with the reason in its banner. A prompt typed since stays, below the failed one.
  From another chat, a toast says where the prompt went.
- Module: `crates/ui/src/composer/background_send.rs`. Fixture:
  `HALTERIO_SIDEBAR_CANVAS=1 HALTERIO_SIDEBAR_BACKGROUND_SEND=1`.
- Not yet: a ⌘-click on the send button, the iOS app.

### T7. Select several sessions ✅

⌘-click toggles a sidebar row without opening it, and ⇧-click selects from the last row
clicked, or from the open session, to the row under the pointer. The next ⇧-click replaces
that range and keeps rows picked with ⌘. Ctrl replaces ⌘ on Windows and Linux. Selected
rows wear the accent wash, so they read apart from the open session, which isn't selected
unless it's picked too. Module: `crates/ui/src/shell/sidebar_selection.rs`.

- **The menu.** Right-clicking a selected row opens a menu for all of them: Regenerate
  titles, Pin, Snooze (the same presets), Settle. Pin reads Unpin once every session is
  pinned, and Snooze reads Wake now once every session is snoozed. Rename and Copy are about
  one session, and so is Delete, so they stay out. Right-clicking a row outside the selection ends it and opens that row's own menu, and
  one selected row keeps the whole menu.
- **Which rows.** Everything a click can reach: the list, pins, custom sections, and the
  open Working and Snoozed shelves. A range skips rows hidden in a collapsed group. Settled
  rows can't be selected, because they have nothing left to settle, so a ⌘-click there
  opens the row as usual. A row that leaves the sidebar leaves the selection.
- **Ending it.** A plain click on a row, any press elsewhere, or Esc, which goes first if an
  Esc would also stop the agent. The action itself ends it too. A press that only closes
  the menu keeps the selection.
- **The Settle shortcut** settles the selection instead of the open session while rows are
  selected: they're what's marked on screen.
- **Undo.** Each action is one entry and one toast, so ⌘Z takes back the whole action, for
  the sessions it can still reach. Undoing a pin puts a session back in the custom section
  it left, and undoing an unpin restores its place among the pins.
- **Titles** run three at a time, because each is a model run on the session's host. Rows
  brighten as their titles land, and one toast covers them after the last reply. A session
  whose automatic title is already running isn't reported as a failure.
- Not yet: dragging several rows, keyboard selection, bulk Reopen, the iOS app.

### T8. Saved drafts ✅

⌘S in the composer saves the prompt as a draft with its attachments, and
empties the composer. A **Drafts** tab with their count appears above the composer, as in
T3 Code's stash, and opens into a tray of rows with the draft's first line, its images, its
age and a delete button. The **Drafts** tab of the command palette (⌘K, then ⌘5, or
`/drafts`) lists them too, with where each was written, and searches their text. A click
on a row, or Enter in the palette, brings a draft into the composer on screen, in any
project or chat, and off the list. Modules: `crates/ui/src/composer/drafts.rs`,
`composer/drafts_tray.rs`, `composer/draft_store.rs`. Fixture:
`HALTERIO_PALETTE_DRAFTS=1|all|empty|applied|tab|tray|canvas|canvas-tray` in
`command-palette-fixture`.

- **The tray.** It floats, so opening it moves neither the transcript nor a centered
  new-session composer. In a session the tab sits at the right end, behind any queue or
  checklist tray. On a new session the project and device chips hold that end, so the tab
  takes the left, and the open tray covers the chips. Esc or a click elsewhere closes it.

- **The shortcut.** ⌘S shares its combo with Save file, and rebinding that moves both.
  It belongs to what has the focus, like ⌘Z: with the composer focused and a prompt in
  it, it saves the draft; with nothing to save, or in any other field, it saves the
  file. Blank text is nothing to save.
- **What it refuses.** While a question or a queued message's edit borrows the input,
  or during dictation or an input method's composition, ⌘S leaves the input alone and
  Apply says why, keeping the draft.
- **Applying.** What's in the composer stays, with the draft below it. Chip numbers belong
  to one draft, so the incoming chips and image names are renumbered past what the composer
  holds. A chip whose attachment had gone becomes its label when the draft is saved.
  From a page without a composer, the draft lands on a new session.
- **What stays behind.** Review comments stay with their session: they point at its
  diff. The harness and model aren't saved; a draft takes the settings of where it lands.
- **Storage.** A folder per draft in the data directory, `composer-drafts/<id>/`. Drafts
  survive a restart and stay on this device, because attachments can be large. Only the
  summaries stay in memory. A folder appears whole, so a crash can't leave half a draft.
- **Undo.** The save toast's Undo applies the draft to the same composer. Deleting (⌘⌫
  on the tab, or the row's button) has its own Undo, until the next start.
- **Failure.** The composer empties at once and the write follows. If it fails, a toast
  says so and the draft stays on the list until Halterio quits.
- Not yet: ⌘Z after ⌘S (the toast's Undo covers it; ⌘Z falls through to undoing a
  settle), syncing drafts between devices, arrow keys in the tray, the iOS app.

### T9. Regenerate title ✅

**Regenerate title** in the session menu asks for a new title. Modules:
`crates/engine/src/titles.rs`, `crates/ui/src/shell/regenerate_title.rs`.

- **What it reads.** The session's first request and its latest three, each cut to 1,000
  characters, so a long session's title covers where it went. Not the agent's replies.
- **What it replaces.** Any title, one the user wrote included: they asked. The toast's
  Undo and ⌘Z put the old one back, until someone renames the session. A rename while the
  model runs wins, and a failed run changes nothing, so there's no fallback to the prompt's
  first words.
- **The branch stays.** It may be pushed by now. Only the first automatic title moves it.
- **Where it runs.** `RegenerateChatTitle` goes to the session's host, like the rename it
  amounts to, and needs the same Drive grant over Direct Link. Side chats don't have the
  row: their history starts with the parent's.
- **Which model.** Settings → General → Thread naming, the device setting automatic titles
  use (`TitleSettings`). Nothing else in Halterio generates text outside a session: an agent
  writes its own commit messages and pull request text in its own run, with the session's
  model. The setting has nothing more to cover until a Commit or Create PR action exists.

## 3. The other ideas

| # | Idea | Notes |
| --- | --- | --- |
| T8 | Saved drafts ✅ | see above |
| T9 | Regenerate title ✅ | see above |
| T10 | Inline HTML visualizations in the transcript (charts, diagrams), sandboxed ✅ | macOS only for now; [inline-html.md](inline-html.md) |
| T11 | Send when limits reset ✅ | is Q8: [quality-of-life.md](quality-of-life.md) |
| T12 | Automations triggered by a webhook URL, with optional replay | new trigger kind |
| T13 | Open a remote session's checkout in VS Code or Cursor over SSH ✅ (PR #328): a per-computer SSH host in Settings → Devices, local only; Cursor / VS Code / Zed over SSH from the session card; host and path checked before launch; not for Cloud or Windows computers | extends Open in |
| T14 | Copy a project to another machine ✅ (PR #348). Cloning onto another device already existed in New project (`CloneRepo` with `targetDeviceId`); the copy-this-project entry and the ignored files (`.env` and friends) were the missing part | Mesh / Direct Link |
| T15 | Update the app and its harnesses on every machine at once ✅ (PR #339): Settings → Devices → Updates lists each computer's app and agent status with Update all; the app applies only on managed installs that run as the service | harness updates per device existed |
| T16 | The machine resource view ✅ (PR #332, [machine-resources.md](machine-resources.md)). The terminal on another machine over Direct Link already worked: terminal RPCs are forwardable, with the `Terminal` scope (`crates/remote/src/policy.rs`) and `targetDeviceId` (`crates/ui/src/terminal/panel.rs`) | |
| T17 | New project from scratch: name, machine, optional new GitHub repository ✅ (PR #334): "New project here…" in the Folders step, `CreateRepo {parent, github}`, `GithubCliStatus`; the relay refuses the GitHub half ([new-project.md](new-project.md)) | |
| T18 | `halterio triage`: start Claude Code or Codex with the logs to diagnose the install and draft an issue ✅ (PR #329): a redacted diagnostics bundle in a new private folder plus the agent writing `issue-draft.md`; nothing uploaded | CLI |
| T19 | Double-⇧ snapshot: grab the frontmost app's text and accessibility context into a new session | macOS first |
| T20 | Sort pull requests by merge readiness ✅ (PR #307): the readiness grouping and the sort menu exist, and "Closest to merging" is done | Pull requests page |
| T21 | Swipe to settle, restore and mark seen are built, on iOS and Android ✅; snooze from the phones is T21a ✅ (PR #338); Live Activities still open | `apps/ios`, `apps/android` |
| T22 | A usage page across every account | is Q11's usage view (done: Settings → Usage) |
