# Halterio implementation plan

Halterio is a native Rust GUI (gpui) for running and supervising coding agents:
Claude Code, Codex, Cursor, Devin, Grok, Hermes, Pi, opencode and Antigravity. It runs
them locally first, with optional multi-device control. The plan has two halves: keep the
core solid, and spend our effort on four things that set Halterio apart:

1. **A new sidebar and shell look** ([design/sidebar-redesign.md](design/sidebar-redesign.md)).
2. **Account-free, end-to-end encrypted remote control** ([design/remote-control.md](design/remote-control.md)).
3. **A mobile companion** ([design/mobile-app.md](design/mobile-app.md)): the iOS and
   Android apps.
4. **How it feels**: a performance budget users can see, the small comforts of daily
   use, and the gaps other agent apps leave open: importing CLI sessions, several
   accounts at once, multi-repo tasks ([design/quality-of-life.md](design/quality-of-life.md)).
   Users of these apps rate how an app feels above how many features it has, so
   this work is weighed against new features, not left for later.

Sizing: **S** ≤ 2 days · **M** ≤ 1 week · **L** ≤ 3 weeks of focused work. Each task
ends in a PR that passes CI and includes a fixture screenshot when it touches UI.

---

## Phase 0: Foundation ✅ (initial commit) / 🟡 follow-ups

Done in the initial commit:

- [x] The app, engine and edge: crates `halterio-*`, binaries `halterio` /
  `halterio-engine`, env vars `HALTERIO_*`.
