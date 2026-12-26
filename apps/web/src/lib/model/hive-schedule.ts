// A bug's timers (H8, docs/design/hive.md §6, "Schedule"): the automations on its host whose
// action messages the bug's session. Word for word with crates/proto/src/hive_schedule.rs
// (`timers`, `proposed`, `when_words`, `state_line`, `runs_on`, `empty_line`, `ask_line`,
// `ASK_PREFILL`) and crates/proto/src/automations.rs (`describe_trigger_in`, `headline`,
// `SkipReason::describe`), webhook triggers (H15) included. The snapshot is read loosely: a
// kind this build doesn't know is passed over, never thrown on.

/** What the composer is filled with when the person asks the bug to set a timer up itself. */
export const ASK_PREFILL = "Every weekday at 9, look over the crew and tell me what’s stuck.";

/** The quiet line of an empty Schedule block (with "Add…", which the web app hasn't). */
export const emptyLine = (name: string): string => `No timers. Add one, or ask ${name}: “Every weekday at 9, tell me what’s stuck.”`;

/** The line under the list for a bug whose timers can't be made from here. */
export const askLine = (name: string, computer: string): string => `Ask ${name} to set one up on ${computer}`;

/** webhook.rs `WEBHOOK_DESCRIPTION`. */
export const WEBHOOK_DESCRIPTION = "When its webhook is called";

type Json = Record<string, unknown>;

export interface TimerView {
  id: string;
  name: string;
  enabled: boolean;
  /** `action.kind`, `action.chat`, `action.prompt`. */
  actionKind: string;
  chat?: string;
  prompt: string;
  triggers: Json[];
  nextRunAt?: number;
  lastRun?: Json;
  error?: string;
  stoppedReason?: string;
  running: number;
}

export interface PendingTimer {
  id: string;
  name: string;
  actionKind: string;
  chat?: string;
}

export interface TimersSnapshot {
  automations: TimerView[];
  pending: PendingTimer[];
  /** The engine takes webhooks (H15). */
  webhooks: boolean;
}

const obj = (v: unknown): Json | undefined => (v && typeof v === "object" && !Array.isArray(v) ? (v as Json) : undefined);
const str = (v: unknown): string | undefined => (typeof v === "string" ? v : undefined);
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
const time = (v: unknown): number | undefined => {
  const t = typeof v === "string" ? Date.parse(v) : NaN;
  return Number.isFinite(t) ? t : undefined;
};

function automationOf(raw: unknown): Omit<TimerView, "nextRunAt" | "lastRun" | "error" | "stoppedReason" | "running"> | undefined {
  const a = obj(raw);
  const action = obj(a?.action);
  if (!a || !action) return undefined;
  const chat = str(action.chat)?.trim();
  return {
    id: str(a.id) ?? "",
    name: str(a.name) ?? "",
    enabled: a.enabled !== false,
    actionKind: str(action.kind) ?? "new_chat",
    ...(chat !== undefined ? { chat } : {}),
    prompt: str(action.prompt) ?? "",
    triggers: arr(a.triggers).flatMap((t) => (obj(t) ? [t as Json] : [])),
  };
}

/** `ListAutomations`'s answer, as far as the Schedule reads it. */
export function parseTimersSnapshot(value: unknown): TimersSnapshot {
  const s = obj(value) ?? {};
  const automations: TimerView[] = [];
  for (const raw of arr(s.automations)) {
    const v = obj(raw);
    const a = automationOf(v?.automation);
    if (!v || !a) continue;
    const next = time(v.nextRunAt);
    const last = obj(v.lastRun);
    const error = str(v.error);
    const stopped = str(obj(v.stopped)?.reason);
    automations.push({ ...a, ...(next !== undefined ? { nextRunAt: next } : {}), ...(last ? { lastRun: last } : {}), ...(error !== undefined ? { error } : {}), ...(stopped !== undefined ? { stoppedReason: stopped } : {}), running: typeof v.running === "number" ? v.running : 0 });
  }
  const pending: PendingTimer[] = [];
  for (const raw of arr(s.pending)) {
    const c = obj(raw);
    const a = automationOf(c?.proposed);
    if (!c || !a) continue;
    pending.push({ id: str(c.id) ?? "", name: a.name, actionKind: a.actionKind, ...(a.chat !== undefined ? { chat: a.chat } : {}) });
  }
  return { automations, pending, webhooks: s.webhooks === true };
}

