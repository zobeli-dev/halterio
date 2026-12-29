// Registry rows and the home engine's watch streams → the input of `buildWorkspace`.
// Pure. registry-and-bff §A4 (rows), §A6 step 6 (pins and sections), web-app.md §3.2.
//
// The registry is the base: it answers with nothing online. What the home engine reports
// and the registry lacks (its paired Cloud computers and their sessions) is merged in. A
// row the registry holds as a tombstone is never brought back by the engine's copy.

import { parseChat, parseDevice, parsePullRequestLink, parseSession, parseSpace } from "../../model/parse";
import { CAP, type Chat, type Device, type Session, type SessionPullRequestLink, type Space } from "../../model/types";
import { canHost, isCloudDevice, type Preferences, type SidebarSectionRow } from "../../model/view";
import type { RegistryReplica, RegistryRow } from "../../protocol/registry-replica";
import { SANDBOX_ROW_PREFIX, parseSessionSandbox, type SessionSandbox } from "../../model/cloud-sandbox";
import { HIVE_PREFIX, HIVE_THREAD_PREFIX, parseHiveRow, parseHiveThreadRow, type HiveBug, type HiveThread } from "../../model/hive";
import { OUTCOME_PREFIX, parseOutcome, type HiveOutcome } from "../../model/hive-outcome";
import { OWN_TEMPLATE_PREFIX, parseOwnTemplate, type OwnTemplate } from "../../model/hive-own-templates";

export interface RegistryProjection {
  devices: Device[];
  spaces: Space[];
  chats: Chat[];
  sessions: Session[];
  snoozes: Map<string, number>;
  pullRequests: SessionPullRequestLink[];
  preferences: Partial<Preferences>;
  pinnedIds: string[];
  sections: SidebarSectionRow[];
  /** The Hive's bugs (`hive:<chatId>` rows with `member: true`), as the rows come. */
  hive: HiveBug[];
  /** A bug's other conversations (`hive-thread:<chatId>` rows, H13), as the rows come. */
  hiveThreads: HiveThread[];
  /** The bugs' outcomes (`hive-outcome:<chatId>` rows, H20). */
  hiveOutcomes: HiveOutcome[];
  /** The person's own templates (`hive-template:<id>` rows, H18). */
  hiveTemplates: OwnTemplate[];
  /** Sessions' sandbox records (`cloud-sandbox:<chatId>` rows, docs/design/cloud-sandboxes.md §10.2). */
  sandboxes: SessionSandbox[];
}

/** Parsed entities by the row object they came from: an unchanged row keeps its parsed identity. */
const parsed = new WeakMap<RegistryRow, unknown>();

function cached<T>(row: RegistryRow, parse: (fields: unknown) => T | undefined): T | undefined {
  if (parsed.has(row)) return parsed.get(row) as T | undefined;
  const value = parse(row.fields);
  parsed.set(row, value);
  return value;
}

function parseKind<T>(replica: RegistryReplica, kind: string, parse: (fields: unknown) => T | undefined): T[] {
  const out: T[] = [];
  for (const row of replica.list(kind)) {
    const value = cached(row, parse);
    if (value !== undefined) out.push(value);
  }
  return out;
}

const SETTLE_DAYS = [0, 1, 3, 7, 14];
const validOrderKey = (k: unknown): k is string => typeof k === "string" && k.length <= 8192 && /^[0-9a-f]*[1-9a-f]$/.test(k);
const cmp = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

/** Where a chat is placed: a section id, `"pinned"`, or `""`. One register per chat, newest clock wins. */
function sidebarLocation(replica: RegistryReplica, chatId: string): string {
  const loc = replica.get("sidebarLocations", chatId);
  const pin = replica.get("sidebarPins", chatId);
  const locClock = loc?.clocks.location;
  const pinClock = pin?.clocks.pinned;
  if (loc && locClock !== undefined && (pinClock === undefined || locClock >= pinClock)) {
    return typeof loc.fields.location === "string" ? loc.fields.location : "";
  }
  return pin?.fields.pinned === true ? "pinned" : "";
}

