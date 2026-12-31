# Development guide

## Prerequisites

| Platform | Install |
| --- | --- |
| All | Latest **stable Rust** via rustup (`rustup update stable`). The pinned GPUI needs a recent stable, and 1.92 is too old. Git. Node.js 22.19+ for `edge/`. |
| Windows | Visual Studio C++ Build Tools, Windows SDK (`rc.exe` embeds the icon), CMake. LLVM/`clang` on ARM64. Details: [reference/windows-development.md](../reference/windows-development.md) |
| macOS | Xcode command-line tools. See `scripts/run-macos-dev.sh` for a signed dev bundle |
| Linux | The GPUI system packages listed in `.github/workflows/ui-tests.yml` (Wayland/X11, xkbcommon, Vulkan, fontconfig, ALSA, …) |

You need at least one agent CLI installed and signed in to run real sessions, for
example `claude` (Claude Code) or `codex`. Without one, `HALTERIO_HARNESS=mock` runs
a scripted agent.

## Build and run

```bash
cargo run -p halterio --bin halterio              # headed app (starts or attaches to the background engine)
cargo run -p halterio --bin halterio -- headless  # engine only, serves IPC on 127.0.0.1:28654
cargo run -p halterio --bin halterio -- status    # engine and profile status
cargo build --release -p halterio     # distribution build (fat LTO, opt-level s; about 18 min cold)
```

The background engine keeps running after the app quits, so a rebuilt app can end up
attached to an old engine. To rebuild and restart both in one step:

```powershell
./scripts/run-windows-dev.ps1              # Windows: stop this build's app + engine, build, run
./scripts/run-windows-dev.ps1 -Isolated    # separate data dir and IPC port
./scripts/run-windows-dev.ps1 -Release
```

On macOS the equivalent is `scripts/run-macos-dev.sh`, which always uses its own data
folder and port. On Linux, or with a plain `cargo run`, set them yourself:

```bash
HALTERIO_DATA_DIR="$PWD/target/dev-data" HALTERIO_IPC_PORT=49777 cargo run -p halterio --bin halterio
```

Without that, your build shares an installed Halterio's sessions and settings, and
attaches to its background engine when it is running.

Computer Use on macOS needs Screen Recording and Accessibility, which macOS grants per
app identity. Test it from the signed dev bundle (`scripts/run-macos-dev.sh`, which
appears as "Halterio Dev" in System Settings → Privacy & Security). A bare `cargo run`
borrows the permissions of whatever terminal launched it. To check capture without
sending input, run
`cargo run -p halterio-engine --example computer_use_probe -- <out-dir> [x y w h]`.

Computer Use app mode on Windows has live tests that drive windows of their own (a classic
window in the test process, a Windows Forms window in a PowerShell process, and
Calculator when it is not already open) and check that none comes to the front:
`cargo test -p halterio-engine --lib computer_use::windows -- --include-ignored --nocapture`.
Those windows open on your desktop. The `computer_use::windows_hidden` tests use Chrome, Edge,
VS Code and the character map on a hidden one, with throwaway profiles.

The `desktop` tool needs the agent-desktop CLI. `scripts/run-macos-dev.sh` installs it in
the dev bundle. Anywhere else, fetch it and point the engine at it:
`scripts/fetch-agent-desktop.sh aarch64-apple-darwin /tmp/agent-desktop`, then
`HALTERIO_AGENT_DESKTOP=/tmp/agent-desktop/agent-desktop`. Its live test is at the top of
`crates/agent-desktop/tests/live.rs`, and
`cargo run -p halterio-engine --example desktop_tool_probe -- '{"command":"status"}'` sends
requests through the engine's rules.
They never touch apps you have open; run them on a desktop session, not over SSH.

The Automations page has a fixture (list, inbox, detail, editor, a pending change):
`HALTERIO_AUTOMATIONS=<list|inbox|detail|editor|new> cargo run -p halterio-ui --example automations-fixture --features automations-fixture -- [--capture <dir>]`.

Automations' "Connect with Linear" uses Halterio's public Linear OAuth application
(its client id is built into `automations/linear_oauth.rs`; no client secret, the
sign-in uses PKCE). To test with your own (Linear → Settings → API → OAuth
applications, callback URL `http://localhost:41872/linear/callback`), build or run with
its client id in `HALTERIO_LINEAR_CLIENT_ID`.

Settings → Cloud → Cloud provider and what the composer says when a send to Cloud needs one
have a fixture (every state is listed at the top of the file; without `--state`, `--capture`
saves them all):
`cargo run -p halterio-ui --example cloud-provider-fixture --features cloud-provider-fixture -- [--state <none|connect|several|reconnect|send-connect|…>] [--capture <dir>]`.

