# Mobile app

Status: **iOS-2 implemented** (`apps/ios` + `crates/mobile-link`, 2026-10-28): pairing and live threads over Direct Link; the demo workspace remains for captures. **Halterio account** (§4.10, 2026-11-15): sign-in, the account's computers over the account relay, Cloud computers with no computer online (MC2) · Phase 6 of [IMPLEMENTATION_PLAN.md](../IMPLEMENTATION_PLAN.md) ·
Mockups: [`mockups/mobile/index.html`](mockups/mobile/index.html) ·
Screens: [`mockups/mobile/screens.png`](mockups/mobile/screens.png)

![Mockups](mockups/mobile/screens.png)

A phone app that **controls** agents running on your computers. It doesn't run agents.
It reaches computers in two ways, and a person can use either or both:

- **Paired**, with no account: it speaks the remote-control protocol
  ([remote-control.md](remote-control.md)) to hosts it paired with, and nothing on the
  phone is trusted beyond the scopes a host granted it.
- **Signed in to Halterio** (§4.10): it is one more device of the account, as the web app
  is. It lists the account's computers, reaches each through the account relay, and
  manages the account's Cloud computers.

The product follows T3 Code's remote app: hosts you pair with, threads grouped by
what needs you, steer and approve from the phone. The build is a native SwiftUI app
(decided 2026-10-28), written fresh, with
Rust only where the desktop already has the code: the Direct Link client and the
wallpaper effects (§6).

## 1. Scope

v1:

- **Threads**: every thread on every paired computer in one list, grouped like the
  desktop sidebar (Needs you / Running / Recent).
- **Thread**: streaming transcript, the activity rail, composer (send, queue, steer,
  stop), permission and question panels (`respondInput`).
- **Changes**: read-only diff of the thread's checkout and of its pull request.
- **New thread**: computer, project, checkout, agent, model, effort, access, prompt.
- **Computers**: pairing (QR or code), paired hosts with link state and scopes, revoke
  from the phone side (forget).
- **Notifications**: "needs you", "finished" and "failed", with Allow / Deny on
  permission requests.

Not in v1: terminal, file editing, harness setup, settings changes on the host
(`terminal`, `workspace`, `admin` scopes), voice, Automations editing. Account sign-in
and the account's computers came later (§4.10).

## 2. Principles

1. **The desktop, held in one hand.** Same words (thread, Needs you, worktree,
   access), the same three-line thread row, the same status colors. Someone who knows
   the sidebar knows the app.
2. **What needs you comes first.** The first screen answers "is anything blocked on
   me?". A permission prompt can be answered from the list, the thread, or the lock
   screen without reading the transcript.
3. **The phone asks, the computer acts.** Every action is an RPC the host checks
   against the device's scopes. Buttons the scopes don't allow are hidden, but the
   host enforces them anyway (remote-control §5.3).
4. **Honest connection state.** Every screen shows which computer a thread lives on
   and whether it is reachable. Nothing pretends to be sent while the host is offline.

## 3. Navigation

```
Tab bar (floating glass)                         + (new thread)
├─ Threads ─────────► Thread ──► Changes (sheet)
│                              └► Model / access pickers (sheets)
├─ Computers ───────► Computer detail (scopes, projects, forget)
│                   └► Pair: scan ─► (code entry) ─► approval wait ─► done
└─ Settings ────────► Appearance
   (Halterio account at the top, About at the bottom)
New thread (full-screen canvas, from + or a computer's project)
```

- Three tabs (Sessions, Computers, Settings) plus a round **+** beside the tab bar,
  which opens New thread from anywhere (a light round button, like the desktop's send
  button).
- The Threads badge counts Needs you.
- Deep links: `halterio://thread/<hostId>/<chatId>` from notifications;
  `halterio://pair?...` (the remote-control §4.1 offer) opens the pairing flow.
- iPad (iOS-6, done 2026-11-30) and unfolded phones: a split view, list on the left
  and thread on the right, like the desktop sidebar. See §3.1 (iPad) and §3.2 (Android).

| Screen | Presentation |
| --- | --- |
| Threads, Computers, Settings | tab roots, one `NavigationStack` each (wallpaper header) |
| Thread | push |
| Changes | sheet, detents medium / large |
| New thread | `fullScreenCover` |
| Pair (scan, code, wait) | `fullScreenCover` with its own stack |
| Computer detail, Appearance | push |

### 3.1 iPad

The iPhone stays portrait. An iPad turns every way and resizes in Split View, Stage
Manager and iPadOS 26 windows.

- **Two columns** when the window is at a regular width and at least 700 points wide
  (`SplitLayout.isSplit`); narrower (an iPad's narrow Split View, Slide Over, a small
  window) it is the iPhone's layout, unchanged.
- **Sidebar**: the current tab's root (Sessions, Computers or Settings, wallpaper hero
  and all) about a third of the window wide (320–400 points), with the floating tab
  bar and **+** under it. What the detail column shows is marked in it: an outline on
  the open session or computer, a fill on the open settings page.
- **Detail column**: what the list opened (a session, a computer, a settings page) is
  its root, with no Back but a sidebar switch (⌃⌘S) that hides the list to read; what
  that screen opens (a pull request, a side chat) pushes over it with Back. Picking
  another row in the list replaces it (`SplitLayout.push`). Nothing open: a note on a
  quiet wallpaper, with New session (or Pair a computer).
- **One navigation state**: both layouts read `AppModel.paths`. The phone's stack is
  tab root + path; the split's detail column is the path's first route with the rest
  pushed over it. So a resize across the line keeps the open session and whatever is
  over it, and the composer's draft lives in `AppModel.drafts` (dropped when the
  session is closed, as before).
- **Wide content**: transcript, composer and settings-style pages stop at 760 points,
  centred; New session's composer at 680. Changes is a page-sized sheet; the model
  picker a popover from its chip; other sheets are form sheets. Sheets that on a phone
  have only the drag indicator get a ✕ on an iPad.
- **Window controls**: iPadOS 26 puts a window's controls in its top-leading corner,
  over the app. The custom headers move their leading buttons clear of them
  (`containerCornerInsets`).
- **Hardware keyboard**: ⌘N New session (the **+**; it leaves an open one be), ⌘1–3
  the tabs, ⌃⌘S the sidebar (`SplitLayoutTests` types them). Close, Cancel and Done in
  sheets and New session carry Esc (`.cancelAction`), but in the simulator Esc reached
  none of them, with or without a focused field: not working yet. Not done: ⌘Return to
  send (the composer's multi-line field takes the key before `onKeyPress` sees it, and
  the send control is a tap-and-long-press view, not a Button that could carry the
  shortcut). Shortcuts sit on visible
  controls only: hidden buttons carrying them showed up to VoiceOver and UI tests, and
  the scene's `.commands` left the window frozen at launch (iOS 26.5 simulator).

### 3.2 Tablets and unfolded phones (Android)

The same shape as the iPad's (§3.1), in Android's units and window classes.

- **Orientation.** Phones (a display whose short side is under 600 dp, a folded phone
  included) stay portrait. Tablets and unfolded phones turn freely, resize, and run in
  split screen and freeform windows. Rotating, resizing and folding don't recreate the
  activity, so the open session, its draft and the list's scroll stay put.
- **Split view** from a window 680 dp wide (a tablet either way up, an unfolded phone
  held sideways, a tablet's wider half of split screen). The tab's root is a sidebar
  (a third of the window, 320–400 dp) with the same floating tab bar and **+** at its
  foot; the pane beside it holds that tab's stack. A row picked in the sidebar replaces
  the pane's stack (the open session's row is marked); what's opened inside the pane
  (a pull request, a side chat) is pushed onto it and keeps Back. The pane's first
  screen has no back button. With nothing open the pane shows the wallpaper and
  "No session open" with **New session**; Computers and Settings say what to pick.
  New session and pairing cover the pane, not the sidebar. Narrower windows get the
  phone's layout unchanged.
- **Wide content.** A session's text and composer stop at 760 dp, centred, while the
  list still scrolls edge to edge; settings and a computer's page stop at 680 dp, a pull
  request at 796 dp; New session's composer at 680 dp, with the wallpaper over the whole
  pane. Sheets keep Material's 640 dp cap and dialogs their own.
- **Keyboard.** Ctrl+N opens New session from anywhere; Ctrl+Enter sends from either
  composer (Enter stays a new line).
- Code: `app/Adaptive.kt` (the numbers and rules, unit-tested in `AdaptiveTests`),
  `screens/RootView.kt` (the split), `screens/SplitView.kt` (the empty pane).

## 4. Screens

### 4.1 Threads (mockup 1)

- The wallpaper header (§5.2) sits behind the title and the first rows. Rows over
  it are frosted panels; rows below it are flat on the canvas, like the desktop
  sidebar.

- Header: computer filter pill (**All computers** / one host, with its link dot),
  search, view options (group by attention, project, or computer; mirrors the sidebar's
  View → Organize).
- Each search word can match a different part of a title, project, branch or pull
  request number. Matching shelves open for the search and return to their previous
  state when cleared. Clear keeps the keyboard ready. **Show all sessions** clears
  the search and computer filter. A list without saved sessions distinguishes a
  first connection, an offline computer and a genuinely empty inbox.
- Groups: **Needs you** (`AwaitingInput`, `Errored`, unseen finished turns), **Running**
  (`Working`), **Recent**. The grouping and the held-open-row rule are the desktop's
  (`halterio_proto::view::attention_group`, sidebar spec §3.6).
