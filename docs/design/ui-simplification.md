# A simpler interface

Status: **built behind a setting, off by default** ("Simpler interface"). Desktop: ⋯ (the
sidebar's menu) → Show → *Simpler interface*. Web: Settings → Appearance → Interface →
*Simpler*. [Status](#status) says what each proposal does and what is left out. Based on the
screenshots in `site/public/img/`, [sidebar-redesign.md](sidebar-redesign.md) and
[inbox.md](inbox.md).

> `web-app-session.webp` is the web app (`apps/web`), not the desktop app. The side pane's
> second header (P4), the "+5 −6" under the composer (P6) and the "Thought process" apart from
> the tools (P7) exist only on the web; on the desktop, thinking is already in the same block
> as the tools.

## What is wrong

No screen is bad by itself; things pile up. Each feature added its own label, badge or row, and
almost nothing left when the next one came:

- **The sidebar says the same thing several times.** A session row takes three lines (project,
  title, branch) and carries up to five signals at once: the project's avatar, the agent's icon,
  the status ("Needs you", "Running", "Done", "Failed"), the pull request's number and
  "2 side · 1 needs you · ● 1". The row also sits under a header that repeats its status
  ("Needs you" above a row that says "Needs you").
- **Too many sections.** Pinned, Needs you, Running, Snoozed, Settled: five buckets, and two
  words for "finished" (Done and Settled).
- **Duplicate navigation.** "New session" is in the list and is the `+` in the title bar. All
  projects, New session, Automations, Pull requests, Code review, Computers and the search
  compete for the same space before the first session.
- **Double headers in the side pane.** A row of tabs, and under it another row with the same
  title ("Why does the port collide?" twice).
- **Dense toolbars.** The design pane has Page/Canvas, the file picker, Fit/1440/834/390 and
  seven icons plus `…` on one line.
- **Loose numbers under the composer** ("31%", "+5 -6") without a label.

## Principles

1. **One signal per thing.** A row shows one status; the section's header doesn't repeat it.
2. **What is rarely used moves to a menu or the command palette (⌘K)**; it doesn't disappear.
3. **One place per action.** What is in the title bar and has a shortcut needs no row.
4. **Show on hover** what is only needed to act (branch, pull request, the row's menu).

## Proposals

From the least risky to the most. Each can ship alone.

### P1. Two-line session rows

| Today | Proposed |
|---|---|
| L1: project avatar · project · counts · status · age | L1: agent icon · **title** · status (a coloured dot) |
| L2: agent icon · title | L2: project · branch · #PR (muted) |
| L3: branch · pull request badge | — |

- The project's avatar ("F", "K") goes: its name is on L2, and with one project filtered L2
  leaves it out.
- The status becomes a coloured dot, with the word only when the section doesn't say it
  already (such as "Failed" inside "Needs you").
- The branch is left out when it is the default one (`main`).
- "2 side · 1 needs you" becomes one count beside the title.
- The age ("9m") shows only on hover or in "Later".

Gain: a row goes from 61 px to 45 px (one line less), about 33 % more sessions without
scrolling.

![Sidebar: Full and Simpler interface](mockups/simple-interface-sidebar.png)

### P2. Three sections instead of five

- **Needs you**: waits for an answer, failed, or finished without a review (takes in "Done").
- **Working**: the agent is at work ("Running" today).
- **Later** (folded): Snoozed + Settled, with the reason in the row ("until tomorrow 9:00",
  "PR merged").

Pinned stops being a section: a pinned session wears a pin and comes first in its own section.
"Done" and "Settled" stop living side by side as words.

### P3. A shorter primary navigation

- Drop the **New session** row (the title bar's `+` and ⌘N stay).
- Join **Pull requests** and **Code review** as **Review**, with tabs inside.
- Move **Automations** and **Computers** to a "More" menu in the footer, beside Settings, and
  to ⌘K. Computers keeps its count as a dot in the footer while something waits.
- The search is the only fixed row under the project picker.

Result: project picker, search, Review; then the sessions.

### P4. One header in the side pane

The active tab already shows the title. The second row (list icon, title, badge, open outside)
folds into the row of tabs: the status badge inside the tab, "open outside" beside maximise.

### P5. The design pane's toolbar

- Fit/1440/834/390 → one width menu ("Fit ▾").
- Keep only Preview, Comments and Tweaks visible; the rest (edit, reload…) goes into `…`.

### P6. The composer's footer

- "31%" (context used) and "+5 -6" (changes) move to the session's header as a chip with a
  tooltip, or show only past a threshold (context > 70 %).

### P7. The transcript

- Join "Thought process" and a turn's tool summary in one line that unfolds ("Thought · ran 1
  command · read 2 files").
- The task list (Todo 2/5) folds to one line while the agent isn't working.

## Status

One setting turns everything on (`UiSettings::simple_ui`, `"simpleInterface"` in
`settings.json`; on the web `halterio.simpleInterface` in `localStorage`).

| | Desktop (`crates/ui`) | Web (`apps/web`) |
|---|---|---|
| P1 two-line rows | Done: `shell/sidebar_two_line.rs`. Status on the title's line; project · branch · PR on the second; leaves out `main`/`master` and a branch prefix that repeats the project. | No |
| P2 sections | Done: `shell/simple_ui.rs`. Needs you, **Working** (Running before), Recent and the **Later** shelf (Snoozed + Settled, each snoozed one with when it returns). No Pinned section: pinned ones come first in theirs, with a pin. | No |
| P3 navigation | Done: New session (`+` and ⌘N stay) and Automations leave the navigation; Automations becomes a button in the footer. They are kept in `sidebar_hidden_items`, so ⋯ → Navigation can bring them back. | No |
| P4 one header | Doesn't apply (there is no second row). | Done: a side chat loses its header; its two buttons float in the corner, and the tab wears an amber dot when it needs an answer. |
| P5 design toolbar | Done: one width button that steps through Fit → 1440 → 834 → 390; Reload moves into the ⋯ menu. | Doesn't apply (there is no design pane). |
| P6 composer footer | Doesn't apply (no "+5 −6"; the rings open their cards). | Done: the context ring shows from 70 %. The changes and the PR stay (they are buttons). |
| P7 transcript | Thinking and tools are together already. Done: the task list folds while the agent isn't working. | No |

Left to do:

- One count of side chats in the row, and the age only on hover (P1).
- Joining Pull requests and Code review, and Computers in the footer (P3): the desktop app has
  no navigation rows for them.
- P1–P3 and P7 on the web, and on iOS and Android.

Fixtures: `HALTERIO_SIMPLE_UI=1` in `sidebar-fixture` and `design-fixture`; on the web,
`?demo=1` with the setting on.

![A side chat on the web: Full and Simpler interface](mockups/simple-interface-web-side-chat.png)

## Out of scope

- Changes to the engine or the RPC: all of the above is presentation of data there is already.
- The customization API: if a part that can be hidden today (row, section, nav) changes its name
  or disappears, a customization breaks. The parts there are must stay under the same name (even
  empty, or somewhere else); read `crates/customize/api/v1.json` before each proposal.

## How to build it

- Behind the **Simpler interface** setting, to compare and go back; it becomes the default once
  it has proved itself.
- New code in new modules (`shell/simple_ui.rs`, `shell/sidebar_two_line.rs`), with small hooks
  in `shell.rs` and `shell/spaces.rs`.
- Each proposal with its fixture in `crates/ui/examples/` (extend `sidebar-fixture.rs` for
  P1–P3) and a screenshot before and after.
- P1–P3 are for iOS and Android too (the same list of sessions); do all three apps together and
  capture them with `scripts/ios/capture.sh` and `scripts/android/capture.sh`.

## Open questions

1. Does "Done, not reviewed" belong in Needs you, or is it enough to go straight to Later?
2. Are Automations and Computers used every day? If so, they may deserve to stay as icons in the
   footer.
3. Does the "Simpler interface" setting stay for good, or does it go after the transition?
4. Should "Recent" fold into Needs you/Working, or is it the main list and stays?