/** Whether an automation messages `chatId` (`messages`). */
const messages = (a: { actionKind: string; chat?: string }, chatId: string): boolean => a.actionKind === "message_chat" && a.chat === chatId;

/** The bug's timers: the ones on first, then the next to run (none last), then by name (`timers`). */
export function timersOf(snapshot: TimersSnapshot, chatId: string): TimerView[] {
  const cmp = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  return snapshot.automations
    .filter((a) => messages(a, chatId))
    .sort(
      (a, b) =>
        Number(b.enabled) - Number(a.enabled) ||
        (a.nextRunAt !== undefined && b.nextRunAt !== undefined ? a.nextRunAt - b.nextRunAt : a.nextRunAt !== undefined ? -1 : b.nextRunAt !== undefined ? 1 : 0) ||
        cmp(a.name, b.name) ||
        cmp(a.id, b.id),
    );
}

/** Changes an agent proposed that would make a timer for the bug (`proposed`). */
export const proposedFor = (snapshot: TimersSnapshot, chatId: string): PendingTimer[] => snapshot.pending.filter((p) => messages(p, chatId));

// ───────────────────────────── plain words ─────────────────────────────

const DAY: Record<string, string> = { mon: "Mon", tue: "Tue", wed: "Wed", thu: "Thu", fri: "Fri", sat: "Sat", sun: "Sun" };
const OUTCOME: Record<string, string> = { done: "Done", blocked: "Needs you", failed: "Failed", no_action: "Nothing to do", unknown: "No report" };
const PR_EVENT: Record<string, string> = {
  opened: "opened",
  pushed: "pushed",
  merged: "merged",
  label_added: "labeled",
  review_requested: "review requested",
  review_submitted: "reviewed",
  review_comment: "review comment",
  ci_failed: "CI failed",
  ci_passed: "CI passed",
  comment_command: "command comment",
};
const capitalize = (t: string) => t.charAt(0).toUpperCase() + t.slice(1);
const pad2 = (n: number) => String(n).padStart(2, "0");

function describeSchedule(s: Json): string {
  const preset = str(s.preset) ?? "";
  const at = str(s.time) ?? "09:00";
  const tz = str(s.tz) ?? "UTC";
  const zone = tz === "UTC" || tz === "" ? "" : ` (${tz})`;
  if (preset === "once") {
    const when = time(s.at);
    if (when === undefined) return "Once";
    const d = new Date(when);
    return `Once at ${d.getUTCFullYear()}-${pad2(d.getUTCMonth() + 1)}-${pad2(d.getUTCDate())} ${pad2(d.getUTCHours())}:${pad2(d.getUTCMinutes())} UTC`;
  }
  const text =
    preset === "hourly"
      ? `Hourly at :${pad2(typeof s.minute === "number" ? s.minute : 0)}`
      : preset === "daily"
        ? `Daily at ${at}`
        : preset === "weekdays"
          ? `Weekdays at ${at}`
          : preset === "weekly"
            ? `${arr(s.days)
                .map((d) => DAY[String(d)] ?? String(d))
                .join(", ")} at ${at}`
            : preset === "monthly"
              ? `Monthly on day ${typeof s.dayOfMonth === "number" ? s.dayOfMonth : 1} at ${at}`
              : preset === "cron"
                ? `Cron ${str(s.cron) ?? ""}`
                : "On a schedule";
  return `${text}${zone}`;
}

/**
 * A trigger in plain words (`describe_trigger_in`). `nameOf` names an automation a chain
 * trigger follows. Undefined for "Run now" and for a kind this build doesn't know.
 */
