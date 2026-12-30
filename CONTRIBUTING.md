# Contributing to Halterio

Thanks for helping! Halterio is early, and bug reports, ideas, documentation and code are
all welcome.

## Report a bug or suggest something

[Open an issue](https://github.com/zobeli-dev/halterio/issues/new/choose) and pick a form.
For a bug, include your Halterio version and the agent you used. `halterio triage` collects
the logs; remove tokens, paths and anything private before you post them.

Found a security problem? Please don't open an issue. Report it privately, as described in
[SECURITY.md](SECURITY.md).

## Find something to work on

- Issues labelled
  [good first issue](https://github.com/zobeli-dev/halterio/labels/good%20first%20issue) or
  [help wanted](https://github.com/zobeli-dev/halterio/labels/help%20wanted).
- The [implementation plan](docs/IMPLEMENTATION_PLAN.md) is the roadmap. Each open task there
  (`S4`, `RC1b`, …) is meant to become one pull request.

A small fix can go straight to a pull request. For anything larger, open an issue first, or
comment on the one that's there, so we can agree on the approach before you put time into it.

## Set up

You need the latest stable Rust, Git and your platform's build tools. The
[development guide](docs/guides/development.md) lists them, along with the code layout and
the settings.

1. [Fork the repository](https://github.com/zobeli-dev/halterio/fork) and clone your fork:
   ```bash
   git clone https://github.com/<you>/halterio
   cd halterio
   ```
2. Build and run it with its own data folder and port. Without them, your build shares the
   sessions and settings of a Halterio you have installed.
   ```bash
   # macOS
   scripts/run-macos-dev.sh
   # Linux
   HALTERIO_DATA_DIR="$PWD/target/dev-data" HALTERIO_IPC_PORT=49777 cargo run -p halterio --bin halterio
   ```
   ```powershell
   # Windows
   ./scripts/run-windows-dev.ps1 -Isolated
   ```

The first build compiles the UI engine and takes a while. To try the app without an agent
CLI, set `HALTERIO_HARNESS=mock`, which runs a scripted agent.

## Make a pull request

1. Branch from `main`: `feat/<slug>`, `fix/<slug>` or `docs/<slug>`.
2. Keep it small and about one thing. Put new features in new modules where possible, so
   open pull requests don't conflict in the large shared files.
3. Before pushing, run the checks for what you touched:
   ```bash
   cargo fmt --all
   cargo check --workspace
   cargo test -p <crates you touched>
   (cd edge && npm ci && npm test)  # if edge/ changed
   (cd site && bun test)            # if site/ changed
   ```
   The [development guide](docs/guides/development.md#tests) has the commands for the other
   parts, and what differs on Windows.
4. Say what changed and why, and how you tested it. For a UI change, add a screenshot of a
   fixture (`crates/ui/examples/*-fixture.rs`).

If you're new here, a maintainer has to approve the CI run on your pull request, so the
checks may wait a little before they start.

Using a coding agent is fine; Halterio is built with them. Point it at
[AGENTS.md](AGENTS.md), and read and test what it wrote before you ask for a review.

## Commit messages

Use the imperative mood with an optional scope:
`ui(sidebar): three-line thread rows`, `remote: Noise IK resume`, `docs: edge guide`.
Mention the plan task id in the body when there is one.

## Code style

- Follow the surrounding code. Its comments explain *why* a choice was made.
  Keep that habit, and skip comments that only restate the code.
- No `unwrap()` on I/O or user input outside tests.
- UI: colors are paint only, layout never depends on them. Every interactive element
  gets an accessible label. Motion honors reduced-motion settings.
- New RPC methods: add the constant in `crates/rpc/src/lib.rs::methods`, classify it
  in the engine's `forwardable` list if it should be device-addressable, and give it a
  remote scope. The policy completeness test fails
  until you do.

## Security-sensitive areas

Changes to `crates/remote`, `crates/engine/src/auth.rs`, `credentials.rs`,
`workspace_files.rs`, `crates/rpc/src/ipc_auth.rs` or `edge/` need a second review.
See [SECURITY.md](SECURITY.md).

## License

By contributing you agree that your contributions are licensed under the
[MIT License](LICENSE), and under the Apache License 2.0 in `vendor/gpui` and
`crates/editor`.