- A session row normally uses three lines, as on the desktop (sidebar spec §3.5).
  1. Project chip, project name, computer and status. A single-computer list
     omits the host, but a relayed session still shows its Cloud computer or
     WSL distribution. At large text sizes or in a narrow split column, the
     computer, status or side-chat count can use the next line.
  2. title, 16.5/500, one line.
  3. branch (mono), `+adds −dels`, provider mark. Running rows show the latest
     activity instead ("Editing src/theme/toggle.tsx…", "$ cargo test").
- Needs you rows are cards. A pending **permission** request adds an inline strip with
  the command and **Deny / Open / Allow**. If the prompt would be clipped, the strip
  offers **Open to review**. Questions and plans also open in the thread.
  When labels need more room, the actions stack in the same order.
- Swipe: right = mark seen, left = archive (the `Mutate` operations the `drive` scope
  allows).
- Snooze (T21, [inbox.md](inbox.md) T1): the desktop's presets (In 1 hour, This evening,
  Tomorrow, Next week; no custom time). iOS: the left swipe's second button, **Snooze**,
  opens a sheet of them, and the long-press menu has them as a submenu. Android's swipe has
  one action a side, so **Snooze** is in the long-press menu and opens the same sheet. A
  snoozed session leaves the list (and the Needs you count) for a **Snoozed** shelf above
  Settled, closed by default, soonest first, each row saying when it comes back; its swipe
  and menu say **Wake**. It comes back on its own when the snooze ends, near the top, or
  sooner if it asks a question. The phone reads the account's `snooze:` rows from
  `WatchSidebarPreferences` and writes `Mutate {op: setChatSnooze}` (`drive`), so the
  desktop and the phone hide the same sessions. The rules and presets are
  `crates/mobile-link/src/snooze.rs`; the apps resolve the presets in their own time zone.
- Pull to refresh reconnects every host.

### 4.1a The Hive (H5)

The phones show the Hive the way the desktop does ([hive.md](hive.md) §4, §6). Making,
editing or removing a bug stays on the desktop and the web app.

- **Where the bugs come from.** Each computer's `WatchSidebarPreferences` stream (its
  `hive` rows); the remote policy lets a paired phone read it (`Remote(Observe)`). Signed in,
  every computer of the account publishes the same list; paired with computers that keep
  their own registries, the phone merges them, a session's later row winning
  (`merge_hive_bugs`). A bug is listed when the phone knows its session as a live top-level
  one; settled, it is in the Settled shelf like any session.
- **The section.** "Hive" above the attention groups on the Sessions tab, under the same
  computer filter and search: each bug's face (with the status dot, the crew's need first),
  its name, its age and one line, then up to four of its crew and "N more". Bugs leave the
  attention groups; the tab's Needs you count still counts them. A bug opens its session;
  a crew row opens that session on top of its bug (Back lands on the bug); "N more" opens
  the bug with its Overview. Tap the Hive heading to collapse the section.
  Searching temporarily reveals matches across all live conversations and crew
  (`hive_search_rows`), keeping the lead for context even when it didn't match.
  At accessibility text sizes the status goes below the title.
- **One rule for the words.** The line ("1 needs you · 3 running", "2 in the crew", or alone
  Running / Needs you / Failed / Done / its last message / "No messages yet"), the face's
  status, the crew's order and the crew rows' words are `crates/mobile-link`'s `hive_rows`,
  ported from the desktop's `bug_line_with`, `bug_status_with`, `child_chat_rows` and
  `needs.rs`. The digest's "Needs you" lines (`SidebarPreferencesState.hiveNeeds`, H3b) count
  with the crew's, a line that names a crew session standing for it, and a bug that waits on
  the person itself says "Answer its question". Such a bug counts in the tab's Needs you.
