# Inline file chips

A file an agent names in its reply — a Markdown file link, a path in a code span, or
a bare path in prose — renders as a chip when it resolves to a file the chat can
open. Clicking the chip opens the file in that chat's side pane, at the line when
the reference has one.

The chip is the transcript's existing **file badge** (tool rows, sent-attachment
pills) sized for a line of prose, so a file looks the same wherever the transcript
names it.

## Anatomy

| Part | Spec |
| --- | --- |
| Pill | `theme.ink(0.06)`, radius 5, 20 px tall on a 22 px line (1 px inset top and bottom), no border, no underline |
| Icon well | 18 px square, radius 4, `file_icons::well_bg`, 1 px from the pill's left edge, vertically centered |
| Icon | the file-icon theme's icon for the path, 14 px, centered in the well |
| Gap | 6 px between the well and the label |
| Label | the file name in the prose font and color; a name two paths in one reply share grows trailing components until they differ (`ui/src/lib.rs`, `engine/src/lib.rs`) |
| Line | ` · L123` after the name when the reference has a line, at 55 % of the label color |
| Right padding | 6 px |

## States

- **Rest:** as above.
- **Hover:** pill to `theme.ink(0.10)`, pointer cursor; the existing link tooltip shows
  the full path.
- **Context menu, keyboard activation, copy:** unchanged from file links. Copy and
  selection read the original path (`crates/ui/src/shell.rs:4360`), never the label.

## Layout rules

- A chip never breaks across lines: its label uses non-breaking spaces and its icon and
  padding are reserved as non-breaking slots in the shaped text, so nothing reflows on
  hover.
- Slot widths come from the pinned slot font, so the geometry above holds at every text
  size; any rounding surplus falls outside the pill.
- A paragraph that is a single chip no longer gets the sole-file icon tile beside it.
- Web links keep their underline. File links outside every known root, links in chats
  on another device, and surfaces without a root snapshot (previews) keep the plain
  link style.

## Mockup

Variants (before/after, hover, light, file list) were reviewed as an HTML mockup in the
implementing session; the running app is the reference now.