Continue on another computer has a fixture with its menu row, every state of the dialog and the
links on both sessions (`--only <name>` shows one of them):
`cargo run -p halterio-ui --example continue-chat-fixture --features ui-fixture -- [--only <name>] [--capture <dir>]`.

The Computer side pane has a fixture inside a real shell:
`HALTERIO_COMPUTER_PANE=<app|working|empty|no-capture|off> cargo run -p halterio-ui --example computer-pane-fixture --features computer-pane-fixture -- [--capture <dir>]`.
`HALTERIO_COMPUTER_PANE_PNG` shows a real capture, such as one from `desktop_tool_probe`.

The Simulators side pane has a fixture with every state:
`HALTERIO_SIMULATORS=<hub|installing|platforms|agents|list|viewer|off|failed> cargo run -p halterio-ui --example simulators-fixture --features simulators-fixture -- [--capture <dir>]`.
Two ignored tests run the real path against a simulator by name: they install and start
Expo Device Hub, boot it, stream it and power it off. Set `HALTERIO_ADAPTERS_DIR` to keep the
install out of `~/.halterio`:

```sh
HALTERIO_ADAPTERS_DIR=/tmp/halterio-tools HALTERIO_LIVE_SIMULATORS="iPhone 16 Pro" \
  cargo test -p halterio-engine --lib live_hub -- --ignored
HALTERIO_ADAPTERS_DIR=/tmp/halterio-tools HALTERIO_LIVE_SIMULATORS="iPhone 16 Pro" \
  cargo test -p halterio-ui --lib a_live_simulator -- --ignored
```

### GPUI

The UI engine, GPUI, is part of this repository: [`vendor/gpui`](../../vendor/gpui/README.md),
under its own Apache-2.0 license. Nothing private is needed to build Halterio.

The first build compiles GPUI and takes a while. Later builds are
incremental. Dependencies are optimized even in the dev profile (`[profile.dev.package."*"]`).

## Layout

| Path | What |
| --- | --- |
| `apps/halterio` | the `halterio` / `halterio-engine` binaries: CLI, headed/headless boot, daemon, paths |
| `apps/ios` | the SwiftUI iOS app ([README](../../apps/ios/README.md)) |
| `crates/proto` | wire types plus pure view derivations shared by every frontend |
| `crates/doc` | Loro session-doc and workspace-registry schemas |
| `crates/sync` | room client, presence, SQLite snapshot store |
| `crates/harness` | agent adapters (Claude Code, Codex, ACP agents, Pi, opencode, mock) |
| `crates/engine` | sessions, run journal, doc host, repos/worktrees, diffs, terminals, accounts, auth, device relay |
| `crates/rpc` | ndjson RPC over WebSocket / in-memory, device-room relay codec |
| `crates/ui` | the gpui app: shell, sidebar, transcript, composer, panes, settings |
| `crates/editor` | the Files code editor, plain text inputs, checkbox and scrollbar (unstyled; `crates/ui` themes them) |
| `vendor/gpui` | GPUI, the UI engine: windows, drawing, text layout and input (Apache-2.0, its own workspace) |
| `crates/remote` | Direct Link: identity, Noise, pairing, scopes, listener and client |
| `crates/mobile-link` | Direct Link for the iOS app, exported with UniFFI |
| `crates/theme`, `syntax`, `markdown`, `text`, `visual*`, `zatex` | theming, highlighting, markdown, text layout, visuals, math |
| `crates/voice*`, `audio`, `orb`, `veil` | optional voice features |
| `crates/mcp` | the `halterio mcp` server agents use to talk to the engine |
| `crates/agent-desktop` | runs the bundled agent-desktop CLI ([design](../design/agent-desktop.md)) |
| `crates/update`, `notify`, `preview` | self-update, desktop notifications, preview tunnels |
| `edge/` | TypeScript Cloudflare Worker + Durable Objects (optional sync, relay, auth) |
| `site/` | the landing site |
| `dist/` | packaging assets (icons, plists, Inno Setup script, desktop entry) |
| `scripts/` | packaging, CI helpers, probes |

The full design is in [ARCHITECTURE.md](../../ARCHITECTURE.md).

## Tests

While iterating, filter to the module you changed, for example
`cargo test --locked -p halterio-engine --lib desktop_notify`. Cargo commands
that build into the same target directory wait on the same lock. Run them
in sequence, or use one invocation with several `-p` arguments.

For the engine's worktree tests, check `git --version` in the environment
running Cargo, including inside WSL. Use Git 2.36 or newer for
`git hook run` and `git worktree list --porcelain -z`.

