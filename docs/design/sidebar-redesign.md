# Sidebar redesign ("Night" shell)

Status: **implemented** (S1–S9, 2026-10-25; differences noted per section) · Phase 1 of [IMPLEMENTATION_PLAN.md](../IMPLEMENTATION_PLAN.md) ·
Reference mockup: [`mockups/new-thread-sidebar.png`](mockups/new-thread-sidebar.png)

The rest of the shell stays as it is: transcript, composer, panes, terminal,
diff, settings. The big change is the **sidebar**. The titlebar and the new-thread
canvas get smaller restyles so they match it. This document maps every element of the
mockup to the code that renders it and the data that feeds it, so the work can be
split into small PRs.

![Mockup](mockups/new-thread-sidebar.png)

## 1. Goals and non-goals

Goals

1. The sidebar reads as a separate navy surface with a fixed structure: brand,
   primary nav, threads, and a provider-usage dock.
2. Each thread row shows, without hovering: project, status, title, branch, PR and
   harness.
3. Grouping is by what needs attention: **Needs you → Running → Settled**.
4. Plan usage for every provider is visible from the sidebar, not only from
   Settings → Accounts or the composer ring.
5. Everything is driven by the resolved theme. The new layout applies to every theme;
   the mockup's navy look ships as an opt-in built-in family, **Halterio Night**.
   Halterio Dark (frosted charcoal, `#8b7cf6`) stays the default (decided 2026-10-25).

Non-goals (this phase)

- Changing the engine, sync, or registry schema. Every field shown already exists
  (§5). One exception, *Automations*, is a new feature with its own phase (§7).
- Replacing the transcript, composer internals or right panes.

## 2. Anatomy

```
┌──────────────────────────────┬────────────────────────────────────────────────────────────┐
│ ● ● ●  ▯  ‹  ›               │                                                     [📱 iPhone paired ●] │  titlebar
├──────────────────────────────┤────────────────────────────────────────────────────────────┤  ← 1px activity hairline
│ ▶ Halterio                   │                                                            │  brand row
│ ┌──────────────────────────┐ │                                                            │
│ │ ✎ New thread          ⌘N │ │               What should your agents build?               │  primary nav
│ └──────────────────────────┘ │                                                            │
│ ◷ Automations                │   [📁 web-app ⌄] [Local|Worktree|Cloud]          [⑂ main ⌄] │
│ ☰ Code review                │   ┌────────────────────────────────────────────────────┐   │
│ ⑂ Pull requests          (3) │   │ Describe a task — / for commands, @ for files…      │   │
│                              │   │                                                    │   │
│ THREADS                ⏷  🗀 │   │ +  [CC Claude Code Opus 5.5][CX][π][GK]  [High effort ⌄]  [🛡 Ask before edits]  (↑) │
│ ┌──────────────────────────┐ │   └────────────────────────────────────────────────────┘   │
│ │ WA web-app     ◌ Needs you│ │                                                            │
│ │ Fix auth token refresh    │ │                                                            │
│ │ fix/token-refresh ⑂ +100 -8 [CC]│                                                      │
│ └──────────────────────────┘ │                                                            │
│   WA web-app       ● Running │                                                            │
│   Add dark mode toggle       │                                                            │
│   feat/dark-mode ⑂ +23 -4 [CX]│                                                           │
│   …                          │                                                            │
│ ▸ Settled  31                │                                                            │
│ ┌──────── usage dock ──────┐ │                                                            │
│ │ All CC CX π GK      ⟳  ⌄ │ │                                                            │
│ │ CC Claude Code [Subscription]                                                           │
│ │   Session ▬▬▬▬▬▭▭  62%  2h 14m                                                         │
│ │   Weekly  ▬▬▭▭▭▭▭  34%  4d 6h                                                          │
│ │ CX Codex      [ChatGPT plan] …                                                          │
│ │ π  Pi         [API keys]  Pay as you go — billed by each provider you connect.          │
│ │ GK Grok CLI   [Signed out]                                                              │
│ │ + Add provider                                                                          │
│ └──────────────────────────┘ │                                                            │
└──────────────────────────────┴────────────────────────────────────────────────────────────┘
```

## 3. Components

Measurements are logical px at 1×. They come from the mockup and are meant as
starting values to tune in the fixture (`crates/ui/examples/sidebar-fixture.rs`).

