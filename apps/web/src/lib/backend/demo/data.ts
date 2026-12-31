// Demo rows and catalogs. Every name here is invented; logins end in `-halterio-demo`.
// Times are offsets from the moment the demo starts, so relative labels are stable.

import type {
  ChangeRequestDetail,
  ChangeRequestSummary,
  Chat,
  ChatConfig,
  CheckoutDiff,
  CloudComputers,
  GithubRepo,
  Device,
  FolderListing,
  HarnessDescriptor,
  HarnessId,
  Model,
  QueuedMessage,
  Repo,
  SecretRequest,
  RepoRef,
  Session,
  SessionPullRequestLink,
  Skill,
  SlashCommand,
  Space,
} from "../../model/types";
import type { Org, User } from "../backend";
import type { HiveBug, HiveThread } from "../../model/hive";
import { needKey } from "../../model/hive-needs";
import { DEMO_PATCH } from "./patch";

export const MIN = 60_000;
export const HOUR = 60 * MIN;
export const DAY = 24 * HOUR;

export const DEMO_USER: User = { id: "user_demo_mara", email: "mara@halterio-demo.example", name: "Mara Okafor" };
export const DEMO_ORG: Org = { id: "org_demo_fennel", name: "Fennel Labs" };

export const MAC = "mac-4c1d9e7a";
export const BOX = "linux-b07a31f2";
export const CLOUD = "cloud-cc-5e2f8a10";

const CAPS = [
  "composer-references-v1",
  "message-queue-v1",
  "message-queue-actions-v1",
  "message-queue-attachments-v1",
  "message-queue-clean-attachment-text-v1",
  "message-queue-edit-lease-v1",
  "harness-updates-v1",
  "projectless-scratch-v1",
  "sidebar-section-order-v1",
  "provider-switch-v1",
  "hive-threads-v1",
];

/** Bugs' outcomes (H20): not on build-box, which is a version behind. */
const OUTCOMES = "hive-outcomes-v1";

export function demoDevices(t0: number): Device[] {
  return [
    { id: MAC, name: "Mara’s MacBook Pro", platform: "macos", version: "0.5.0", createdAt: t0 - 70 * DAY, lastSeenAt: t0, capabilities: [...CAPS, OUTCOMES, "desktop-notifications-v1", "remote-link-v1"] },
    { id: BOX, name: "build-box", platform: "linux", version: "0.5.0", createdAt: t0 - 41 * DAY, lastSeenAt: t0 - 19 * HOUR, capabilities: [...CAPS, "remote-link-v1"] },
    { id: CLOUD, name: "Cloud computer", platform: "cloud", version: "0.5.0", createdAt: t0 - 6 * DAY, lastSeenAt: t0, capabilities: [...CAPS, OUTCOMES, "direct-link-host"] },
    { id: "ios-91be22c0", name: "Mara’s iPhone", platform: "ios", version: "0.5.0", createdAt: t0 - 30 * DAY, lastSeenAt: t0 - 2 * HOUR, capabilities: [] },
  ];
}

export const SP_KESTREL = "sp-kestrel-mac";
export const SP_KESTREL_CLOUD = "sp-kestrel-cloud";
export const SP_TIDEPOOL = "sp-tidepool-mac";
export const SP_TIDEPOOL_BOX = "sp-tidepool-box";
export const SP_DOCS = "sp-docs-mac";

export function demoSpaces(t0: number): Space[] {
  return [
    { id: SP_KESTREL, deviceId: MAC, path: "/Users/mara/src/kestrel", gitDetected: true, repositoryId: "github.com/fennel-labs-halterio-demo/kestrel", githubRepo: "fennel-labs-halterio-demo/kestrel", checkoutId: "co-kestrel-main", createdAt: t0 - 60 * DAY },
    { id: SP_KESTREL_CLOUD, deviceId: CLOUD, path: "/home/halterio/kestrel", gitDetected: true, repositoryId: "github.com/fennel-labs-halterio-demo/kestrel", githubRepo: "fennel-labs-halterio-demo/kestrel", createdAt: t0 - 5 * DAY },
    { id: SP_TIDEPOOL, deviceId: MAC, path: "/Users/mara/src/tidepool-app", gitDetected: true, repositoryId: "github.com/fennel-labs-halterio-demo/tidepool-app", githubRepo: "fennel-labs-halterio-demo/tidepool-app", createdAt: t0 - 44 * DAY },
    { id: SP_TIDEPOOL_BOX, deviceId: BOX, path: "/home/mara/tidepool-app", gitDetected: true, repositoryId: "github.com/fennel-labs-halterio-demo/tidepool-app", githubRepo: "fennel-labs-halterio-demo/tidepool-app", createdAt: t0 - 40 * DAY },
    { id: SP_DOCS, deviceId: MAC, path: "/Users/mara/src/docs-site", name: "Docs site", gitDetected: true, repositoryId: "github.com/fennel-labs-halterio-demo/docs-site", githubRepo: "fennel-labs-halterio-demo/docs-site", createdAt: t0 - 21 * DAY },
  ];
}

export const cfg = (harness: HarnessId, model: string, reasoning: ChatConfig["reasoning"] = "high", modelOptions: Record<string, unknown> = {}): ChatConfig => ({
  harness,
  model,
  reasoning,
  modelOptions,
  sandbox: "workspace-write",
});

export const CLAUDE = cfg("claude-code", "claude-opus-4-5", "high", { contextWindow: "200k" });
export const CODEX = cfg("codex", "gpt-5.1-codex", "medium");
export const CURSOR = cfg("cursor", "composer-1", null);

