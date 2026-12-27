<p align="center">
  <img src="dist/halterio.svg" width="96" alt="Halterio">
</p>

<h1 align="center">Halterio</h1>

<p align="center">
  A native desktop app for running, supervising and remotely controlling coding agents,
  written in Rust.
</p>

---

Halterio runs **Claude Code, Codex, Cursor, Devin, Grok, Hermes, Pi, opencode,
Antigravity, GitHub Copilot and oh-my-pi** side by side. Each thread gets its own checkout (local folder or git
worktree), with live transcripts, diffs, terminals and pull requests in one window. It is
local-first: no account and no network service are needed, and sessions stay on your
machine. It is free.

> **Status: pre-1.0.** Download the latest version for macOS, Windows or Linux from
> [halterio.com](https://halterio.com/#download); the app updates itself.
> macOS builds are signed and notarized; Windows builds are unsigned. See
> [CHANGELOG.md](CHANGELOG.md) and the [implementation plan](docs/IMPLEMENTATION_PLAN.md).

![The Halterio window: the sidebar groups sessions on several agents into Pinned, Needs you, Running and Settled, with branches and pull request numbers; the open Claude Code session sits beside the Design pane rendering the landing page it wrote.](site/public/img/app-busy-wings-dark.webp)

## Features

- **Many agents, one UI**: start sessions on any installed agent CLI, pick model and
  effort, steer or interrupt mid-run, and answer permission prompts and questions inline.
- **Isolated checkouts**: run each session in a fresh git worktree or directly in a
  folder. Diff pane, file browser, terminals (ConPTY / PTY) and PR views per session.
- **A sidebar that works like an inbox**: Needs you, snooze, undo, multi-select, and
  sessions that settle by themselves when their pull request merges or they go idle
  ([design](docs/design/inbox.md)).
- **Fast native UI**: gpui rendering, a virtualized transcript with streaming markdown
  and syntax highlighting, themes (including VS Code theme import).
- **Headed or headless**: the same engine runs inside the app or as a background
  daemon (`halterio headless`), so it can live on a server.
- **Remote control without an account**: pair another computer or a phone once, end-to-end
  encrypted, with per-device permissions ([Direct Link](docs/design/remote-control.md)).
- **iOS app**: follow and steer sessions from your phone over Direct Link
  ([apps/ios](apps/ios/README.md)).
- **Mesh**: agents start and follow work on your other computers
  ([design](docs/design/mesh.md)).
- **Automations**: agent runs that start on a schedule, on git or pull request events, or
  from Linear, and report back to an inbox ([design](docs/design/automations.md)).
- **Pull requests**: pull requests stay with their session, with review comments that go
  back to the agent.
- **Designs and browser**: agents write clickable HTML designs; comment on an element in a
  design or a web page and it goes to the agent ([design](docs/design/design-canvas.md)).
- **Computer Use**: agents can operate apps on this computer, behind a switch that is off
  by default ([architecture](ARCHITECTURE.md), §10.4).
- **Simulators**: iOS Simulators and Android Emulators in the session's side pane.
- **Agent accounts**: switch CLI logins and see plan usage meters.
- **Optional multi-device sync** through Halterio's Cloudflare edge, or one you host.
- **Optional Cloud**: connect your own account at a cloud provider and agents keep working on
  a Cloud computer with your laptop closed, or build and test in sandboxes. The provider bills
  you; Halterio is free ([design](docs/design/cloud-providers.md)).

Planned (see the [plan](docs/IMPLEMENTATION_PLAN.md)):

- **Quality of life**: a performance page in the app, find in chat, auto-resume after usage
  limits, commit and PR from the Changes pane, import of CLI sessions, several accounts at
  once, and multi-repo tasks ([design](docs/design/quality-of-life.md)).
- **Agent orchestration**: a worktree per child, wait-for-any, parent wake-up and budgets
  ([design](docs/design/agent-orchestration.md)).
- **The rest of the T3 Code ideas**, starting with inline HTML visualizations
  ([design](docs/design/inbox.md)).

## Build from source

Prerequisites: latest stable Rust (`rustup update stable`), Git, and the platform
toolchain (Windows: Visual Studio C++ Build Tools + Windows SDK; macOS: Xcode CLT;
Linux: the GPUI system packages). Details: [docs/guides/development.md](docs/guides/development.md).

```bash
git clone https://github.com/zobeli-dev/halterio
cd halterio
cargo run -p halterio --bin halterio                # the desktop app
cargo run -p halterio --bin halterio -- headless    # engine only (IPC on 127.0.0.1:28654)
```

You also need at least one agent CLI installed and signed in, for example `claude` or
`codex`.

Halterio keeps its data in `%LOCALAPPDATA%\Halterio` (Windows) or `~/.halterio`
(macOS/Linux). A build you make uses the same data and port as an installed Halterio. To
keep them apart, use `./scripts/run-windows-dev.ps1 -Isolated`, `scripts/run-macos-dev.sh`,
or set `HALTERIO_DATA_DIR` and `HALTERIO_IPC_PORT`
([development guide](docs/guides/development.md#build-and-run)).

## Documentation

| | |
| --- | --- |
| [Implementation plan](docs/IMPLEMENTATION_PLAN.md) | phases, tasks, milestones |
| [Architecture](ARCHITECTURE.md) | engine, sync, RPC, UI, edge |
| [Changelog](CHANGELOG.md) | what each release added, and what's unreleased |
| [Sidebar redesign](docs/design/sidebar-redesign.md) | the new shell, component by component |
| [Remote control](docs/design/remote-control.md) | pairing, Noise transport, scopes, protocol |
| [Mobile app](docs/design/mobile-app.md) | the iOS app: design and phases ([build it](apps/ios/README.md)) |
| [Development guide](docs/guides/development.md) | build, test, configuration |
| [Self-hosting the edge](docs/guides/self-hosting-edge.md) | optional sync and relay on Cloudflare |
| [Releasing](docs/guides/releasing.md) | tagging, building and publishing a version |
| [Docs index](docs/README.md) | everything else, including engineering notes |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Report security issues privately as described
in [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE), except [`vendor/gpui`](vendor/gpui) and [`crates/editor`](crates/editor), which
are under the Apache License 2.0 ([NOTICE.md](NOTICE.md)). Third-party components are listed
in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
