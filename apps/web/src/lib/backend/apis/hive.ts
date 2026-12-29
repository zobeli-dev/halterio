// The Hive's calls (docs/design/hive.md): make a bug, change it, take it out, and read its
// files for the Overview (src/ui/surfaces/overview). The bugs themselves come with the
// workspace (`WorkspaceSnapshot.hive`), from the registry's `hive:<chatId>` rows.
//
// The rows are this account's list, like the pins: `setHiveBug` and `removeHiveBug` go to
// the home engine, which writes them to the account's registry and never sends them on to
// the session's computer. A bug's files are on its host, so `HiveFiles` goes there.

import { createStore, type ReadableStore, type Store } from "../../store";
import type { HomeFile, HomeFiles, Species } from "../../model/hive";
import type { PutOff } from "../../model/hive-needs";
import type { HiveOutcome, OutcomeAction, OutcomeApproval } from "../../model/hive-outcome";
import type { OwnTemplateInput } from "../../model/hive-own-templates";
import type { TimersSnapshot } from "../../model/hive-schedule";
import type { ChatConfig } from "../../model/types";
import type { Loadable, NewSessionProgress, NewSessionResult, NewSessionTarget } from "../backend";

/** The phrases in "Couldn’t …". */
export const HIVE_ACTION = {
  create: "create the bug",
  name: "name the bug",
  add: "add it to the Hive",
  change: "change the Hive",
  remove: "take it out of the Hive",
  files: "read the bug’s files",
  /** file_edit.rs: "Couldn’t save the rules …", "Couldn’t read the rules …". */
  saveRules: "save the rules",
  readRules: "read the rules",
  /** schedule.rs: "Couldn’t read the timers on …", "Couldn’t turn the timer on/off …". */
  timers: "read the timers",
  timerOn: "turn the timer on",
  timerOff: "turn the timer off",
  /** H14 (user_error.rs, look_around.rs). */
  tidy: "change the notes tidy-up",
  lookAround: "add the look-around timer",
  /** H13 (user_error.rs). */
  conversation: "start the conversation",
  /** user_error.rs `sidebar_action` for each op, word for word. */
  pullRequestNews: "change pull request news",
  pause: "pause the bug",
  resume: "resume the bug",
  pauseHive: "pause the Hive",
  resumeHive: "resume the Hive",
  adopt: "move the session to the crew",
  release: "release the session from its crew",
  putOff: "put the line off",
  bringBack: "bring the line back",
  saveTemplate: "save the template",
  removeTemplate: "remove the template",
  /** H20. */
  outcome: "read the outcome",
  approveOutcome: "track the number",
  setGoal: "set the goal",
  addTurns: "add turns to this week",
  measureNow: "measure it now",
  endOutcome: "end the outcome",
} as const;

/** What a bug lists besides its session's own project. */
export interface BugRowInput {
  species: Species;
  /** Other projects (space ids); at most 32, cleaned by the backend. */
  spaceIds: readonly string[];
  /** GitHub repositories no project covers, `owner/name`; at most 32. */
  githubRepos: readonly string[];
  /**
   * What it is for (H6), cleaned by the backend (`cleanPurpose`). Undefined leaves the row's
   * as it is; "" clears it. The dialog decides (`purposeToSend`); a new bug sends it only when
   * it has one. An older engine ignores it.
   */
  purpose?: string;
  /**
   * The colour of its face (H18): one of `FACE_HUES`, or `OWN_HUE` for the species' own.
   * Undefined leaves the row's as it is. An older engine ignores it.
   */
  hue?: number;
}

export interface NewBugInput extends BugRowInput {
  /* `purpose` (BugRowInput): sent on the create's `setHiveBug` when not empty, and the kickoff says it (`kickoffPromptFor`). */
  /** Its name: the session's title. */
  name: string;
  /** Where its session starts (`planTarget`, src/ui/hive/logic.ts). Never a side chat. */
  target: NewSessionTarget;
  /**
   * The agent and model a new session would get now: its first turn, the greeting, runs on
   * them. Halterio sends the kickoff (`kickoffPrompt`) as that turn's message.
   */
  config: ChatConfig;
  /**
   * The template it starts from (H7, a `BUG_TEMPLATES` id, or H18, one of the person's own):
   * the create's `setHiveBug` carries it with `templateTz` (this browser's zone), and the
   * kickoff is `templateKickoff` or `ownKickoff`. An Edit never sends it; an older engine
   * ignores it.
   */
  template?: string;
  /** Mint it to show the bug before the call resolves. */
  chatId?: string;
  onProgress?: (event: NewSessionProgress) => void;
}