/** Session ids, named for what they show. */
export const S = {
  relay: "d0c1a7e2-relay-working",
  relaySideA: "d0c1a7e2-side-port",
  relaySideB: "d0c1a7e2-side-changelog",
  rateLimit: "7b1e44aa-needs-you",
  figment: "31f09c5d-failed",
  audit: "a4e8b6f0-done-pr",
  backoff: "58cc2e19-idle",
  tokio: "c93d7714-snoozed",
  v1routes: "0e6a5b83-settled",
  bench: "f2b47d06-cloud-working",
  coldStart: "64a0e9b1-host-offline",
  // Continues coldStart on the MacBook, on its commit.
  coldStartMac: "a71c5d20-continued",
  detox: "9d15c3fe-done",
  quickstart: "be72016c-pinned",
  links: "17e3aa40-interrupted",
  sqlite: "2c8f51d7-no-project",
  runners: "83b6d2ea-settled-2",
  clap: "46d9b0c3-limit-wait",
  // The Hive: a bug that leads a crew, one alone, and one just made (its greeting runs).
  lead: "5e0b7a11-hive-lead",
  crewPrice: "5e0b7a11-crew-price",
  crewTax: "5e0b7a11-crew-tax",
  crewReview: "5e0b7a11-crew-review",
  crewCopy: "5e0b7a11-crew-copy",
  crewFlags: "5e0b7a11-crew-flags",
  // H13: a second conversation with Checkout, and the crew session it started.
  leadThread: "5e0b7a11-hive-thread",
  threadCrew: "5e0b7a11-thread-crew",
  // Settled crew (H9's Done): their reports carry the first 8 letters and digits of these ids.
  crewCoupons: "c0d3a9e1-crew-coupons",
  crewSpinner: "b7f05c22-crew-spinner",
  keeper: "6a2d9c40-hive-keeper",
  fresh: "7f3e1b52-hive-fresh",
  // A bug on build-box, which is offline: its row says so.
  nightly: "8e4c2a17-hive-nightly",
} as const;

const COLD_START = "Crash on cold start when offline";

