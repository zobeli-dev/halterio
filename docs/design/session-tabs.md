# Session tabs

Status: **implemented** (2026-12-06, the owner's request), desktop only.
Code: `crates/ui/src/shell/session_tabs.rs`; the titlebar in `shell/tabs.rs`.

Several sessions can be open in the main view at once, one tab each, in the
titlebar where the open session's name used to be. There was a tab strip once,
and it was taken out in August 2026 in favour of "the sidebar is the
session list"; tabs come back on top of that list, not instead of it.

## Model

- The selection stays the one source of truth. The open tab always shows the
  selected session, or the new-session canvas (a tab whose id is empty).
- Whatever changes the selection (a sidebar click, ⌘1–9, Ctrl+Tab, a
  notification, the palette) changes what the open tab shows. When the session is
  already in another tab, that tab comes forward instead.
- Only these add or remove tabs: "Open in new tab", the new-session canvas, closing
  a tab, and settling a session (its tab closes).
- `reconcile` (pure, tested) brings the tab list in line with the selection on every
  titlebar render: it drops tabs of sessions that are gone or settled, keeps one
  canvas tab and no session twice. A settled open tab's place goes to the session
  the app selects next.
- Tabs are this computer's: `sessionTabs` and `sessionTabActive` in
  `ui-settings.json`. At launch the tab that was open comes back. Phones and the web
  app have no tabs.

## Opening and closing

| Action | Effect |
| --- | --- |
| Click a sidebar row | Opens it in the open tab (as before tabs) |
| Middle-click a row, or its menu's **Open in new tab** | A new tab after the open one. ⌘-click stays multi-select |
| Titlebar **+**, ⌘N, ⌘T, New session, a project's **+** | The canvas in a new tab (an existing canvas tab is reused) |
| Click a tab | Shows it |
| Middle-click a tab, its ×, or ⌘W | Closes it; the session keeps running. The next tab shows, else the one before. The last tab leaves the canvas |
| ⌘W on a lone canvas tab | Closes the window (macOS), as ⌘W did before |
| ⌘⇧] / ⌘⇧[ | Next and previous tab, wrapping |
| Right-click a tab | Close tab, Close other tabs, Close tabs to the right, Show in sidebar, Settle session |
| Drag a tab onto another | Takes its place |

The tab keys are fixed (not in Settings → Shortcuts yet) and bound in the
shell's key context, so the browser pane keeps its own ⌘T and ⌘W. Off macOS they
are Ctrl keys, and the terminal keeps them (Ctrl-W deletes a word there).

## Look

- One tab draws exactly as the titlebar did before: the agent mark and the title.
  A customization's `#session-header` replacement applies then. With two or more
  tabs the strip shows, and the header's extra items follow it.
- A tab is the agent mark, the title, the status (wings while running, the amber or
  red dot when it needs you or failed) and a close button on hover. The open tab
  has the raised fill.
- Tabs are 220 wide while there's room, then shrink alike down to the agent mark;
  the open one keeps 120. Past that the strip scrolls sideways.

## Left out

- A "+N" overflow menu (the strip scrolls instead).
- Rebinding the tab keys.
- Per-tab panes: switching tabs switches sessions exactly as the sidebar does, so
  the right pane, files and terminal follow the session as they always have.
