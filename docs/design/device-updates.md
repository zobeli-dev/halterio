# Updates on every computer (T15)

Settings → Devices has an **Updates** section: one row per computer (this one
first, then the others, Cloud computers left out) with its Halterio version and
what is known about a newer one, its agents' pending updates, and one
**Update all** button.

- **Reading.** For each online computer the section opens the engine's own
  streams with `targetDeviceId`: `UpdateStatus` (the app) and
  `WatchHarnessUpdates` (the agents, when the computer has
  `harness-updates-v1`). They open when the Devices page renders and close ten
  seconds after it last rendered (`settings/device_updates.rs`). Nothing is
  read while Settings is closed, and nothing polls.
- **Where an app update can be applied.** `UpdateStatus.remoteApply` (new,
  `halterio_update::remote_apply_supported`) is true for a managed install
  (`~/.halterio/app/<ver>` + `current`) that is not the desktop app's
  background engine and runs as the installed service (`halterio.service`
  cgroup, or launchd's `dev.halterio.app`), so `restart_service` restarts it
  into the new version. A hand-started `halterio headless` or an engine
  embedded in a Linux desktop app reads false. Only there does
  Update all call `ApplyUpdate`. A desktop app elsewhere reads "Update on that
  computer" (before remote engine updates, below); this computer's app reads
  "Restart to update from the sidebar". Older engines leave the field out,
  which reads as false, the conservative answer.
- **Update all.** For every online computer, in parallel: the agent updates
  that can be applied (`ApplyHarnessUpdate`, all at once), then the app update
  where `remoteApply` allows it (`ApplyUpdate`, whose service restart ends
  that computer's engine). `ApplyHarnessUpdate` answers only when the update
  is done, and for an agent with a running turn that is when the turn ends,
  possibly after the 20-minute forward deadline. So Update all stops waiting
  for an agent once its stream says `WaitingForIdle`, or after 30 seconds
  without install progress, and reports it as "Agent update waits for the
  current run"; the engine there keeps the update. An install in progress is
  waited for, up to ten minutes, so a restart doesn't cut it off.
  An app update on a computer with a running or waiting session is held back
  until the person answers: **Update anyway**, **Skip those** (agents still
  update) or **Cancel**. Each computer then shows its outcome: agents updated
  or waiting, the version Halterio is restarting into, "Halterio skipped: a
  session is running", "Skipped: offline", or a "Couldn’t update …" line from
  `user_error`. A report goes when it stops being true (the computer is back
  online, or runs the version it was restarting into) and when the page
  closes. When the local engine reconnects, the streams open again on the new
  connection.
- **Engine.** No new RPC: `UpdateStatus` and `ApplyUpdate` were already
  device-addressable (Observe and Admin over Direct Link). An unmanaged install
  still refuses `ApplyUpdate` with "not update-managed";
  `device_routing.rs::a_forwarded_apply_update_on_an_unmanaged_install_is_refused`
  covers the forwarded case.
- **Cloud computers** keep their own update path (`CloudComputerUpdate`) and
  are not listed.

## Remote engine updates

Since remote engine updates, `ApplyUpdate` also works on the desktop app's
background engine, so the web app (the computers page) and another
computer's Update all can update a Mac or PC away from its owner
(`crates/engine/src/remote_update.rs`).

- **Status.** `remoteApply` is also true on a desktop app's engine whose
  install updates itself (`InstallKind::supports_desktop_update`).
  `remoteApplyBlocker` says why it can't right now (read-only location, disk
  image), and `installedVersion` is set while a newer version is installed
  than the engine runs (the app updated, its engine hasn't restarted yet).
  The engine refreshes both on every pass of its check loop.
- **`ApplyUpdate { onlyIfIdle? }`.** With `onlyIfIdle`, a running session or
  terminal program refuses with `busy: …` (`halterio_update::UPDATE_BUSY`),
  so a client can ask first. Then, in order:
  1. A newer version is installed: restart into it now, without waiting for
     sessions (`Updater::restart_into_installed`). On macOS only the app may
     start the engine, so the engine opens the app when it isn't running.
  2. A service install: stage, flip, restart, as before.
  3. The app is open (`WatchAppUpdateRequests` has a subscriber): the app
     downloads if it hasn't yet, installs the way "Restart to update" does,
     answers (`AnswerAppUpdateRequest`), and quits into the new version;
     the engine restarts once the new app runs. Unsaved file edits hold it
     back, with a message. Both methods are local only.
  4. The app runs but didn't subscribe (macOS only, an older app): refused.
  5. No app: the engine stages and installs the app itself
     (`Updater::install_desktop_from_engine`), then restarts; on macOS it
     opens the app, which starts the new engine.
  The reply is `{ok, version, how: "restart" | "install" | "app"}`.
- **Scope.** `ApplyUpdate` moved from `admin` to `drive`: it can only move a
  computer to the newest official release (its manifest signed with the
  offline release key pinned in the app, every file checked against that
  manifest's sha256, never a downgrade; docs/guides/releasing.md, "Release
  signing"), so what it can do is restart Halterio, which stops sessions, as
  `drive` can. Browsers never hold `admin` by default, so the web app could
  not have updated a computer otherwise.
- **This computer** keeps "Restart to update" in its sidebar; Update all
  never sends `ApplyUpdate` to its own engine.