export function demoChats(t0: number): Chat[] {
  const chat = (id: string, over: Partial<Chat> & Pick<Chat, "deviceId">): Chat => ({
    id,
    archived: false,
    createdAt: t0 - 3 * DAY,
    roomGen: 2,
    ...over,
  });
  const wt = (name: string) => `/Users/mara/.halterio/worktrees/${name}`;
  return [
    chat(S.relay, { deviceId: MAC, spaceId: SP_KESTREL, title: "Fix flaky relay reconnect test", config: CLAUDE, cwd: wt("quiet-otter"), branch: "halterio/quiet-otter", checkoutId: "co-quiet-otter", createdAt: t0 - 26 * MIN, lastMessageAt: t0 - 20_000, lastSeenAt: t0 - 5 * MIN, lastMessagePreview: "The reconnect test races on a shared port." }),
    chat(S.relaySideA, { deviceId: MAC, spaceId: SP_KESTREL, parentChatId: S.relay, title: "Why does the port collide?", config: CLAUDE, cwd: wt("quiet-otter"), branch: "halterio/quiet-otter", createdAt: t0 - 9 * MIN, lastMessageAt: t0 - 4 * MIN, lastSeenAt: t0 - 8 * MIN }),
    chat(S.relaySideB, { deviceId: MAC, spaceId: SP_KESTREL, parentChatId: S.relay, title: "Check the tungstenite changelog", config: CODEX, cwd: wt("quiet-otter"), branch: "halterio/quiet-otter", createdAt: t0 - 18 * MIN, lastMessageAt: t0 - 15 * MIN, lastSeenAt: t0 - 14 * MIN }),
    chat(S.rateLimit, { deviceId: MAC, spaceId: SP_KESTREL, title: "Add rate limiting to the ingest endpoint", config: CODEX, cwd: wt("amber-finch"), branch: "halterio/amber-finch", checkoutId: "co-amber-finch", createdAt: t0 - 52 * MIN, lastMessageAt: t0 - 6 * MIN, lastSeenAt: t0 - 30 * MIN }),
    chat(S.figment, { deviceId: MAC, spaceId: SP_KESTREL, title: "Migrate the config loader to figment", config: CURSOR, cwd: "/Users/mara/src/kestrel", branch: "main", checkoutId: "co-kestrel-main", createdAt: t0 - 3 * HOUR, lastMessageAt: t0 - 41 * MIN, lastSeenAt: t0 - 2 * HOUR }),
    chat(S.audit, { deviceId: MAC, spaceId: SP_KESTREL, title: "Paginate the audit log API", config: CLAUDE, cwd: wt("brisk-heron"), branch: "halterio/brisk-heron", checkoutId: "co-brisk-heron", createdAt: t0 - 2 * HOUR, lastMessageAt: t0 - 12 * MIN, lastSeenAt: t0 - 70 * MIN }),
    chat(S.backoff, { deviceId: MAC, spaceId: SP_KESTREL, title: "Explain the retry backoff in the sync client", config: CLAUDE, cwd: "/Users/mara/src/kestrel", branch: "main", checkoutId: "co-kestrel-main", createdAt: t0 - 5 * HOUR, lastMessageAt: t0 - 3 * HOUR, lastSeenAt: t0 - 2 * HOUR }),
    chat(S.tokio, { deviceId: MAC, spaceId: SP_KESTREL, title: "Upgrade tokio to 1.48", config: CODEX, cwd: wt("pale-wren"), branch: "halterio/pale-wren", createdAt: t0 - 2 * DAY, lastMessageAt: t0 - 26 * HOUR, lastSeenAt: t0 - 25 * HOUR }),
    chat(S.v1routes, { deviceId: MAC, spaceId: SP_KESTREL, title: "Remove the legacy v1 routes", config: CLAUDE, archived: true, cwd: wt("dusty-lark"), branch: "halterio/dusty-lark", createdAt: t0 - 6 * DAY, lastMessageAt: t0 - 4 * DAY, lastSeenAt: t0 - 4 * DAY }),
    chat(S.bench, { deviceId: CLOUD, spaceId: SP_KESTREL_CLOUD, title: "Speed up the ingest benchmark", config: CLAUDE, cwd: "/home/halterio/kestrel", branch: "halterio/swift-plover", createdAt: t0 - 14 * MIN, lastMessageAt: t0 - 40_000, lastSeenAt: t0 - 10 * MIN }),
    chat(S.coldStart, { deviceId: BOX, spaceId: SP_TIDEPOOL_BOX, title: COLD_START, config: CODEX, cwd: "/home/mara/tidepool-app", branch: "fix/cold-start", createdAt: t0 - 2 * DAY, lastMessageAt: t0 - 20 * HOUR, lastSeenAt: t0 - 19 * HOUR, continuedTo: { chatId: S.coldStartMac, deviceId: MAC, deviceName: "Mara’s MacBook Pro", title: `${COLD_START} (continued)`, at: t0 - 19.5 * HOUR } }),
    chat(S.coldStartMac, { deviceId: MAC, spaceId: SP_TIDEPOOL, title: `${COLD_START} (continued)`, config: CODEX, cwd: wt("still-godwit"), branch: "halterio/still-godwit", checkoutId: "co-still-godwit", createdAt: t0 - 19.5 * HOUR, lastMessageAt: t0 - 18 * HOUR, lastSeenAt: t0 - 17 * HOUR, continuedFrom: { chatId: S.coldStart, deviceId: BOX, deviceName: "build-box", title: COLD_START, at: t0 - 19.5 * HOUR } }),
    chat(S.detox, { deviceId: MAC, spaceId: SP_TIDEPOOL, title: "Write Detox tests for onboarding", config: CURSOR, cwd: "/Users/mara/.halterio/worktrees/mild-tern", branch: "halterio/mild-tern", createdAt: t0 - 4 * HOUR, lastMessageAt: t0 - 95 * MIN, lastSeenAt: t0 - 3 * HOUR }),
    chat(S.quickstart, { deviceId: MAC, spaceId: SP_DOCS, title: "Rewrite the quickstart for 0.5", config: CLAUDE, cwd: "/Users/mara/src/docs-site", branch: "main", createdAt: t0 - 3 * DAY, lastMessageAt: t0 - 7 * HOUR, lastSeenAt: t0 - 6 * HOUR }),
    chat(S.links, { deviceId: MAC, spaceId: SP_DOCS, title: "Broken links in the API reference", config: CODEX, cwd: "/Users/mara/src/docs-site", branch: "main", createdAt: t0 - 30 * HOUR, lastMessageAt: t0 - 28 * HOUR }),
    chat(S.sqlite, { deviceId: MAC, title: "Compare SQLite WAL and rollback journal", config: CLAUDE, cwd: "/Users/mara/.halterio/scratch/2026-11-09-2c8f51d7", createdAt: t0 - 2 * DAY, lastMessageAt: t0 - 47 * HOUR, lastSeenAt: t0 - 46 * HOUR }),
    chat(S.clap, { deviceId: MAC, spaceId: SP_KESTREL, title: "Port the CLI to clap 5", config: CLAUDE, cwd: wt("lone-egret"), branch: "halterio/lone-egret", createdAt: t0 - 100 * MIN, lastMessageAt: t0 - 34 * MIN, lastSeenAt: t0 - 30 * MIN }),
    chat(S.runners, { deviceId: MAC, spaceId: SP_TIDEPOOL, title: "Bump CI runners to Ubuntu 24.04", config: CODEX, archived: true, cwd: "/Users/mara/src/tidepool-app", branch: "main", createdAt: t0 - 9 * DAY, lastMessageAt: t0 - 8 * DAY, lastSeenAt: t0 - 8 * DAY }),
    chat(S.lead, { deviceId: MAC, spaceId: SP_KESTREL, title: "Checkout", config: CLAUDE, cwd: "/Users/mara/src/kestrel", branch: "main", createdAt: t0 - 2 * DAY, lastMessageAt: t0 - 9 * MIN, lastSeenAt: t0 - 9 * MIN, lastMessagePreview: "Two of the crew are on it; the tax one needs your call on rounding." }),
    chat(S.crewPrice, { deviceId: MAC, spaceId: SP_KESTREL, parentChatId: S.lead, title: "Price rounding in the cart", config: CLAUDE, cwd: wt("tidy-shrike"), branch: "halterio/tidy-shrike", createdAt: t0 - 50 * MIN, lastMessageAt: t0 - 2 * MIN }),
    chat(S.crewTax, { deviceId: MAC, spaceId: SP_KESTREL, parentChatId: S.lead, title: "VAT for EU orders", config: CLAUDE, cwd: wt("keen-tern"), branch: "halterio/keen-tern", createdAt: t0 - 45 * MIN, lastMessageAt: t0 - 6 * MIN }),
    chat(S.crewReview, { deviceId: MAC, spaceId: SP_KESTREL, parentChatId: S.lead, title: "Review the payment retries", config: CODEX, cwd: wt("swift-ibis"), branch: "halterio/swift-ibis", createdAt: t0 - 40 * MIN, lastMessageAt: t0 - 60_000 }),
    chat(S.crewCopy, { deviceId: MAC, spaceId: SP_KESTREL, parentChatId: S.lead, title: "Checkout button copy", config: CLAUDE, cwd: "/Users/mara/src/kestrel", branch: "main", createdAt: t0 - 3 * HOUR, lastMessageAt: t0 - 2 * HOUR, lastSeenAt: t0 - 3 * HOUR }),
    chat(S.crewFlags, { deviceId: MAC, spaceId: SP_KESTREL, parentChatId: S.lead, title: "Feature flag for the new flow", config: CLAUDE, cwd: "/Users/mara/src/kestrel", branch: "main", createdAt: t0 - 5 * HOUR, lastMessageAt: t0 - 4 * HOUR, lastSeenAt: t0 - 4 * HOUR }),
    chat(S.leadThread, { deviceId: MAC, spaceId: SP_KESTREL, title: "Morning check", config: CLAUDE, cwd: "/Users/mara/src/kestrel", branch: "main", createdAt: t0 - 3 * HOUR, lastMessageAt: t0 - 25 * MIN, lastSeenAt: t0 - 25 * MIN, lastMessagePreview: "One thing is stuck: the webhook retries. I asked a crew session to look." }),
    chat(S.threadCrew, { deviceId: MAC, spaceId: SP_KESTREL, parentChatId: S.leadThread, title: "Webhook retries stuck", config: CLAUDE, cwd: wt("quiet-heron"), branch: "halterio/quiet-heron", createdAt: t0 - 24 * MIN, lastMessageAt: t0 - 3 * MIN }),
    chat(S.crewCoupons, { deviceId: MAC, spaceId: SP_KESTREL, parentChatId: S.lead, archived: true, title: "Coupon codes at checkout", config: CLAUDE, cwd: wt("bold-crane"), branch: "halterio/bold-crane", createdAt: t0 - 30 * HOUR, lastMessageAt: t0 - 26 * HOUR, lastSeenAt: t0 - 26 * HOUR }),
    chat(S.crewSpinner, { deviceId: MAC, spaceId: SP_KESTREL, parentChatId: S.lead, archived: true, title: "Spinner on slow payments", config: CODEX, cwd: wt("calm-stilt"), branch: "halterio/calm-stilt", createdAt: t0 - 4 * DAY, lastMessageAt: t0 - 3 * DAY, lastSeenAt: t0 - 3 * DAY }),
    chat(S.nightly, { deviceId: BOX, spaceId: SP_TIDEPOOL_BOX, title: "Nightly builds", config: CODEX, cwd: "/home/mara/tidepool-app", branch: "main", createdAt: t0 - 5 * DAY, lastMessageAt: t0 - 20 * HOUR, lastSeenAt: t0 - 20 * HOUR, lastMessagePreview: "Last night’s build is green; I’ll look again tonight." }),
    chat(S.keeper, { deviceId: MAC, spaceId: SP_DOCS, title: "Docs keeper", config: CLAUDE, cwd: "/Users/mara/src/docs-site", branch: "main", createdAt: t0 - 6 * DAY, lastMessageAt: t0 - 5 * HOUR, lastSeenAt: t0 - 5 * HOUR, lastMessagePreview: "Noted: every release gets a changelog page before the tag." }),
    chat(S.fresh, { deviceId: MAC, spaceId: SP_TIDEPOOL, title: "Release train", config: CLAUDE, cwd: "/Users/mara/src/tidepool-app", branch: "main", createdAt: t0 - 20_000, lastMessageAt: t0 - 20_000, lastMessagePreview: "[Halterio: the person just made you, Release train, a lead in the Hive. Nobody typed this.]" }),
  ];
}