export function projectRegistry(replica: RegistryReplica): RegistryProjection {
  const chats = parseKind(replica, "chats", parseChat);
  const chatIds = new Set(chats.map((c) => c.id));

  const snoozes = new Map<string, number>();
  const pullRequests: SessionPullRequestLink[] = [];
  const preferences: Partial<Preferences> = {};
  const hive: HiveBug[] = [];
  const hiveThreads: HiveThread[] = [];
  const hiveOutcomes: HiveOutcome[] = [];
  const hiveTemplates: OwnTemplate[] = [];
  const sandboxes: SessionSandbox[] = [];
  for (const row of replica.list("preferences")) {
    const f = row.fields;
    if (row.id === "sidebarPins") {
      if (f.initialized === true) preferences.pinsReady = true;
    } else if (row.id === "mesh") {
      if (typeof f.agents === "boolean") preferences.meshAgents = f.agents;
    } else if (row.id === "settle") {
      if (typeof f.onMerge === "boolean") preferences.settleOnMerge = f.onMerge;
      if (typeof f.idleDays === "number") preferences.settleIdleDays = SETTLE_DAYS.includes(f.idleDays) ? f.idleDays : 3;
    } else if (row.id === "limitResume") {
      if (typeof f.on === "boolean") preferences.limitResume = f.on;
    } else if (row.id.startsWith("snooze:")) {
      const chatId = row.id.slice("snooze:".length);
      if (typeof f.until === "number" && f.until > 0 && chatIds.has(chatId)) snoozes.set(chatId, f.until);
    } else if (row.id.startsWith(HIVE_PREFIX)) {
      // Not checked against the chats here: a bug's session may live on a paired computer.
      // The workspace lists the bugs whose session it knows (`buildWorkspace`).
      const bug = cached(row, (fields) => parseHiveRow(row.id.slice(HIVE_PREFIX.length), fields as Record<string, unknown>));
      if (bug) hive.push(bug);
    } else if (row.id.startsWith(HIVE_THREAD_PREFIX)) {
      // H13. Not checked here either: the view decides which conversations are live.
      const thread = cached(row, (fields) => parseHiveThreadRow(row.id.slice(HIVE_THREAD_PREFIX.length), fields as Record<string, unknown>));
      if (thread) hiveThreads.push(thread);
    } else if (row.id.startsWith(OUTCOME_PREFIX)) {
      const outcome = cached(row, (fields) => parseOutcome(row.id.slice(OUTCOME_PREFIX.length), fields));
      if (outcome) hiveOutcomes.push(outcome);
    } else if (row.id.startsWith(OWN_TEMPLATE_PREFIX)) {
      const template = cached(row, (fields) => parseOwnTemplate(row.id.slice(OWN_TEMPLATE_PREFIX.length), fields as Record<string, unknown>));
      if (template) hiveTemplates.push(template);
    } else if (row.id.startsWith(SANDBOX_ROW_PREFIX)) {
      // `buildWorkspace` puts a record on its session; one whose session this view lacks shows nowhere.
      const chatId = row.id.slice(SANDBOX_ROW_PREFIX.length);
      const record = cached(row, (fields) => parseSessionSandbox(chatId, fields));
      if (record) sandboxes.push(record);
    } else if (row.id.startsWith("pr:")) {
      const link = cached(row, parsePullRequestLink);
      if (link && chatIds.has(link.chatId)) pullRequests.push(link);
    }
  }

  // A session that is a bug itself is no conversation, whatever its row says (the row is for
  // life; registry/hive_thread.rs `hive_threads`).
  const bugIds = new Set(hive.map((b) => b.sessionId));
  const conversations = hiveThreads.filter((t) => !bugIds.has(t.sessionId));

  const pinnedIds = replica
    .list("sidebarPins")
    .filter((r) => validOrderKey(r.fields.orderKey) && sidebarLocation(replica, r.id) === "pinned")
    .sort((a, b) => cmp(a.fields.orderKey as string, b.fields.orderKey as string) || cmp(a.id, b.id))
    .map((r) => r.id);

  const sectionRows = replica.list("sidebarSections").filter((r) => r.fields.deleted !== true && typeof r.fields.name === "string" && r.id !== "pinned");
  const keyed = sectionRows.filter((r) => validOrderKey(r.fields.orderKey)).sort((a, b) => cmp(a.fields.orderKey as string, b.fields.orderKey as string) || cmp(a.id, b.id));
  const unkeyed = sectionRows
    .filter((r) => !validOrderKey(r.fields.orderKey))
    .sort((a, b) => cmp(String(a.fields.createdAt ?? ""), String(b.fields.createdAt ?? "")) || cmp(a.id, b.id));
  const members = new Map<string, { id: string; key?: string }[]>();
  if (sectionRows.length > 0) {
    for (const row of replica.list("sidebarLocations")) {
      const location = sidebarLocation(replica, row.id);
      if (location === "" || location === "pinned") continue;
      const orderClock = row.clocks.orderKey;
      const locClock = row.clocks.location;
      const key = validOrderKey(row.fields.orderKey) && orderClock !== undefined && locClock !== undefined && orderClock >= locClock ? row.fields.orderKey : undefined;
      const list = members.get(location);
      if (list) list.push({ id: row.id, key });
      else members.set(location, [{ id: row.id, key }]);
    }
  }
  const sections: SidebarSectionRow[] = [...keyed, ...unkeyed].map((row) => {
    const list = members.get(row.id) ?? [];
    const withKey = list.filter((m) => m.key !== undefined).sort((a, b) => cmp(a.key as string, b.key as string) || cmp(a.id, b.id));
    const without = list.filter((m) => m.key === undefined).sort((a, b) => cmp(a.id, b.id));
    return { id: row.id, name: row.fields.name as string, collapsed: row.fields.collapsed === true, chatIds: [...withKey, ...without].map((m) => m.id) };
  });

  return {
    devices: parseKind(replica, "devices", parseDevice),
    spaces: parseKind(replica, "spaces", parseSpace),
    chats,
    sessions: parseKind(replica, "sessions", parseSession),
    snoozes,
    pullRequests,
    preferences,
    pinnedIds,
    sections,
    hive,
    hiveThreads: conversations,
    hiveOutcomes,
    hiveTemplates,
    sandboxes,
  };
}