### 3.1 Sidebar surface

- Default width **320** (resizable as today, `SidebarResize`; clamp 260–420).
- Background: vertical gradient `sidebar.top` → `sidebar.bottom` (§4). In frost mode
  the theme's frost tint is applied over the gradient. Hairline right border
  `border.subtle`.
- Content padding 12 horizontally. Sections are separated by 16 vertical gap.
- The sidebar spans the full window height under the titlebar, as today
  (`Shell::sidebar_tone`).

### 3.2 Brand row

**Dropped** after review: the row took space without helping, so the sidebar
still opens with the project filter. S2 kept the sidebar surface, in
`shell/sidebar_surface.rs`. Themes that author a sidebar (`authored_sidebar`, e.g. Night) paint
the `sidebar.top` → `sidebar.bottom` gradient, thinned to the glass alpha under frost,
and own the nav fills (`nav.active` / `nav.hover`). Other themes keep the old
translucent wash and glass hovers, so frosted Halterio Dark is unchanged.

The original proposal:

- 18px Halterio mark (`icons/halterio-logo.svg`) tinted `accent`, then the "Halterio"
  wordmark, 17/600, `text.primary`.
- Height 40. Double-click toggles the sidebar, matching the titlebar toggle.

### 3.3 Primary nav

**Implemented** in `shell/sidebar_nav.rs`, directly under the project filter, in the
order New session, Automations, Pull requests, Code review. Every destination follows
the filter: the selected project, or every project under "All projects". The Pull
requests badge counts distinct open PRs linked to sessions in scope. Code review lists
sessions in scope with uncommitted changes (`WatchCheckoutDiffs` per hosting device,
only while the page is open) or an open PR. Automations is an empty page until
Phase 4. Rows are 32 high with 13/500 labels to match the existing sidebar density.

Each row can be hidden from the sidebar's View menu (**⋯ → Navigation**), and the
footer's agent-update pill from **⋯ → Show → Harness updates** (update banners still
arrive). Show no longer
offers Pull request: rows always show their PR, since a hidden one also stopped the
polling behind the Pull requests page and badge. Hidden pieces are stored
as keys in `ui-settings.json` (`sidebarHiddenItems`); hiding every nav row removes the
nav block entirely. New session stays on its shortcut and the titlebar `+`; Automations,
Pull requests and Code review have no other entry point, so hiding one hides its page
until it is shown again.

The original spec, kept for reference: four rows, height 40, radius 10, icon 16,
label 15/500, 12px gap.

| Row | Action | Existing code |
| --- | --- | --- |
| **New thread** `⌘N` / `Ctrl+N` | opens the new-thread canvas | `ShortcutId::NewSession`, `Route::NewThread` path in `shell.rs` |
| **Automations** | opens the Automations page (Phase 4). Until then the row is hidden behind `ui-settings.json` `experimental.automations` | — (new) |
| **Code review** | opens the review queue: sessions whose checkout has diffs or open review threads | `changes.rs`, `source_control_review_threads.rs` (engine), `pull_request_detail.rs` |
| **Pull requests** `(n)` | opens the existing Pull requests surface. The badge counts open PRs authored by or assigned to the user | `pull_requests.rs`. It is a footer button today (`render_sidebar_footer_row`, aria "Pull requests") and moves up here |

- The active route's row gets the `nav.active` fill. Hovered rows get `nav.hover`.
- The shortcut hint is right-aligned, 13/500 `text.faint`, and appears only on the
  New thread row.
- The count badge is a pill: min-width 22, 12/600, `badge.bg`/`badge.fg`. Hidden at 0.

### 3.4 Threads header

- "THREADS": 12/600, letter-spacing 0.08em, `text.faint`.
- On the right: **filter** (opens the existing sidebar view options from
  `render_sidebar_options_titlebar`, i.e. organization, harness filter, spaces filter)
  and **new folder** (creates a custom section, `sidebar_sections.rs`).

### 3.5 Thread row (three lines)

**Implemented** (S4) on top of the old three-line row (project / harness mark +
project chip + title / branch + PR):