- **Faces.** `hive_face` gives the nine 9 × 9 matrices from `halterio_proto::hive::face_rows`
  (the desktop's own table) with their tones on dark and on light as ARGB; each app draws
  the dots natively (SwiftUI `Canvas`, Compose `Canvas`). The apps are dark only, so they
  wear the dark tones.
- **The kickoff.** The message Halterio sends a new bug maps to a hidden transcript entry
  (`is_hive_kickoff`), never a bubble, never a row title. While it is all there is (or,
  before the transcript arrives, while the row's preview is the kickoff) the session shows
  the face, the name and "Setting up <name>…"; a bug nobody has written to shows "Tell it
  what it’s for…". The phones have no notifications yet (§4.9), so there is nothing else
  to hide it from.
- **The Overview** is a sheet over the bug's session, opened from the face in its header or
  ⋯ → Overview: who it is, Needs you (the digest's lines first, one that names a crew
  session opening it, then the crew that waits or failed), Crew (a long press offers Open, Stop while it runs,
  Settle), and Files from `HiveFiles {chatId, file?}`, read again every 8 s while the sheet
  is up; a file opens whole, drawn as Markdown. The call goes through the connection that
  holds the session; a computer that only relays it sends it on.

**After H6–H17 (2026-11-24, iOS and Android, over the same functions).** The phones
show and answer; they still make and edit nothing of a bug (no New bug, templates, editing
RULES.md or CREW.md, playbooks, pull request news or upkeep switches, New conversation).

- **Row.** A paused bug's line ends "Paused · 3 waiting" (H11). A bug whose computer the
  phone can't reach says so instead of its stale part: "Studio is offline · 1 report
  waits", "Asleep on the Cloud computer" (`hive_away_line`). Its other conversations (H13)
  sit under it with a chat glyph, above its crew (three, the rest in "N more"), and leave
  the Sessions list; their crew is its crew. A long press offers Overview and Pause/Resume
  (`Mutate setHivePaused`; the row changes only when the computer's row does, and a
  failure shows "Couldn’t pause the bug. …"). It goes to a computer that relays the bug's
  session when one does (that one keeps the account's row and tells the bug's host first);
  to the bug's own host only when nothing else lists it, and then the account's row
  doesn't learn the pause (hive.md §8).
- **Overview.** Under the name: what it is for (H6), its kind and crew, "Lives on Studio ·
  crew there too" (`hive_host_line`) and, while away, what a message does meanwhile. Then
  a paused card with Resume; Needs you, where a line's answers (H10) are buttons: a tap
  sends `QueueMessage {chatId, text: hive_answer_message(..), holdForTurnEnd: true}` once,
  the choice stays filled with "Sent: …" until the lead takes the line out, or lists it
  again after the turn that had the answer (the desktop's rule, `hive_prune_answers`: the
  row's `needsAt`, and the reply's queue row seen in the bug's transcript while it is the
  open session), and the buttons wait
  ("Answer its question first") while the bug itself asks; a line another conversation
  listed opens that conversation. Then Conversations, Crew (a crew row a conversation
  started says "· in “…”"), Done (settled crew with their report's first line and pull
  request, five then "Show N more", `hive_done`), Schedule (`ListAutomations` on the bug's
  computer, never waking an asleep Cloud computer, `hive_schedule`; a paused bug's timers
  say "Skips while paused · last: …" as on the desktop; a switch only with the
  `admin` scope, else "On"), and Hive’s mind (playbooks named and read without their front
  matter, a tidied NOTES.md saying "Tidied today · 18 KB → 7 KB").
- **Transcript.** A hand-off (H16) reads "From <title>" over its body, and rows preview it
  so. A bug's proposal of a bug (§7) is a card asked for with `knownParts: ["hiveProposal"]`:
  "Scout proposes a new bug", the name, purpose and "Works in …", and "Make it on a computer
  or on the web".
- **Not on the phones.** No ringing for a digest: that needs push credentials and an edge
  deploy.

Code: `crates/mobile-link/src/hive.rs`, `hive_done.rs`, `hive_files.rs`, `hive_place.rs`,
`hive_proposal.rs`, `hive_schedule.rs`, `hive_words.rs`; iOS `Model/Hive.swift`,
`Model/HiveActions.swift`, `Design/HiveFace.swift`, `Screens/Threads/HiveSection.swift`,
`Screens/Thread/HiveOverview.swift`, `Screens/Thread/HiveProposalCard.swift`; Android
`model/Hive.kt`, `model/HiveActions.kt`, `screens/HiveViews.kt`, `screens/HiveProposalCard.kt`;
the computer a row switch goes to is `crates/mobile-link/src/hive_route.rs` (`hive_row_holder`), for both. Demo screens `hiveBug`, `hiveSettingUp`,
`hiveOverview`, `hivePaused`, `hiveAway`, `hiveProposal` (and the Sessions tab itself).

### 4.2 Thread (mockup 3)

- Header: back, title, `project · branch · computer` in mono, the diff pill
  (`+100 −8`) that opens Changes, and a ⋯ menu (rename, archive, copy link, open on
  the computer).
- Transcript: user messages as right-aligned bubbles (22pt corners),
  assistant text at 16/1.5, code in Geist Mono. Tool calls fold
  into the desktop's activity rail: one quiet line per group ("Read 4 files ·
  searched 2"), edits with their line counts, failed tools in `status.error`. Tapping a
  line expands it (command output, the edit's hunk).
- Streaming: new text fades in (the veil). The view follows the tail only after a
  send, a jump, or when the reader is already at the bottom.
- The **pending request card** sits above the composer.
  - A permission shows the full prompt, **Deny** and **Allow**. **Allow for session**
    appears only when the agent offers that exact scope. A yes/no poll keeps its
    own labels. Codex's yes/no approval headers identify permission requests.
    Custom scopes keep the agent's wording.
  - A simple question offers its choices and **Write an answer**. A plan preview,
    a description, multiple questions or selections, or an editable document gets
    **Review and answer**. The sheet shows one question at a time with the preview,
    **Back**, **Next** and **Submit**. A written answer overrides the selections
    for that question. Clearing it restores the selections. Multiline documents
    preserve whitespace and can be intentionally empty.
  - An answer is independent of the chat draft. Submit sends all the question IDs
    and labels in one `respondInput` for the displayed request. The card stays
    while the command is in flight. Offline, the person can still review a plan.
    A failed send keeps the answers for a retry. Keep the written answer in
    view when the keyboard or a failure message takes space from the page.
    A newer request supersedes the old one, including when a response to the
    old one is still in flight.
- **Composer**: glass capsule. `+` (photo, file from Files, paste), model chip
  (provider mark, model, effort), access chip, then:
  - idle: **Send**.
  - running: **Stop** (■) and **Send**. Send queues the message. Long-press Send
    for **Steer now**. The queue shows above the composer as removable chips.
  - At larger text sizes or narrow widths the model and access controls can move
    above the action buttons. The microphone stays next to Send. In New session
    the project and computer menus wrap as a group, as do the branch and destination.
    Long questions and permission cards scroll independently above the reply field.
- Offline host: the composer is replaced by "Studio is offline · last seen 2 h ago ·
  Retry". The transcript stays readable from the cache.

- **Continued sessions** ([design](continue-on-another-computer.md)): the
  header of a session continued on this computer from another starts with "Continued from
  {computer}", and on both sides the ⋯ menu opens the session at the other end, while the
  phone has it. Continuing starts on the desktop.

#### Composer: files, slash commands, model picker

Both phones, the same feature for feature; the web app (`apps/web`) is the reference and
nothing on the wire is new. Pure rules live outside the views (iOS `Model/Composer/`,
tested in `ComposerTests`; Android the same names in `model/`).

- **Model picker.** The model chip (provider mark, model, effort, a small ⚡ when fast
  mode is on) opens a sheet laid out like the desktop panel (`crates/ui/src/pickers/`):
  a rail of ★ Favorites then one mark per enabled, installed agent (plus the session's
  own), the viewed tab with the amber bar; search and model rows (star, a check on the
  pick, the description when two labels repeat) with the stars first; "Reasoning" with
  the model's ladder (else the agent's, else an effort-like option) as chips, Default
  marked; other options as rows ("Context window 200K ›"); and pinned at the bottom
  `Standard | ⚡ Fast` and the on/off options as mono tags (`ultracode` dashed when off,
  `<ultracode/>` on amber when on). The rail only changes what is listed; picking a model
  of another agent resets effort and options to that model's defaults. Favorites are per
  phone (`halterio.model.favorites`, `[{harness, model}]`). The catalog is per computer
  (`ListHarnesses` + `ListModels`, with relayed WSL distros' and Cloud computers' merged
  in). `createChat` configs and every `run` carry `modelOptions`: the phone's pick, else
  the session's own, so fast mode, ultracode and the context window survive a phone send.
  An old `reasoning: "ultracode"` shows as X-High with the switch on.
- **Files and photos.** `+` opens Photos, Camera (when the phone has one), Files and
  Slash command. Picked files sit in a strip above the text (thumbnails, file chips with
  size, a remove ×); 12 per message, 32 MB each ("Couldn’t attach … because it’s larger
  than 32 MB."); HEIC/HEIF photos become JPEG, PNG/JPEG/GIF/WebP stay; nameless photos
  are `image-1.jpg`. Sending uploads each file to the device that runs the session
  (`UploadChunk` in 510 000-byte chunks, three in flight, three tries on a connection
  error, then `UploadCommit`; `targetDeviceId` for a relayed device), then sends the
  prompt with the desktop's trailer (`Attached images (local files — open them to
  view):` and `- <path>` lines) and `request.attachments`. While a turn runs the message
  is queued with them (`QueueMessage {attachments}`) when the computer has
  `message-queue-attachments-v1`, else the phone says it can't queue files there yet;
  long-press steer is off while files are attached. A failure keeps the draft and the
  files. New session: `createChat`, upload, then the first `run`. In the transcript a
  message's trailer becomes chips; images load through `ReadAttachmentChunk` and open
  full screen.
- **Slash commands.** While the draft starts with `/` and its first word has no space
  yet, a list above the composer offers `ListCommands` plus the skills that have a
  command (`ListSkills`), filtered by what is typed, at most five rows tall; a tap puts
  `/name ` in. Params: `{harness, chatId, targetDeviceId?}` in a session, `{harness,
  spaceId}` on New session (the engine reads `chatId`/`spaceId`/`path`, not `cwd`).
  Cached per computer, agent and place while the app runs; an offline computer or a
  failed call shows nothing. The command is sent as plain prompt text, queued like any
  message while a turn runs.

### 4.3 Changes (mockup 4)

- Sheet with a segmented control: **Uncommitted** (`GetCheckoutDiff`) and **Pull
  request #n** (`GetChangeRequest*`), the second only when a PR is linked.
- File list with counts. Files open as unified diffs, wrapped by default with a
  toggle to scroll sideways. Large files and lockfiles start collapsed.
- A file's row leads with its name: the folder is faint and gives way first, a **New**,
  **Deleted** or **Renamed** tag follows the name, and a count of zero is left out. The
  header draws the share of additions as a slim bar beside the totals.
- A line shows its number, a `+` or `−` (nothing for an unchanged line) and its code. In
  a removed line and the added line that replaced it, the words that changed sit on a
  stronger tint (the desktop's rule, `crates/ui/src/changes/emphasis.rs`; lines that
  share less than half their words are left plain). A hunk header shows its range
  faint and what git names for it clearer.
- PR mode adds checks, review state and comments (read-only in v1;
  `PostChangeRequestComment` later).
- Actions: **Ask for changes** (focuses the composer, quoting the file and lines you
  long-pressed) and **Commit & open PR** (sends the agent a fixed prompt). The phone
  never writes to the checkout itself; that would need the `workspace` scope.

### 4.3a Pull request

Modeled on T3 Code's PR screen, fed by `GetChangeRequest` (`ChangeRequestDetail`) on
the computer that owns the checkout:

- Header `#54 · owner/repo` and ⋯ (Open on GitHub, Copy link, Refresh). Then the
  state (Open, Draft, Merged, Closed), exact `+adds −dels`, file count, title, author
  and "Updated …", and `base ← head`.
- **Overview**: a card with CI (`ChangeRequestCi`, expandable to every check, each
  linking to its run), reviews (decision plus latest reviewer), branch (mergeability),
  and a split **Squash and merge** button (merge commit and rebase in its menu).
  Below it, the description rendered as markdown.
- **Activity**: comments, reviews and inline review comments (`path:line`) in time
  order, with a comment box that posts through `PostChangeRequestComment`.
- Bottom bar: ✨ hands the PR to an agent (Review, Address feedback, Fix failing
  checks, Resolve conflicts, offered per the desktop's assessment), **Continue
  thread** (the thread linked to the PR, or "Review in a thread"), and the changed
  files.
- **Nothing on the phone calls GitHub.** Merging and every ✨ action stage the
  desktop's handoff prompt (`pull_request_handoff.rs`, ported in
  `PullRequestHandoff.swift`) in an editable sheet, then send it to the linked
  thread or a new one; the agent runs `gh` on the computer. Merge refuses `--admin`
  and re-checks the PR first.
- When the computer is offline the screen shows the last copy it fetched, with its
  age.

Entry points: the PR pill in a thread's header and the Changes sheet.

### 4.4 Settings tab

The third tab, with a gear. A list, top to bottom:

- **Halterio account** (§4.10): sign in, or the account, workspace, Sign out and Delete account,
  which opens `halterio.com/delete-account` (account-deletion.md).
- A row per settings page, each pushing its page: **Appearance** (§4.8) for now.
  Notifications and Voice go between the account and Appearance, in that order.
- **Security** (§4.4a): the optional lock and how soon it locks again.
- **About**: the version, and where the data comes from (demo workspace, paired
  computers, or the account and paired computers).

There was a Review tab here until 2026-11-26, mirroring the desktop's Code review page
(sessions with uncommitted changes or an open pull request). The desktop removed that
page (PR #389), and the phones followed; a session's Changes and its PR pill stay.

### 4.4a App lock

Optional, off by default, on both phones (2026-11-26; `apps/ios/Halterio/Lock/`,
`apps/android/…/lock/`). Settings → **Security**:

- **Require Face ID** (Touch ID, Optic ID, or "Require passcode" with no biometrics
  enrolled; from `LAContext.biometryType`) on iOS; **Require fingerprint**, **Require face
  unlock**, **Require fingerprint or face unlock**, or **Require screen lock** on Android
  (from the phone's sensors and what is enrolled). Turning it on *and* off each takes a
  check first, so nobody turns it on with their own face, or off without the owner's. A
  phone without a passcode or screen lock shows the switch off and disabled with "Set a
  passcode on this iPhone to use this." / "Set a screen lock on this phone to use this."
- **Lock again**: Immediately, After 1 minute (the default), After 15 minutes.

When on, a lock screen (the wallpaper, the mark, "Halterio is locked", **Unlock**) covers
the app at launch and when it comes back after being away for the grace period or
longer. It asks by itself once when it comes up in front; after a cancel it waits for
Unlock. The rules are `AppLockState` (the same in both apps, unit-tested): time is a
clock that counts through sleep and can't be set back (`CLOCK_MONOTONIC`,
`elapsedRealtime`), a clock that went backwards locks, and the prompt's own trips out of
the app (Android's credential screen) don't count as leaving.

- **What unlocks**: biometrics with the device passcode / PIN, pattern or password as the
  fallback (iOS `LAPolicy.deviceOwnerAuthentication`; Android `BiometricPrompt` with
  `BIOMETRIC_STRONG | DEVICE_CREDENTIAL`, `BIOMETRIC_WEAK | DEVICE_CREDENTIAL` on
  Android 9–10, which can't combine strong with the credential). Biometrics that were
  removed fall back to the passcode; a phone whose passcode was removed stays locked and
  says to set one. Nothing ever unlocks without a check.
- **Changed biometrics**: when the enrolled faces or fingers changed since the last
  unlock, the next unlock takes the passcode alone. iOS compares
  `LAContext.domainState.biometry.stateHash` and asks through
  `evaluateAccessControl(.devicePasscode)`; Android keeps an unused Keystore key that
  requires a strong biometric and is invalidated on enrollment
  (`setInvalidatedByBiometricEnrollment`), and asks for `DEVICE_CREDENTIAL` alone
  (Android 11+; older ones ask as usual).
- **Nothing renders behind it**: iOS draws the lock in a window of its own above the app's
  (so it also covers sheets and alerts) and hides the app's window while locked; the views
  stay alive, so drafts and open screens come back. Android doesn't compose the app at all
  while locked (its dialogs are windows of their own); its saveable state, drafts
  included, is kept for the unlock.
- **The app switcher**: iOS shows the cover whenever the scene isn't active (except for
  the prompt's own sheet), so the snapshot is the cover. Android covers the app while it is
  paused (recent apps shows the live app while it's open, before any snapshot; measured on
  Android 15) and turns the recents screenshot off (`setRecentsScreenshotEnabled(false)`,
  Android 13+). Not `FLAG_SECURE`: that would also black out the person's own screenshots
  and screen recordings, and the debug captures.
- **Links wait**: `halterio://thread/…`, `halterio://pair…` and notification taps that
  arrive while locked are held and applied in order after the unlock. A sign-in coming
  back from the browser (Android) finishes anyway: it shows nothing until the unlock.
- **Notification actions**: Allow / Deny need the phone unlocked (iOS
  `.authenticationRequired`, Android `setAuthenticationRequired`, §4.9). Android 11 and
  older can't require that, so with the lock on a permission request offers Open, which
  goes through the lock.
- **A UI gate, not a disconnect**: links, notifications and the Live Activity keep
  running while locked.

Not done: protecting the stored secrets themselves with biometrics. The account's refresh
token and the Direct Link identity key are read without UI by the background paths: an
Allow / Deny that wakes the app, the reconnect after the app returns, and the refresh that
replaces the single-use refresh token. A Keychain item with `.userPresence` (or a
Keystore key with `setUserAuthenticationRequired`, even with a validity window) can't be
read there once the window passed, so those paths would fail, and a rotated refresh token
that can't be written back signs the phone out. A Keystore key bound to biometric
enrollment would also lose every pairing when a finger is added. Doing it properly needs
the secrets split (a background-readable key for the link, the refresh token behind the
lock with the access token cached) and is left for later.

Against a stolen phone: the lock keeps someone holding an unlocked phone out of the app's
screens; it doesn't encrypt what the app stores (that is the Keychain's and Keystore's
"this device only" protection), and the phone keeps its pairings and sign-in until they're
revoked from a computer or the account.

### 4.5 New thread (mockup 2)

The desktop's new-session canvas, full screen (a modal from **+**):

- The wallpaper hero over 72% of the screen, with the soft cutout behind the composer
  (§5.2). Without a background image the canvas is plain matte.
- Above the composer, right-aligned: **project** and **computer**. The computer is a
  menu (online computers first); the project opens its own screen (§4.5b).
- The composer pill: "Describe a task for your agent…" ("Reply to {agent}…" in a
  session), attach, the model button (provider mark, model, effort; opens a sheet with
  harness chips from `ListHarnesses`, then `ListModels`), and the round send button.
- Below it: **branch** and **checkout** (Current checkout / New worktree), as on the
  desktop. Access mode is a pill in the top bar.
- With the keyboard up, the composer rides above it and the hero stays put.
- `@` files and `/` commands are completed by the host. Dictation: §4.11.
- Send: `Mutate createChat` with the first message. Every choice defaults to what was
  used last on that computer.

### 4.5b Project, and adding one

A project list outgrows a menu (a Cloud computer lists the account's repositories too),
and a menu has no room to add one. So the project is picked on a **picker screen**: a
page that covers the phone, and a centered dialog on a tablet. The model picker is
presented the same way. One rule for both apps: under 600 pt/dp wide it is a full
screen, from there up a dialog (iOS: a large-detent sheet with form sizing; Android:
`PickerScreen`).

**Project** (from New session's project button):

- Header: close, **Project**, "On {computer}", and **+** (Add project).
- The computers as chips, so the computer can change without leaving the screen.
- Search, then **No project** ("Runs in the computer’s home folder"), then the
  computer's projects, each with where it is (`~/code/web-app`; a Windows folder as
  `D:\GitSources\alba`, never as its name). A Windows computer's WSL distros follow as
  sections of their own.
- On a Cloud computer, signed in: **GitHub**, the account's repositories no project
  covers ("cloned when the session starts"), as before.
- Last row: **Add a project** ("A folder on the computer, or a clone").

**Add project** (also on a computer's page, under Projects):

- **Where**, when the computer relays WSL distros: the computer itself or a distro.
- **Folder**: browse the computer's folders (`ListFolders`, `ListDrives`; hidden
  folders are left out by the host). Chips for Home and the drives, a filter, an **Up**
  row, repositories marked **Git repository**. The button at the bottom adds the folder
  that is open: **Add “name”**, or **Use “name”** when it is a project already.
- **Git address**: `owner/name`, a GitHub link, or any `https`/`ssh` address, cloned
  into a folder picked the same way (`CloneRepo`), then added.
- **GitHub** (signed in): the account's repositories, which fill the address.
- Adding is `Mutate createSpace`; the screen waits until the project is listed, then
  closes on it selected.
- Adding a project needs **Workspace** and a connection to the computer. On a
  personal computer, allow Workspace when pairing or in Settings → Remote access.
  Signing in alone doesn't grant it. The phone uses the computer's reported
  permissions. On an older version it can check by asking for the home folder.
  If blocked, the rows dim under an explanation ("Studio is offline. Projects are added while
  it’s connected.", "This device isn’t allowed to change projects on Air. Turn on
  Workspace for it there: Settings → Remote access.").

### 4.5a Cloud (mobile Cloud, MC1)

The desktop's Run on → Cloud, through a computer that relays its Cloud computers
(remote-control.md §5.3a). The computer is signed in and does the Cloud work. It
checks the phone's `cloud` scope on both routes. A signed-in phone has that scope
by default over the account relay.

**Only signed in to Halterio** (§4.10, since 2026-11-16). Cloud is the account's. A phone
that only paired shows the computers it paired with and nothing of Cloud, whatever the
pairing was granted: no Cloud section, no Run on → Cloud, no sessions of a computer's
Cloud computers (a Windows host's WSL distros stay), and it asks no computer about Cloud.
Signing in brings all of it at once, and signing out takes it away.

- **New session.** The checkout row reads **Current checkout / New worktree / Cloud**.
  Cloud is offered for the computer picked above; with several Cloud computers a
  **Cloud computer** menu follows (by name, state beside it). The default is the
  desktop's (HC11): `ResolveCloudComputer {wake: false, repo}` on the computer, the
  least busy one (online first, then the one with the repository, fewest running,
  used last); the shared rule is `halterio_proto::cloud_chats::pick_computer`, also
  exported by `mobile-link` (`pick_cloud_computer`) for the demo and for a host
  that can't answer. The agent and model list are the Cloud computer's own
  (`ListHarnesses` / `ListModels` with its `targetDeviceId`).
- **Send.** `Mutate createChat {cloud: true, chatId, spaceId?, deviceId?, config,
  branch}` on the computer, which places the session (clone, fetch, worktree) and
  answers with its placement; then the first `run` goes to the Cloud computer
  (`targetDeviceId`) in the placement's worktree, as the desktop composer does. An
  asleep computer is started by the computer and the session reads **Starting {Cloud
  computer}…** until its row arrives.
- **When Cloud can't be offered** the row stays, disabled, with one line under it
  (`mobile-link::cloud_refusal` classifies the computer's answer):
  - the phone lacks `cloud`: "Allow Cloud for this phone on {computer}: Settings →
    Remote access → {phone} → Cloud." Re-pairing is not needed: scopes are editable
    there.
  - the computer is older: "Update Halterio on {computer} to start Cloud sessions from
    this phone."
  - the computer isn't signed in to Halterio: "Sign in to Halterio on {computer} to use
    Cloud."
  - no Cloud computer on the account: "Add a Cloud computer on {computer}: Settings →
    Cloud."
  - no paired computer online: "Cloud starts through one of your computers. Open
    Halterio on one that’s signed in." (Cloud with no computer online is a later
    phase.)
- **Sessions on a Cloud computer** are ordinary rows: the host lists them (the
  Cloud computer's own rows, relayed), and transcript, send, steer, queue, stop,
  questions, Changes and the pull request go through the computer by `chatId`. The
  row and the thread header say **on {Cloud computer}**. While the Cloud computer
  starts (its state is `starting`, or a write is waking it) the row's activity is
  **Starting {Cloud computer}…**.
- **A start the computer refuses** marks the row failed with one line
  (`mobile-link::cloud_start_failure`): a refusal the phone knows gets its line from the
  list above; the host's own sentences that say what to do (agent not signed in on the
  Cloud computer, still starting, GitHub access, no repository) are kept; anything else
  reads "Couldn’t start the Cloud session. Try again in a moment.", with the raw error
  kept out of the UI.
- **Granting or removing `cloud`** on the computer closes the phone's connection; it
  reconnects into the view it now has, so Cloud sessions appear (or go) at once.
- **The account's own Cloud list**, adding one, and reaching a Cloud computer with no
  other computer online are §4.10.

### 4.6 Computers (mockup 5)

- Same wallpaper header as Threads; every tab root shares it, so switching tabs never
  changes the backdrop.

- One card per paired host: name, platform icon, link state (**Connected** /
  **Connecting** / **Offline · seen 2 h ago**), path (**LAN**, **Tailnet**, later
  **Relay**) and round-trip time, counts (running, needs you, failed), granted scopes.
  The state is one line: in a narrow column the round-trip time goes first, then the
  path, instead of wrapping. Round-trip times from a second up read in seconds
  ("1.5 s"). A WSL distro's row hangs from its computer's card on a short line.
- **Pair a computer** opens the scanner.
- Detail page: addresses tried, host fingerprint (four words), scopes, projects
  with **Add project** (§4.5b),
  **Forget this computer** (deletes the key from the Keychain; the host still lists the
  device until it is revoked there, and the page says so).
- **Signed out** that is all, with a dashed **Sign in to Halterio** card under **Pair a
  computer**. No Cloud.
- **Signed in to Halterio** (§4.10) the list also holds the account's other computers,
  and a **Cloud computers** section follows, from Halterio itself: name, size, state in
  the desktop's words (**Running**, **Stopped**, **Starting…**, **Stopping…**,
  **Updating Halterio…**, **Needs attention**; `mobile-link::cloud_computer_status`),
  **Start** / **Stop**, and **Add a Cloud computer**. The list refreshes every few
  seconds while one is busy.

### 4.7 Pairing (mockup 7)

1. **Scan**: the camera with an accent viewfinder, and a line saying where the QR is
   (Settings → Remote access → Start pairing, or `halterio remote pair`). **Enter code
   instead** opens a 12-character field (`XXXX-XXXX-XXXX`) plus host:port when mDNS
   can't find the host.
2. **Approve on <host>**: the four-word host fingerprint, large, and the requested
   scopes (observe, drive, review). On the typed-code path the copy asks the person
   to compare the words, which `ApprovePairing` requires (R-12).
3. Outcome: **approved** goes to the computer's threads; **rejected** and **expired**
   explain and offer Try again.

### 4.8 Appearance (mockup 6)

Settings → Appearance mirrors the desktop's Appearance page:

- **Theme** (Halterio Dark / Light first; more built-ins later) and **Glass**
  (Theme default / Frosted / Opaque, the desktop's `SurfacePreference`).
- **Background**: a live preview with the composer outline, **Adjust** (drag to pan,
  pinch to zoom; stored as the desktop's `NewThreadBackgroundAdjustment`: `focalX`,
  `focalY`, `zoom` 1–4), and the effect row: **None, Dither, ASCII, Halftone,
  Scanlines** with thumbnails.
- **Choose from Photos**, **Remove background**.
- **Tint glass from image**: the desktop's `wallpaperThemeColors`, using the same
  color extraction (`settings/wallpaper_colors.rs`).
- **Use <computer>'s background** (optional): show the image and effect a paired
  computer uses. Needs a new `observe`-scope read (`GetAppearance`, returning the
  setting plus the image bytes). Off by default.

### 4.10 Halterio account

The phone the way the web app works ([web-app.md](web-app.md)): sign in, and it is a
device of the account. Pairing stays as it was and needs no account; a person can do
either or both. Built 2026-11-15 on iOS and Android (`crates/mobile-link/src/account*.rs`,
`apps/ios/Halterio/Account`, `Link/LiveBackend+Account.swift`).

**Sign-in.** Settings → **Halterio account → Sign in to Halterio**; the same button sits
on the Computers tab, the empty Sessions list and New session when there is no computer.

1. The app makes a state and a PKCE verifier and opens `{edge}/auth/mobile/start?state=…
   &challenge=…` in the system browser sheet (`ASWebAuthenticationSession`; a Custom Tab
   on Android). The edge sends the browser on to WorkOS AuthKit with its own client id, the
   challenge, and `{edge}/auth/cli/callback` as the redirect: the one redirect URI every
   deployment already has registered, so nothing changes in WorkOS and the app knows only
   the edge.
2. WorkOS comes back to that callback. A state that starts with `m.` is a phone's: the
   page goes to `halterio://auth/callback?state=…&code=…` by itself and keeps an **Open
   Halterio** button for a browser that wants a tap.
3. The app checks the state is its own (`sign_in_code`) and exchanges the code with the
   verifier (`POST /auth/exchange {code, codeVerifier}`), which WorkOS checks against the
   challenge. A code another app caught on the way back is worth nothing without the
   verifier, which never left the phone.
4. **Workspace.** One workspace: it is used. Several: a sheet lists them. None: **Create
   your workspace** asks for a name (`POST /auth/orgs`). The tokens are then scoped to it
   (`POST /auth/refresh {refreshToken, organizationId}`).

**Tokens.** The refresh token and the access token are one item in the Keychain (this
device only, never synced) or a Keystore-wrapped file in `noBackupFilesDir`. WorkOS
refresh tokens are single use: `mobile-link` runs one refresh at a time, finishes it even
when its caller stopped waiting, and hands the new pair to the app, which stores it before
it is used (`AccountListener.on_tokens`). When the edge refuses the refresh token itself
the sign-in is over: the app forgets the account and says so. An outage is not that.

**The account's computers.** `Account.computers()` reads the `devices` rows and presence
from the registry room over HTTPS (`GET /registry/{org}/rows`, with a cursor after the
first read). The phone never writes a row and never beats presence, so it does not show up
as a device, like the web app. Listed: computers an engine answers on (not phones, Cloud
session machines, or rows another computer wrote for a device only it reaches), online
first, leaving out ones not seen for 30 days. Online is a presence beat in the last 45 s;
before believing a computer without one is off, the phone asks its relay room
(`GET /device/{id}/status`), at most every 30 s, as the desktop does. The app reads again
every 15 s in the foreground.

**Reaching one.** `Account.connect(deviceId)` dials the account relay
(`/device/{id}/ws?role=client`) with the desktop's own client
(`halterio_rpc::device_room::DeviceLink`) and waits for the engine to answer a probe. It
gives the same `Link` a pairing does, so everything above it is unchanged. A computer
that is both paired and on the account keeps **one** connection: Direct Link first (it is
end to end and usually shorter), the relay when no address answers or the pairing was
revoked. Its card says how: **LAN**, **Tailnet**, or **Halterio account**. Offline account
computers are listed with when they were last seen and are not dialed until they come
online.

**What the phone may do.** A signed-in phone starts with Observe, Drive, Review
and Cloud on a personal computer ([one connection model](one-connection-model.md) §4).
The person at that computer can change access. The route and the permissions appear
separately on the detail page. **Access for this phone** explains each permission
and the computer's last answer. A phone asks on connection and when opening or
refreshing the page (`EngineInfo` with `includeGrantedScopes`, see
[remote control](remote-control.md) §5.3). An empty list means no permissions.

An older computer can omit the list. Label saved permissions **Was allowed** or
**Wasn’t allowed** on a direct pairing. On the account route use **Allowed by
default** or **Off by default**. Individual answers from folder browsing and
the Cloud list take precedence over those estimates. A new connection starts
with a fresh check. Show a read-only sandbox setting and how to change it
when this phone lacks Admin.

**Cloud computers, with no computer in between (MC2).** Signed in, the Cloud section is
the account's own list from Halterio (`GET /cloud/{org}/computers`), not a computer's:

- **Add a Cloud computer** (`POST /cloud/{org}/computers {machine}`), with the size asked
  when the provider offers several; **Start** and **Stop**. With no cloud provider connected
  the section offers **Connect a cloud provider** ("Your cloud provider" below). The edge's own
  sentences point at the desktop's Settings pages, so `mobile-link` words refusals for
  the phone (`account_cloud::refusal_text`).
- **The phone reaches a running one itself.** For a registered Cloud computer,
  `Account.pair_cloud_computer` checks the account directory and resumes Direct
  Link at its public address. Workspace is included so the phone can clone
  repositories. When this phone creates a new computer, the edge supplies the
  first pairing offer (`POST …/computers/{id}/pair`). The creator also gets
  Terminal and Admin. The apps hide Cloud on a Cloud computer, which has no
  computers of its own to offer. The connection is end-to-end encrypted and
  works with no other computer online. Its card stays in the Cloud section and
  opens its page. A session it also gets
  from a computer that relays the same Cloud computer is listed once, as the Cloud
  computer's own.
- **A stopped one** is not dialed. Its sessions' composer says its state and offers
  **Start**.
- **A Cloud computer the account no longer has**, and signing out, delete the phone's
  pairing with it.

**Agent sign-in from the phone.** A Cloud computer's page has an **Agents** group: Claude
Code and Codex, each with who it is signed in as (`ListAgentAccounts`) and **Sign in**.
The sheet starts the sign-in on the computer (`StartAgentLogin`), opens its page in the
browser and finishes it:

- Claude Code: the page shows a code; paste it (`CompleteAgentLogin`). The computer asks
  for `claude auth login`'s paste page, the one a browser on another device can finish.
- Codex: the sheet shows a code to type into the page, and asks the computer until it
  landed (`PollAgentLogin`).

The sign-in happens on the Cloud computer and stays there; only the one-time code passes
through the phone. "Use my Claude plan on every Cloud computer" (`claude setup-token`)
needs a computer to run the CLI and stays on the desktop.

**Your cloud provider.** Cloud computers and sandboxes are made in the person's own account at a
cloud provider ([cloud-providers.md](cloud-providers.md)). The phone reads the providers and the
connected accounts from the edge (`GET /cloud/{org}/providers`) and connects one there: sign in on
the provider's page in the browser, or paste an API key. The key goes to the edge once and is
never kept on the phone. Halterio itself is free, so the apps have no plan, no purchase flow and
no link to one; what a machine costs is on the provider's own billing page.

**Sign out** deletes the stored tokens, spends the refresh token, and removes the account's
computers and the Cloud computer pairings from the phone. Pairings the person made stay.

Not done: sessions of offline computers from the registry (the web app lists them), a
repository cloned onto a Cloud computer from the phone (New session offers the projects
it already has, and no project), revoking the phone's pairing on a Cloud computer short of
deleting the computer (the same gap as the web app's WA8) and push notifications. The
optional app lock is §4.4a.

Testing: `cargo test -p halterio-mobile-link`; `cargo run -p halterio-mobile-link --example
account-live` and `scripts/ios/live-account-smoke.sh` run the relay path against the web
rig (`scripts/web/dev-rig.sh`); `scripts/mobile/live-account-cloud.sh [--ios]` pairs with a
local engine that stands in for a Cloud computer, through a fake edge that has it make
the offer, and runs a session there; `scripts/mobile/fake-account-edge.py` plays the
sign-in (PKCE checked, single-use refresh tokens) for trying it by hand in a simulator.

**Account lock** (P5 of [one-connection-model.md](one-connection-model.md), §6 and §8).
Signed in, the phone reads the lock every 15 s while in front
(`crates/mobile-link/src/account_lock.rs`, `Account/AccountModel+Lock.swift`,
`account/AccountModel.kt`) and Settings shows an **Account lock** group under the account:

- **Off** (every account until the person turns it on): nothing asks. Signing in is enough
  to join, and the group has Turn on.
- **A device wants to join** (this phone approved): "Pixel 9 wants to join your account",
  its kind and 16-digit code, Deny (confirmed: "It can’t ask again") and Approve, signed
  with the phone's signing key. Each new request also raises a local notification (the
  Needs you channel on Android) that opens Settings.
- **This phone waits**: "Approve this phone" with its code, where to approve it, and a
  recovery code field. A computer the account lists as not connected can't show the request
  (off, or signed in and still to be restarted): it isn't named when another device can, and
  alone it comes with "open it, or restart it". For any other device the phone can't know, so
  the card says to restart Halterio there if nothing is waiting.
- **Pairing refused by the lock**: a computer with the lock on answers a QR or code pairing
  with `rejected` and the reason `accountLock`, and Pair says the same. Hosts up to 0.14.0
  give no reason, and apps up to 0.14.0 skip it: both say the computer rejected the pairing.
- **Turn on** approves every device listed then and shows the recovery code once (Copy, I
  saved it). **Turn off**, in the group and under a request to join, asks first; it lets
  the waiting devices in.
- While the lock is on, the phone dials only computers the approval chain vouches for
  (Direct Link and `dl` through the relay); it keeps no pin of its own.
- **Sign out** first revokes the phone's own directory entry with its signature, so every
  computer drops its key; signing in again is a new admission that needs an approval.

The card state, copy and "announce each request once" are plain models with unit tests
(`AccountLockTests` on both). Demo screens: `accountLockRequests`, `accountLockWaiting`,
`accountLockOffline`, `accountLockCode`.

### 4.11 Voice

The person can speak to the agent, with the microphone beside Send in the session composer
and in New session. It works as OpenCode's mobile apps do (the code in `voice/live/` and
`Voice/Live/` is adapted from them, MIT: `THIRD_PARTY_NOTICES.md`):

- **It listens from the touch.** The microphone starts when the finger lands, and what is
  said while the recognizer still loads is kept and given to it. The recognizer stays loaded
  between recordings.
- **Tap** to record hands-free. **Hold** to talk and let go to send. While holding, slide up
  to lock (hands-free from there) or left to cancel.
- **The composer becomes the recording**: a dot scope that follows the voice, with × (cancel),
  Stop and Send. No words show while recording.
- **Stop** puts the words in the draft to edit. **Send** sends the draft and the words
  together, as the composer's Send does: while the agent works they queue, and a long press on
  Send offers Steer now. A send that can't go out leaves the words in the draft.
- The words join the draft with one space (none when it is empty or ends in whitespace).
  Nothing heard leaves the draft as it was, without a message.
- Leaving a session while recording ends it, and the words go in that session's draft.
  Closing New session drops them.
- Leaving the app doesn't stop a hands-free recording (iOS: the audio background mode;
  Android: a microphone foreground service). Nothing is sent while the app is away: the words
  wait in the draft.

Errors show in one line under the field. The microphone permission (and on iOS the speech
one, for This phone only) is asked on first use. iOS keeps the audio session for a few seconds
after a recording, so that the next one starts at once; sooner released when other audio
was playing (`DictationHoldPolicy`).

**Settings → Voice** chooses where speech becomes text, saved on the phone:

- **This phone** (the default): on-device recognition. iOS uses `SpeechAnalyzer` /
  `SpeechTranscriber` where the OS has them, else `SFSpeechRecognizer` with
  `requiresOnDeviceRecognition`; Android uses `SpeechRecognizer.createOnDeviceSpeechRecognizer`
  (Android 12+). Where neither is available the phone says so and offers the other mode; it
  never falls back to a cloud recognizer. Nothing leaves the phone.
- **Another computer**: the phone records 16 kHz mono 16-bit PCM in memory and sends it over
  the Halterio connection (Direct Link or the account relay), once it stops and at most a
  minute of it, to a computer chosen from the
  person's computers. That computer's Halterio transcribes it with the Parakeet model its
  desktop Settings → Voice downloaded, and answers the words. The picker shows each
  computer as Ready, Offline, Needs an update (an engine without `transcribe-audio-v1` in
  `EngineInfo.capabilities`), or the computer's own reason (no speech model, no desktop app).

The engine side (`crates/engine/src/transcribe.rs`): `TranscribeStatus` and `TranscribeAudio`,
both `drive` (the scope that sends messages). The recording comes in chunks of at most
512 KiB (the edge closes a relay message over 1 MiB): `{uploadId, index, final, sampleRate,
audio}`, answered `{received}` until the final chunk's `{text}`. The engine takes 16 kHz only,
a minute at most; one recording at a time (another phone's upload, unless abandoned for
20 s, or inference gets "busy"); chunks out of order start over. The audio stays in the
engine's memory, is never written to a document, journal, log or disk, and is dropped once
answered, refused or abandoned. Inference runs in a worker process, not the engine: the
desktop app's own executable in its hidden `transcribe-worker` mode, which loads the model
like the desktop dictation, answers over stdin/stdout, and exits 90 s after its last
recording (see desktop-parakeet-v3.md for why). `crates/mobile-link/src/transcribe.rs` gives
both apps `Link.transcribeReadiness()` and `Link.transcribeAudio(pcm16, sampleRate)`, which
does the chunking.

Not done: the desktop's vocabulary and filler cleanup (IM42) on
the phone's words, and voice from a lock-screen notification.

Testing: `cargo test -p halterio-engine transcribe`, `cargo test -p halterio-mobile-link
transcribe`, the apps' unit tests (the recording, the gestures, the scope and where words go), and the demo screens `voice`,
`dictating` and `dictated`. Simulators have no usable microphone: a debug build records a
WAV file instead (iOS `-voiceInputFile <path>`; Android: see its README).

### 4.9 Notifications and lock screen (mockup 8)

Built 2026-11-26 on iOS and Android (iOS-3's notifications and Live Activity):
`apps/ios/Halterio/Notifications/`, `apps/ios/HalterioWidgets/`,
`apps/android/…/notifications/`.

- Categories are **Needs you**, **Finished** and **Failed**. A short permission prompt
  offers **Allow** and **Deny**. Questions, multiline prompts, blank prompts and prompts
  longer than 64 UTF-16 units open the session for review. The length limit keeps
  quick actions to brief prompts where the system might truncate the text.
  **Allow for session** stays in the session itself.
- What notifies (`NotificationRules`, the same in both apps and unit-tested): a session
  *moving into* Needs you (or to a new request while it waits), into Finished (a
  finished turn nobody has seen) or into Failed. A session that first appears (a
  computer connecting, the app starting) never notifies; neither does an archived or
  snoozed one, nor the session open on screen while the app is in front. A notification
  is taken back when its request is answered or its turn seen elsewhere, or the session
  is archived. One notification per session: a newer one replaces the older.
- A "Needs you" whose request hasn't reached the phone yet is held two seconds so it can
  carry Allow / Deny.
- Tapping one opens the session (`halterio://thread/<hostId>/<chatId>`, also the Live
  Activity's link).
- Answering from the lock screen requires device authentication (iOS
  `authenticationRequired`, Android `setAuthenticationRequired`). The app waits up to
  12 s for the link and the request, answers, and waits for the computer to take it; if
  it can't, it says "Couldn’t reach <computer>. Open the session to answer."
- **Settings → Notifications**: a switch per category and per computer, the Live
  Activity switch (iOS), and what the system allows, with a way to its settings when
  notifications are off. The category switches start off; the first one turned on asks
  for the system permission (never at launch).
- **Live Activity** (iOS, the `HalterioWidgets` extension): the running count, the
  Needs you count, and the two most recent running sessions. Started when the app
  leaves the front with something running, kept while something runs, ended when
  nothing does. The app writes it while it runs; once iOS suspends the app it stays as
  it was and, ten minutes after its last write, says "As of <time>". Android has no
  equivalent.
- Delivery: §7.
- Demo screens: `notifications`, `notificationsDenied` and `notificationSample` (sample
  notifications four seconds after launch) on both apps; `liveActivity` on iOS.

## 5. Visual system

The reference is the running desktop app, not the earlier spec mockups. Two things
define its look: the **Halterio Dark** palette ("Wings",
[halterio-identity.md](halterio-identity.md) §2: Dracula-like gray neutrals, one flat
amber plate for the primary action, periwinkle for running, amber for Needs you) on a
**matte glass**
(flat, not glossy), and the **background image** that fades into it on the new-session
canvas. Both come to the phone.

### 5.1 Matte glass

The desktop's Halterio Dark recommends opaque surfaces; the phone keeps a matte glass
where controls sit over the wallpaper and the plain colours everywhere else. Values are
the desktop's (`crates/theme/src/builtins/halterio.rs`), as the apps hard-code them in
`apps/ios/Halterio/Design/Tokens.swift` (`Palette`) and
`apps/android/.../design/Tokens.kt` + `MatteGlass.kt`:

| Role | Desktop role | Value | Phone use |
| --- | --- | --- | --- |
| canvas | shell | `#282A36` | every screen's base; the iOS launch screen and Android `@color/canvas` |
| panel | card | `#2E303D` | sheets, grouped settings rows, cards on the canvas |
| selected | raised | `#3B3E4F` | selected tab, secondary buttons, user bubbles |
| popover | popover | `#323543` | menus and popovers; the opaque glass over art |
| input | input plate (raised at 64%) on background | `#323442` | the opaque flat glass |
| edge / hairline | border | white 10% / 7% | 1px border on every glass surface / dividers |
| glass panel | card at `GLASS_ALPHA` | `#2E303D` at 80% (iOS, over a blur); 92% (Android) | bars and panels |
| glass over art | input plate | `#323442` at 52% + blur (iOS); 72% (Android) | composer, pills and cards over the wallpaper |
| glass flat | input plate | `#323442` at 86% (iOS); 94% (Android) | the composer on the plain canvas |
| hero scrim | — | `#21222C` at 48% fading to 0 | status bar and titles over the wallpaper's top |
| primary plate | `primary_plate()` | flat `#FF9F23`, pressed `#F98C00`, Ink `#0D0F3A` on it (8.9:1 / 7.7:1); never a gradient | Allow, send, **+**, Start pairing, Merge |
| text / muted / faint | text / muted / faint | `#F4F5FA` / `#C3C6D8` / `#A7AAC1` | three text levels (13.1 / 8.4 / 6.2:1 on the canvas); faint also numbers diff lines |
| accent | accent | `#FF9F23`, Ink on it | toggles, caret, selection, focus |
| running | busy | Periwinkle `#A5B4FC` | the running dot and "Running" |
| needs you | status_attention | Amber `#FDBA0C` | the Needs you ring and label; request cards (`#433E38`: the panel 10% toward amber, amber 22% edge) |
| status | warning / danger / success | `#FACC15` / `#FC8888` / `#34D399` | warnings, Failed, Done and Connected; danger lifted from `#F87171` to clear 4.5:1 on raised |
| inline code | code wash | text on white 7% | never the accent |
| pairing backdrop | — | radial `#3B3E4F` → `#2B2D39` → `#21222C` | behind the scanner |

Rules:

- **Matte, not liquid.** iOS 26 Liquid Glass is glossy and refracts; the desktop isn't.
  Glass surfaces are a `UIVisualEffectView` blur under the tint above and the 10% edge:
  no specular highlights, no inner shadows. Android has no live blur of what is behind
  a view, so its tints are a little denser.
- **Gray base.** A phone has no desktop behind the app, so the canvas is the shell gray
  `#282A36` (Halterio Dark is gray since 2026-11-12; dark blue is Halterio Night). **Tint glass from image** (the desktop's `wallpaperThemeColors`) mixes in
  the wallpaper's extracted colour, as the desktop's vibrancy picks up its desktop.
- **Accent discipline.** The primary action is the flat amber plate, as on the desktop;
  the Gold→Orange gradient stays in the mark. Amber means Needs you and periwinkle means
  running; nothing else is gold.
- **Opaque** (the Glass setting, and Reduce Transparency): same colours, no blur.
- The apps are dark only; Halterio Light's values are not used on the phone. All tokens
  come from `halterio-theme`; the apps hard-code them with the source of each, and a
  theme export replaces that table later.

### 5.2 Background image

The desktop paints an optional image (`newThreadComposerBackground`) behind the
new-session composer. The phone uses the same image, framing and effect:

- **Where.** The New thread canvas (as on the desktop) and the headers of the three
  tab roots. Reading screens (thread, Changes, settings) never show it.
- **Hero.** Cover-cropped with the stored framing (`focalX`, `focalY`, `zoom`).
  Height: 72% of the screen on New thread (the desktop's
  `NEW_THREAD_BACKGROUND_VIEWPORT_RATIO`), about half the screen on tab roots.
- **Fade.** Alpha falls from 100% at the top to 0 at the bottom across the hero's
  full height (the desktop's `bottom_fade`), and the whole hero is drawn at 84%
  under frost (`NEW_THREAD_BACKGROUND_FROSTED_OPACITY`).
- **Composer cutout** (New thread): the image is feathered out behind the composer
  (feather ≈ 52% of the hero height, clamped 120–280), and a second pass at 50%
  without the cutout keeps the shape soft (`CUTOUT_REVEAL_OPACITY`). Same as
  `new_thread_background_mask.rs`.
- **Legibility.** A short top scrim protects the status bar. The three tab roots
  also fade the artwork earlier under headings and section labels, to 39% at
  21% of the hero height and 25% at 36%. This leaves the New thread cutout
  unchanged. Tab-root headers scroll with a slight parallax and fade out.
- **Effects.** None, Dither, ASCII, Halftone, Scanlines, with the desktop's
  algorithms (mockup strip). Effects are rasterized once per image × effect ×
  appearance and cached, never per frame. Cells are sized in image pixels, as on
  the desktop. So the phone rasterizes from a thumbnail at about the hero's device
  pixel size ÷ 1.25, which makes a halftone cell ≈ 5 device pixels as on a
  Retina desktop window.
- **Crossfade** when the image or effect changes (the desktop's
  `WALLPAPER_CROSSFADE`), skipped with Reduce Motion.
- Images are device-local, like on the desktop, and picked from Photos.
  **Use <computer>'s background** (§4.8) is the only sync.

### 5.3 Type, shape, motion

- Hanken Grotesk (UI) and JetBrains Mono NL (code), the desktop's default faces
  (`crates/ui/assets/fonts`, identity §3), bundled in both apps. Body 16–17, row titles
  16.5/500, metadata 12.5–13. Mono for branches, paths, commands and diffs. Dynamic Type
  (iOS) and font scale (Android) scale all of them.
- Radii: 14–16 rows and cards, 22 composer and bubbles, 34 sheets. Targets ≥ 44pt.
- Provider marks: `crates/ui/assets/icons/*-mark.svg`, Claude tinted `#D97757`, the
  rest monochrome.
- Motion: a pulsing periwinkle dot for running, an amber ring for Needs you, the veil
  for new text.
  Haptics: success on Allow and send, warning on Deny, a light tap on a new Needs you
  while the app is open.

## 6. Implementation shape

### 6.1 Native Swift

The app is SwiftUI (iOS 18+), in `apps/ios`, generated with XcodeGen
(`apps/ios/project.yml`; the `.xcodeproj` is not committed). Reasons over React
Native: the matte glass and the wallpaper mask are native blur and compositing; the
Direct Link client is Rust, and UniFFI produces Swift directly; one platform for v1
keeps the scope small.

### 6.1a Android

The Android app is Kotlin and Jetpack Compose (Android 8+), in `apps/android`, over the
same Rust core: `crates/mobile-link` builds as a shared library with `cargo-ndk`, and
UniFFI generates its Kotlin bindings (`scripts/android/build-link.sh`, run by Gradle). It
ports the iOS app screen for screen (same tokens, words, models, demo data and recorded
fixtures). Where the platforms differ: the identity key is wrapped by the Android Keystore
and never backed up; Compose can't blur behind a view, so the matte tints are denser; QR
codes are read with CameraX and ZXing. See `apps/android/README.md`.

Cloud (MC1, §4.5a) is the same on Android: `model/Cloud.kt` ports the iOS
`Model/Cloud.swift` over the same mobile-link rules (`cloud.rs`), `LiveBackend` keeps the
relayed Cloud computers' chats, diff stats and pull requests and polls `CloudComputers`,
and the screens match (Run on → Cloud with the computer inside that menu, the "Cloud
computers · through …" section with Start / Stop, the computer's name on rows and in the
session header, the waking line and the stopped-computer hint). The demo reads the iOS
app's `cloud-computers.json`. `scripts/android/live-cloud-smoke.sh` brings up the same
rig as the iOS script (two local engines and a fake edge) and pairs the emulator with
`cloud`; the checks are then made on screen.

### 6.2 Layout

```
apps/ios/
  project.yml                XcodeGen spec: app + unit tests, fonts from crates/ui/assets
  Halterio/App               app entry, AppModel, launch arguments (screens for captures)
  Halterio/Design            tokens (§5.1), fonts, MatteGlass, shared components
  Halterio/Wallpaper         store, effects, hero (fade, cutout, framing)
  Halterio/Model             entities, attention grouping, Workspace protocol, demo workspace
  Halterio/Screens/*         Threads, Thread, Changes, NewThread, Computers, Settings
  HalterioTests/             grouping, effects, formatting, offer parsing
crates/mobile-link/          (iOS-2) UniFFI facade over halterio-remote::client: pair,
                             resume, frames; Swift bindings committed
crates/wallpaper/            (iOS-2) the desktop's effect rasterizers without gpui,
                             shared by crates/ui and mobile-link
```

### 6.3 The client stack

```
SwiftUI screens ─ @Observable stores (per host) ─ Workspace (protocol)
                                                    ├─ DemoWorkspace   (iOS-1, captures, tests)
                                                    └─ LinkWorkspace   (iOS-2+)
                                                          │ RpcClient: ndjson envelopes
                                              MobileLink (Rust, UniFFI)
                              ┌───────────────────────────┴──────────────────────────┐
              Noise XXpsk3 / IK · fragments · keepalive          account relay (§4.10): TLS
                              │ WebSocket                                   │ WebSocket
                        host :28655 /link                 edge /device/{id}/ws?role=client
```

Both give the same `Link` (`call`, `subscribe`, `closed`); `Link.is_relay()` tells them
apart.

- **Crypto stays in Rust.** Noise, offer parsing, fragmenting and keepalive are the
  `crates/remote` code that passed the RC1 security review and fuzzing.
  `MobileLink.pair(offer, deviceInfo)`, `MobileLink.connect(host)`, `send`,
  `onMessage`, `close`.
- **Keys** live in the Keychain (`kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`,
  no iCloud sync).
- **As built (iOS-2).** `crates/mobile-link` exports `pair_with_offer`,
  `pair_with_code`, `connect_computer` and a `Link` with `call` / `subscribe` / `closed`;
  JSON crosses the boundary as strings. `scripts/ios/build-link.sh` builds it for the
  simulator and device, regenerates `apps/ios/Halterio/Link/Generated/` and packages
  `apps/ios/Frameworks/HalterioLink.xcframework` (Xcode runs it before each build).
  `LiveBackend` keeps one `HostConnection` per paired computer: resume with backoff
  across its addresses, the watch streams, and per-chat transcript watches while a
  thread is open or waiting on a question. Commands match the desktop composer
  (`autoApprove: false` unless the access mode says otherwise).
- **Wire types**: hand-written `Codable` mirrors of the dozen methods the app calls
  (`WatchSessions`, `WatchChats`, `WatchSpaces`, `WatchDocMessages`, `QueueCommand`,
  `Mutate`, `GetCheckoutDiff`, `ListHarnesses`, `ListModels`, `EngineInfo`, …), each
  tested against JSON recorded from a real engine. Generating them from the Rust types
  can come later if the list grows.
- **Shared logic, tested twice.** Attention grouping and status words are ported to
  Swift (`AttentionGroup`), with tests that mirror `halterio_proto::view`.
- **Wallpaper effects.** iOS-1 ports the four rasterizers to Swift line by line.
  iOS-3 moves the Rust originals into `halterio-wallpaper` and the app calls them
  through `mobile-link`, so the desktop and the phone draw the same pixels; the Swift
  port then goes away.
- **Commands** go through `QueueCommand` with client-made ids, so a retry after a
  reconnect is deduplicated by the host's command ledger (remote-control §8).
- **Reconnect** (`dial.rs`, `wake.rs` in `crates/mobile-link`): one call,
  `connect_computer`, tries a computer's ways side by side and keeps the first that
  works. Direct addresses start 250 ms apart, the last good one first; the account
  relay starts 500 ms after them, so Direct Link still wins at home. Sockets race,
  handshakes take turns: a host refuses a third one at once and counts it as a
  failure. The account's ways join a dial under way (`AccountRoute`), and the
  dials of several computers share one reading of the directory (5 s).
  - *F1-14 still comes first*: a pairing waits for the account's directory (5 s, or
    1 s when an earlier reading is known, which then decides) and isn't dialed when
    the account lists the computer with another key.
  - *Coming back and changing network* (`app_returned`, `network_changed`): a live
    link must answer within 2 s (8 s while an upload is under way), or it ends as
    `stale` and is dialed again at once. Without that only the 25 s silence lease
    finds a dead one. Dials and reads stuck on the old network start over.
  - Otherwise retries back off with jitter.
- **Saved sessions** (`saved.rs`): each computer's sessions and projects, and the
  account's computers, are kept for the next launch, which draws them at once, dimmed
  and with "Updating…" beside the computer filter, until the computers answer.
  - *What is kept*: titles, projects, branches, times, the Hive's bugs and snoozes; the
    300 newest sessions of a computer. No message text, no questions, and nothing of what
    was running or waiting: a saved row never says so, never notifies, and never decides
    an answer given from a notification (`ThreadSummary.saved`).
  - *Where*: one file in the app's own storage, out of backups; on iOS readable only while
    the phone is unlocked. The app lock covers it like the live list.
  - *When it goes*: with a forgotten computer, and at sign-out everything of the account,
    its Cloud computers' sessions on paired computers included.

### 6.4 Transcript performance budget

- A `LazyVStack` of one row per user message, markdown block and tool group, with
  the streaming tail block reparsed per coalesced frame.
- The first open loads the last 50 rows; scrolling up pages older ones.
- Gate: no dropped frames scrolling a 1,000-row thread while streaming on an
  iPhone 13. If SwiftUI misses it, the transcript becomes a `UICollectionView` with
  the same row model; nothing else changes.

## 7. Notifications delivery

iOS doesn't keep sockets open in the background, so notifications need a push
service:

1. **Foreground and recent background**: the open link raises local notifications.
   No server involved. This is the only path until (2) ships. Built 2026-11-26 (§4.9):
   on leaving the front the iOS app asks for background time to keep its links up (about
   half a minute, iOS decides); after that it is suspended, nothing arrives and the Live
   Activity stops updating until the app runs again. Settings → Notifications says so.
   Android keeps the process for as long as the system lets it.
2. **Push through the edge** (needs RC4): the app registers its APNs token with
   each host (`RegisterPushTarget`, a new `drive`-scope method). On a status change the
   host sends a push through the edge (`edge/src/apns.ts`, `push-notify.ts`). The
   payload is sealed to the phone's static key; a Notification Service Extension
   decrypts it and writes the text. The edge sees only
   "something happened for device X".
3. **Lock-screen actions** (Allow / Deny) wake the app in the background, open the
   link, send `respondInput`, and finish within the OS time limit. When the host is
   unreachable from where the phone is, the action falls back to opening the thread.

## 8. Phases

| Phase | Deliverable | Depends on |
| --- | --- | --- |
| **iOS-1** ✓ | App shell, matte design system, wallpaper (hero, fade, cutout, effects, Appearance), every screen on a demo workspace, offer parsing, unit tests | — |
| **iOS-2** ✓ | `crates/mobile-link` (UniFFI over `halterio-remote::client`), pairing (QR, pasted link, code), Keychain identity, `LiveBackend`: spaces, chats, sessions, diff stats, PR links, catalogs, transcripts (reset + deltas), run / queue / steer / stop / respondInput, createChat with worktrees, archive, mark seen, `GetCheckoutDiff`, `GetChangeRequest`, comments. End-to-end test: `scripts/ios/live-smoke.sh` | the client in `crates/remote` |
| **iOS-3** | Local notifications ✓ (iOS and Android, 2026-11-26: §4.9, Settings → Notifications), Live Activity from the app ✓; `crates/wallpaper` (Rust effects replace the Swift port); attachments | iOS-2 |
| **iOS-4** | `WatchQueue` for queued follow-ups; mDNS discovery | iOS-3 |
| **iOS-5** | Push through the edge (APNs, so notifications and Live Activity updates arrive while the app is suspended), lock-screen actions that wake a suspended app | RC4 |
| **iOS-6** | iPad split view ✓ (2026-11-30, §3.1), TestFlight | iOS-4 |
| **MC1** | Cloud on the phone through a computer that relays it (§4.5a): the `cloud` scope, New session → Cloud, sessions on Cloud computers with the waking state. iOS and Android done (2026-11-11; `scripts/ios/live-cloud-smoke.sh` and `scripts/android/live-cloud-smoke.sh` run them against two local engines and a fake edge). Since 2026-11-16 only for a phone signed in to Halterio, and the Cloud section on Computers is the account's own (§4.10) | remote-control §5.3a, HC11 |
| **MA** ✓ | Halterio account on the phone (§4.10): sign-in with PKCE through the edge, tokens in the Keychain / Keystore, the account's computers over the account relay. iOS and Android (2026-11-15). Needs the edge with `/auth/mobile/start` deployed | the edge |
| **MC2** ✓ | Cloud with no computer online (§4.10): add, start and stop through the edge; the phone pairs with each running Cloud computer directly; agent sign-in from the phone. Run against a local engine standing in for the Cloud computer (`scripts/mobile/live-account-cloud.sh`), not yet against a real one on Boat, and an agent's sign-in not at all | MA, MC1 |
| **MV** ✓ | Voice mode (§4.11): a microphone in both composers, transcription on the phone (on-device only) or on a chosen computer over the Halterio connection (`TranscribeAudio`, Parakeet in the desktop app's worker), Settings → Voice with each computer's readiness. iOS and Android (2026-11-26); hold to talk, the scope and sending by voice since 2026-12-29, not yet built with Apple's SDK | desktop Settings → Voice (the model) |

Each phase keeps the demo workspace working, so screens can be captured and tested
without an engine (launch arguments pick the screen), like the desktop's
`crates/ui/examples/*-fixture.rs`.

## 9. Open questions

- ~~Bundle and package id?~~ `com.halterio` on both stores (iOS since 2026-12-12, the
  widget `com.halterio.widgets`). Both accounts are individual ones.
- ~~Should v1 also list account-relay devices for people who signed in?~~ Yes: §4.10.
  One connection per computer, Direct Link first.
- ~~Is the Review tab worth a tab, or should it be a Threads filter until PR comments are
  writable?~~ Neither: removed with the desktop's Code review page (§4.4).
- Face ID for every `drive` action, or only for lock-screen actions (the draft's
  default)? Lock-screen actions need the phone unlocked (§4.9), and the whole app can be
  locked (§4.4a); no per-action check yet.
- Should the phone show a paired computer's background (`GetAppearance`), or only its
  own image?
- Minimum OS: iOS 18 (the matte glass is a plain blur, so nothing needs iOS 26). Lower?