// ───────────────────────────── the home engine's view ─────────────────────────────

/**
 * The latest `WatchDevices` / `WatchSpaces` / `WatchChats` / `WatchSessions` items of the
 * home engine, parsed. An element whose JSON did not change keeps its parsed identity.
 */
export class EngineView {
  devices: Device[] | undefined;
  spaces: Space[] | undefined;
  chats: Chat[] | undefined;
  sessions: Session[] | undefined;
  private caches = { devices: new Map<string, unknown>(), spaces: new Map<string, unknown>(), chats: new Map<string, unknown>(), sessions: new Map<string, unknown>() };

  set(kind: "devices" | "spaces" | "chats" | "sessions", item: unknown): void {
    const parse = { devices: parseDevice, spaces: parseSpace, chats: parseChat, sessions: parseSession }[kind] as (raw: unknown) => unknown;
    const before = this.caches[kind];
    const after = new Map<string, unknown>();
    const out: unknown[] = [];
    for (const raw of Array.isArray(item) ? item : []) {
      const json = JSON.stringify(raw);
      const value = before.has(json) ? before.get(json) : parse(raw);
      after.set(json, value);
      if (value !== undefined) out.push(value);
    }
    this.caches[kind] = after;
    (this as unknown as Record<string, unknown>)[kind] = out;
  }

  clear(): void {
    this.devices = this.spaces = this.chats = this.sessions = undefined;
    for (const cache of Object.values(this.caches)) cache.clear();
  }

  get loaded(): boolean {
    return this.chats !== undefined && this.devices !== undefined;
  }
}

/** `base` plus the `extra` entities whose id it lacks and the registry has not deleted. */
export function mergeLacking<T>(base: readonly T[], extra: readonly T[] | undefined, idOf: (value: T) => string, deleted: (id: string) => boolean): T[] {
  if (!extra || extra.length === 0) return base as T[];
  const have = new Set(base.map(idOf));
  const out = [...base];
  for (const value of extra) {
    const id = idOf(value);
    if (have.has(id) || deleted(id)) continue;
    have.add(id);
    out.push(value);
  }
  return out.length === base.length ? (base as T[]) : out;
}

/**
 * A computer the browser can dial over the account relay: an engine, not a phone, not a
 * Cloud machine (those are Direct Link hosts, reached through the home engine) and not a
 * row that stands for something reached through another device.
 */
export function dialable(device: Pick<Device, "id" | "platform" | "capabilities"> | undefined): boolean {
  if (!device) return false;
  if (!canHost(device) || isCloudDevice(device.id, device.platform)) return false;
  const caps = device.capabilities;
  return !caps.includes(CAP.directLinkHost) && !caps.includes(CAP.relayedDevice) && !caps.includes(CAP.cloudAccount) && !caps.includes(CAP.cloudSession);
}