- **Removed 2026-10-30: `+adds -dels` on the row.** The count measured the checkout, so
  every session sharing one showed the same number and it read as work the session
  hadn't done. The row's line 3 is now the branch and the PR. The session info panel
  still shows the checkout's uncommitted totals beside the branch, where they read as
  the checkout's, and the iOS app's rows still use `WatchCheckoutDiffStats`.
- The project icon sits on line 1 before the project name, and the title line keeps
  only the harness mark. A row with no line 1 (Location hidden) keeps the icon on the
  title line, and compact rows keep theirs there too.
- Status words follow the spec: **Running**, **Needs you**, **Failed**, **Done**.
  Themes that author their sidebar take the `status.*` hues; the rest keep the tuned
  status colors.
- The harness badge stays the provider mark (`icons/*-mark.svg`) rather than a
  two-letter code, and the project chip stays `shell/project_icon.rs`.

Row height ≈ 92 with metadata and 72 without branch/diff. Radius 12, horizontal
padding 14. The selected row gets `row.selected` fill plus a 1px `row.selected.border`.

| Line | Left | Right |
| --- | --- | --- |
| 1 (13/500 `text.muted`) | **project chip** (20×20, radius 5, two-letter monogram, project color) + project name | **status**: `◌ Needs you` (`status.attention`, ring spinner) · `● Running` (`status.running`, pulsing dot) · `! Failed` (`status.error`) · blank when idle |
| 2 (16/500 `text.primary`, 1 line, faded truncation via `sidebar_faded_label`) | thread title | — |
| 3 (13 mono `text.muted`) | branch name | PR glyph when a change request exists · **harness badge** (18×18, radius 4, two-letter code: CC, CX, CU, DV, GK, HM, π, OC, AG) |

- When a project has a custom icon (`shell/project_icon.rs`), it replaces the monogram.
- The monogram color is a stable hash of `repository_id` (else `space.id`) into an
  8-color project palette defined by the theme.
- In compact density (`sidebar_row_height(compact, …)`) line 3 is folded into line 1's
  right side.
- Hover shows the existing session hover card (`shell/session_hover_card.rs`).
- Drag and drop, pinning, rename, archive and the jump hints behave as they do today.

### 3.6 Grouping

**Implemented** (S5). `SidebarOrganization::ByAttention` is the first entry under
View → Organize. It was the default for new settings until 2026-10-27, when the user
made **None** (`InOneList`, one list without group headers) the default; saved choices
are kept. The
pure grouping is `halterio_proto::view::{AttentionGroup, attention_group}`;
`shell/sidebar_attention.rs` orders the groups and holds the open row. The third group
is **Recent**, since the archive shelf already owns "Settled", and the shelf keeps its
paging.

The open row is held in the group it was drawn in when it was opened. It can move up to
a more urgent group but never down until another row is opened. Without this, opening a
finished session (unseen → seen → idle) would pull the row out from under the pointer,
the regression `view::sort_active` documents.

The **Organization: By attention** view becomes the default (the existing
"In one list" / "By project" / "By device" options stay):

1. **Needs you**: `SessionStatus::AwaitingInput` or `Errored`, plus unseen finished
   turns.
2. **Running**: `SessionStatus::Working`.
3. **Settled** `n`: everything else, collapsed each time the app opens (the header
   toggles it for the session; opening a settled session expands it) and paged ("Show more"),
   with the age (`2h`, `1d`) and PR number (`#219`) on the right instead of a status.

> **Naming change:** the archived shelf is now labelled **Settled** and docked at the
> bottom of the sidebar, above the footer (`render_archived_section`), as
> `Settled  n ─── ›`. If S5 lands, its third group needs another name.

Pinned and custom sections stay above these groups. Moves between groups use the
existing resort glide (260ms `cubic-bezier(0.22,1,0.36,1)`).

### 3.7 Provider usage dock

