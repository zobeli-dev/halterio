# Notes for coding agents

Halterio is a Rust (gpui) desktop app for running coding agents. Read
[docs/IMPLEMENTATION_PLAN.md](docs/IMPLEMENTATION_PLAN.md) first. Most work is a task from it.

## Orientation

- Architecture: [ARCHITECTURE.md](ARCHITECTURE.md). Crate map:
  [docs/guides/development.md](docs/guides/development.md#layout).
- The sidebar is in `crates/ui/src/shell.rs` (`render_chat_sidebar`,
  `render_sidebar_footer`) and `crates/ui/src/shell/spaces.rs` (rows). Spec:
  [docs/design/sidebar-redesign.md](docs/design/sidebar-redesign.md). Snooze, settling,
  multi-select and the rest of the inbox: [docs/design/inbox.md](docs/design/inbox.md).
- RPC method names: `crates/rpc/src/lib.rs::methods`. Device-addressable methods:
  `crates/engine/src/rpc.rs::forwardable`.
- Remote control design: [docs/design/remote-control.md](docs/design/remote-control.md).
  The new code goes in `crates/remote`. The engine hosts in `remote_host.rs` and, as a
  controller, keeps paired hosts connected and in its views in `remote_peers.rs`.
- Mesh (agents working on other machines): [docs/design/mesh.md](docs/design/mesh.md).
- Handing a session off to another computer (`chat_handoff`; "handoff brief" is the
  provider switch): [docs/design/session-handoff.md](docs/design/session-handoff.md).
- iOS app: `apps/ios` (SwiftUI, XcodeGen; see its README) over `crates/mobile-link`
  (Direct Link via UniFFI; `scripts/ios/build-link.sh`). Design:
  [docs/design/mobile-app.md](docs/design/mobile-app.md). Capture screens with
  `scripts/ios/capture.sh` after UI changes.
- Android app: `apps/android` (Jetpack Compose, Gradle; see its README), the same screens
  over the same `crates/mobile-link` (Kotlin bindings; `scripts/android/build-link.sh`, run
  by Gradle). A change to one app's screens or models usually belongs in the other too.
  Capture screens with `scripts/android/capture.sh`.
- Both phone apps reach computers two ways: paired (Direct Link) and signed in to
  Halterio (the account relay, Cloud computers through the edge):
  [docs/design/mobile-app.md](docs/design/mobile-app.md) §4.10,
  `crates/mobile-link/src/account*.rs`. `scripts/mobile/` has the rigs for it; a release
  build signs in to Halterio's own edge only.
- Computer Use: [ARCHITECTURE.md](ARCHITECTURE.md) §10.4. The `desktop` tool is the bundled
  agent-desktop CLI ([docs/design/agent-desktop.md](docs/design/agent-desktop.md)); its rules
  are in `crates/engine/src/computer_use/desktop_tool.rs`.
- Automations: [docs/design/automations.md](docs/design/automations.md) §11 lists the
  modules (`crates/engine/src/automations*`, `crates/ui/src/automations/`).
- Annotate (experimental narrated screen recordings): [docs/design/annotate.md](docs/design/annotate.md);
  `crates/annotate` plus `crates/ui/src/annotate/`.
- Customizations (what an agent adds to, or draws in place of, the window on one computer):
  [docs/customizations.md](docs/customizations.md). `crates/customize` (manifest, slots, runtimes),
  `crates/ui/src/customizations/` (the window's host). What they can use is an API with a number
  (`"api"` in their manifest), in `crates/customize/src/api.rs`; see the rule below before changing
  anything they can reach.
- Cloud sandboxes (`sandbox_run`: an agent runs builds, tests and servers on a Cloud machine
  of its session's own): [docs/design/cloud-sandboxes.md](docs/design/cloud-sandboxes.md),
  `crates/engine/src/cloud_sandbox/`. Its §10 is the contract the apps build from.
- What an agent waits on (`waiting_on`, the "Waiting on …" line):
  [docs/design/waiting.md](docs/design/waiting.md).
- Dialogs an agent asks the person with (`ask_with_dialog`):
  [docs/design/agent-dialogs.md](docs/design/agent-dialogs.md). An agent sends blocks, never
  HTML, and never answers one.
- Suggested next prompts (the empty composer's Tab text):
  [docs/design/prompt-suggestions.md](docs/design/prompt-suggestions.md).
- A session's programs (`terminal_run`: an agent's dev servers and watchers in terminal tabs of
  its session): [docs/design/agent-terminals.md](docs/design/agent-terminals.md),
  `crates/engine/src/terminals/programs.rs`, `crates/engine/src/rpc/chat_programs.rs`,
  `crates/mcp/src/terminal_programs.rs`. Its "For the apps" section is the contract.
- Continue on another computer (a session goes on as a new one elsewhere, on the same commit):
  [docs/design/continue-on-another-computer.md](docs/design/continue-on-another-computer.md),
  `crates/engine/src/chat_continuation/`, `crates/engine/src/rpc/chat_continuation.rs`,
  `crates/ui/src/shell/continue_chat.rs`. Its refusals are sentences in
  `crates/proto/src/chat_continuation.rs`. Agents can't start one.
- Secret requests (`request_secret`): [docs/design/secret-requests.md](docs/design/secret-requests.md).
  A secret value never goes through a session doc, a journal or the account relay.

## Rules

- Put new features in new modules. Avoid broad edits to the large shared files
  (`shell.rs`, `composer.rs`, `rpc.rs`): several people and agents work in them at once.
- GPUI, the UI engine, is in `vendor/gpui`: a workspace of its own under Apache-2.0, skipped
  by the formatter. Change it only when the app can't do it itself, and note the change in
  its README. Never add GPL code from Zed.
- The Files code editor, the text inputs, the Markdown checkbox and the scrollbar are
  Halterio's own `crates/editor`. Don't add `gpui-component` or `gpui-base` back.
- The customization API only grows. People's customizations were written once and must keep
  running, so anything one can use (a manifest field, a slot or what its `ctx` holds, a part that
  hides, a `halterio.*` or `ui.*` name or prop, a glyph, a colour token) is never renamed, removed
  or given a different meaning.
  - **Adding** something: add it, then record it with
    `HALTERIO_UPDATE_API=1 cargo test -p halterio-customize api::` and commit
    `crates/customize/api/v1.json`. Don't raise `API_VERSION`, and don't touch any manifest.
  - **A change that can't be made by adding**: it's a new API. Raise `API_VERSION`, keep the old
    number working exactly as it was (`OLDEST_API` stays), start `api/v2.json` and `api/v2/`, and
    say so in the guide. Manifests that say `"api": 1` are left alone and keep API 1.
  - Never edit the files in `crates/customize/api/v1/`, their SHA-256 in `api.rs`, or remove a
    line from `api/v1.json` to make a test pass: a failing test there means a real customization
    would break.
- On Windows, verify with `cargo check --workspace` and the package lists in
  `.github/workflows/windows.yml`, not `--all-targets` (some tests are
  Unix-only).
- UI changes: update or add a fixture in `crates/ui/examples/` and look at it.