On Windows, `cargo test --locked -p halterio-engine --lib cloud_sandbox::`
uses the Bash and coreutils bundled with Git for Windows to simulate the
Linux sandbox locally. Only `git.exe` needs to be on `PATH`.

In `apps/web`, run `bun install --frozen-lockfile` once, then `bun test src server`,
`bun run typecheck` and `bun run typecheck:server`. For repeat runs, start a
fresh Bun process each time so the server fixtures get new listeners.
In `site`, run `bun test`.

Run what CI runs for the area you touched:

```bash
cargo test -p halterio-proto -p halterio-doc -p halterio-rpc      # fast core suites
cargo test -p halterio-engine --lib
cargo test -p halterio-harness --lib
cargo test -p halterio-ui --lib -- --test-threads=1                # UI unit tests
cd edge && npm ci && npm test                                      # edge
```

Pull-request CI for the Rust code (`.github/workflows/ui-tests.yml`) has two jobs, which run
only when the pull request changes something they read. `ui-tests` runs the UI crate's unit
tests. `core-tests` runs `scripts/ci/test-core.sh`: the harness, engine, sync, update, doc,
preview and remote suites. A pull request that changes only crates
those suites don't depend on (`crates/ui`, mostly) or documentation skips the suites and
`core-tests` stays green with a "core-tests skipped" notice.
`scripts/ci/affected.py` decides that from the crate graph in the manifests, so a new
dependency needs no change there. Keep integration tests out of `crates/ui/tests`: one
of them makes CI compile the whole UI crate a second time.

`.github/workflows/service-tests.yml` covers the rest: the edge, the vault, the web app,
the website and the Android app, each in its own job. A job runs only when the pull
request changes its part or a file its tests read (`scripts/ci/changed-parts.sh`, which
decides for the Rust jobs too). When a test starts reading a file outside its own folder,
add that file there. The iOS app needs a Mac and has no pull-request CI: build it and run
its tests yourself when you change `apps/ios` or `crates/mobile-link`.

`main` requires all these checks. A skipped job counts as passed, but a workflow that never
starts leaves its checks waiting and blocks the pull request, so don't give these two
workflows a `paths` filter for pull requests.

On Windows, don't use `cargo check --workspace --all-targets`. A few
integration tests are Unix-only (`crates/engine/tests/adapter_chaos_live.rs`, for
example) and are only built on Linux and macOS by CI. Use the package lists in
`.github/workflows/windows.yml`.

UI work: extend or add a fixture under `crates/ui/examples/` (for example
`sidebar-fixture.rs`) and attach its screenshot to the PR.

## Configuration

| Variable | Default | Purpose |
| --- | --- | --- |
| `HALTERIO_DATA_DIR` | `%LOCALAPPDATA%\Halterio` / `~/.halterio` | profile, logs, journals, settings |
| `HALTERIO_IPC_PORT` | `28654` | engine IPC port (`0` = in-process engine, no port) |
| `HALTERIO_EMBED_ENGINE` | unset | `1` forces the in-process engine |
| `HALTERIO_NO_RESUME` | unset | `1` starts nothing by itself (the same as `--no-resume`, [cli.md](cli.md)) |
| `HALTERIO_HARNESS` | `claude-code` | default harness for new chats (`mock`, `codex`, `cursor`, `devin`, `grok`, `hermes`, `pi`, `antigravity`) |
| `HALTERIO_EDGE_URL` | `https://api.halterio.com` | edge for optional sync and relay ([self-hosting-edge.md](self-hosting-edge.md)) |
| `HALTERIO_WORKOS_CLIENT_ID` | placeholder | WorkOS client id. Empty string means dev-mode auth |
| `HALTERIO_EDGE_TOKEN` | unset | dev bearer (`AUTH_MODE=dev` edges) |
| `HALTERIO_ORG_ID` | `dev-org` | org scope in dev mode |
| `HALTERIO_CALLBACK_PORT` | `27641` | loopback port for the WorkOS sign-in callback |
| `HALTERIO_DEVICE_NAME` | hostname | device display name |
| `RUST_LOG` | `info` (long-running) | tracing filter |

Logs go to `{data_dir}/logs/halterio-{mode}.log`.

## Conventions

- Match the surrounding code: comment density, naming, module layout.
  Comments explain *why* in detail, so keep doing that.
- Put new features in **new modules** (`shell/sidebar_nav.rs`, `crates/remote`, …) so
  open PRs don't conflict in the large shared files.
- Colors are paint only and must never change layout. Animations honor reduced
  motion.
- Security-sensitive changes (remote, auth, file access) follow [SECURITY.md](../../SECURITY.md).