**Implemented differently** (S6, PR #2): instead of a card pinned to the bottom of the
sidebar, a gauge button in the sidebar footer, tinted by the most-used window, opens one
card with every signed-in provider's plan and meters (`agent_usage.rs`). It reads and
writes `AccountsSnapshotCache`, has the 30s forced-refresh floor, and links to Settings
via "Manage accounts". The thread list keeps its full height. The rest of this section
is the original proposal.

A card docked to the bottom of the sidebar (radius 14, `dock.bg`, `dock.border`, 12
padding). It is **collapsible**: the chevron folds it to its 36px header, the state
persists in `ui-settings.json`, and the thread list scrolls beneath it.

- Header: filter chips `All · CC · CX · π · GK …`, one per harness that has an account
  or a CLI installed, then **refresh** (forces a usage probe; obeys the 30s floor from
  `account_usage.rs::FORCE_MIN_INTERVAL`) and **collapse**.
- One block per harness:
  - icon + name (15/600) + **plan pill** (`plan_label`, else "API keys" for
    `api-key` sign-in, else "Signed out").
  - One meter row per `AgentUsageWindow`: label (`Session`, `Weekly`, …), a 70px bar,
    percentage, reset countdown. Bar color comes from `usage_level`: `meter.ok` (lime)
    under 70%, `meter.warn` (amber) from 70% to 90%, `meter.critical` from 90% up.
  - Harnesses that don't report usage show their billing note ("Pay as you go — billed
    by each provider you connect.").
  - Signed out: a "Sign in" link that opens Settings → Accounts for that harness.
- Footer: **+ Add provider** opens Settings → Harnesses.
- Agent updates are a pill at the end of the sidebar footer row: a download glyph and
  an overlapping circle with each updating agent's mark (two at most; a third agent
  or more folds into a "…" circle). It opens an upward menu
  with one row per agent and device (`shell/harness_updates.rs`). Home's canvas shows
  no update notice.

Data: `AccountsSnapshotCache` (shared with Settings → Accounts and the composer ring)
and `render_usage_meter` from `settings/accounts.rs`. No new RPC.

### 3.8 Titlebar

**Implemented** (S7) in `shell/activity_hairline.rs`:

- No search field. One shipped in S7 (the palette hung under it) and was taken back out
  at the user's request: `⌘K` / `Ctrl+K` opens the command palette centered, as before.
- The activity hairline sweeps a 1px accent segment under the titlebar while any visible
  session is working. Under reduced motion it is a still line.
- The remote pill shipped with RC2 and was removed 2026-11-09, along with the
  performance warning pill: the titlebar's right side has no status pills.

- Left: platform window controls, sidebar toggle (`icons::sidebar_glyph`), back and
  forward (route history).
- Center: empty (drag region). `⌘K`/`Ctrl+K` opens the command palette centered.
- Right: **remote status pill**, e.g. `📱 iPhone paired ●`. It shows the paired
  remote-control clients ([remote-control.md](remote-control.md) §6): a green dot when
  one is connected, gray when paired but offline. Hidden when nothing is paired.
  Clicking opens Settings → Remote access.
- **Activity hairline**: a 1px `accent` line under the titlebar while any agent is
  running. It is an indeterminate sweep, removed under reduced motion.

### 3.9 New-thread canvas

**Implemented** (S8) in `canvas_hero.rs`:

- No heading: one shipped and was taken back out after review, so the canvas keeps
  its uncluttered look.
- The theme's `canvas.glow.a` / `canvas.glow.b` paint as two blurred discs (top right,
  bottom) behind the canvas. They fade out as the composer docks and are skipped when
  the user has set canvas artwork. Halterio Dark authors none; Night does.
- The checkout control stays a menu: it also offers reusing an existing worktree,
  which a three-way segmented control would drop. The composer footer is unchanged
  (composer internals are a non-goal, §1).

The structure already exists (`pickers.rs::render_new_thread_target_selectors`,
`render_new_thread_git_selectors`). Changes are restyle only:

- Heading "What should your agents build?" 40/700, centered, 40% from the top.
- Row above the composer: project picker, **Local | Worktree | Cloud** segmented control
  (maps to the existing checkout options; Cloud is disabled when unavailable), branch
  picker on the right.
- Composer footer: `+` attach, harness picker with the model, quick-switch harness icons
  (an orange dot means an update or attention), effort picker, permission-mode picker
  ("Ask before edits"), and a round `accent` send button.
- Background: the theme's `canvas.bg` with an optional dot grid and two soft radial
  glows (`canvas.glow.a`, `canvas.glow.b`). Static, drawn in paint only.

### 3.10 Projects sidebar

