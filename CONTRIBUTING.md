# Contributing to Halterio

Thanks for helping! Halterio is early. The roadmap lives in
[docs/IMPLEMENTATION_PLAN.md](docs/IMPLEMENTATION_PLAN.md), and each task there
(`S4`, `RC1b`, …) is meant to become one pull request.

## Workflow

1. Open or claim an issue that names a plan task, or describe the change if it's a fix.
2. Branch from `main`: `feat/<task>-<slug>`, `fix/<slug>` or `docs/<slug>`.
3. Keep PRs small and focused. Put new features in new modules where possible, so open
   PRs don't conflict in the large shared files.
4. Before pushing:
   ```bash
   cargo fmt --all
   cargo check --workspace
   cargo test -p <crates you touched>
   (cd edge && npm test)            # if edge/ changed
   ```
5. In the PR description, include what changed and why, how you tested it, and a
   fixture screenshot for UI changes (`crates/ui/examples/*-fixture.rs`).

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