export function describeTrigger(t: Json, nameOf: (id: string) => string | undefined): string | undefined {
  // H15: a webhook rides on a Run now trigger (wire.rs); check it before the kind.
  if (obj(t.webhook) || t.kind === "webhook") return WEBHOOK_DESCRIPTION;
  switch (t.kind) {
    case "manual":
      return undefined;
    case "schedule":
      return describeSchedule(t);
    case "automation": {
      const id = (str(t.automationId) ?? "").trim();
      const upstream = id === "" ? "another automation" : nameOf(id) !== undefined ? `“${nameOf(id)}”` : "a deleted automation";
      const outcomes = t.outcomes === undefined ? ["done"] : arr(t.outcomes).map(String);
      return outcomes.length === 1 && outcomes[0] === "done" ? `After ${upstream} is done` : `After ${upstream} finishes: ${outcomes.map((o) => (OUTCOME[o] ?? o).toLowerCase()).join(" or ")}`;
    }
    case "git": {
      const events = arr(t.events).map(String);
      const branches = arr(t.branches).map(String);
      const tags = arr(t.tags).map(String);
      const parts: string[] = [];
      if (events.includes("branch_updated")) parts.push(branches.length === 0 ? "a branch is updated" : `${branches.join(", ")} is updated`);
      if (events.includes("tag_created")) parts.push(tags.length === 0 ? "a tag is created" : `a ${tags.join(", ")} tag is created`);
      return `When ${parts.join(" or ")}`;
    }
    case "linear": {
      let text = "Linear issue created";
      if (str(t.team)) text += ` in ${str(t.team)}`;
      if (str(t.project)) text += ` in ${str(t.project)}`;
      const labels = arr(t.labels).map(String);
      if (labels.length > 0) text += ` labeled ${labels.join(", ")}`;
      return text;
    }
    case "folder": {
      let text = `When a file lands in ${str(t.path) ?? ""}`;
      if (t.recursive === true) text += " or a subfolder";
      const pattern = str(t.pattern)?.trim();
      if (pattern) text += ` named ${pattern}`;
      return text;
    }
    case "pr": {
      const events = arr(t.events).map((e) => PR_EVENT[String(e)] ?? String(e));
      const mine = arr(t.filters).some((f) => {
        const o = obj(f);
        return o?.field === "author" && o.op === "equals" && o.value === "@me";
      });
      return `${capitalize(events.join(", "))} on ${mine ? "my " : ""}PRs`;
    }
    default:
      return undefined;
  }
}

/** When a timer fires: its triggers other than Run now, joined with " · "; "On demand" without any (`when_words`). */
export function whenWords(timer: Pick<TimerView, "triggers">, nameOf: (id: string) => string | undefined): string {
  const words = timer.triggers.flatMap((t) => {
    const w = describeTrigger(t, nameOf);
    return w !== undefined ? [w] : [];
  });
  return words.length === 0 ? "On demand" : words.join(" · ");
}

const SKIP: Record<string, string> = {
  missed: "missed (the device was asleep)",
  engine_offline: "missed (Halterio wasn’t running)",
  queue_full: "the queue was full",
  rate_limited: "hit the hourly run limit",
  previous_running: "the previous run was still going",
  quiet_hours: "quiet hours",
  missing_project: "the project is missing on this device",
  disabled: "the automation was turned off",
  paused: "the bug it messages is paused",
};
const STATUS: Record<string, string> = { queued: "Queued", skipped: "Skipped", running: "Running", awaitingInput: "Waiting for input", settled: "Finished", failed: "Failed", cancelled: "Cancelled", timedOut: "Timed out" };