export function demoSessions(t0: number): Session[] {
  const row = (chatId: string, deviceId: string, over: Partial<Session>): Session => ({
    chatId,
    deviceId,
    status: "idle",
    updatedAt: t0,
    runningSubagents: 0,
    ...over,
  });
  const done = (minsAgo: number): Session["lastTurnOutcome"] => ({ status: "completed", finishedAt: t0 - minsAgo * MIN });
  return [
    row(S.relay, MAC, { status: "working", startedAt: t0 - 95_000, runningSubagents: 1 }),
    row(S.relaySideA, MAC, { status: "awaitingInput", startedAt: t0 - 5 * MIN }),
    row(S.relaySideB, MAC, { lastTurnOutcome: done(15) }),
    row(S.rateLimit, MAC, { status: "awaitingInput", startedAt: t0 - 8 * MIN }),
    row(S.figment, MAC, { status: "errored", lastTurnOutcome: { status: "errored", finishedAt: t0 - 41 * MIN } }),
    row(S.audit, MAC, { lastTurnOutcome: done(12) }),
    row(S.backoff, MAC, { lastTurnOutcome: done(180) }),
    row(S.tokio, MAC, { lastTurnOutcome: done(26 * 60) }),
    row(S.bench, CLOUD, { status: "working", startedAt: t0 - 3 * MIN }),
    row(S.coldStart, BOX, { updatedAt: t0 - 19 * HOUR, lastTurnOutcome: done(20 * 60) }),
    row(S.coldStartMac, MAC, { lastTurnOutcome: done(18 * 60) }),
    row(S.detox, MAC, { lastTurnOutcome: done(95) }),
    row(S.quickstart, MAC, { lastTurnOutcome: done(7 * 60) }),
    row(S.links, MAC, { lastTurnOutcome: { status: "interrupted", finishedAt: t0 - 28 * HOUR } }),
    row(S.sqlite, MAC, { lastTurnOutcome: done(47 * 60) }),
    // Stopped by the plan's limit; the host sends the turn again when it lifts.
    row(S.clap, MAC, { lastTurnOutcome: { status: "errored", finishedAt: t0 - 34 * MIN, limit: { state: "waiting", resetsAt: t0 + 47 * MIN } } }),
    row(S.lead, MAC, { lastTurnOutcome: done(9) }),
    row(S.crewPrice, MAC, { status: "working", startedAt: t0 - 4 * MIN }),
    row(S.crewTax, MAC, { status: "awaitingInput", startedAt: t0 - 7 * MIN }),
    row(S.crewReview, MAC, { status: "working", startedAt: t0 - 2 * MIN }),
    row(S.threadCrew, MAC, { status: "working", startedAt: t0 - 3 * MIN }),
    row(S.crewCopy, MAC, { lastTurnOutcome: done(120) }),
    row(S.crewFlags, MAC, { lastTurnOutcome: done(240) }),
    row(S.keeper, MAC, { lastTurnOutcome: done(300) }),
    row(S.crewCoupons, MAC, { lastTurnOutcome: done(26 * 60) }),
    row(S.crewSpinner, MAC, { lastTurnOutcome: done(3 * 24 * 60) }),
    row(S.nightly, BOX, { updatedAt: t0 - 19 * HOUR, lastTurnOutcome: done(20 * 60) }),
    // Its greeting: the first turn, on the kickoff Halterio sent it.
    row(S.fresh, MAC, { status: "working", startedAt: t0 - 18_000 }),
  ];
}