export interface HiveApi {
  /**
   * Make a bug, as the desktop's dialog does: an empty session where `target` says, named,
   * in the Hive, then its kickoff, so it greets first. Resolves when the kickoff was
   * accepted; rejects with nothing left behind.
   * RPC: `Mutate createChat` (as `createSession`), `Mutate renameChat` (the same engine),
   * `Mutate setHiveBug` (home), then `QueueCommand run` with the kickoff.
   */
  create(input: NewBugInput): Promise<NewSessionResult>;
  /** Put a session in the Hive, or change its face, other projects and purpose. RPC: `Mutate setHiveBug {chatId, species, spaceIds, githubRepos, purpose?, hue?}` (home). */
  set(chatId: string, row: BugRowInput): Promise<void>;
  /**
   * Whether news about its crew's pull requests wakes it (H4). Not optimistic: for a bug on a
   * paired host the engine tells that host first and fails the op when it can't, so the row
   * changes only when it took. RPC: `Mutate setHivePullRequestNews {chatId, on}` (home).
   */
  setPullRequestNews(chatId: string, on: boolean): Promise<void>;
  /** Pause a bug, or resume it (H11); not optimistic, as `setPullRequestNews`. RPC: `Mutate setHivePaused {chatId, paused}` (home). */
  setPaused(chatId: string, paused: boolean): Promise<void>;
  /**
   * "Pause the Hive" / "Resume the Hive": one op for each of `chatIds` whose state differs,
   * one after another. Rejects with the first failure (as "Couldn’t pause the Hive …") after
   * trying them all.
   */
  pauseAll(chatIds: readonly string[], paused: boolean): Promise<void>;
  /** Move a session into a bug's crew (H4); the engine says why it won't. RPC: `Mutate adoptIntoCrew {chatId, bugChatId}` (home). */
  adopt(chatId: string, bugChatId: string): Promise<void>;
  /** Out of the crew, back to the Sessions list (H4). RPC: `Mutate releaseFromCrew {chatId}` (home). */
  release(chatId: string): Promise<void>;
  /** Its session and crew stay as they are. RPC: `Mutate removeHiveBug {chatId}` (home). */
  remove(chatId: string): Promise<void>;
  /**
   * What is in the bug's home, kept fresh while subscribed (read again every few seconds).
   * `idle` while no engine can reach its host. An empty listing for a session whose host
   * has no home for it yet. RPC: `HiveFiles {chatId}` (the bug's host).
   */
  files(chatId: string): ReadableStore<Loadable<HomeFiles>>;
  /** One file, whole. RPC: `HiveFiles {chatId, file}` (the bug's host). */
  readFile(chatId: string, name: string): Promise<string>;
  /**
   * Save RULES.md or CREW.md as the person edited it (hive-edit.ts); refuses any other file
   * before calling. `base` is the text read when editing began: the host refuses with
   * `EDIT_CONFLICT` when the file changed since. Resolves with the file as now listed.
   * RPC: `WriteHiveFile {chatId, file, content, base}` (the bug's host, as `HiveFiles`).
   */
  writeFile(chatId: string, name: string, content: string, base: string): Promise<HomeFile>;
  /**
   * The automations on the bug's host (H8), read again every 30 s while subscribed; the
   * Schedule picks the bug's own (`timerRows`). `idle` while no engine reaches the host;
   * never asked while its computer isn't online (a stopped Cloud computer isn't woken by a
   * look). RPC: `ListAutomations {}` (the bug's host).
   */
  timers(chatId: string): ReadableStore<Loadable<TimersSnapshot>>;
  /**
   * Turn a timer on or off on the bug's host, waking a stopped Cloud computer (the switch
   * does something). The next read shows it. RPC: `SetAutomationEnabled {id, enabled,
   * wakeCloudComputer?}` (the bug's host).
   */
  setTimerEnabled(chatId: string, id: string, on: boolean): Promise<void>;
  /**
   * Tidy its notes at night, or stop (H14); not optimistic, as `setPullRequestNews`. RPC:
   * `Mutate setHiveTidyNotes {chatId, on}` (home; the engine tells the bug's host first).
   */
  setTidyNotes(chatId: string, on: boolean): Promise<void>;
  /**
   * "Look around on weekday mornings…" (H14): save `lookAroundAutomation` on the bug's host and
   * put it in the timers at once, so the item hides. Resolves with nothing when one already
   * looks around. RPC: `SaveAutomation {automation, confirmFullAccess: false,
   * wakeCloudComputer?}` (the bug's host).
   */
  addLookAround(chatId: string): Promise<void>;
  /**
   * "New conversation" (H13): an empty top-level session in the bug's place, with its agent,
   * made one of its conversations; nothing is sent. Resolves with its id; on a refusal the
   * session is deleted again. RPC: `Mutate createChat {chatId, spaceId | deviceId, cwd?,
   * config?}`, then `Mutate setHiveThread {chatId, bugChatId, targetDeviceId}` (home); on
   * failure `Mutate deleteChat`.
   */
  newConversation(bugChatId: string): Promise<string>;
  /**
   * Put off one of its "Needs you" lines, let it go or bring it back (H19); shown at once.
   * `item` is the line as the row lists it. RPC: `Mutate snoozeHiveNeed {chatId, item,
   * untilMs? | restore?}` (home).
   */
  putOff(chatId: string, item: string, how: PutOff): Promise<void>;
  /** Keep a template of the person's own (H18), in place of the one with its id. RPC: `Mutate saveHiveTemplate {id, name, description, purpose, rules, crew}` (home). */
  saveTemplate(template: OwnTemplateInput): Promise<void>;
  /** Bugs made from it stay as they are. RPC: `Mutate removeHiveTemplate {id}` (home). */
  removeTemplate(id: string): Promise<void>;
  /**
   * The bug's outcome as its host answers it, read again every 30 s while subscribed: for a
   * host whose rows this account doesn't have (paired over Direct Link). The others' are in
   * `WorkspaceSnapshot.hiveOutcomes`. `data.outcome` null: none. `idle` while the host
   * can't be reached or doesn't keep outcomes. RPC: `HiveOutcome {chatId, action: {kind:
   * "get"}}` (the bug's host).
   */
  outcome(chatId: string): ReadableStore<Loadable<{ outcome: HiveOutcome | null }>>;
  /** What the person decides about it: goal, turns, measure now, end. RPC: `HiveOutcome {chatId, action}` (the bug's host). */
  changeOutcome(chatId: string, action: OutcomeAction): Promise<void>;
  /**
   * "Track it": let the bug's host run `approval.command`, exactly as given. Rejects with
   * code `scope` when this browser isn't allowed to (it needs `admin` there). RPC:
   * `ApproveHiveOutcome {chatId, id, command, every, timeoutSecs}` (the bug's host).
   */
  approveOutcome(chatId: string, approval: OutcomeApproval): Promise<void>;
}

