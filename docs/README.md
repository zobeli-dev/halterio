# Documentation index

## Halterio

| Document | Purpose |
| --- | --- |
| [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) | phases, tasks, sizing, milestones |
| [IMPROVEMENTS.md](IMPROVEMENTS.md) | ideas taken from other products that aren't scheduled yet, with what Halterio has today and a size for each |
| [design/sidebar-redesign.md](design/sidebar-redesign.md) | the new sidebar, titlebar and new-thread canvas ([mockup](design/mockups/new-thread-sidebar.png)) |
| [design/remote-control.md](design/remote-control.md) | Direct Link: pairing, Noise transport, scopes, wire protocol |
| [design/mobile-app.md](design/mobile-app.md) | the iOS app: scope, design and phases ([build and run](../apps/ios/README.md)) |
| [design/web-app.md](design/web-app.md) | the web app at app.halterio.com: architecture, security and phases |
| [design/agent-orchestration.md](design/agent-orchestration.md) | delegation improvements: worktrees per child, wait-for-any, parent wake-up, structured results, depth and budgets |
| [design/agent-desktop.md](design/agent-desktop.md) | the `desktop` tool: why Halterio ships Vercel Labs' agent-desktop, the rules around it, and its limits |
| [design/mesh.md](design/mesh.md) | Mesh: one agent runs work on the user's other machines |
| [design/hive.md](design/hive.md) | the Hive: long-lived lead sessions with a bug for a face, and their crews |
| [design/hive-from-orca-bots.md](design/hive-from-orca-bots.md) | review of Orca's bots and what the Hive could take from them: proposed steps H6–H17 (nothing decided) |
| [design/agent-dialogs.md](design/agent-dialogs.md) | dialogs an agent makes to ask the person: text, pictures, choices, fields, approvals |
| [design/automations.md](design/automations.md) | Automations: triggers, missed runs, approval, the inbox, security |
| [design/file-chips.md](design/file-chips.md) | file links and paths in chat as chips |
| [design/design-canvas.md](design/design-canvas.md) | the Design surface: HTML designs written by agents, comments on elements, tweak sliders, design MCP tools |
| [design/browser-annotations.md](design/browser-annotations.md) | Comment mode in browser tabs: comments on a page's elements staged for the agent |
| [design/quality-of-life.md](design/quality-of-life.md) | what users of other agent apps love and miss, the performance budget, daily comforts, and the gaps Halterio can own (Phase 9) |
| [design/inbox.md](design/inbox.md) | ideas from T3 Code: the sidebar as an inbox (snooze, undo, auto-settle, background send, multi-select) and the rest (Phase 10) |
| [design/inline-html.md](design/inline-html.md) | inline HTML pages in chat (T10): the `show_html` tool, offscreen snapshots, the sandbox and the work split; no longer offered to agents (DAN-101), pages already sent still show |
| [design/cloud-providers.md](design/cloud-providers.md) | bring your own cloud: Halterio is free, and Cloud runs in the person's own account at a cloud provider they connect; the providers, the credential, the edge's contract (Phase 17) |
| [design/halterio-cloud.md](design/halterio-cloud.md) | Halterio Cloud: repository environments, the base image, how agents use machines, sign-ins (Phase 11). Its paid product and pricing are superseded by cloud-providers.md |
| [design/halterio-bot.md](design/halterio-bot.md) | analysis and proposal for a bot: a message in Slack, Teams, GitHub or the web app starts work on the sender's Cloud computer (not scheduled) |
| [design/account-deletion.md](design/account-deletion.md) | deleting an account: what a person sees, what is stored where, the list of rooms, the order of work |
| [design/agent-sign-in.md](design/agent-sign-in.md) | how agents sign in: each harness signs itself in on its own machine, as in T3 Code, and nothing keeps sign-in sessions; the one stored subscription credential is a Claude plan token for Cloud machines (Phase 13) |
| [security/remote-control-review.md](security/remote-control-review.md) | security review of Direct Link |
| [performance-budget.md](performance-budget.md) | the performance budget (Q1): what is measured, the baseline, how to run it before a release, and what it found |
| [performance-speed-and-size.md](performance-speed-and-size.md) | startup, frame, idle, memory and binary-size measurements and fixes, and the benchmarks that reproduce them |
| [guides/development.md](guides/development.md) | build, run, test, configuration |
| [guides/self-hosting-edge.md](guides/self-hosting-edge.md) | deploying the optional Cloudflare edge |
| [guides/releasing.md](guides/releasing.md) | tagging a version, CI builds, publishing to GitHub and R2 |
| [../ARCHITECTURE.md](../ARCHITECTURE.md) | system architecture |
| [../CHANGELOG.md](../CHANGELOG.md) | what each release added, and what's unreleased |
| [../NOTICE.md](../NOTICE.md) | copyright and licenses |

## Engineering notes

Notes on how parts of the app were built and measured. Some are older than the code around
them, and some link to screenshots that aren't kept in this repository.

| Area | Documents |
| --- | --- |
| Feature parity and status | `PARITY.md`, `program-status.md` |
| [UX and UI audit, January 2027](research/ux-ui-2027-01-01/README.md) | Desktop, iOS, Android and web findings, before and after captures, reproduction steps and test coverage |
| Sync | `chat2-sync.md`, `registry-sync.md`, `session-publication.md`, `remote-send-delivery.md`, `sync-*.md`, `transport-reliability.md` |
| Performance | `performance-*.md`, `performance/`, `memory-plan.md` |
| UI behavior | `file-tree-interactions.md`, `image-preview.md`, `markdown-preview.md`, `theme-system.md`, `todo-panel.md`, `transcript-*.md`, `syntax-highlighting.md` |
| Agents and tools | `mcp.md`, `pi.md`, `harness-skill-completion.md`, `context-usage.md`, `research/acp.md`, `research/harness.md` |
| Platforms | `reference/windows-development.md`, `reference/linux-browser.md`, `macos-frame-recovery.md` |
| Cloud sessions | `design/cloud-device.md` |
| Decisions | `adr/` |
| Research | `research/` |
| Regressions | `regressions/` |