/** Two of Checkout's lines the person put off and let go (H19), after the ones that still ask. */
const CHECKOUT_LATER = "Say which countries the new VAT rules start with";
const CHECKOUT_LET_GO = "Look at the old checkout’s screenshots";

/**
 * The Hive's rows, the oldest first: the docs keeper (paused, three things wait for it), the
 * nightly builds on build-box (offline), the lead (a purpose, its digest asks two things, one
 * with answers, and its other conversation a third; two more were put off and let go), then
 * the one just made. The ones with an outcome are in fixtures/hive-outcomes.ts.
 */
export function demoHive(t0: number): HiveBug[] {
  return [
    { sessionId: S.keeper, species: "ladybug", spaceIds: [], githubRepos: [], createdAt: t0 - 6 * DAY, paused: true, held: 3 },
    { sessionId: S.nightly, species: "spider", spaceIds: [], githubRepos: [], createdAt: t0 - 5 * DAY, purpose: "Keep the nightly tidepool-app build green" },
    {
      sessionId: S.lead,
      species: "bee",
      spaceIds: [SP_TIDEPOOL],
      githubRepos: [],
      createdAt: t0 - 2 * DAY,
      purpose: "The checkout flow in kestrel: correct totals, fewer abandoned carts",
      tidyNotes: true,
      needs: [
        "VAT for EU orders: round per line or once per order? [Per line (suggested) | Per order]",
        "Approve the cart rounding pull request #418 when CI is green",
        "Pick a retry budget for the payment webhooks [3 tries | 5 tries]",
        CHECKOUT_LATER,
        CHECKOUT_LET_GO,
      ],
      // The third line is the Morning check conversation's (H13): it is answered there.
      needsFrom: [S.lead, S.lead, S.leadThread, S.lead, S.lead],
      snoozed: [{ item: needKey(CHECKOUT_LATER), untilMs: t0 + 20 * HOUR }, { item: needKey(CHECKOUT_LET_GO) }],
      needsAt: t0 - 8 * MIN,
    },
    { sessionId: S.fresh, species: "moth", spaceIds: [], githubRepos: [], createdAt: t0 - 20_000 },
  ];
}

/** A bug's other conversations (H13): Checkout's "Morning check". */
export function demoHiveThreads(t0: number): HiveThread[] {
  return [{ sessionId: S.leadThread, bugId: S.lead, createdAt: t0 - 3 * HOUR }];
}

const pr = (number: number, title: string, state: ChangeRequestSummary["state"], headRef: string, repo = "kestrel"): ChangeRequestSummary => ({
  provider: "github",
  number,
  title,
  url: `https://github.com/fennel-labs-halterio-demo/${repo}/pull/${number}`,
  state,
  baseRef: "main",
  headRef,
});

export const AUDIT_PR = pr(212, "Paginate the audit log API", "open", "halterio/brisk-heron");