/** A finished run's headline (`AutomationRun::headline`). */
export function runHeadline(run: Json): string {
  const status = str(run.status) ?? "";
  if (status === "skipped") {
    const reason = obj(run.skipReason);
    // A paused bug's skip is written as a preflight one with `paused: true`
    // (wire.rs, so a v0.8.0 app reads it).
    const code = reason?.paused === true ? "paused" : (str(reason?.code) ?? "");
    const detail = str(reason?.detail) ?? "";
    const words = code === "preflight" ? `preflight: ${detail}` : code === "preflight_error" ? `preflight failed: ${detail}` : (SKIP[code] ?? "");
    return `Skipped: ${words}`;
  }
  if (status === "settled") return OUTCOME[str(run.outcome) ?? ""] ?? "Finished";
  return STATUS[status] ?? "Finished";
}

export interface StateLine {
  text: string;
  danger: boolean;
}

/** A timer the engine stopped on an error, in the Hive's words (`stopped_by`): "Paused" is a bug's (H11). */
function stoppedBy(error: string): string {
  if (error.startsWith("Paused after ")) return `Stopped after ${error.slice("Paused after ".length)}`;
  // It waits for the person (DAN-120), and says so itself.
  if (error.startsWith("Needs your choice")) return error;
  if (error === "The chat this automation messages is archived or gone") return "Stopped: The session it messages is settled or gone";
  return `Stopped: ${error}`;
}

/** What the last finished run did (`last_words`): its outcome, or "skipped, <why>", which the engine names only when nothing ran since. */
function lastWords(run: Json | undefined): string | undefined {
  const status = str(run?.status) ?? "";
  if (run === undefined || ["queued", "running", "awaitingInput"].includes(status)) return undefined;
  if (status !== "skipped") return runHeadline(run).toLowerCase();
  const why = runHeadline(run).slice("Skipped: ".length).replace(/^preflight: /, "");
  return why === "" ? "skipped" : `skipped, ${why}`;
}

/** A paused bug's timer (`state_line_paused`, H11): "Skips while paused" where "Next …" would be. */
export function stateLinePaused(timer: Pick<TimerView, "error" | "enabled" | "stoppedReason" | "running" | "lastRun">, next: string | undefined): StateLine {
  if (timer.error !== undefined || !timer.enabled || timer.running > 0) return stateLine(timer, next);
  const last = lastWords(timer.lastRun);
  return { text: last !== undefined ? `Skips while paused · last: ${last}` : "Skips while paused", danger: false };
}

/** The timer's state (`state_line`); `next` is the next run in this browser's words. */
export function stateLine(timer: Pick<TimerView, "error" | "enabled" | "stoppedReason" | "running" | "lastRun">, next: string | undefined): StateLine {
  if (timer.error !== undefined) return { text: stoppedBy(timer.error), danger: true };
  if (!timer.enabled) return { text: timer.stoppedReason !== undefined ? `Stopped: ${timer.stoppedReason}` : "Off", danger: false };
  if (timer.running > 0) return { text: "Running now", danger: false };
  const last = lastWords(timer.lastRun);
  const text = next !== undefined ? (last !== undefined ? `Next ${next} · last: ${last}` : `Next ${next}`) : last !== undefined ? `Last: ${last}` : "No runs yet";
  return { text, danger: false };
}

/** The switch: on, and not paused or stopped (schedule.rs `engine_on`). */
export const timerOn = (t: Pick<TimerView, "enabled" | "error" | "stoppedReason">): boolean => t.enabled && t.error === undefined && t.stoppedReason === undefined;

const SHORT_DAY = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const SHORT_MONTH = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** When a run is, in this browser's zone (automations/mod.rs `when`): "today 09:00", "tomorrow 09:00", "Mon Nov 3, 09:00". */
export function nextWords(atMs: number, nowMs: number): string {
  const at = new Date(atMs);
  const now = new Date(nowMs);
  const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const hm = `${pad2(at.getHours())}:${pad2(at.getMinutes())}`;
  const today = day(now);
  const tomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).getTime();
  if (day(at) === today) return `today ${hm}`;
  if (day(at) === tomorrow) return `tomorrow ${hm}`;
  return `${SHORT_DAY[at.getDay()]} ${SHORT_MONTH[at.getMonth()]} ${at.getDate()}, ${hm}`;
}

