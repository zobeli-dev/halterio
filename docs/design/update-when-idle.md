# Restart to update when idle (IM23)

The desktop app downloads a new release in the background and offers
"Restart to update"; until now it installed only when someone clicked that or
quit. With **Settings → About → Restart to update when idle** on, the app
restarts into the downloaded release by itself once nothing has been busy for
15 minutes.

## The setting

- Off by default. Kept on this computer in `update-when-idle.json` in the
  app's data folder (`{"enabled": true}`); not synced, not an RPC.
- Shown on every install. Where this copy doesn't update itself (a source
  build, an unmanaged binary, a translocated or read-only bundle) the switch
  is dimmed and says so.
- Settings search finds it under "update", "restart", "idle", "overnight".

## When it restarts

All of these, across every main window, for the whole wait:

| Holds the restart | How it is read |
| --- | --- |
| A session on this computer has a turn running or waits on the person | `effective_indicator` is Working or AwaitingInput for a session whose `device_id` is this computer (any session when this computer's id is unknown) |
| A terminal tab still runs its shell | `TerminalPanel::any_running_tab`, bottom and right panels |
| Unsent composer text or files, or a send (and its uploads) in progress | `Composer::holds_unsent_work`, the main composer and every side chat |
| A file with unsaved edits | `Shell::all_file_edits_flushed` |
| A dialog drawn over the window | the window's overlays on its last frame |
| A live voice session | `VoiceController::is_live` |
| Key or pointer input while the window was in front | captured on the Shell root; input to a window behind others doesn't count |

The wait (`IDLE_FOR`, 15 minutes) starts when the update is staged or the
switch is turned on, and starts again whenever any of the above is seen. It
can be shortened for trying it out with `HALTERIO_IDLE_RESTART_AFTER_SECS`.

## How

- `crates/ui/src/app_update/idle_restart.rs`: the pure part. `armed(enabled,
  self_updating, flow)` (switch on, install updates itself, `Flow::Ready`),
  `IdleClock` (since when nothing has been busy; moves forward only), and
  `should_restart`. Unit tests with a fake clock.
- `crates/ui/src/shell/idle_update.rs`: one app-wide check, started at boot
  by `idle_update::init` and following the updater entity (`cx.observe`). It
  runs only while armed, once a minute: it reads every main window, reports to
  the clock, and when the wait is over restarts through
  `Shell::apply_staged_update`, the same path as the "Restart to update"
  button (`install_for_restart`, then the normal relaunch). Nothing runs
  while the switch is off or no update is staged.
- The check belongs to the app, not to a window's render: a minimized or
  covered window may not draw for hours (found on Linux, where a window
  without a window manager never rendered after the update was staged and the
  first, render-started version never fired).

Only the app restarts. The background engine keeps running; after the
relaunch the app reports an engine older than itself as it already does
(DAN-107, "Restart background service"). The engine's own
`HALTERIO_AUTO_UPDATE` for headless installs is unchanged.

## Verified

Linux, end to end: a managed install (`~/.halterio/app/0.7.0` behind
`current`) of the real app, a local feed (`HALTERIO_EDGE_URL`) offering
99.0.0, the switch on and a 20 s wait. The app downloaded and staged 99.0.0,
restarted 20 s later, `current` pointed at 99.0.0 and the relauncher started
the new binary; with or without a window manager. With the switch off it never
restarted; with the pointer moving over the window for 40 s it restarted 20 s
after the input stopped.

Not verified: the macOS bundle swap and Windows exe swap (the same
`install_for_restart` path the button already uses).