export function demoPullRequests(t0: number): SessionPullRequestLink[] {
  const link = (chatId: string, summary: ChangeRequestSummary, ago: number): SessionPullRequestLink => ({
    chatId,
    url: summary.url,
    source: "agent",
    linkedAt: t0 - ago,
    summary,
  });
  return [
    link(S.audit, AUDIT_PR, 14 * MIN),
    // More pull requests from the same session (WA15: the Pull request surface lists them all).
    link(S.audit, pr(205, "Index the audit log by created_at", "merged", "halterio/brisk-heron-index"), 3 * HOUR),
    // An open one on another branch: its hand-offs start a new session by default.
    link(S.audit, pr(209, "Export the audit log as CSV", "open", "halterio/brisk-heron-export"), 2 * HOUR),
    link(S.v1routes, pr(197, "Remove the legacy v1 routes", "merged", "halterio/dusty-lark"), 4 * DAY),
    link(S.detox, pr(58, "Detox tests for onboarding", "open", "halterio/mild-tern", "tidepool-app"), 100 * MIN),
    link(S.runners, pr(51, "Bump CI runners to Ubuntu 24.04", "closed", "ci/ubuntu-24", "tidepool-app"), 8 * DAY),
    // The one Checkout's second line names (H19): "Open pull request".
    link(S.crewPrice, pr(418, "Round prices per line in the cart", "open", "halterio/tidy-shrike"), 20 * MIN),
    // A settled crew session's own pull request: Done shows "#409 · merged".
    link(S.crewCoupons, pr(409, "Coupon codes at checkout", "merged", "halterio/bold-crane"), 26 * HOUR),
  ];
}

export function demoQueue(t0: number): Record<string, QueuedMessage[]> {
  return {
    [S.relay]: [
      { id: "q-01", text: "When that passes, run the whole relay suite ten times to make sure the flake is gone.", issuedBy: MAC, issuedAt: t0 - 50_000, holdForTurnEnd: true },
      { id: "q-02", text: "Then open a pull request.", issuedBy: MAC, issuedAt: t0 - 30_000, holdForTurnEnd: true },
    ],
  };
}

/** Open secret cards, by session: the agent on the Cloud computer waits for one. */
export function demoSecretRequests(t0: number): Record<string, SecretRequest[]> {
  return {
    [S.bench]: [
      {
        id: "sec-01",
        chatId: S.bench,
        label: "Benchmark bucket access key",
        reason: "The ingest benchmark reads its fixtures from the kestrel-bench bucket. Create a read-only key in the storage console.",
        placeholder: "bench_ro_…",
        delivery: "file",
        createdAt: new Date(t0 - 50_000).toISOString(),
        expiresAt: new Date(t0 + 9 * MIN).toISOString(),
      },
    ],
  };
}

// ───────────────────────────── catalogs ─────────────────────────────

export const DEMO_AGENTS: HarnessDescriptor[] = [
  { id: "claude-code", name: "Claude Code", supportsSteering: true, enforcesSandbox: true, steeringMode: "step-boundary", reasoningLevels: ["low", "medium", "high", "ultrathink"], installed: true, canInstall: true, enabled: true },
  { id: "codex", name: "Codex", supportsSteering: true, enforcesSandbox: true, steeringMode: "turn-boundary", reasoningLevels: ["minimal", "low", "medium", "high", "xhigh"], installed: true, canInstall: true, enabled: true },
  { id: "cursor", name: "Cursor", supportsSteering: false, steeringMode: "turn-boundary", reasoningLevels: [], installed: true, canInstall: true, enabled: true },
  { id: "opencode", name: "OpenCode", supportsSteering: false, steeringMode: "turn-boundary", reasoningLevels: ["low", "medium", "high"], installed: true, canInstall: true, enabled: true },
  { id: "devin", name: "Devin", supportsSteering: false, steeringMode: "turn-boundary", reasoningLevels: [], installed: false, canInstall: true, enabled: false },
  { id: "grok", name: "Grok", supportsSteering: false, steeringMode: "turn-boundary", reasoningLevels: ["low", "high"], installed: false, canInstall: true, enabled: false },
  { id: "pi", name: "Pi", supportsSteering: true, steeringMode: "step-boundary", reasoningLevels: ["low", "medium", "high"], installed: false, canInstall: true, enabled: false },
];

const CONTEXT = { id: "contextWindow", label: "Context window", defaultChoice: "200k", choices: [{ id: "200k", label: "200k" }, { id: "1m", label: "1M" }] };
const TIER = { id: "serviceTier", label: "Service tier", defaultChoice: "standard", choices: [{ id: "standard", label: "Standard" }, { id: "fast", label: "Fast" }] };

/** Illustrative model lists: ids and ladders are for the demo only. */
export const DEMO_MODELS: Partial<Record<HarnessId, Model[]>> = {
  "claude-code": [
    { id: "claude-opus-4-5", label: "Opus 4.5", description: "Most capable for long, hard tasks", reasoningLevels: ["low", "medium", "high", "ultrathink"], options: [CONTEXT] },
    { id: "claude-sonnet-4-5", label: "Sonnet 4.5", description: "Fast and strong for everyday work", reasoningLevels: ["low", "medium", "high", "ultrathink"], options: [CONTEXT] },
    { id: "claude-haiku-4-5", label: "Haiku 4.5", description: "Quickest replies", reasoningLevels: ["low", "medium", "high"], options: [] },
  ],
  codex: [
    { id: "gpt-5.1-codex", label: "GPT-5.1 Codex", description: "Tuned for agentic coding", reasoningLevels: ["minimal", "low", "medium", "high", "xhigh"], options: [TIER] },
    { id: "gpt-5.1-codex-mini", label: "GPT-5.1 Codex Mini", reasoningLevels: ["low", "medium", "high"], options: [TIER] },
    { id: "gpt-5.1", label: "GPT-5.1", description: "General purpose", reasoningLevels: ["minimal", "low", "medium", "high"], options: [] },
  ],
  cursor: [
    { id: "composer-1", label: "Composer 1", description: "Cursor’s own coding model", reasoningLevels: [], options: [] },
    { id: "auto", label: "Auto", description: "Cursor picks per request", reasoningLevels: [], options: [] },
  ],
  opencode: [
    { id: "anthropic/claude-sonnet-4-5", label: "Sonnet 4.5", reasoningLevels: ["low", "medium", "high"], options: [] },
    { id: "openai/gpt-5.1", label: "GPT-5.1", reasoningLevels: ["low", "medium", "high"], options: [] },
  ],
};