// ───────────────────────────── look around (H14) ─────────────────────────────

/** How a look-around timer's message starts (upkeep.rs `LOOK_AROUND_MARK`). */
export const LOOK_AROUND_MARK = "[Look around]";
/** The bug menu's item (look_around.rs `LOOK_AROUND_LABEL`). */
export const LOOK_AROUND_LABEL = "Look around on weekday mornings…";

/** upkeep.rs `look_around_prompt`, word for word. */
export const lookAroundPrompt = (): string =>
  `${LOOK_AROUND_MARK} Start one crew session with \`create_chats\`, \`sandbox: "read-only"\` and no worktree, in your projects. Ask it to look at open pull requests, failing checks on the default branch and branches with no commits for 30 days, to change nothing, and to report at most three suggestions, each one line with why. When it reports, put its suggestions under New in your digest, a line each, and end your turn. Don’t start work on them until the person says so.`;

export const isLookAround = (prompt: string): boolean => prompt.trimStart().startsWith(LOOK_AROUND_MARK);

/** Whether one of the bug's timers already looks around (`has_look_around`). */
export const hasLookAround = (snapshot: TimersSnapshot, chatId: string): boolean => timersOf(snapshot, chatId).some((t) => isLookAround(t.prompt));

/**
 * The timer the item saves (upkeep.rs `look_around_automation` on `message_chat_draft`):
 * weekdays at 09:00 in `tz`, messaging the bug in its own session, skipped when no commit
 * moved, at most one run an hour, on (the click is the opt-in).
 */
export function lookAroundAutomation(name: string, chatId: string, projectId: string, harness: string, tz: string, nowIso: string): Record<string, unknown> {
  return {
    id: "",
    name: `${name}: look around`,
    enabled: true,
    projectId,
    triggers: [{ kind: "schedule", preset: "weekdays", time: "09:00", tz }],
    preflight: { kind: "no_new_commits" },
    action: { kind: "message_chat", chat: chatId, harness, prompt: lookAroundPrompt(), checkout: "local", autoApprove: true },
    policy: { maxConcurrent: 1, queueDepth: 5, maxRunsPerHour: 1, timeoutMinutes: 60 },
    memory: false,
    allowSelfReschedule: false,
    createdAt: nowIso,
    updatedAt: nowIso,
  };
}

/** The snapshot with `saved` in it, so the menu hides the item at once (look_around.rs). */
export function withSaved(snapshot: TimersSnapshot, saved: unknown): TimersSnapshot {
  const [view] = parseTimersSnapshot({ automations: [{ automation: saved }] }).automations;
  if (!view || snapshot.automations.some((a) => a.id === view.id && view.id !== "")) return snapshot;
  return { ...snapshot, automations: [...snapshot.automations, view] };
}

export interface TimerRow {
  id: string;
  name: string;
  when: string;
  line: StateLine;
  on: boolean;
}

/** The Schedule's rows from the bug's host's snapshot (schedule.rs `timer_rows`, the web app being on no computer); a `paused` bug's say they skip. */
export function timerRows(snapshot: TimersSnapshot, chatId: string, nowMs: number, paused = false): { rows: TimerRow[]; pending: { id: string; name: string }[] } {
  const nameOf = (id: string) => snapshot.automations.find((a) => a.id === id)?.name;
  const line = paused ? stateLinePaused : stateLine;
  const rows = timersOf(snapshot, chatId).map((t) => ({
    id: t.id,
    name: t.name,
    when: whenWords(t, nameOf),
    line: line(t, t.nextRunAt !== undefined ? nextWords(t.nextRunAt, nowMs) : undefined),
    on: timerOn(t),
  }));
  const pending = proposedFor(snapshot, chatId).map((p) => ({ id: p.id, name: p.name.trim() === "" ? "A new timer" : p.name }));
  return { rows, pending };
}
