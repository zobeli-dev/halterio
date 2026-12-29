# agent-desktop

Halterio ships [agent-desktop](https://github.com/vercel-labs/agent-desktop) (Vercel Labs,
Apache-2.0) and offers it to agents as one tool, `desktop`. It is the only Computer Use on
Linux and the main way to work on macOS, where `/computer-use` asks for it first. On Windows
the app tools stay first: they also reach what has no accessibility action, in the background.

## What it adds

Computer Use already had a whole-screen mode and a background app mode on macOS and
Windows. agent-desktop adds:

| | App mode (macOS, Windows) | `desktop` (macOS, Windows, Linux) |
| --- | --- | --- |
| Dense apps | a tree of up to 1,200 elements | a shallow skeleton, then drill into one region |
| Finding an element | read the tree | `find` by role, name, value or text |
| Waiting | fixed settling | `wait` on an element, text or window |
| Stale targets | a number from the latest state | a ref that fails with `STALE_REF` instead of hitting the wrong element |
| Knowing an action landed | a note | a delivery state that says whether a retry is safe |
| Windows | no | move, resize, minimize, maximize, restore, focus |
| Several steps in one call | no | `batch`, with every rule applied to each step |
| Background pointer | Windows: click, right-click, drag, wheel | no |
| Real pointer | whole-screen mode | `double-click`, `drag`, `hover`, `mouse-*`, on a ref or a point |
| Clipboard and notifications | no | behind a second switch |
| Linux | no | yes (AT-SPI, X11 and Wayland) |

App mode and the whole-screen tools stay. They're the fallback when the CLI isn't installed,
which is the case on a Windows install that updated itself.

## Why ship it rather than port or link it

- **Porting** would mean maintaining about 190,000 lines of platform code against a project
  that released three times in the week we adopted it.
- **Linking** isn't available: its crates are `publish = false`. Even as a git dependency it
  would put native accessibility calls in the engine's process, where a crash takes every
  running session down and a hung app can't be killed. On macOS it also keeps native objects
  in a private host process, which a library call wouldn't have.
- **A separate process** can be killed on a deadline, adds 4 to 8 MB depending on the
  platform, and upgrades by changing one pin.

## How it's put together

```
agent ── halterio mcp `desktop` ── IPC ComputerUseDesktop ── computer_use::desktop_tool ── agent-desktop
                                                              the rules, in the engine      beside the engine
```

- `crates/agent-desktop` knows the CLI: where it is, how to run it with a deadline, the
  requests agents may make, and what an agent has seen. No Halterio dependencies, so it
  builds for every target and runs alone in a Linux container.
- `crates/engine/src/computer_use/desktop_tool.rs` applies the rules.
- `crates/mcp/src/computer_desktop.rs` is the tool.

While the user's Hidden desktop switch is on (Windows), `launch` is refused and names
`get_app_state`: the CLI only sees the user's desktop and would open the app there.
- `crates/engine/src/computer_use/desktop_preview.rs` keeps the side pane's picture.
- `dist/agent-desktop/pin.txt` holds the version and each archive's checksum.
  `scripts/fetch-agent-desktop.sh` (and `Get-AgentDesktop` in `scripts/package-windows.ps1`)
  download and verify it, and a mismatch fails the build. Packages put the CLI beside the
  engine; the engine never looks on `PATH`.
- State goes in `{data_dir}/agent-desktop`, not `~/.agent-desktop`, with mode 0700.

## The side pane

agent-desktop answers in text, so on its own the Computer surface would have nothing to show.
While a command runs and for 4 seconds after, the engine captures the app's window about once
a second and publishes it to the Computer Use view. An image that hasn't changed isn't sent
again. The agent never receives these frames. It sees what it asked for.

- Only an app the tool already let through is captured, so the protected list needs no second
  check. A launched app is looked up in the inventory first, because a launch names something
  that wasn't running.
- A frame is published only while the switch is on and the caller still holds Computer Use in
  that app. Turning the switch off waits for the worker, so nothing is captured afterwards and
  deleted state can't come back.
- Commands with no app (`status`, `list-apps`) leave the pane where it is. Moving to another app
  drops the previous image at once.
- An app with several windows can't be captured by name. The capture falls back to the focused
  window, or else the first visible one, from the CLI's own refusal. A command that names a
  window shows that window.
- On macOS this needs Screen Recording. Without it the surface says so.

## The rules

Every Computer Use rule applies. Upstream's protections stay on underneath.

- **The switch, one call at a time, one holder.** The same `begin` as every other Computer Use
  call. Turning it off kills a running command and deletes stored snapshots. RPCs are local
  only.
- **Protected apps.** Commands name a target: without `--app`, the CLI would act on the
  focused app, which may be a terminal. The name is resolved through `list-apps` first, by the
  CLI's own matching rule, and if anything it could mean is protected the command never runs.
  Protected windows don't appear in `list-windows`, because titles leak.