- [x] Names and places: IPC port `28654`, data dir `%LOCALAPPDATA%\Halterio` /
  `~/.halterio`, bundle id `dev.halterio.app`, Windows installer `AppId`. Default edge
  `edge.halterio.invalid` (can't resolve).
- [x] New brand mark (`dist/halterio.svg`, `.png`, `.ico`, in-app
  `halterio-logo.svg`).
- [x] Mobile app, landing site and media left out. CI trimmed (no iOS, no landing
  deploy, scheduled jobs set to manual).
- [x] Documentation set (README, ARCHITECTURE, this plan, design docs, guides,
  CONTRIBUTING, SECURITY, AGENTS).
- [x] Portable fix for one test that didn't build on Windows
  (`crates/preview/src/login.rs`).

Follow-ups:

| # | Task | Size |
| --- | --- | --- |
| F1 | Create the GitHub repo `zobeli-dev/halterio`, push, enable Actions, set branch protection on `main` 🟡 repo and Actions ✅; branch protection needs a paid GitHub plan on a private repo | S |
| F2 | Get CI green on Linux, Windows and macOS (`ui-tests.yml`, `windows.yml`, `macos.yml`). Fix or quarantine flaky tests with an issue each | M |
| F3 | Smoke-run the headed app on Windows. Confirm engine, data and tray identity | S |
| F4 | Updater: disable the background update check until Halterio publishes releases (feature flag `HALTERIO_UPDATES=0` as default), or point it at GitHub Releases ✅ replaced by E3: Halterio publishes releases and the updater reads them from its edge | S |
| F5 | Sweep user-visible copy (Cloud billing, "Star on GitHub" banner, sponsor links) | S |
| F6 | Halterio's own app sounds and DMG background | S |
| F7 | Decide which features stay visible in v0.1: Cloud, voice, vault. Hide them behind flags until the edge exists | M |
| F8 | CI access to GPUI. First private copies with a token in every workflow, now the engine is in this repo (`vendor/gpui`) and CI needs no token ✅ | S |

Exit criteria: CI green on three OSes, the app runs locally with Claude Code and
Codex, and no network call reaches a host that isn't Halterio's.

---

## Phase 1: Sidebar and shell redesign

Spec: [design/sidebar-redesign.md](design/sidebar-redesign.md). The tasks follow §6 of
that spec.

Status: every task shipped in v0.2.0 (PRs #13–#19). Where
the build differs from the spec (frosted Halterio Dark stays the default, the usage card
lives in the footer, the checkout stays a menu), the spec's sections say so. Still open
against §7: fixture screenshots at 1440×900 / 1920×1200 and the 300-session frame-time
check.

| # | Task | Size | Depends |
| --- | --- | --- | --- |
| S1 | Theme roles + built-in **Halterio Night** family (opt-in; Halterio Dark stays the default) ✅ | M | F2 |
| S2 | Sidebar gradient surface ✅ (brand row dropped: wasted space) | S | S1 |
| S3 | Primary nav (New thread, Code review, Pull requests + badge, Automations behind a flag) ✅ | M | S2 |
| S4 | Three-line thread row: project monogram, status pill, branch, diff stats, PR, harness badge ✅ | L | S1 |
| S5 | Attention grouping (Needs you / Running / Recent) ✅; since 2026-10-27 "None" (one list) is the default organization | M | S4 |
| S6 | Provider usage dock (reuses `AccountsSnapshotCache`) ✅ as the sidebar footer's usage card (`agent_usage.rs`) | M | S1 |
| S7 | Titlebar: activity hairline ✅ (the search field shipped and was removed; ⌘K stays centered) | M | S1 |
| S8 | New-thread canvas restyle (heading, Local / Worktree / Cloud segmented control, footer pickers, glow) ✅ glows only; no heading (dropped after review), checkout stays a menu, composer footer unchanged | M | S1 |
| S9 | Accessibility, keyboard navigation, reduced motion, Windows/Linux titlebar variants ✅ | M | S3–S8 |

Exit criteria: §7 of the spec. Fixture screenshots match the mockup structure, with
no frame-time regression.

---

## Phase 2: Remote control (Direct Link)

Spec: [design/remote-control.md](design/remote-control.md).

| # | Task | Size | Depends |
| --- | --- | --- | --- |
| RC0 | Design review. Verify the account relay against a self-hosted edge (Phase 3 E1) ✅ ([review](design/remote-control.md#11-rc0-review-2026-10-26)) | S | — |
| RC1a | `crates/remote`: identity (file in v1; keychain later), Noise XXpsk3 + IK over `snow`, frame codec + fuzz targets ✅ | L | F2 |
| RC1b | Pairing state machine, paired-device store, offer URI + code ✅ | M | RC1a |
| RC1c | Scope policy table + `ScopedService`. Completeness test over `halterio_rpc::methods` ✅ | M | RC1a |
| RC1d | Listener (bind modes, rate limits) + engine `remote_host.rs` + remote RPCs (§5.2; the controller-side `*RemoteHost` methods move to RC3) ✅ | M | RC1b, RC1c |
| RC1e | Headless CLI: `halterio remote status/enable/disable/pair/list/revoke/audit` with terminal QR (`apps/halterio/src/remote_cli.rs`) ✅ | S | RC1d |
| RC1f | Integration tests (a host engine and a Direct Link controller on loopback, `crates/engine/tests/remote_link.rs`) + `scripts/remote-smoke.sh` ✅ | M | RC1d |
| RC2 | Settings → Remote access page, approval sheet, audit view ✅ (the titlebar pill was removed in PR #156) | L | RC1d, S7 |
| RC3 | Desktop-as-controller: paired hosts as devices, `targetDeviceId` routing via Direct Link ✅ (RC3a), mDNS discovery ✅ (RC3b) | L | RC2 |
| RC4 | Off-network: `paired` auth mode on the edge DeviceRoom, Noise-in-relay | M | RC3, E1 |
| RC5 | Client SDK surface: done as `crates/mobile-link` over `crates/remote`, which the phone apps use. The thin client crate first planned for this was never used and is gone | M | RC3 |

Exit criteria: a phone-like client (CLI controller in tests) pairs over LAN, drives a
mock-harness run, answers an input request, and is denied `ReadWorkspaceFile` without
the `workspace` scope. Revoking it kills a live stream within 1 s.

---

## Phase 3: Self-hosted edge, sync and releases (optional services)

Everything runs on Cloudflare, under a Halterio-owned account. Guide:
[guides/self-hosting-edge.md](guides/self-hosting-edge.md).

| # | Task | Size |
| --- | --- | --- |
| E1 | Deploy `edge` + `edge/vault` to a Halterio Cloudflare account (staging first). WorkOS project for sign-in. Set `DEFAULT_EDGE_URL` / `DEFAULT_WORKOS_CLIENT_ID` ✅ — the edge is `api.halterio.com` (PR #275); the `auth.halterio.com` sign-in domain is a paid WorkOS add-on, skipped for now | M |
| E2 | Release pipeline: `release.yml` → GitHub Releases + R2 `halterio-releases`. Sign Windows builds (Authenticode) and notarize macOS builds 🟡 pipeline ✅ ([guides/releasing.md](guides/releasing.md)); macOS signed and notarized since 0.5.1 (`scripts/package-macos.sh`); Windows builds unsigned — the Azure Artifact Signing path was removed | L |
| E3 | Re-enable the updater against the Halterio feed (`crates/update`) ✅ | S |
| E4 | Optional multi-device sync (registry + chat2 rooms) validated end to end with `scripts/e2e-smoke.sh` ✅ the script ran end to end on Linux (2026-11-20, PR #344): two headless engines against a local wrangler dev edge, chat created on A, run from B, synced both ways; it installs the edge's pinned wrangler itself | M |
| E5 | Decide whether Halterio offers **Cloud** sessions (sandbox provider, billing). ✅ Yes ([Phase 11](#phase-11-halterio-cloud)), free and in the person's own cloud provider account since 2026-12-22 ([Phase 17](#phase-17-bring-your-own-cloud)) | S |

---

## Phase 4: Automations (new feature)

Status: shipped in v0.3.0, except A12 ([design/automations.md](design/automations.md) §7
and §11). The task list below is the original outline; the design doc tracks the rest.

The mockup's **Automations** nav entry. Agent runs that start without a person typing:

- Triggers: schedule (cron), git events on a watched repo (push to a branch, new tag),
  PR events (opened, review requested, CI failed, polled through the existing
  change-request store), and manual "run now".
- Action: create a chat on a chosen device / project / harness / model with a prompt
  template (`{{branch}}`, `{{pr.title}}`, `{{diff}}`), plus checkout mode (worktree by
  default).
- Policy: max concurrent runs, quiet hours, auto-archive when settled without changes.
- Storage: device-local, `{data_dir}/automations.json`, owned by the device that
  runs them (like Project Actions, `project_actions.rs`).
- Runs show in the sidebar as normal threads with an automation glyph.

| # | Task | Size |
| --- | --- | --- |
| A1 | Design doc `docs/design/automations.md` (trigger semantics, missed-run policy, security) ✅ | S |
| A2 | Engine scheduler (`automations.rs`): cron and manual triggers, persisted last-run, catch-up policy ✅ | M |
| A3 | Git and PR triggers on top of `fs_watch.rs` / the change-request store ✅ | M |
| A4 | Automations page (list, editor, run history) + nav entry out of the flag ✅ | L |
| A5 | Headless: `halterio automations list/run/enable` ✅ | S |

---

## Phase 5: Code review surface

The mockup's **Code review** entry. A queue of agent-produced changes waiting for a
human:

- Sessions with uncommitted or unpushed diffs, plus PRs authored by agents.
- Review a diff with inline comments that become a follow-up message to the agent
  ("Address review comments"), building on `changes.rs`, `pull_request_detail.rs` and
  `source_control_review_threads.rs`.
- Actions: approve and commit, push, open PR, discard (`DiscardWorkingTree`).

| # | Task | Size |
| --- | --- | --- |
| C1 | Review queue page (sessions with diffs, sorted by attention) ✅ sorted by last activity | M |
| C2 | Inline comments → agent follow-up message ✅ comments in the Changes pane stage on the composer | M |
| C3 | Batch actions (commit, push, open PR, discard) with confirmation. Shares the `CommitCheckout` RPC with Q9, which built it ✅ (PR #149) | M |

---

## Phase 6: Mobile companion

Design: [design/mobile-app.md](design/mobile-app.md), with the phases in its §8. iOS-1 and
iOS-2 are done: a SwiftUI app in `apps/ios` pairs with computers and drives live sessions
over Direct Link through `crates/mobile-link`. It isn't on TestFlight yet (iOS-6).

**Halterio account on the phone** (design §4.10, 2026-11-15, iOS and Android): sign in and
the phone is a device of the account, as the web app is. It lists the account's computers
and reaches them over the account relay, manages Cloud computers through the edge with no
computer online (MC2), pairs with each running one, and signs agents in there. Pairing
still needs no account. The edge gained `/auth/mobile/start` and the phone branch of
`/auth/cli/callback`; it must be deployed before a release build can sign in. Not yet run:
a real WorkOS sign-in and a real Cloud computer.

---

## Phase 7: Agent orchestration

Make one agent a dependable lead for others. Delegation through the Halterio MCP server
already works across every harness. This phase adds what a parent needs to run several
coding children unattended. Design: [design/agent-orchestration.md](design/agent-orchestration.md).

- Isolation: each child can get its own `halterio/<name>` worktree.
- Results come back without polling: wait-for-any, parent wake-up, structured results.
- Humans see blocked children: side chats notify on questions and errors, and the
  sidebar rolls them up under their parent.
- Guardrails: configurable delegation depth and a live-children budget, enforced in the
  engine.

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| O1 | `worktree` option on `create_chat` / `create_chats` → `WorktreeSpec` on the first Run ✅ | S | — |
| O2 | `wait_for_chats { until: any \| all }` ✅ | S | — |
| O3 | Engine `parent_wake.rs`: child settle → report message to parent, with dedupe, coalescing and an off switch ✅ (its switch is in Settings → General, with O4) | M | — |
| O4 | Side-chat Request/Attention notifications, sidebar child rollup, lanes card badges and "Stop all" ✅ | M | S4, S5 |
| O5 | `report_result` tool and result card, surfaced in get/wait/report ✅ | M | O3 |
| O6 | `checkout` in `get_chat`; `archive_chat { remove_worktree }` with dirty/unmerged guards ✅ | S | O1 |
| O7 | `maxDepth` (engine-enforced) and `maxLiveChildren` settings ✅ | M | O3 |
| O8 | Live multi-harness orchestration test (fan out, wait any, report, clean up) ✅ (Codex, Cursor and Claude children) | M | O1–O3, O6 |
| O9 | Docs: `mcp.md`, `PARITY.md`, tool descriptions ✅ | S | O1–O7 |

O1, O2 and O3 don't depend on any other phase and can land at any time. Automations
(A2) should reuse O1's worktree option for its checkout mode.

### Mesh

One agent runs work on the user's other machines: a chat on the laptop starts side chats
on the desktop and collects their results. The routing was there already and works over
the account relay. Design: [design/mesh.md](design/mesh.md).

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| M1 | `mesh` tool, `online` in `list_devices`, device id prefixes, server instructions ✅ | S | — |
| M2 | Paired Direct Link hosts in the mesh ✅ (with RC3a) | M | RC3 |
| M3 | Settings → Devices → Mesh switches, enforced by the host engine ✅ | M | — |
| M4 | Device badge on remote side chats (lanes card, sidebar, tool card) ✅ (PR #311): “on <computer>” in the lanes card, a computer glyph with that tooltip on the parent's sidebar rollup, the device named on the `create_chat` tool chip; local children unmarked | S | — |
| M5 | `worktree` for children on a remote project ✅ (PR #313): proven with two engines over the relay (`remote_worktree_on_run.rs`, in the CI core list) and over Direct Link; the parent's handBack tells the agent to push or open a pull request. A real two-machine run is still open | S | O1 |
| M6 | `working` count per device in `mesh` ✅ | S | — |

---

## Phase 8: Design canvas

A **Design** side-pane surface modelled on Claude Design: the agent writes clickable
HTML designs under `designs/`, the user looks at them, points at an element and says
what to change. Design: [design/design-canvas.md](design/design-canvas.md).

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| D1 | Design surface: `RightSurface::Design`, design web view on the `halterio-design://` scheme (macOS `WKWebView`, Windows WebView2, Linux WebKitGTK helper), picker, viewport presets, live reload ✅ | M | — |
| D2 | Engine broker + `halterio mcp` tools: `design_open`, `design_screenshot`, `design_console`, `design_selection` ✅ | M | — |
| D3 | Comment mode: pick an element, stage a design comment on the composer ✅ | M | D1 |
| D4 | Edit text in place and `@tweak` sliders, written back to the file ✅ | L | D1 |
| D5 | Project canvas: every design and viewport of a project side by side on an infinite board, arranged by `designs/canvas.json` in the repo ✅ | L | D1 |
| D6 | Design system guidance, `/design-canvas` command, export PNG/PDF, "Implement this" ✅ | M | D1, D2 |

---

## Phase 9: Quality of life

Design: [design/quality-of-life.md](design/quality-of-life.md). Three tracks, in order:
**feel and trust** (a performance budget that is enforced in CI and visible in the app),
**daily comforts** (small and medium changes), and **gaps to own** (larger features users
of other apps ask for and can't get). Most of what users love about these apps (steer
and queue, the Needs you inbox, finish notifications, usage meters, optional worktrees)
is already in Halterio; this phase builds on it.

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| Q1 | Performance budget: macOS baseline, budgets set from it, pre-release profile + 8 h soak against the replay harness (`scripts/perf-budget.mjs`), fail on breach ✅ ([report](performance-budget.md)); no weekly CI job (macOS minutes). Cold start 520 ms and soak +2.1% since 2026-11-10, inside budget ([performance-budget.md](performance-budget.md)) | M | F2 |
| Q2 | Settings → About → Performance: live memory/CPU for UI, engine and each harness process, budget line, titlebar warning only on a sustained breach, numbers in the diagnostics bundle ✅ (PR #150; process sampling verified on Linux, macOS type-checked) | M | Q1 |
| Q3 | `NextNeedsYou` shortcut, macOS dock badge + bounce on approvals, Windows taskbar badge, Linux launcher count ✅ (Settings → Notifications → Taskbar/Launcher) | S | S5 |
| Q4 | Prompt recall: ↑/↓ in an empty composer steps through the chat's sent messages ✅ | S | — |
| Q5 | Open the checkout in Cursor / VS Code / Zed / Terminal / Finder, last choice remembered ✅ (session card, file preview, palette, `mod-shift-o`) | S | — |
| Q6 | Shortcut overlay (`mod-shift-/`): every binding including the fixed ones, links to Settings → Shortcuts ✅ | S | — |
| Q7 | Find in chat (`mod-f`) over the transcript's doc model, not just the rows on screen ✅ (PR #146) | M | — |
| Q8 | Auto-resume after a plan limit: *Resumes at …* strip, cancel / resume now, engine `limit_resume.rs` ✅ | M | — |
| Q9 | Commit, commit and push, commit + push + PR from the Changes pane, with messages generated in the repo's own commit style ✅ (`CommitCheckout` built; C3 reuses it) | M | — (shares RPC with C3) |
| Q10 | Import Claude Code / Codex / opencode CLI sessions and resume them natively; handoff brief card when switching harness ✅ (PR #153; `HandoffBrief` ready for Q12) | L | — |
| Q11 | Several accounts per provider at once (config home per account, signed in by the CLI: SI2; Codex homes too), account per project, per-session account in the model picker, full usage page (Settings → Usage). No automatic failover between subscription accounts ([agent-sign-in.md](design/agent-sign-in.md) §2) ✅ (PR #158) | L | S6, SI2 |
| Q12 | Edit and resend, fork from any message (summary fallback when the harness can't resume mid-history) ✅ (PR #159; native forks on Claude Code, Codex, opencode) | L | Q10 (handoff brief) |
| Q13a | Design doc for multi-repo tasks ✅ ([design/multi-repo.md](design/multi-repo.md), PR #342): a task folder of worktrees on one branch as every agent's cwd; the chat row gains `taskRoot` + checkouts, mirrored to the legacy fields. Owner review pending before Q13 | S | — |
| Q13 | Multi-repo tasks: one session across worktrees in several repos, per-repo diffs and PRs | L | Q13a, Q9 |
| Q14 | Multiple windows | L | — |
| — | Continue on another computer (DAN-130, [design](design/continue-on-another-computer.md)): an idle session whose commit is on origin goes on as a new one on an account, paired or Cloud computer, and the two link to each other. Desktop starts it; the web app and the phones show the links. Left: starting it from those, a run on two real computers and a real Cloud computer, uncommitted changes | L | Q10, Q12 |

Q3–Q6 are independent and can land in any order. Q1 comes before any large feature
in this phase, so Q10–Q14 are measured against the budget. Out of scope (built-in
editor and LSP, issue tracker integrations, embedded VS Code): see the design doc's
§4.

Exit criteria: the budget check passes before two releases in a row; Q3–Q9 shipped with
fixtures; a Claude Code session started in the terminal can be imported, continued
in Halterio and resumed again in the CLI.

---

## Phase 10: Ideas from T3 Code

Design: [design/inbox.md](design/inbox.md). Ideas from Theo's tour of T3 Code
(2026-10-29) that Halterio doesn't have yet, in the order the user asked for: the inbox
group first, then the composer, then machines, then the rest. One PR per task.

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| T1 | Snooze: presets in the session menu, Snoozed shelf, synced `snooze:<chatId>` rows, wake near the top ✅ | M | — |
| T2 | ⌘Z and toast Undo for settle, snooze and bulk actions ✅ | S | T1 |
| — | Pull requests attached to sessions: `gh pr create`, `link_pull_request`, session card ✅ | M | — |
| T3 | Settle a session when its pull request merges (setting + per-session switch) ✅ | S | — |
| T4 | Settle sessions idle for N days (default 3) ✅ | S | — |
| T5 | Working section (opt-in) ✅ | M | — |
| T6 | ⌘↩ sends a new session in the background and keeps the canvas ✅ | S | — |
| T7 | Multi-select in the sidebar with bulk Settle / Snooze / Pin / Regenerate titles ✅ | M | T1, T9 |
| T8 | Composer drafts list and stash (⌘S) ✅ | M | — |
| T9 | Regenerate title; model setting for generated text ✅ | S | — |
| T10 | Inline HTML visualizations in chat, on macOS ✅ | L | — |
| T11 | Send when limits reset (= Q8) ✅ | M | — |
| T12 | Webhook trigger for automations — since split into HB1 (edge intake, L, needs HC11) and HB2 (local receive, M) in [design/halterio-bot.md](design/halterio-bot.md) | M | — |
| T13 | Open a remote checkout in VS Code / Cursor over SSH ✅ (PR #328): a per-computer SSH host in Settings → Devices, local only; Cursor / VS Code / Zed over SSH from the session card; host and path checked before launch; not for Cloud or Windows computers | S | — |
| T14 | Copy a project to another machine ✅ (PR #348): Settings → Projects ⋯ → Copy to another computer; clone of origin on the current branch, refused with unpushed commits; ignored files from `.worktreeinclude` opt-in, Direct Link only, 1 MB each; never to or from a Cloud computer | M | — |
| T15 | Update app and harnesses on every machine ✅ (PR #339): Settings → Devices → Updates lists each computer's app and agent status with Update all; the app applies only on managed installs that run as the service; a real remote app update still unproven | M | — |
| T16 | Remote terminal over Direct Link + machine resource view ✅ (PR #332; the terminal already worked over Direct Link — `MachineUsage` and the resource line in Settings → Devices are the new half, M in the end; samplers verified on Linux only) | L | — |
| T17 | New project from scratch (optional GitHub repo) ✅ (PR #334): “New project here…” in the Folders step, `CreateRepo {parent, github}`, `GithubCliStatus`; the relay refuses the GitHub half ([design/new-project.md](design/new-project.md)) | M | — |
| T18 | `halterio triage` ✅ (PR #329): a redacted diagnostics bundle in a new private folder plus Claude Code or Codex writing `issue-draft.md`; nothing uploaded | S | — |
| T19 | Double-⇧ snapshot into a new session (macOS) | M | — |
| T20 | Sort pull requests by merge readiness ✅ (PR #307): “Closest to merging” / “Furthest from merging” in the board's sort menu, ranking inside the existing groups from list data only; fixture `pull-request-fixture --canned-board` | S | — |
| T21 | iOS swipe actions and Live Activities 🟡 swipe to settle, restore and mark seen already existed on iOS and Android; snooze from the phones done as T21a (PR #338), a Snoozed shelf with Wake, rules in `crates/mobile-link/src/snooze.rs`; Live Activities still open | M | T1 |
| T22 | Usage page across accounts (= Q11's usage view) ✅ (PR #158) | M | — |

---

## Phase 11: Halterio Cloud

Design: [design/halterio-cloud.md](design/halterio-cloud.md). Agents run on machines in the
cloud with the person's own AI plans or keys. It was planned, built and sold as a paid
subscription on machines Halterio hosted; on 2026-12-22 that ended
([Phase 17](#phase-17-bring-your-own-cloud)): Halterio is free and the machines are made in the
person's own account. The payment tasks (HC2, HC3, HC10) are closed.

The persistent **Cloud computer**, paired over Direct Link, is in
[design/cloud-computer.md](design/cloud-computer.md); `scripts/cloud-computer.sh` is the proof of
concept it came from.

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| HC1 | Confirm the credential plan (sign in on the machine, [agent-sign-in.md](design/agent-sign-in.md)) with Anthropic and OpenAI in writing (= SI7) | S | — |
| HC2 | ~~Confirm with Boat: resale~~ Closed 2026-12-22: nothing is resold. Starts and stopped-disk billing were answered on 2026-11-08 ([halterio-cloud.md](design/halterio-cloud.md) section 5) | — | — |
| HC3 | ~~Credit grants, credit pack, Stripe catalog~~ Done 2026-11-08, removed 2026-12-22 (BC2) | — | — |
| HC4 | Cloud computers: edge routes, lifecycle, their number and the size picker ✅. The limits went by plan until 2026-12-22, were the same for everyone for a day (BC2), and are gone since 2026-12-23 ([cloud-providers.md §5](design/cloud-providers.md#5-no-limits-a-warning-and-a-setting)); sandbox limits came with HC15, template limits come with HC7 | S | — |
| HC5 | Push work to its session branch before sleep, and warn before the provider deletes a stopped disk (Boat: 14 days) 🟡 the warning is done (PR #345: `stoppedAt` from the edge, Settings → Cloud and the web Computers page warn from day 7, warning colour from day 11; needs an edge deploy); pushing before sleep and a snapshot before the delete are open | M | — |
| HC6 | Repository environments: settings, env vars and secrets in the vault, setup script, delivery at start | M | HC1 |
| HC7 | Per-repository templates: build, refresh and fork from a snapshot | L | HC6 |
| HC8 | ~~Agent machines~~ Replaced by sandboxes (HC15–HC20, 2026-12-08): agents control a sandbox instead of running in a machine of their own, so no Claude token on a Cloud machine ([halterio-cloud.md](design/halterio-cloud.md) section 6) | — | — |
| HC9 | `halterio ssh <session>` for people | S | HC12 |
| HC10 | ~~Launch: production Boat and Stripe keys, trial grant, pricing page, security review~~ Closed 2026-12-22: there is no paid launch. A provider goes live after its own check (BC10–BC14) | — | — |
| HC11 | `create_chat { cloud: true }` and the composer's Cloud row run on the user's Cloud computer (named by `device` or picked, else the least busy; woken through the edge), with its sign-ins, in a worktree of its clone of the repository; never a new machine ([cloud-computer.md](design/cloud-computer.md) section 2) ✅ PR #167; run end to end on production 2026-11-10 (section 4), with the fixes that run found | M | HC4 |
| HC12 | Base image: one saved Boat snapshot with the release binary and systemd unit installed but never started (identity made on first boot), every supported harness pinned, git, gh, build tools, no sign-ins; rebuilt by `publish-release.sh`, one kept; every Cloud machine starts `from` it in seconds instead of building for ~8 minutes ([halterio-cloud.md](design/halterio-cloud.md) section 5) ✅ PR #145: `scripts/build-base-image.sh`, step 7 of `publish-release.sh`; since 2026-12-22 machines start from its share code (BC5) | M | — |
| HC13 | Cloud computers update their Halterio: the edge runs the installer at create, every start and on `POST …/{id}/update` (state `updating`); a base-image machine moves on too; a busy engine is never restarted; the edge records each computer's version and Settings → Cloud shows it with "Update" ([cloud-computer.md](design/cloud-computer.md) section 1, Updates) ✅ PR #160 | S | HC12 |
| HC14 | The Cloud computer's screen in the side pane: Cloud desktop and Cloud browser surfaces for a session on a Cloud computer, playing Boat's stream page (`POST …/computers/{id}/screen`, `CloudComputerScreen`) in the browser pane's web view on macOS and Windows; looking never starts a machine and an open pane never keeps one up ([cloud-computer.md](design/cloud-computer.md#watching-the-screen)). ✅ PR #198; edge deployed and checked live on production 2026-11-11. Boat's browser stream fails after a long stop on a machine that showed it before | M | HC4, HC11 |
| HC15 | Cloud sandboxes, the edge: `/cloud/{org}/sandboxes` list, create (idempotent key), start, stop, resize (`fresh`), pair, activity, port, screen, delete; sizes from the provider, a maximum of running sandboxes (by plan until 2026-12-22, the person's own since 2026-12-23, none by default; an idle one gives way, `409 sandbox_limit` when all are busy), several per session by name, `422 gpu_unavailable`, idle stop on activity and `halterio idle`, delete when abandoned; a narrow credential for a Cloud computer's engine ([cloud-sandboxes.md](design/cloud-sandboxes.md) §9) | L | HC12 |
| HC16 | Cloud sandboxes, the engine and tools: the host's manager (create, wake, resize, pair, git snapshot sync, run, patch back or hold, activity, delete with the session, recovery), the sandbox side (`CloudSandboxEngine*`, runs count as busy), `sandbox_run` / `_status` / `_output` / `_stop_run` / `_expose` / `_release`, the synced `cloud-sandbox:<chat>` record, the apps' RPCs, the two switches ([cloud-sandboxes.md](design/cloud-sandboxes.md)) 🟡 built and tested against a fake edge and an in-process sandbox; not run live | L | HC15 (contract) |
| HC17 | Cloud sandboxes on the desktop: the session's sandbox chip and detail (runs, output, stop, ports, held changes), `sandbox_run` command cards, Settings → Cloud's switches and the account's sandboxes ([cloud-sandboxes.md](design/cloud-sandboxes.md) §10) | M | HC16 |
| HC18 | Cloud sandboxes in the web app: the record and command cards, run detail through the host, the account's sandboxes through the edge | M | HC15, HC16 |
| HC19 | Cloud sandboxes on the phones (iOS and Android): the record and command cards, run output and stop through the host, the account's sandboxes through the edge | M | HC15, HC16 |
| HC20 | Cloud sandboxes, the join and a live run on Boat: the Cloud computer's credential (`TODO(cloud-sandboxes-join)`), the pairing scopes, edge deploy to staging, a real run from a desktop and from a Cloud computer, idle stop under a long run | M | HC15, HC16 |

---

## Phase 12: WSL on Windows

Design: [design/wsl.md](design/wsl.md). Each WSL distro runs the Linux `halterio-engine`
and pairs with the Windows engine over loopback, so its providers, projects, Git and
terminals are a device of their own.

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| W1 | Detection and paths: `wsl.exe` discovery, `--list --verbose` parser, UNC ↔ Linux paths, `ListWslDistros` ✅ (shipped in v0.5.0) | S | — |
| W2 | Host install, process supervision, automatic pairing, `SetWslDistroEnabled`, `WatchWslDistros` ✅ (shipped in v0.5.0) | L | W1, RC3 |
| W3 | Settings → Devices → WSL section: a switch and live status per distro ✅ (shipped in v0.5.0) | M | W2 |
| W4 | Terminal shell setting on Windows: Command Prompt, PowerShell, WSL ✅ (shipped in v0.5.0) | S | — |
| W5 | Folder handoff from `\\wsl.localhost\…` paths; distro roots in the folder browser ✅ (shipped in v0.5.0) | M | W2 |
| W6 | Live test on a `windows-2022` runner with a WSL 1 distro ✅ (PR #154; `windows.yml` with `wsl_live: true`) | M | W2 |
| W7 | Distros through Direct Link: a computer or phone paired with the Windows host reaches its distros through it (W7a host, W7b controller shipped; W7c the iOS and Android apps ✅ PR #343; W7d turning distros on remotely) | M | W2, RC3 |

---

## Phase 13: Agent sign-in

Design: [design/agent-sign-in.md](design/agent-sign-in.md). Each harness signs itself in on
the machine where it runs, the way T3 Code does; Halterio opens the browser and carries what
the user types. Until SI1 Halterio ran Claude's OAuth flow itself, and until SI3 it kept
subscription logins in the vault, which Anthropic's terms forbid; both landed (PRs #147, #151)
before the releases that followed and before Cloud. SI1–SI5 and SI8 are done; the rest is not scheduled. SI8
puts one subscription credential back in the vault on purpose, before Anthropic has answered
(SI7).

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| SI1 | Claude sign-in runs `claude auth login`: local, remote over the forwarded port, paste-code fallback; remove the engine's own Claude PKCE flow ✅ | M | — |
| SI2 | Claude accounts as config homes: drop slot swapping and slot refresh, migrate saved slots, usage read-only ✅ (PR #151) | M | SI1 |
| SI3 | Remove the vault's subscription paths and the unused `provider_login.rs`; delete stored material; fix the arrangement comments ✅ (PR #147) | M | — |
| SI4 | OpenCode and Pi sign in through their own logins ✅ (PR #152) | S | — |
| SI5 | Codex on remote machines and the phone through `codex login --device-auth` ✅ (PR #148) | S | — |
| SI6 | Sign in with ChatGPT: eligibility and terms, then the client | M | — |
| SI7 | Send the Anthropic and OpenAI questions and record the answers (= HC1) | S | — |
| SI8 | A Claude plan for every Cloud machine: `claude setup-token` on the user's computer, the one-year token kept by the vault as `claude-plan`, Cloud machines run Claude Code on it; a sign-in on the machine still wins ([agent-sign-in.md](design/agent-sign-in.md) §3.6). Not confirmed by Anthropic ✅ | M | SI3 |

## Phase 14: Web app

Design: [design/web-app.md](design/web-app.md). Halterio in a browser at app.halterio.com:
sign in with the Halterio account and run agents on the computers that are already signed
in and on Cloud computers. A new DOM UI (React) over the account relay; the edge does not
change until WA8.

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| WA1 | Design doc and this entry ✅ (PR #201) | S | — |
| WA2 | `apps/web` scaffold: Bun server (sign-in, token, edge proxy, CSP), Vite app, theme tokens, fonts, icons, primitives, `Backend` contract, demo backend ✅ (PR #201) | M | WA1 |
| WA3 | Protocol and live backend: registry socket, relay links, RPC, view rules, transcript reducer; local rig scripts ✅ (PR #201) | M | WA2 |
| WA4 | Sidebar, conversation, composer with pickers, question panel ✅ (PR #201) | M | WA2 |
| WA5 | New session: project, computer, checkout, branch ✅ (PR #201) | S | WA4 |
| WA6 | Right pane: Changes and Pull request ✅ (PR #201) | S | WA4 |
| WA7 | Cloud through an online computer: computers page, start and stop, Cloud checkout, screen. 🟡 Computers page, start, stop and add in PR #201; the screen (Cloud desktop and Cloud browser surfaces, and Open desktop / Open browser on the Computers page, through the edge proxy so they need no computer online) in PR #207. ✅ Cloud checkout with no computer online (PR #337: the Computers page and checkout fall back to the edge proxy) | M | WA5 |
| WA8 | Direct Link in the browser, so Cloud works with no computer online: Noise client, pairing, placement, one shared link. Needs the security review | L | WA7 |
| WA9 | The relay refuses the Auth methods (`SignOut`, `SelectOrg`) ✅ (PR #336: the whole Auth group, in `crates/engine/src/auth_relay.rs`, as Direct Link does) | S | — |
| WA10 | Deploy: Railway service, DNS, WorkOS redirect, link from halterio.com. 🟡 Service, WorkOS redirect and deploy on every release done; DNS and the link done too (site links to app.halterio.com, PR #270) | S | WA4 |
| WA11 | Attachments, terminal, file explorer. 🟡 Terminal: xterm.js surface on the session's computer, reattach with the backlog, flow control, demo shell, CSP unchanged (PR #210); files (PR #208); composer attachments beyond images ✅ PR #333 (any file to 32 MiB, file chips, same prompt trailer). Attaching from Files still open | M | WA6 |
| WA12 | Phone layout, offline transcripts, notifications 🟡 phone layout ✅ PR #274; in-tab browser notifications (needs you, run finished) with Settings → Notifications and a needs-you count in the tab title ✅ PR #335; offline transcripts and web push with the tab closed still open | L | WA10 |
| WA13 | Right pane as a surface host: a surface registry (one folder and one list line per surface), tabs per session restored on reload, the "Open a surface" launcher with one key per surface, expand over the conversation, `openSurface`, a session or computer context, and one file per backend API. ✅ PR #206, review fixes PR #213 | M | WA6 |
| WA15 | Commit, discard and pull request actions in the web app: commit with a drafted message, push and open a pull request off the default branch, discard, History and the Commit view, merge and the hand-offs as staged prompts, comments, linked pull requests ([web-app.md §5.5](design/web-app.md)). Merging directly, review-thread replies and resolves, per-file commit and discard need engine RPCs. Engine follow-ups ✅ PR #341: `CommitCheckout` runs in its own task, and `DraftCommitMessage` (100 s), `CommitCheckout` (10 min) and `DiscardWorkingTree` (2 min) have their own forward deadlines. 🟡 PR #209; merging directly, review-thread replies and resolves, and per-file commit and discard still need engine RPCs (`MergeChangeRequest` exists, refused over the relay on purpose) | M | WA13 |
| WA11 (files) | The file explorer part of WA11: a Files surface over the engine's workspace file RPCs. The explorer tab (tree a folder at a time, Git marks, ignored files on request, name search as quick open) and a tab per file (colours and line numbers, large, binary and image files, edit and save with the engine's content-hash conflict check, unsaved-changes guard); Open in Files from reply links, tool rows and Changes; copy path, download. ✅ PR #208; the terminal and composer attachments beyond images are the rest of WA11 | M | WA13 |
| WA14 | Side chat and subagent transcripts in the right pane: the Side chat surface forks the open session (as the desktop's surface picker does) or starts an empty side chat with the parent's computer, checkout, agent and model, and lists the session's side chats and subagents; a side chat runs in the pane with the session's own transcript and composer and opens as a session of its own; a subagent's spawn chip opens its transcript as a read-only, live tab; the sidebar opens a side chat beside its session. ✅ PR #211 | M | WA13 |

---

## Phase 15: Improvements from other products

Status: done. The first push (sixteen tasks) merged as PR #257 on 2026-11-15 and shipped in v0.7.0. A second push on 2026-11-20/21 built the candidates picked that day into `feat/open-work-2026-11` (PRs #307–#349, one per task; not released yet); their rows follow.

Ideas picked from [IMPROVEMENTS.md](IMPROVEMENTS.md) on 2026-11-14: IM1–IM13 from Synara, IM14–IM21 from bb.
The ideas that weren't picked stay in that file. One PR per task. The decisions on each
idea's open questions are in its row.

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| IM1 | Ask before resuming a large, long-idle Claude Code session: at least 100,000 tokens of context and idle longer than the prompt cache lives. Continue, compact then send, start a new session from a summary, or cancel; a setting turns it off. Only for messages sent by hand from the desktop composer ✅ (PR #253) | M | Q12 (summary) |
| IM2 | Keep this computer awake: off (default), while agents work, always. Held by the engine: macOS power assertion, Windows `SetThreadExecutionState`, Linux logind inhibitor. Idle system sleep only; a closed lid still sleeps ✅ (PR #249) | S | — |
| IM3 | Persistent goal: `/goal` keeps a session going turn after turn until the agent reports the goal met with a `halterio` MCP tool. Budget of 20 turns or 2 hours; pauses on a user message, a failed turn, plan mode, a blocked agent or no progress. Design: `design/goals.md` (written with the task) ✅ (PR #254) | M–L | — |
| IM4 | Auto-fix CI on a session's own pull request: a switch on the session's pull request, off by default. When all checks have finished and one failed, the engine asks that session to fix and push. 3 attempts, pauses when nothing was pushed, never merges ✅ (PR #252) | M | — |
| IM6 | What's-new dialog once per release after an update, and the release history in Settings → About, both from the bundled `CHANGELOG.md` ✅ (PR #248) | S | — |
| IM7 | Export a session: Markdown, or a ZIP with the transcript, the session as JSON and its attachments. Tool calls folded ✅ (PR #250) | S | — |
| IM12 | Composer polish: a large paste collapses into a card, prompt recall restores attachments, send selected transcript text to this session, a side chat or a new session, a shortcut to cycle favourite models ✅ (PR #256) | S | — |
| IM13 | Inbox polish: a custom time for snooze, deleted sessions go to "Recently deleted" for 30 days, a notification is held only while its session is the one open ✅ (PR #255) | S–M | T1, T2 |
| IM14 | Send later: a send menu on the composer (send, queue, save draft, send later) and a time on a queued message, held by the engine until it is due ✅ (PR #262) | S–M | — |
| IM15 | A notification level per session (all activity, needs you only, muted; a parent's level limits its side chats), and an unread session opens at a NEW divider before what arrived while you were away ✅ (PR #264) | S–M | — |
| IM16 | Diff review comforts in Changes and Code review: mark a file viewed so it stays collapsed until it changes, hide whitespace changes, filter files by name or glob ✅ (PR #259) | M | — |
| IM17 | Worktree environment: copy the files a `.worktreeinclude` names (such as `.env`) into a new worktree, variables per project for agents, terminals and Actions, and an Action that runs before a worktree is removed ✅ (PR #258) | M | — |
| IM18 | Search in Settings: pages and single settings, `/` to focus ✅ (PR #263) | S | — |
| IM19 | Terminal comforts: search the scrollback, open file paths and links with a modifier click, copy on select ✅ (PR #261) | S–M | — |
| IM20 | Turn reliability: a turn that never starts fails after a timeout, provider overload and connection errors retry with backoff and one pending retry per session, and the session says what happened ✅ (PR #260) | M | Q8 |
| IM21 | Prompt library: search every prompt you sent, across sessions, star favourites, insert into the draft ✅ (PR #265) | S–M | Q4 |
| IM5 | Search message text across all chats: an FTS5 index in its own `search.db` (a cache; delete it and it rebuilds), user and assistant text only, updated when a run goes idle, backfilled on the blocking pool after EngineReady, rows dropped with the chat; `SearchMessages` forwardable (Direct Link Observe); a Messages section in the palette from two characters, debounced, excerpts with the match marked. Cost measured ([design/message-search.md](design/message-search.md)): backfill of 300 seeded sessions 1.1–1.3 s once, cold start and idle memory unchanged, binary +175 KB ✅ (PR #349) | M | — |
| IM9 | Connectors: stdio MCP servers with a token for every new session on this computer (Slack, Sentry, Notion presets or a custom command), an off switch and an off list per project; a slow connector never holds a tools/list for more than 5 s; tokens write-only in a 0600 file, refused over the account relay. Open: OAuth to remote servers, a paired or Cloud computer's connectors from this page, a per-session switch ([design/connectors.md](design/connectors.md)) ✅ (PR #331) | M | — |
| IM10 | Recurring automations that stop themselves: `stopWhen` checked by the generated-text model after each settled non-failed run, fail-open; met turns the automation off with reason and run recorded, Resume clears it ✅ (PR #309; real-model wording unverified) | S–M | — |
| IM22 | `halterio sessions list/new/send/log` with `--json` and `--wait` over the engine's IPC; [guides/cli.md](guides/cli.md). Not in v1: exec on a device, terminals, pull requests, archive/delete ✅ (PR #326) | S | — |
| IM23 | Restart to update when idle: Settings → About, off by default; one app-wide check restarts after 15 quiet minutes (no running session, open terminal, unsent text, dialog or input). Proven on a Linux managed install; macOS and Windows swaps not run ✅ (PR #321) | S | — |
| IM25 | Storage page: what sessions, worktrees and uploads use on each computer, and cleaning up. Settings → Storage, `GetStorageUsage`/`CleanUpStorage` per computer; cleanup through `RemoveChatWorktree`'s guards, never forced, nothing automatic ✅ (PR #323; not live-tested on macOS/Windows or against a remote computer) | M | — |
| IM31 | Read answers aloud: the OS voice (`say` / `System.Speech` / espeak), a button beside Copy, opt-in auto-read of the focused session and reply by voice into dictation, off by default in Settings → Voice. Not heard on macOS or Windows yet ✅ (PR #340) | S–M | — |
| IM32 | Automations start when a file lands in a folder: settle, a wait for finished downloads, a per-watch baseline and a persisted seen set. Unverified: a real agent reading the file outside its worktree, and the macOS/Windows watch backends ✅ (PR #308) | M | — |
| IM34 | One automation's result starts another: "After another automation" trigger, outcome filter, `{{previous.*}}` vars, loop check, chains capped at five. A real two-agent chain unverified; A12 (watchers, workflows, fan-out) stays open ✅ (PR #312) | S | IM32 |
| IM37 | Skills manager: Settings → Skills installs a folder or Git address into `~/.agents/skills` after showing SKILL.md, lists global skills with the agents that see them, updates or removes only its own installs; changes need Direct Link ([design/skills-manager.md](design/skills-manager.md)). Not tested: macOS and Windows, real CLIs, real clones ✅ (PR #327) | M | — |
| IM38 | Run a script or call a URL when a notification fires: Settings → Notifications; local-only RPCs, no shell, 30 s timeout, https or loopback URL only, never logged ✅ (PR #310) | S | — |
| IM40 | Answer an agent's question two ways: the session keeps one answer, a summary fork made at the turn (its own worktree, or the same checkout with uncommitted changes or no git) gets the other and opens beside the session; hosts advertise question-fork-v1. Untested with a real agent ✅ (PR #322) | S | Q12 |
| IM42 | Dictation learns your words: a personal and per-project vocabulary applied after transcription, plus optional English filler-word removal, in Settings → Voice ✅ (PR #330) | S | — |
| IM43 | CSV/TSV open as a table in the Files editor (read-only, Table/Raw toggle, sticky header, virtualized rows, 100 columns); PDFs open in the default app — a renderer measured at 4.4 MB of binary was over the 2 MB budget, so revisit if a smaller one appears ✅ (CSV PR #319, PDF PR #320) | M | — |
| IM46 | HTTP request tab beside the session: user-driven requests with the session's dev servers one click away (remote and Cloud too), status, time, headers and body, redirects wait, credentials dropped across origins, redacted Add to chat, history in memory. Open: a live check of a remote or Cloud session's server through the preview proxy ✅ (PR #324) | M | — |
| IM47 | Browser comments tell the agent what the element is: HTML outline, main computed styles and the dev-tool source line, local addresses only, redacted in JS and again in Rust. The cropped screenshot (WKWebView snapshot of the pick rect) is still open, Mac-only ✅ (text half, PR #318) | S | — |
| IM49 | Put an automation on a keyboard shortcut: nine unbound launch slots in Settings → Shortcuts → Saved launches; pressing the keys runs the automation in a fresh worktree and opens its session. An end-to-end key press is unverified ✅ (PR #317) | S | — |
| Polish (a) | Stop one subagent: a Stop row on a live subagent's tab and a `StopSubagent` RPC (Claude `stop_task`, Codex `turn/interrupt` on the child thread); no message field — Claude has no call ([research/subagent-controls.md](research/subagent-controls.md)) ✅ (PR #316) | M | — |
| Polish (b) | Debug mode in the composer: the bug button makes the next message a debugging task (observe, reproduce, investigate, fix, verify, say what was found at each step), turns off after the send, a Debug chip in the transcript ✅ (PR #315) | S | — |



## Phase 16: The Hive

Status: done, shipped in v0.7.0 (PRs #285–#297). Design: [design/hive.md](design/hive.md).
H6–H17 and the smaller steps from [design/hive-from-orca-bots.md](design/hive-from-orca-bots.md)
were built on 2026-11-24/25 into the branch `feat/hive-orca` (PRs #355–#382), which merges
into `main` only on the owner's word.

Long-lived lead sessions with a bug for a face, at the top of the sidebar, each with the
sessions it started nested under it. The idea is Capy's Captains; the decisions are in the
design doc's §1.

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| H1 | The Hive section above the pins, nine dot-matrix faces, the bug dialog (new, add the open session, edit), `hive:<chatId>` rows and the `setHiveBug` / `removeHiveBug` ops. Desktop ✅ (PR #285) | M | Phase 7 |
| H1b | The dialog without a computer or model: a projects menu with search, "Select multiple" and the GitHub repositories Cloud reaches; a new bug lives on the Cloud computer when Cloud is on, else on the computer that holds its project ✅ | S–M | H1 |
| H2 | A bug that leads: a home with its guide, rules, crew rules and notes; one line in its prompt; the `hive_file` tool; crew rules and the report shape in every brief. Checked with a real agent ✅ | M | H1 |
| H3 | The greeting (a new bug speaks first, "Setting up…" meanwhile), the Overview pane (who it is, what needs you, crew, files over `HiveFiles`), crew results kept in `reports/` ✅ | M | H2 |
| H3b | The bug's own digest of what needs the person, in the inbox and with a notification (`DIGEST.md`, its Needs you lines in the bug's row, the Overview, Next needs you and a banner). Actions on a crew row (open, message, stop, settle) and files drawn as Markdown in the Overview ✅ | M | H3 |
| H4 | Adopt a session into a crew and release one (`adoptIntoCrew` / `releaseFromCrew`, the lead's `take_into_crew` / `release_from_crew`, "Move to the Hive", drop on a bug, "Release from crew"; design §2) ✅ | M | H2 |
| H4 wakes | Pull request news (checks failed or passing again, reviews, merges) wakes a bug from the existing sweep, batched, once, with a switch per bug; timers through automations, documented ✅ | M | H2 |
| H5 | The Hive in the web app and on the phones. Web app ✅ (PR #290); phones ✅ (iOS and Android: the section, faces, kickoff and "Setting up", the Overview sheet; no making or editing a bug) | M | H1 |
| H6 | A purpose, set once and kept by the engine: an optional "What is it for?" line in New, Add and Edit, the row field `purpose`, a line in the Overview's header and a "What you are for" section in `LEAD.md` before every run; the lead saves one with `hive_file purpose` (`setHivePurpose`), and with a purpose the kickoff asks only what to start on. The guide gains "do one small piece first" and the extension point `hive::GUIDE_SECTIONS` ✅ (PR #355); not yet run with a signed-in lead | S | H2 |
| H7 | Templates: "Start from" in the New bug dialog with five (bug investigation, pull request review, CI failures, release notes, a morning summary; `halterio_proto::hive::templates`, golden JSON for the web). The host seeds `RULES.md` and `CREW.md` once and proposes the template's timer, paused, for approval; the kickoff carries purpose, rules and timer ✅ (PR #363); the phones make no bugs | M | H6, H8 |
| H8 | The Schedule in a bug's Overview: the timers that message it in plain words, with next run, last outcome ("Skips while paused" for a paused bug) and a switch, proposed ones with Review…; "Add…" opens the automation editor, which learned `message_chat` ✅ (PR #359); no "Add…" on the web and the phones, which have no automation editor | S–M | H2 |
| H9 | Done in the Overview: settled crew sessions (a conversation's too), newest first, with their report's line and a pull request chip only for a whole http(s) link, five before "Show more"; `hive_done` in proto shares the report-name rule with the engine ✅ (PR #356) | S | H3 |
| H10 | Answer from the list: a "Needs you" line can end with two or three answers in brackets (one parser in proto; `clean_needs` keeps them whole), shown as buttons in the Overview; a tap sends an ordinary `QueueMessage` quoting the line, with "Sent:" until its turn and "Answer its question first". No new row field, op or RPC ✅ (PR #360); phones don't ring for a digest | S–M | H3b |
| H11 | Pause a bug, and "Pause the Hive": row `paused`/`held`, `setHivePaused` (told to a paired host first), engine `hive_pause`: reports, pull request news and outside events wait, timers skip, goals and Fix failing checks wait, and the resume sends one message, once across a restart. Menus, the row line and the Overview's Resume card. Also fixed: `setHivePullRequestNews` now reaches a bug's paired host ✅ (PR #357, with #378) | S–M | H4 wakes |
| H12 | The engine keeps what needs no judgement: the guide ends with "Crew now" and "Since your last turn" (`hive::ledger`, `.lead-turn.json` once per message, a retry is the same turn); the digest is Needs you and New, with no crew lines in the notes ✅ (PR #358); whether a real lead stops writing crew lines is not yet run with a signed-in agent | M | H2 |
| H13 | More than one conversation with a bug (the owner's choice: a home with several conversations): `hive-thread:<chatId>` rows and `setHiveThread`, a conversation leads from the bug's home with its own digest, append-only rules, crew and notes, every home write under `.lock`, the host merges every conversation's Needs you (`needsFrom`), crew reports and news go to the conversation that started the crew, and any lead of the bug briefs the whole crew and hears back for what it asked (#382). "New conversation", rows under the bug, Conversations in the Overview, capability `hive-threads-v1` ✅ (PRs #364, #375, #382); `hive_threads::create_thread` has no caller yet, so no timer or outside call opens a conversation | L | H2 |
| H14 | Upkeep, both off for every bug until turned on in its menu: "Tidy its notes at night" (`tidyNotes`, `setHiveTidyNotes`, engine `hive_upkeep`: one turn without tools, 01:00–05:00 local, only when `NOTES.md` changed and is over 12 KB, `NOTES.prev.md` kept with a card and a diff) and "Look around on weekday mornings" (a `message_chat` timer asking for one read-only crew session and at most three suggestions) ✅ (PR #365); off by default, look around is in no template, not yet run with a signed-in agent | M | H8 |
| H15 | Reach a bug from outside, the webhook slice only: a webhook trigger on automations, `halterio automations deliver` (local only), a signing key shown once (`SetAutomationWebhookKey`, Direct Link only), dedupe and replay refusal, own actions ignored, the calls received; "From outside…" in a bug's Schedule, the guide's "From outside" and the attribution marker in briefs ✅ (PR #367). The edge intake (HB1: `POST /hooks/{hookId}`, wakes a stopped Cloud computer at most 12 times a day) is written ✅ (PR #369) but off (`HOOKS_INTAKE`) and not deployed, and no app shows its URL. No Slack, Linear or GitHub-mention intake; T12 partly done | L | H8, H13 |
| H16 | Hand something to a bug from any session: `@<bug>` in any composer sends the message to the bug's queue with a header naming its session, then offers "Move this session to <bug>’s crew"; "Hand to a bug…" in the selection menu puts the quote in the bug's composer; the lead's own hand-off line ✅ (PR #366); text only, not from side chats, Send later refuses a bug chip | S–M | H1 |
| H17 | A bug's own playbooks: `playbooks/<name>/SKILL.md` in the home, written with `hive_file playbook`; a `Playbook: <name>` line at the top of a lead's brief is replaced with its text (3 a brief, 12 KB), listed in the guide and the Overview's files ✅ (PR #361, with #377); a skill file, never installed; Settings → Skills install unverified | S–M | H2 |
| H18–H22 | What the Hive takes from Devin's Bots ([design/hive-from-devin-bots.md](design/hive-from-devin-bots.md)): goal-first creation with nine templates, starters and templates of one's own (H18), better "Needs you" lines (H19), outcomes with a weekly budget in turns (H20), the Hive page (H21), a bug asking another (H22) | L |
| H-edit | Edit `RULES.md` and `CREW.md` by hand in the Overview: `WriteHiveFile` answered only on the bug's host, at most 128 KB, only when the file still reads the text the edit began from; a conflict keeps the draft and offers "Load the new version"; the lead's next turn is told once (`.edited.json`) ✅ (PR #362); the phones stay read only, real Cloud and Direct Link writes unverified | S–M | H3 |
| H-host | The Overview's first card says where the bug lives and where its crew run ("Lives on … · crew on …") ✅ (PR #356) | S | H3 |
| H-propose | A bug proposes a bug: `propose_bug` puts a card in the bug's transcript (`ProposeHiveBug`, checked on the host, at most 3 waiting) whose button opens New bug filled in; nothing is made until Create; the part goes only to watchers that send `knownParts` ✅ (PR #368) | S | H2 |
| H-asleep | A bug whose computer is asleep or offline says so in its row with what waits ("Asleep on the Cloud computer · 2 reports wait", a conversation's crew counted too), with a tooltip on what a send does ✅ (PR #356, with #382); the send behaviours are traced in code, not run on real machines, and the phones' count leaves out a conversation's crew | S | H3 |
| H6–H17 clients | The web app level with the desktop through H17 (PRs #370, #372: no automation editor, so no "Add…" or "From outside…" there; not deployed). The iPhone and Android show and act on the same (PRs #371, #373, #381: answers, pause, timers with Admin, conversations, Done, playbooks, tidied notes, proposals; no making or editing a bug, no ringing for a digest). Review fixes across the branch: PRs #374–#382 ✅; none of the clients run against a real engine | M | H6–H17 |

---

## Phase 17: Bring your own cloud

Status: being built on the branch `feat/byo-cloud` (2026-12-22). Nothing is deployed.
Design: [design/cloud-providers.md](design/cloud-providers.md). Halterio is free. Cloud is
optional and runs in the person's own account at a cloud provider they connect; the provider
bills them. This replaces the paid product of Phase 11.

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| BC1 | Vault: a class of its own for provider credentials, leased only to the edge acting for that person; sign-in flows with a confirm page naming the account; refresh one at a time inside the vault; a kill switch that still lets machines be stopped and deleted (design §3) | L | — |
| BC2 | Edge: the provider routes, `connectionId` on every machine, the `provider_*` refusals, one set of limits for everyone. Remove Stripe, credits, metering, `CLOUD_ACCESS` and the operator's credit routes (§4–§6) | L | BC1 |
| BC3 | The provider seam: a provider built per connection from a lease, and capabilities instead of special cases; machines without systemd, addresses that reach only 0.0.0.0, ports fixed at create (§7) | L | BC2 |
| BC4 | Providers: Boat, Fly.io Sprites, Freestyle, Railway, Daytona, each one file and tested against a fake of its API (§2) | L | BC3 |
| BC5 | The Boat base image by share code (`BOAT_BASE_SHARE`), with the installer as the fallback (§7) | S | BC3 |
| BC6 | Desktop: Settings → Cloud → Cloud provider (connect, reconnect, disconnect, which one is used), "Connect a cloud provider" in the composer, "Your own server", and no Billing page (§1) | L | BC2 |
| BC7 | Web app: the same on the Computers page, and no plan cards (§1) | M | BC2 |
| BC8 | iPhone and Android: the same for Cloud in Settings and New session, and no plan rows (§1) | M | BC2 |
| BC9 | Website, docs, self-hosting guide, changelog, and the local rigs in `scripts/`; `stripe-setup.py` removed | M | — |
| BC10 | Live check: **Boat**, signed in and with a key, a Cloud computer and a sandbox (§8) | S | BC4, BC5 |
| BC11 | Live check: **Fly.io Sprites**, a Cloud computer and a sandbox (§8) | S | BC4 |
| BC12 | Live check: **Freestyle**, a Cloud computer and a sandbox (§8) | S | BC4 |
| BC13 | Live check: **Railway**, signed in and with a key, a sandbox (§8) | S | BC4 |
| BC14 | Live check: **Daytona**, a sandbox (§8) | S | BC4 |
| BC15 | Rollout, by the owner (§9): register the Boat app (later Railway's) and set the vault's secrets; cancel the live Stripe subscriptions and turn its webhook off; after the live check, deploy the vault and the edge and offer Boat; release the desktop, which deploys the web app; then the website, then the phones | M | BC10 |
| BC16 | Retire Halterio's own Boat account: everyone with a machine on it connects their own or deletes it, then `BOAT_API_KEY` goes (§9) | S | BC15 |

A live check needs a real account of that provider and covers all of §8: connect, add, pair, run
with a non-zero exit, open a port, stop when idle, start again with the same address and disk, a
refused disconnect, delete with nothing left behind, and a credential revoked at the provider. A
provider is named in production's `CLOUD_PROVIDERS` only after it passed.

---

## Cross-cutting

### Visual identity ("Wings")

Spec: [design/halterio-identity.md](design/halterio-identity.md). One identity taken from
the app icon for the desktop app, the site, the web app and the phones: palette and
accent discipline, Hanken Grotesk and JetBrains Mono, Phosphor icons, the working wings,
the mark in colour, the new-session canvas and composer, shape and sounds (WP0 to WP8).
The first look stays selectable as the Graphite theme. ✅ Merged as PR #221, shipped
in v0.6.0; the site was redone in PR #270.

### Quality gates

- `cargo fmt --check`, `cargo clippy --workspace --all-targets -D warnings` (after F2
  establishes a clean baseline), `cargo test --workspace`, edge `npm test`.
- UI PRs attach a fixture screenshot (`crates/ui/examples/*-fixture.rs`).
- Performance budget (Q1): the pre-release macOS profile and soak (`scripts/perf-budget.mjs`) stay
  inside the budgets in [performance/budget.json](performance/budget.json), set out in [design/quality-of-life.md](design/quality-of-life.md#31-feel-and-trust-a-visible-performance-budget-q1-q2).
  A PR that knowingly spends budget says so and by how much.
- Security-sensitive PRs (remote, auth, vault, file access) need a second reviewer and
  a note in `SECURITY.md` if the trust model changes.

### Risks

| Risk | Mitigation |
| --- | --- |
| gpui came from outside forks, whose pinned revs lived only on feature branches | ✅ The engine is part of this repo (`vendor/gpui`), and the widgets Halterio used are its own `crates/editor`. No private dependency and no CI token (F8) |
| The codebase is large (~30 crates, ~1,600 files) | Change the sidebar, remote and automations in their own modules, and leave the rest alone |
| Harness CLIs change their protocols | Harness tests + `cursor-compatibility.yml` |
| A provider bans users over how Halterio signs agents in | Harnesses sign themselves in, no sign-in sessions in the vault, no automatic account switching (Phase 13). Open: the vault keeps a Claude plan token for Cloud (SI8) that Anthropic hasn't confirmed (SI7); a "no" means removing it |
| Remote control widens the attack surface | Off by default, deny-by-default scopes, Noise, fuzzing, explicit review gate (remote-control.md §8) |
| Feature growth makes Halterio heavy (users report ~1 GB idle for Orca and a 3.3 GB leak in MonoCode) | Performance budget checked before each release, and shown in the app (Q1, Q2); the "Not doing" list in the quality-of-life doc |

## Milestones

| Milestone | Contents |
| --- | --- |
| **v0.1.0** | Phase 0: runs locally. Never published; included in v0.2.0 |
| **v0.2.0** ✅ | Phase 1: new sidebar and shell |
| **v0.3.0** ✅ | RC1–RC3: pair a device, headless and desktop host, desktop controller, mDNS discovery. Mesh M1–M3, M6. Automations. Q3–Q6: the first daily comforts |
| **v0.4.0** ✅ | Q1: performance budget. Q8: auto-resume after usage limits. Phase 10 T1–T11: inbox and composer ideas from T3 Code, inline HTML pages. Browser comments, the `desktop` tool and Computer Use on Linux |
| **v0.5.0** ✅ | Phase 3 E2: the release pipeline (macOS signed from 0.5.1; Windows unsigned). Phase 12: WSL on Windows. Q2: performance page. Q7, Q9, Q10: find in chat, commit and PR, CLI session import (moved from v0.4.0). Phase 5: code review. Q11–Q12: several accounts, edit and fork |
| **v0.6.0** ✅ | The Wings identity, agent-written customizations, the engine’s menu bar and tray icon, the three-column model picker, animated wallpapers, the first Cloud send sets up the Cloud computer. 0.5.1 before it: signed and notarized macOS |
| **v0.7.0** ✅ | Phase 16: the Hive (desktop, web, phones). Phase 15 improvements: goals, send later, fix failing checks, prompt library, diff review, terminal search, Settings search. Customizations that redraw parts of the app. Sign in on the phones. The web app on phones. Annotate on macOS, Windows and Linux. The new pull request view |
| **v0.8.0** ✅ | The 2026-11 open-work push: message search in the palette, connectors, the devices group (SSH open, copy a project, update everywhere, machine resources, storage), automation triggers (folder, chaining), stop conditions and launch shortcuts, the notification hook, voice (read aloud, dictation vocabulary), phone snooze and WSL distros, the web app's attachments and notifications and Cloud with no computer online, the sessions CLI and `halterio triage`, Debug mode, answer two ways, CSV/PDF viewers, the HTTP request tab |
| **v0.9.0** ✅ | The one connection model (P1–P5): the account introduces devices, Direct Link end to end through the relay (web app and Cloud computers too), narrower remote reach, signed commands, account lock. Hive H6–H17 from the Orca bots review (desktop, web, phones). Phones: Settings tab, notifications and Live Activity, voice, app lock. Computer Use through updates and under Codex, remote Halterio updates from the web app, agent watchers, Carbon icons, the Code review page removed |
| **v1.0.0** | RC4–RC5, hardening, mobile companion beta. Q13–Q14: multi-repo tasks, multiple windows |
| **Next** | Phase 17: bring your own cloud. Halterio is free, and Cloud runs in the person's own provider account |
| **Not scheduled** | Phase 11: the rest of Halterio Cloud (HC5–HC7, HC9). Phase 13: agent sign-in (SI1–SI5, SI8 done; SI6–SI7 open) |