/** How old a listing may get while the Overview shows it (overview.rs `FILES_FRESH_FOR`). */
export const FILES_FRESH_MS = 4_000;

type Files = Loadable<HomeFiles>;

/**
 * A listing that reads itself while subscribed: now, then every `FILES_FRESH_MS` after the
 * last read ends. `read` resolves undefined when nothing can reach the host (the store
 * reads `idle`, or keeps what it had). A failed read keeps what was known.
 */
export function pollingFiles(
  read: () => Promise<HomeFiles | undefined>,
  toError: (cause: unknown) => import("../errors").BackendError,
  timers?: Timers,
): ReadableStore<Files> {
  return pollingStore(read, toError, timers, FILES_FRESH_MS);
}

type Timers = { setTimeout(fn: () => void, ms: number): unknown; clearTimeout(handle: unknown): void };

/** How old a bug's timers may get while its Overview shows them (schedule.rs `TIMERS_FRESH_FOR`). */
export const TIMERS_FRESH_MS = 30_000;

/**
 * `pollingFiles` for anything: read now, then every `everyMs` after the last read ends. An
 * older host (`outdated`) isn't asked again while subscribed: no use.
 */
export function pollingStore<T>(
  read: () => Promise<T | undefined>,
  toError: (cause: unknown) => import("../errors").BackendError,
  timers: Timers = {
    setTimeout: (fn, ms) => setTimeout(fn, ms),
    clearTimeout: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
  },
  everyMs: number = FILES_FRESH_MS,
): Store<Loadable<T>> {
  return createStore<Loadable<T>>({ status: "idle" }, {
    equals: (a, b) => a.status === b.status && a.error === b.error && JSON.stringify(a.data ?? null) === JSON.stringify(b.data ?? null),
    lingerMs: 5_000,
    onActive(store) {
      let live = true;
      let timer: unknown;
      const tick = async () => {
        const last = store.get().data;
        if (!last) store.set({ status: "loading" });
        try {
          const data = await read();
          if (!live) return;
          store.set(data ? { status: "ready", data } : last ? { status: "ready", data: last } : { status: "idle" });
        } catch (cause) {
          if (!live) return;
          const error = toError(cause);
          store.set({ status: "error", ...(last ? { data: last } : {}), error });
          if (error.code === "outdated") return;
        }
        if (live) timer = timers.setTimeout(() => void tick(), everyMs);
      };
      void tick();
      return () => {
        live = false;
        if (timer !== undefined) timers.clearTimeout(timer);
      };
    },
  });
}