export const DEMO_COMMANDS: SlashCommand[] = [
  { name: "compact", description: "Summarize the conversation to free up context", inputHint: "focus" },
  { name: "review", description: "Review the current changes" },
  { name: "init", description: "Write a project guide for agents" },
  { name: "clear", description: "Start over with an empty context" },
];

export const demoSkills = (agent: HarnessId): Skill[] => [
  { name: "code-review", path: "/Users/mara/.claude/skills/code-review", description: "Review a diff across correctness, readability and tests", enabled: true, command: { name: "code-review", harness: agent } },
  { name: "release-notes", path: "/Users/mara/.claude/skills/release-notes", description: "Draft release notes from merged pull requests", enabled: true, command: { name: "release-notes", harness: agent } },
  { name: "flaky-test-hunt", path: "/Users/mara/src/kestrel/.claude/skills/flaky-test-hunt", description: "Run a test in a loop and bisect the failure", enabled: true, command: { name: "flaky-test-hunt", harness: agent } },
];

export const DEMO_FILES: string[] = [
  "Cargo.toml",
  "README.md",
  "docs/audit-log.md",
  "docs/relay.md",
  "src/audit.rs",
  "src/config.rs",
  "src/error.rs",
  "src/lib.rs",
  "src/main.rs",
  "src/pagination.rs",
  "src/relay/backoff.rs",
  "src/relay/client.rs",
  "src/relay/mod.rs",
  "src/relay/socket.rs",
  "src/routes/audit.rs",
  "src/routes/ingest.rs",
  "src/routes/mod.rs",
  "src/sync/client.rs",
  "tests/audit_api.rs",
  "tests/common/mod.rs",
  "tests/relay_reconnect.rs",
];

export function demoFolders(deviceId: string, path?: string): FolderListing {
  const home = deviceId === MAC ? "/Users/mara" : deviceId === BOX ? "/home/mara" : "/home/halterio";
  const at = path ?? home;
  const dir = (name: string, isRepo = false) => ({ name, isDir: true, isRepo });
  if (at === home) return { path: at, entries: [dir("src"), dir("Documents"), dir("Downloads"), dir("notes")], truncated: false };
  if (at === `${home}/src`) {
    return { path: at, entries: [dir("docs-site", true), dir("kestrel", true), dir("kestrel-bench", true), dir("playground"), dir("tidepool-app", true)], truncated: false };
  }
  return { path: at, entries: [dir("assets"), dir("src"), { name: "README.md", isDir: false, isRepo: false }], truncated: false };
}

export const demoRepos = (deviceId: string): Repo[] =>
  deviceId === MAC
    ? [
        { path: "/Users/mara/src/kestrel", name: "kestrel", defaultBranch: "main" },
        { path: "/Users/mara/src/tidepool-app", name: "tidepool-app", defaultBranch: "main" },
        { path: "/Users/mara/src/docs-site", name: "docs-site", defaultBranch: "main" },
        { path: "/Users/mara/src/kestrel-bench", name: "kestrel-bench", defaultBranch: "main" },
      ]
    : [{ path: deviceId === BOX ? "/home/mara/tidepool-app" : "/home/halterio/kestrel", name: deviceId === BOX ? "tidepool-app" : "kestrel", defaultBranch: "main" }];

export const DEMO_REFS: RepoRef[] = [
  { name: "main", current: true },
  { name: "halterio/quiet-otter", current: false, worktreePath: "/Users/mara/.halterio/worktrees/quiet-otter" },
  { name: "halterio/amber-finch", current: false, worktreePath: "/Users/mara/.halterio/worktrees/amber-finch" },
  { name: "halterio/brisk-heron", current: false, worktreePath: "/Users/mara/.halterio/worktrees/brisk-heron" },
  { name: "release/0.5", current: false },
  { name: "origin/main", current: false },
];

// ───────────────────────────── changes and pull request ─────────────────────────────

export function demoDiff(t0: number): CheckoutDiff {
  return {
    checkoutId: "co-brisk-heron",
    deviceId: MAC,
    cwd: "/Users/mara/.halterio/worktrees/brisk-heron",
    patch: DEMO_PATCH,
    files: [
      { path: "docs/audit-log.md", status: "added", additions: 9, deletions: 0, binary: false },
      { path: "docs/audit.md", status: "deleted", additions: 0, deletions: 8, binary: false },
      { path: "src/pagination.rs", status: "added", additions: 43, deletions: 0, binary: false },
      { path: "src/routes/audit.rs", status: "modified", additions: 27, deletions: 6, binary: false },
      { path: "tests/audit_api.rs", status: "modified", additions: 39, deletions: 3, binary: false },
    ],
    additions: 118,
    deletions: 17,
    truncated: false,
    checksum: "5f1c0a9e7d3b4a6f8e2d1c0b9a8f7e6d",
    updatedAt: new Date(t0 - 12 * MIN).toISOString(),
  };
}

