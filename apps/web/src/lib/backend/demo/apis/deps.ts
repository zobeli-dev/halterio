// What a DemoBackend surface API is built from (./index.ts, backend.ts `SurfaceApis`).
// The demo's own clock, failure switches and rows, so an API's fixtures behave like the
// rest of the demo: `?demoSpeed=0` freezes them, `?demoConn=none` makes them reject with
// `noComputer`, `?demoFail=<kind>` makes them fail.

import type { ChangeRequestSummary, Chat, CheckoutDiff, Device, SessionMessageEntry, Space } from "../../../model/types";
import type { DevicePresence } from "../../../model/view";
import type { DemoGit } from "../git";
import type { DemoUse } from "../use";
import type { CloudApi, NewSessionInput, NewSessionResult } from "../../backend";
import type { HiveBug, HiveThread } from "../../../model/hive";
import type { HiveOutcome } from "../../../model/hive-outcome";
import type { OwnTemplate } from "../../../model/hive-own-templates";
import type { SessionSandbox } from "../../../model/cloud-sandbox";
import type { DemoSandboxWorld } from "../fixtures/sandboxes";

export interface DemoApiDeps {
  /** The demo's start time; fixtures date themselves from it. */
  t0: number;
  now(): number;
  /** Scripted delay, scaled by `?demoSpeed=`. Resolves false when the demo was disposed. At speed 0 it does not wait. */
  sleep(ms: number): Promise<boolean>;
  /** A one-shot reply after a short scripted latency (default 180 ms). */
  later<T>(value: T | (() => T), ms?: number): Promise<T>;
  /**
   * Throw what a real backend would: `noComputer` / `network` while `?demoConn=` says no
   * engine carries calls, or `rejected` with `detail` when `?demoFail=` lists `kind`.
   * Call it first in every method. Pick a new `kind` for your API and list it in the header
   * comment of your demo/apis/<name>.ts (apps/web/README.md points there).
   */
  check(action: string, kind?: string, detail?: string): void;
  /** Throw `deviceOffline` when the session's computer is not online. */
  checkHost(chatId: string, action: string): void;
  devices(): readonly Device[];
  spaces(): readonly Space[];
  chat(chatId: string): Chat | undefined;
  presence(deviceId: string): DevicePresence;
  /** Recompute `backend.workspace` after changing a row the sidebar shows. */
  rebuild(): void;
  /** Git in the demo's checkouts: what commits and discards leave behind, and History (../git.ts). */
  git: DemoGit;
  /** The session's working-tree diff, as `getDiff()` returns it now. */
  workingTree(chatId: string): CheckoutDiff;
  /** An agent is working in the session or waiting on it: the host refuses commits and discards. */
  agentActive(chatId: string): boolean;
  /** Link a pull request to the session (what a commit that opens one does). */
  linkPullRequest(chatId: string, summary: ChangeRequestSummary): void;
  /** The URL of the session's open pull request, if it has one. */
  pullRequestOf(chatId: string): string | undefined;
  /** `?demoFail=` lists `kind`: for a step that fails after others landed (a push after a commit). */
  failing(kind: string): boolean;
  /** The demo's Cloud computers, as `backend.cloud` plays them (start, stop, their states). */
  cloud: CloudApi;
  /** How the person's agents use Cloud, and what runs now (../use.ts). */
  use: DemoUse;
  /** A session's transcript as it stands (its fixture, plus what the demo played since). */
  entries(chatId: string): readonly SessionMessageEntry[];
  /** The Hive's rows; `set(chatId, null)` takes a bug out. Rebuilds. */
  hive: { list(): readonly HiveBug[]; set(chatId: string, bug: HiveBug | null): void };
  /** A bug's other conversations (H13); `set(chatId, null)` drops one. Rebuilds. */
  hiveThreads: { list(): readonly HiveThread[]; set(chatId: string, thread: HiveThread | null): void };
  /** The bugs' outcomes (H20), one a bug; `set(chatId, null)` ends one. Rebuilds. */
  hiveOutcomes: { get(chatId: string): HiveOutcome | undefined; set(chatId: string, outcome: HiveOutcome | null): void };
  /** The person's own templates (H18). Rebuilds. */
  hiveTemplates: { list(): readonly OwnTemplate[]; set(id: string, template: OwnTemplate | null): void };
  /** Sessions' sandbox records (fixtures/sandboxes.ts); `set(chatId, null)` drops one. Rebuilds. */
  sandboxes: { world: DemoSandboxWorld; get(chatId: string): SessionSandbox | undefined; list(): readonly SessionSandbox[]; set(chatId: string, record: SessionSandbox | null): void };
  /** `backend.createSession`, as the demo plays it. */
  createSession(input: NewSessionInput): Promise<NewSessionResult>;
  /** Move a session into a crew (`parent`, a bug) or out of one (undefined), as `adoptIntoCrew` and `releaseFromCrew` do on a host. Rebuilds. */
  setParent(chatId: string, parent: string | undefined): void;
  /** Add a session row, its transcript starting from `history`, and rebuild. */
  addChat(chat: Chat, history?: readonly SessionMessageEntry[]): void;
}