- **Only what was shown.** A ref or window id must be one this agent received
  (`agent_desktop::Session`). That list is cleared when the lease changes hands, and nothing
  from a protected app is ever on it.
- **Password fields.** An element's states are read before any text moves, in either
  direction. The CLI leaves password values out of its trees.
- **No flags from agents.** `plan` builds every argv from typed fields. Values are attached to
  their flag (`--app=…`) or follow `--`, so `--headed` in a text field is text.
- **The real pointer is asked for by name.** Everything else stays headless. A plan that uses
  the pointer says so, and only those plans carry `--headed`. `physical` is accepted on `click`
  and `right-click` but not on `type`, `clear` or `scroll`, because physical typing goes to
  whatever has focus rather than to the ref.
- **Refs with the pointer.** A ref must be one this agent saw, like any other, and for a `drag`
  that goes for both ends. The CLI focuses the exact window and hit-tests before it delivers.
- **Bare points.** A point has no app to check, so the engine asks the OS what's under it
  (`Desktop::target_at`, macOS) and refuses a protected app. On Linux and Windows any protected
  window at that point refuses, read from the CLI's window list, which uses the same
  coordinates and has no stacking order. That's stricter than it needs to be, and it can refuse
  a point an unprotected window covers. Moving
  the pointer (`mouse-move`, `hover`) lands on nothing and isn't checked, as in the
  whole-screen tools.
- **Clipboard and notifications.** They have no single app to check and hold passwords and
  sign-in codes, so they need a second switch in Settings. It starts off, isn't saved, and goes
  off with Computer Use. A clipboard its owner marked as a password (macOS, by the
  nspasteboard.org types) needs a third switch, Copied passwords, which only shows while the
  second is on and goes off with it. The switches are the user's: the tool has no field for
  them, because the engine can't tell an agent saying the user agreed from the user agreeing.
  What's read goes to the agent's model and stays in the chat, and the switch says so. Protected apps' notifications are removed from results, and an action
  on a notification must name its sender. The clipboard takes text only, so no paths.
- **`batch` is the engine's, not the CLI's.** The CLI's own `batch` would run steps past these
  rules. A batch is planned whole first, so a malformed one runs nothing, then each step goes
  through the same path as a single call. It holds Computer Use for its whole length (at most 32
  steps, 2 minutes). The CLI's event baseline isn't shared between steps, so a `wait` on an event
  starts counting from when that step runs.
- **Left out:**
  - Shell surfaces (`open-system-surface`, the Dock, Spotlight, the Start menu). They reach
    every app, so they're a way round the protected list.
  - Anything taking a path or a process: `--screenshot`, `--trace`, `session`, `trace`,
    `launch --arg/--env/--cwd/--cdp`, `clipboard-get --out`, `clipboard-set --image/--file-url`,
    `permissions --request/--guide`.
  - `--force`, on `close-app` and `press`.
  - `cursor-overlay`, which needs a CLI session for every command, and `wait --notification`.
  - `key-down`, `key-up`, `mouse-down`, `mouse-up`, which the CLI reserves and fails closed.

### What these rules don't cover

They bind the `desktop` tool. An agent with a shell can run the binary inside the app bundle
directly, as it can run `osascript` today, and on macOS a child of Halterio shares Halterio's
Accessibility grant. That is the existing trust model ([SECURITY.md](../../SECURITY.md)): the
harness's sandbox and permission prompts are what limit shell access. The binary is kept off
`PATH` so nothing reaches it by accident.

## Limits

- **macOS, locked screen.** While the screen is locked, `_AXUIElementGetWindow` fails, so the
  CLI can't match accessibility windows to on-screen ones and refuses every snapshot
  (`window_without_accessibility_element`; seen on macOS 26.6).
- **Windows updates.** The in-app updater replaces only `halterio.exe`, so an install gets the
  CLI from the installer or zip and keeps that version until the next one. Without it the tool
  says so; app mode is unaffected.
- **Clipboard passwords** are only recognized on macOS, and only when the password manager marks
  them. On Windows and Linux, and for an app that doesn't mark them, the second switch is the
  only protection, and Copied passwords isn't offered.
- **Notifications on macOS and Windows.** With the list closed, `list-notifications` needs
  `physical`, which opens it and brings it forward.
- **Linux** needs the user's graphical session, `at-spi2-core` and a window manager. Upstream
  targets GNOME on Ubuntu 24.04. There's no whole-screen mode, and `screenshot` depends on the
  session type.
- **Host process (macOS).** The CLI's private host exits after 15 idle minutes, so it can
  outlive the switch by that long. It answers only its own user and holds no stored snapshots.

## Upgrading

Change the version in `dist/agent-desktop/pin.txt`, copy each archive's sha256 from the
release's `checksums.txt`, check origin with
`gh attestation verify <archive> --repo vercel-labs/agent-desktop`, and run the live test at
the top of `crates/agent-desktop/tests/live.rs`. Commands and flags are pinned by `plan`, so
a renamed flag shows up there as a failed live test, not as a silent change.