export function demoPullRequestDetail(t0: number): ChangeRequestDetail {
  const at = (ago: number) => new Date(t0 - ago).toISOString();
  const check = (name: string, conclusion: string, status = "COMPLETED") => ({
    name,
    context: "",
    status,
    conclusion,
    state: "",
    detailsUrl: `${AUDIT_PR.url}/checks`,
    targetUrl: "",
  });
  return {
    title: AUDIT_PR.title,
    body:
      "## What\n\n`GET /v1/audit` now returns one page at a time as `{items, next_cursor}`.\n\n" +
      "- New `pagination` module with an opaque cursor over `(created_at, id)`\n" +
      "- Page size is clamped to 1–200 (default 50)\n" +
      "- The handler fetches one extra row to learn whether another page exists\n\n" +
      "## Testing\n\n`cargo test -p kestrel --test audit_api` — 4 passed.",
    url: AUDIT_PR.url,
    number: AUDIT_PR.number,
    author: { login: "mara-halterio-demo" },
    baseRefName: "main",
    baseRefOid: "3f2a9c1e0b7d4f6a8c5e2d1b0a9f8e7d6c5b4a39",
    headRefName: AUDIT_PR.headRef,
    headRefOid: "9b1c4e7a2d5f8b0c3e6a9d2f5b8e1c4a7d0f3b62",
    ci: { state: "pending", totalCount: 4 },
    viewerDidAuthor: true,
    viewerReviewRequested: false,
    state: "OPEN",
    isDraft: false,
    reviewDecision: "REVIEW_REQUIRED",
    mergeable: "MERGEABLE",
    additions: 118,
    deletions: 17,
    changedFiles: 5,
    comments: [
      { id: "c1", url: `${AUDIT_PR.url}#issuecomment-1`, replyTo: null, viewerDidAuthor: false, author: { login: "tobi-halterio-demo" }, body: "Nice. Could the cursor also carry the actor filter, so a client can’t mix pages of two queries?", state: "", createdAt: at(9 * MIN), submittedAt: null },
    ],
    reviews: [
      { id: "r1", url: `${AUDIT_PR.url}#pullrequestreview-1`, replyTo: null, viewerDidAuthor: false, author: { login: "tobi-halterio-demo" }, body: "One question inline, otherwise this looks right.", state: "COMMENTED", createdAt: at(8 * MIN), submittedAt: at(8 * MIN) },
    ],
    reviewThreads: [
      {
        id: "t1",
        isResolved: false,
        isOutdated: false,
        path: "src/routes/audit.rs",
        line: 31,
        startLine: null,
        originalLine: 31,
        originalStartLine: null,
        diffSide: "RIGHT",
        startDiffSide: null,
        comments: [
          { id: "tc1", url: `${AUDIT_PR.url}#discussion_r1`, replyTo: null, viewerDidAuthor: false, author: { login: "tobi-halterio-demo" }, body: "`limit + 1` can overflow if someone removes the clamp later. Worth a `saturating_add`?", state: "", createdAt: at(8 * MIN), submittedAt: at(8 * MIN) },
        ],
      },
    ],
    files: [
      { path: "docs/audit-log.md", additions: 9, deletions: 0 },
      { path: "docs/audit.md", additions: 0, deletions: 8 },
      { path: "src/pagination.rs", additions: 43, deletions: 0 },
      { path: "src/routes/audit.rs", additions: 27, deletions: 6 },
      { path: "tests/audit_api.rs", additions: 39, deletions: 3 },
    ],
    statusCheckRollup: [check("test (ubuntu)", "SUCCESS"), check("clippy", "SUCCESS"), check("fmt", "SUCCESS"), check("test (macos)", "", "IN_PROGRESS")],
    viewerLogin: "mara-halterio-demo",
  };
}

// ───────────────────────────── Cloud ─────────────────────────────

const SIZES = [
  { id: "default", vcpu: 4, memoryGb: 8 },
  { id: "large", vcpu: 8, memoryGb: 16 },
];

export const demoCloudComputers = (t0: number): CloudComputers => ({
  computers: [
    // One release behind `latestVersion`: the page offers Update.
    { id: "cc-5e2f8a10", name: "Cloud computer", state: "ready", machine: "large", createdAt: t0 - 6 * DAY, address: "wss://cc-5e2f8a10.on.boat.dev/link", deviceId: CLOUD, version: "0.4.2", provider: "boat", screen: true, stoppedDiskDays: 14 },
  ],
  limit: 4,
  machines: SIZES,
  latestVersion: "0.5.0",
  available: true,
});

/**
 * Repositories the demo's GitHub connection reaches (`ListGithubRepos`): the three the
 * projects already cover, and three that are on no computer yet.
 */
export const demoGithubRepos = (t0: number): GithubRepo[] => {
  const repo = (name: string, pushedAgo: number, over: Partial<GithubRepo> = {}): GithubRepo => ({
    fullName: `fennel-labs-halterio-demo/${name}`,
    cloneUrl: `https://github.com/fennel-labs-halterio-demo/${name}.git`,
    defaultBranch: "main",
    private: false,
    pushedAt: t0 - pushedAgo,
    ...over,
  });
  return [
    repo("kestrel", 20 * MIN),
    repo("heron-api", 2 * HOUR, { private: true, description: "The ingest API behind Kestrel" }),
    repo("tidepool-app", 5 * HOUR),
    repo("ledger-sync", 3 * DAY, { private: true, defaultBranch: "trunk" }),
    repo("docs-site", 4 * DAY),
    repo("brand-assets", 40 * DAY),
  ];
};