**Implemented** in `shell/sidebar_projects.rs` (2026-12-06, the owner's request). There
are two sidebars, picked in the sidebar's menu under **⋯ → Sidebar** (and in the
command palette, "Show projects in the sidebar"); the choice is `sidebarView` in
`ui-settings.json`. There is no tab for it in the sidebar itself (the owner's call).

- **Sessions** is the sidebar described above, unchanged: Organize, the Hive, Pinned,
  custom sections, the Working, Snoozed and Settled shelves and the project filter.
- **Projects** lists every attached project (the projects in Settings → Projects;
  clones of one repository are one project, as in By project), each with its sessions
  that aren't settled. A project without sessions still shows, as a header with nothing
  to fold, unless **⋯ → Empty projects** is off. Sessions outside any project gather
  under **No project**, last. A project with no checkout on this computer names its
  computer ("API server · Studio"); when all its computers are offline it is dimmed
  and says so.
- Rows leave out their project line, since the header names it.
- Each project is drawn as a tree (the owner's sketch): a line drops from under the
  header's icon and curves into each session's agent mark, and rows step 20px right to
  make room. Rows keep their heights, so drag and hit testing are unchanged.
- Project order is stable: drag a project's header onto another to move it there
  (`sidebarProjectOrder`, project keys). Projects never moved follow, oldest first.
  Sessions inside a project follow ⋯ → Sort.
- The header shows the session count; hovering it reveals **+** (a new session in the
  project) and **⋯**, the project's menu, which in this sidebar starts with New session
  and **Settled sessions (n)**. That item switches to the Sessions sidebar filtered to
  the project, with its Settled shelf open.
- The Hive, Pinned, custom sections and the shelves step aside: a Hive bug's, a pinned
  or a running session sits under its project like any other. The project filter is
  hidden and doesn't narrow the list; it is kept for when you switch back.
- In ⋯, Organize leaves (the list is always by project) and Create section's place
  holds the Empty projects switch.

## 4. Theme tokens (Halterio Night)

**Implemented** (S1): `crates/theme/src/roles.rs` (`ShellRoleOverrides`, `ShellRoles`,
`ThemeVariant::resolved_shell_roles`) and `Theme::shell` in the UI
(`crates/ui/src/theme/shell.rs`). The text and accent rows below reuse the existing
roles, and harness colors stay with the provider marks (`icons/*-mark.svg`). See
[theme-system.md](../theme-system.md#shell-roles).

New semantic roles are added to the theme schema (`crates/theme`). Each one has a
fallback derived from existing roles, so imported VS Code themes keep working.

| Role | Night value | Fallback for other themes |
| --- | --- | --- |
| `sidebar.top` / `sidebar.bottom` | `#0F1C40` / `#0C1530` | `surface.sidebar` (both) |
| `nav.active` / `nav.hover` | `#FFFFFF14` / `#FFFFFF0A` | `wash(0.08)` / `wash(0.04)` |
| `row.selected` / `row.selected.border` | `#FFFFFF0F` / `#FFFFFF1F` | `wash(0.06)` / `border.subtle` |
| `text.primary` / `text.muted` / `text.faint` | `#F2F4F8` / `#9AA3B8` / `#6B7490` | existing text roles |
| `accent` | `#C6F432` (lime) | theme accent |
| `status.running` | `#C6F432` | `accent` |
| `status.attention` | `#F5B93A` | `warning` |
| `status.error` | `#F87171` | `error` |
| `diff.add` / `diff.del` | `#A5B4FC` / `#A5B4FC99` | theme diff colors |
| `meter.ok` / `meter.warn` / `meter.critical` | `#C6F432` / `#F5B93A` / `#F87171` | `success` / `warning` / `error` |
| `dock.bg` / `dock.border` | `#101A36F2` / `#FFFFFF14` | `surface.popover` / `border.subtle` |
| `badge.bg` / `badge.fg` | `#FFFFFF1A` / `#F2F4F8` | `wash(0.1)` / text |
| `canvas.bg` | `#0A0C14` | `surface.editor` |
| `canvas.glow.a` / `canvas.glow.b` | `#5B2A8C40` (top right) / `#4A5A1A30` (bottom) | none (no glow) |
| harness colors | CC `#E8743B`, CX `#F2F4F8`, π `#6B8AF5`, GK `#A78BFA`, CU `#7DD3FC`, others from the project palette | — |

Typography: the bundled Geist / Geist Mono. Colors are paint only and never affect
layout.

## 5. Data mapping (no engine changes)

| UI element | Source |
| --- | --- |
| project name, chip | registry `spaces` (`name`, `path`, `repository_id`), `shell/project_icon.rs` |
| title | registry chats index `title` |
| status | registry session-status rows → `SessionStatus { Idle, Working, AwaitingInput, Errored }` |
| branch | chats index `branch` |
| PR glyph / number | the session's link ([inbox.md](inbox.md)), else its branch's `ChangeRequestSummary` (`change_requests.rs`) |
| harness badge | chat `config.harness` (`HarnessId`) |
| age | `lastMessageAt` |
| usage dock | `AgentAccountsSnapshot` via `AccountsSnapshotCache` |
| PR badge count | change-request store (`change_request_store.rs`) |
| remote pill | new `ListPairedDevices` / presence stream ([remote-control.md](remote-control.md) §5) |

## 6. Implementation tasks

Each task is one PR with a fixture screenshot (`crates/ui/examples/sidebar-fixture.rs`,
`scripts/ci/*` appshots) and keeps the existing sidebar tests green.

1. **S1 Theme roles.** Add the roles in §4 to `crates/theme` with fallbacks. Add the
   built-in `Halterio Night` family (opt-in; Halterio Dark stays the default). Add unit tests
   for the fallback derivation.
2. **S2 Sidebar surface.** Gradient tone in `Shell::sidebar_tone`. (The brand row was
   dropped, §3.2.)
3. **S3 Primary nav.** New `shell/sidebar_nav.rs`: New thread, Code review, Pull
   requests (moved out of `render_sidebar_footer_row`), and Automations behind a flag.
   Adds the route for the Code review page (initially a filtered session list:
   sessions with diffs).
4. **S4 Thread row v2.** Three-line row in `shell/spaces.rs`. Includes the project
   monogram palette, harness badge (`icons.rs`), status pill and diff stats.
   `sidebar_row_height` is updated and covered by tests.
5. **S5 Attention grouping.** `SidebarOrganization::ByAttention` (default), Settled
   paging. Pure grouping function in `halterio-proto::view` with tests.
6. **S6 Usage dock.** New `shell/usage_dock.rs` reusing `AccountsSnapshotCache` and
   `render_usage_meter`, with the collapse state stored in `ui-settings.json`.
7. **S7 Titlebar.** Search field that opens the anchored command palette, plus the
   activity hairline. The remote pill lands with RC3.
8. **S8 New-thread canvas restyle.** Heading, segmented checkout control, footer
   pickers, glow background.
9. **S9 Polish.** Keyboard navigation across nav and threads, screen-reader labels
   (`aria_label` on every row and control), reduced motion, Windows/Linux titlebar
   variants.

## 7. Acceptance criteria

S9 (`shell/sidebar_a11y.rs`):

- Every thread row is a button named by one sentence covering its three lines (title,
  project, status, branch, diff size, PR) and marked selected when it is open. It isn't
  tab-focusable: rows are reached with the jump shortcuts and session cycling, and they
  carry no focus ring on purpose.
- Every section header (Pinned, Sessions, attention and project groups, custom sections,
  Settled) is a button with its label and expanded state.
- The nav rows and the titlebar search field are focusable, and Enter or Space activates
  them. The field announces its `⌘K` / `Ctrl+K` shortcut.
- Reduced motion: GPUI snaps every `with_animation` (resort glide, row fade-in), and the
  activity hairline becomes a still line. On Windows and Linux the search band sits
  between the title and the caption-aware trailing controls.


- The fixture screenshot matches the mockup's structure at 1440×900 and 1920×1200, in
  dark Night, light Night, and one imported theme.
- No new RPCs except the remote-pill stream. The sidebar renders from local registry
  state with the engine offline.
- Every element is reachable by keyboard and has an accessible name.
- Sidebar frame time stays within 10% of the current one in
  `docs/performance-runway-scroll.md`'s scenario with 300 sessions.

## 8. Open questions

1. Should Code review include sessions on remote devices? (Proposed: yes, since
   registry rows are already synced.)
2. Should the usage dock scroll with the list or stay pinned? (Proposed: pinned,
   collapsible.)
3. Project monogram: first letters of the two first words, or of the folder name?
   (Proposed: folder name, `web-app` → `WA`.)
