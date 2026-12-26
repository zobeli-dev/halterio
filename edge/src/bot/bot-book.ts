/**
 * The Halterio bot's block of `CloudAccount` (docs/design/halterio-bot.md
 * §11.3, §11.5): which computer takes the person's tasks, the task records,
 * the hand-over (a Cloud computer through `provider.exec`, a home computer
 * through a device-room frame and `GET /bot/tasks/pending`), the fall-back
 * to the Cloud computer, and a computer's events back to the thread.
 *
 * State is CloudAccount's SQLite (bot.ts `ensureBotTables`); the account
 * owns the alarm and the computers, and hands them over through `BotHost`,
 * as SandboxBook gets its host. A task comes from the linked person, so
 * starting the computer for one has no daily limit (an outside call has:
 * hooks.ts `HOOK_WAKES_PER_DAY`).
 */
import type { Env } from "../env";
import { AUTH_USER_HEADER } from "../env";
import type { ComputerRecord } from "../cloud/computers";
import { constantTimeEqual, sha256B64url } from "../cloud/crypto";
import { DELIVER_TIMEOUT_SECONDS, MAX_DELIVERY_ATTEMPTS, WAITING_RECHECK_MS, retryDelay } from "../cloud/hooks";
import { SandboxError, type SandboxProvider } from "../cloud/sandbox-provider";
import {
  HOME_FALLBACK_MS,
  MAX_LISTED_TASKS,
  MAX_TASKS_PER_HOUR,
  MAX_WAITING_TASKS,
  REPLY_TOKEN_TTL_MS,
  TASK_RETENTION_MS,
  botOn,
  buildTask,
  cutChars,
  ensureBotTables,
  newReplyToken,
  parseVerdict,
  readTaskDelivery,
  replyUrl,
  taskCommands,
  type BotEvent,
  type BotSource,
  type BotTask,
  type BotTaskView,
  type ReplyTarget,
  type TaskInput,
  type TaskState,
  type TaskVerdict
} from "./bot";
import type { BotOwner } from "./bot-index";
import { writeEvent, writeFailure } from "./replies";

export type BotResult<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly status: number; readonly error: string; readonly message: string };

const fail = <T>(status: number, error: string, message: string): BotResult<T> => ({ ok: false, status, error, message });

/** What the account lends the bot. */
export interface BotHost {
  readonly env: Env;
  sql(): SqlStorage;
  /** Stamp or check the account's identity (CloudAccount `bind`). */
  bind(owner: BotOwner): boolean;
  owner(): BotOwner | undefined;
  computers(): readonly ComputerRecord[];
  computer(id: string): ComputerRecord | undefined;
  /** Why a stopped computer can't be started for a task (its cloud provider),
   * or undefined. */
  wakeRefusal(c: ComputerRecord): Promise<string | undefined>;
  wake(c: ComputerRecord): Promise<void>;
  /** The cloud provider a computer runs at, with its owner's credential. */
  provider(c: ComputerRecord): SandboxProvider | undefined;
  /** An account device's name, when the directory lists it unrevoked. */
  deviceName(deviceId: string): Promise<string | undefined>;
  nextAt(): number | undefined;
  setNextAt(at: number | undefined): void;
  save(): Promise<void>;
}

const FINAL: ReadonlySet<string> = new Set(["finished", "failed"]);
/** States a task blocks its conversation's later tasks in. */
const BUSY = "('waiting', 'delivered', 'running')";

export const NO_CLOUD = "You have no Cloud computer to take tasks. Pick one of your computers in Halterio → Settings → Integrations.";
const NO_DEVICE = "The computer that takes your tasks isn't on your account any more. Pick another in Halterio → Settings → Integrations.";
const OFFLINE = "Your computer is offline, and you have no Cloud computer to take the task instead.";

interface TaskRow {
  id: string;
  source: BotSource;
  conversation: string;
  kind: "new" | "followUp";
  title: string;
  state: TaskState;
  target: string;
  created_at: number;
  updated_at: number;
  delivered_at: number | null;
  done_at: number | null;
  attempts: number;
  next_at: number | null;
  body: string | null;
  token_hash: string;
  token_expires_at: number;
  last_seq: number | null;
  chat_id: string | null;
  session_url: string | null;
  pull_request_url: string | null;
  outcome: string | null;
  reply: string;
  computer_name: string;
  thread_url: string | null;
}

/** Where a task goes: a Cloud computer, or an account device. */
type Resolved =
  | { readonly kind: "cloud"; readonly target: string; readonly computer: ComputerRecord; readonly name: string }
  | { readonly kind: "device"; readonly target: string; readonly deviceId: string; readonly name: string };

export interface BotSettingsView {
  /** `cloud`, or the account device id that takes tasks. */
  readonly target: string;
}

const view = (r: TaskRow): BotTaskView => {
  const [kind, id] = splitTarget(r.target);
  return {
    id: r.id,
    source: r.source,
    conversation: r.conversation,
    kind: r.kind,
    title: r.title,
    state: r.state,
    computer: kind === "cloud" ? "cloud" : id,
    ...(kind === "cloud" ? { computerId: id } : {}),
    createdAt: r.created_at,
    updatedAt: r.updated_at,
    ...(r.delivered_at === null ? {} : { deliveredAt: r.delivered_at }),
    ...(r.done_at === null ? {} : { doneAt: r.done_at }),
    ...(r.chat_id === null ? {} : { chatId: r.chat_id }),
    ...(r.session_url === null ? {} : { sessionUrl: r.session_url }),
    ...(r.pull_request_url === null ? {} : { pullRequestUrl: r.pull_request_url }),
    ...(r.outcome === null ? {} : { outcome: r.outcome }),
    ...(r.thread_url === null ? {} : { threadUrl: r.thread_url })
  };
};

const splitTarget = (target: string): ["cloud" | "device", string] => {
  const at = target.indexOf(":");
  return [target.slice(0, at) === "cloud" ? "cloud" : "device", target.slice(at + 1)];
};

export class BotBook {
  private ready = false;
  private pass?: Promise<void>;

  constructor(private readonly host: BotHost) {}

  private sql(): SqlStorage {
    const sql = this.host.sql();
    if (!this.ready) {
      ensureBotTables(sql);
      this.ready = true;
    }
    return sql;
  }

  private row(id: string): TaskRow | undefined {
    return [...this.sql().exec("SELECT * FROM bot_tasks WHERE id = ?", id)][0] as unknown as TaskRow | undefined;
  }

  /** Whether any task waits to be handed over (a computer's `ready` brings
   * the alarm forward then). */
  waiting(): boolean {
    return [...this.sql().exec("SELECT 1 FROM bot_tasks WHERE state = 'waiting' LIMIT 1")].length > 0;
  }

  // ── settings ────────────────────────────────────────────────────────────

  private target(): string {
    const row = [...this.sql().exec("SELECT target FROM bot_settings WHERE id = 1")][0];
    return (row?.target as string | undefined) ?? "cloud";
  }

  settings(owner: BotOwner): BotResult<BotSettingsView> {
    if (!this.host.bind(owner)) return fail(403, "forbidden", "Not your account.");
    return { ok: true, value: { target: this.target() } };
  }

  /** `cloud`, or an account device id (the route checked it's one of the
   * person's computers). */
  async setTarget(owner: BotOwner, target: string): Promise<BotResult<BotSettingsView>> {
    if (!this.host.bind(owner)) return fail(403, "forbidden", "Not your account.");
    this.sql().exec(
      "INSERT INTO bot_settings (id, target, updated_at) VALUES (1, ?, ?) ON CONFLICT (id) DO UPDATE SET target = excluded.target, updated_at = excluded.updated_at",
      target,
      Date.now()
    );
    await this.host.save();
    return { ok: true, value: { target } };
  }

  // ── where a task goes ───────────────────────────────────────────────────

  /** The Cloud computer that takes tasks: the oldest running one, else the
   * oldest that can be started. */
  private cloudComputer(): ComputerRecord | undefined {
    const usable = [...this.host.computers()].filter((c) => c.state !== "deleting" && c.state !== "error").sort((a, b) => a.createdAt - b.createdAt);
    return usable.find((c) => c.state === "ready") ?? usable[0];
  }

  private async resolve(conversation: string): Promise<BotResult<Resolved>> {
    const mapped = [...this.sql().exec("SELECT target FROM bot_conversations WHERE conversation = ?", conversation)][0]?.target as string | undefined;
    if (mapped) {
      const [kind, id] = splitTarget(mapped);
      if (kind === "cloud") {
        const c = this.host.computer(id);
        if (c && c.state !== "deleting") return { ok: true, value: { kind: "cloud", target: mapped, computer: c, name: "your Cloud computer" } };
      } else {
        const name = await this.host.deviceName(id);
        if (name) return { ok: true, value: { kind: "device", target: mapped, deviceId: id, name } };
      }
    }
    const target = this.target();
    if (target === "cloud") {
      const c = this.cloudComputer();
      if (!c) return fail(409, "no_cloud_computer", NO_CLOUD);
      return { ok: true, value: { kind: "cloud", target: `cloud:${c.id}`, computer: c, name: "your Cloud computer" } };
    }
    const name = await this.host.deviceName(target);
    if (!name) return fail(409, "no_device", NO_DEVICE);
    return { ok: true, value: { kind: "device", target: `device:${target}`, deviceId: target, name } };
  }

  /** Why a Cloud computer can't take a task now, or undefined. */
  private async cloudRefusal(c: ComputerRecord): Promise<string | undefined> {
    if (c.state === "error" || c.state === "deleting") return "Your Cloud computer isn't running.";
    if (c.state === "stopped") return this.host.wakeRefusal(c);
    return undefined;
  }

  /** The first words in the thread (Linear's `thought` within 10 s), or why
   * the task can't be taken. Changes nothing. */
  async prepare(owner: BotOwner, conversation: string): Promise<BotResult<{ label: string }>> {
    if (!this.host.bind(owner)) return fail(403, "forbidden", "Not your account.");
    const where = await this.resolve(conversation);
    if (!where.ok) return where;
    if (where.value.kind === "device") return { ok: true, value: { label: `Sending it to ${where.value.name}…` } };
    const c = where.value.computer;
    const why = await this.cloudRefusal(c);
    if (why) return fail(409, "cant_start", why);
    const label =
      c.state === "ready" ? "Sending it to your Cloud computer…" : c.state === "stopped" ? "Starting your Cloud computer…" : "Waiting for your Cloud computer to start…";
    return { ok: true, value: { label } };
  }

  // ── intake ──────────────────────────────────────────────────────────────

  /** Keep a task until its computer takes it. `taskId` is already bound to
   * this account in BotIndex. */
  async intake(
    owner: BotOwner,
    taskId: string,
    input: TaskInput,
    edgeUrl: string,
    now = Date.now()
  ): Promise<BotResult<{ taskId: string; kind: "new" | "followUp" }>> {
    if (!this.host.bind(owner)) return fail(403, "forbidden", "Not your account.");
    const sql = this.sql();
    this.prune(now);
    if ([...sql.exec("SELECT 1 FROM bot_tasks WHERE id = ?", taskId)].length > 0) return { ok: true, value: { taskId, kind: input.kind } };
    const waiting = [...sql.exec("SELECT COUNT(*) AS n FROM bot_tasks WHERE state = 'waiting'")][0]?.n as number;
    if (waiting >= MAX_WAITING_TASKS) return fail(429, "too_many", `Too many tasks are waiting for your computer (at most ${MAX_WAITING_TASKS}). Try again later.`);
    const lastHour = [...sql.exec("SELECT COUNT(*) AS n FROM bot_tasks WHERE created_at > ?", now - 3_600_000)][0]?.n as number;
    if (lastHour >= MAX_TASKS_PER_HOUR) return fail(429, "rate_limited", `You've sent ${MAX_TASKS_PER_HOUR} tasks in the last hour. Try again later.`);
    const where = await this.resolve(input.conversation);
    if (!where.ok) return where;
    if (where.value.kind === "cloud") {
      const why = await this.cloudRefusal(where.value.computer);
      if (why) return fail(409, "cant_start", why);
    }
    const earlier = [...sql.exec("SELECT 1 FROM bot_tasks WHERE conversation = ? LIMIT 1", input.conversation)].length > 0;
    const kind = input.kind === "new" && earlier ? "followUp" : input.kind;
    const token = newReplyToken();
    const task: BotTask = buildTask(taskId, { ...input, kind }, { url: replyUrl(edgeUrl, taskId), token });
    sql.exec(
      `INSERT INTO bot_tasks (id, source, conversation, kind, title, state, target, created_at, updated_at, attempts, next_at, body,
         token_hash, token_expires_at, reply, computer_name, thread_url)
       VALUES (?, ?, ?, ?, ?, 'waiting', ?, ?, ?, 0, ?, ?, ?, ?, ?, ?, ?)`,
      taskId,
      input.source,
      input.conversation,
      kind,
      cutChars(input.title.trim() || "Task", 200),
      where.value.target,
      now,
      now,
      now,
      JSON.stringify(task),
      await sha256B64url(token),
      now + REPLY_TOKEN_TTL_MS,
      JSON.stringify(input.reply),
      where.value.name,
      input.links?.thread ?? null
    );
    if (where.value.kind === "cloud") {
      const c = where.value.computer;
      if (c.state === "stopped") await this.host.wake(c);
      this.soon(c.state === "ready" ? now : now + WAITING_RECHECK_MS);
    } else {
      await this.nudge(where.value.deviceId);
      this.soon(now + HOME_FALLBACK_MS);
    }
    await this.host.save();
    return { ok: true, value: { taskId, kind } };
  }

  private soon(at: number): void {
    const next = this.host.nextAt();
    this.host.setNextAt(next === undefined ? at : Math.min(next, at));
  }

  /** "Tasks are waiting": a `botTasks` frame to the device's engine, if it's
   * connected (device-room.ts). It fetches them with `GET /bot/tasks/pending`. */
  private async nudge(deviceId: string): Promise<void> {
    const owner = this.host.owner();
    const ns = this.host.env.DEVICE_ROOMS;
    if (!owner || !ns) return;
    try {
      await ns.get(ns.idFromName(`d2/${deviceId}`)).fetch("https://device/bot-tasks", { method: "POST", headers: { [AUTH_USER_HEADER]: owner.userId } });
    } catch (e) {
      console.warn("bot: device nudge failed", deviceId, String(e));
    }
  }

  // ── hand-over ───────────────────────────────────────────────────────────

  /** An earlier task of the same conversation still works (one running task
   * per conversation; a question it asked doesn't block: the follow-up is
   * the answer). */
  private blocked(r: TaskRow, now: number): boolean {
    return (
      [
        ...this.sql().exec(
          `SELECT 1 FROM bot_tasks WHERE conversation = ? AND id != ? AND state IN ${BUSY} AND token_expires_at > ?
             AND (created_at < ? OR (created_at = ? AND id < ?)) LIMIT 1`,
          r.conversation,
          r.id,
          now,
          r.created_at,
          r.created_at,
          r.id
        )
      ].length > 0
    );
  }

  /** A computer took the task: its text goes, its conversation is mapped to
   * that computer, and a question an earlier task asked is answered. */
  private taken(r: TaskRow, outcome: string, now: number): void {
    const sql = this.sql();
    sql.exec(
      `UPDATE bot_tasks SET state = CASE WHEN state = 'waiting' THEN 'delivered' ELSE state END, body = NULL,
         delivered_at = COALESCE(delivered_at, ?), next_at = NULL, outcome = COALESCE(outcome, ?), updated_at = ? WHERE id = ?`,
      now,
      outcome,
      now,
      r.id
    );
    sql.exec(
      `INSERT INTO bot_conversations (conversation, target, created_at, updated_at) VALUES (?, ?, ?, ?)
       ON CONFLICT (conversation) DO UPDATE SET target = excluded.target, updated_at = excluded.updated_at`,
      r.conversation,
      r.target,
      now,
      now
    );
    sql.exec(
      `UPDATE bot_tasks SET state = 'finished', outcome = 'Continued in a follow-up', done_at = ?, updated_at = ?
       WHERE conversation = ? AND id != ? AND state = 'asking' AND created_at <= ?`,
      now,
      now,
      r.conversation,
      r.id,
      r.created_at
    );
  }

  /** Close a task as failed; say so in its thread when `say`. */
  private async failTask(r: TaskRow, outcome: string, now: number, say: boolean): Promise<void> {
    this.sql().exec(
      `UPDATE bot_tasks SET state = 'failed', outcome = ?, body = NULL, next_at = NULL, done_at = ?, updated_at = ?
       WHERE id = ? AND state NOT IN ('finished', 'failed')`,
      cutChars(outcome, 300),
      now,
      now,
      r.id
    );
    if (!say) return;
    try {
      await writeFailure(this.host.env, JSON.parse(r.reply) as ReplyTarget, outcome);
    } catch (e) {
      console.warn("bot: couldn't write a failure in the thread", r.id, String(e));
    }
  }

  private async handOver(c: ComputerRecord, r: TaskRow): Promise<TaskVerdict> {
    const provider = this.host.provider(c);
    if (!provider || !c.sandboxId || !r.body) return { final: false, why: "no provider" };
    const commands = taskCommands(JSON.parse(r.body) as BotTask);
    try {
      for (const [i, command] of commands.entries()) {
        const result = await provider.exec(c.sandboxId, { command, timeoutSeconds: DELIVER_TIMEOUT_SECONDS });
        if (i === commands.length - 1) return readTaskDelivery(result);
        if (result.exitCode !== 0) return { final: false, why: `writing the task: exit ${result.exitCode ?? "?"}` };
      }
    } catch (e) {
      return { final: false, why: e instanceof SandboxError ? `${e.provider} ${e.providerCode}` : String(e) };
    }
    return { final: false, why: "no command" };
  }

  /** The alarm's part, one pass at a time (a hand-over awaits the computer). */
  async alarm(now: number): Promise<void> {
    while (this.pass) await this.pass;
    const pass = this.alarmPass(Math.max(now, Date.now())).finally(() => {
      this.pass = undefined;
    });
    this.pass = pass;
    await pass;
  }

  private async alarmPass(now: number): Promise<void> {
    const sql = this.sql();
    this.prune(now);
    const waiting = () => [...sql.exec("SELECT * FROM bot_tasks WHERE state = 'waiting' ORDER BY created_at, id")] as unknown as TaskRow[];
    if (!botOn(this.host.env)) {
      // Switched off: nothing more is handed over, no computer started.
      for (const r of waiting()) await this.failTask(r, "The Halterio bot was switched off", now, false);
      this.host.setNextAt(this.nextLook(now));
      return;
    }
    // A home computer that didn't take its task within the hour: the Cloud
    // computer takes it, if there is one.
    for (const r of waiting()) {
      if (!r.target.startsWith("device:") || now - r.created_at < HOME_FALLBACK_MS) continue;
      const c = this.cloudComputer();
      if (c) {
        sql.exec(
          "UPDATE bot_tasks SET target = ?, computer_name = ?, attempts = 0, next_at = ?, updated_at = ? WHERE id = ? AND state = 'waiting'",
          `cloud:${c.id}`,
          "your Cloud computer",
          now,
          now,
          r.id
        );
      } else {
        await this.failTask(r, OFFLINE, now, true);
      }
    }
    for (const r of waiting()) {
      if (!r.target.startsWith("cloud:") || (r.next_at ?? 0) > now) continue;
      const fresh = this.row(r.id);
      if (!fresh || fresh.state !== "waiting" || this.blocked(fresh, now)) continue;
      const c = this.host.computer(splitTarget(r.target)[1]);
      if (!c) {
        await this.failTask(r, "Your Cloud computer was deleted.", now, true);
        continue;
      }
      if (c.state === "stopped") {
        const why = await this.cloudRefusal(c);
        // That awaited: it may be starting already, or gone.
        if (this.host.computer(c.id) !== c || (c.state as ComputerRecord["state"]) !== "stopped") continue;
        if (why) await this.failTask(r, why, now, true);
        else await this.host.wake(c);
        continue;
      }
      if (c.state === "error" || c.state === "deleting") {
        await this.failTask(r, "Your Cloud computer isn't running.", now, true);
        continue;
      }
      if (c.state !== "ready") continue;
      const verdict = await this.handOver(c, fresh);
      const after = this.row(r.id);
      if (!after || after.state !== "waiting") continue;
      if (verdict.final) {
        if (verdict.taken) this.taken(after, verdict.outcome, Date.now());
        else await this.failTask(after, verdict.outcome, Date.now(), true);
        continue;
      }
      const attempts = after.attempts + 1;
      console.warn("bot: task hand-over failed", c.id, r.id, attempts, verdict.why);
      if (attempts >= MAX_DELIVERY_ATTEMPTS) {
        await this.failTask(after, "Couldn't reach Halterio on your Cloud computer.", Date.now(), true);
        continue;
      }
      sql.exec("UPDATE bot_tasks SET attempts = ?, next_at = ? WHERE id = ? AND state = 'waiting'", attempts, Date.now() + retryDelay(attempts), r.id);
    }
    this.host.setNextAt(this.nextLook(Date.now()));
  }

  /** When the alarm next looks: a running Cloud computer's tasks when due,
   * blocked ones and those waiting for a computer after a while, home tasks
   * at their fall-back, and the oldest record when it's to be forgotten. */
  private nextLook(now: number): number | undefined {
    let next: number | undefined;
    const at = (t: number) => {
      next = next === undefined ? t : Math.min(next, t);
    };
    for (const r of [...this.sql().exec("SELECT * FROM bot_tasks WHERE state = 'waiting'")] as unknown as TaskRow[]) {
      if (r.target.startsWith("device:")) {
        at(r.created_at + HOME_FALLBACK_MS);
        continue;
      }
      const c = this.host.computer(splitTarget(r.target)[1]);
      at(c?.state === "ready" && !this.blocked(r, now) ? Math.max(r.next_at ?? now, now) : now + WAITING_RECHECK_MS);
    }
    const oldest = [...this.sql().exec("SELECT MIN(updated_at) AS t FROM bot_tasks WHERE state != 'waiting'")][0]?.t;
    if (typeof oldest === "number") at(Math.max(oldest + TASK_RETENTION_MS, now + 60_000));
    return next;
  }

  /** Forget records past the retention (a task's text went when it was
   * taken; one never taken is closed by its fall-back or retries first). */
  private prune(now: number): void {
    const sql = this.sql();
    sql.exec("DELETE FROM bot_tasks WHERE state != 'waiting' AND updated_at < ?", now - TASK_RETENTION_MS);
    sql.exec("DELETE FROM bot_conversations WHERE updated_at < ?", now - TASK_RETENTION_MS);
  }

  // ── a home computer's side ──────────────────────────────────────────────

  /** `GET /bot/tasks/pending?device=`: the tasks waiting for that computer
   * (with their reply tokens), in order; the next of a conversation only
   * once the one before it is done. */
  pending(owner: BotOwner, deviceId: string, now = Date.now()): BotResult<{ tasks: BotTask[] }> {
    if (!this.host.bind(owner)) return fail(403, "forbidden", "Not your account.");
    const rows = [
      ...this.sql().exec("SELECT * FROM bot_tasks WHERE state = 'waiting' AND target = ? ORDER BY created_at, id", `device:${deviceId}`)
    ] as unknown as TaskRow[];
    const tasks = rows.filter((r) => r.body !== null && !this.blocked(r, now)).map((r) => JSON.parse(r.body!) as BotTask);
    return { ok: true, value: { tasks } };
  }

  private async tokenMatches(r: TaskRow, token: string): Promise<boolean> {
    return constantTimeEqual(await sha256B64url(token), r.token_hash);
  }

  /** `POST /bot/tasks/{id}/ack`: a home computer's verdict. `token`: the
   * task's reply token, or undefined when the account's own bearer vouched
   * for the caller (the route checked it's this account). */
  async ack(taskId: string, token: string | undefined, verdict: string, now = Date.now()): Promise<BotResult<{ state: TaskState }>> {
    const r = this.row(taskId);
    if (!r) return fail(404, "not_found", "No such task.");
    if (token !== undefined && !(await this.tokenMatches(r, token))) return fail(401, "bad_token", "That token isn't this task's.");
    if (r.state !== "waiting") return { ok: true, value: { state: r.state } };
    if (!r.target.startsWith("device:")) return fail(409, "not_yours", "This task went to a Cloud computer.");
    const parsed = parseVerdict(verdict);
    if (!parsed || !parsed.final) return fail(400, "bad_verdict", "Answer Accepted, Already received or Refused: <why>.");
    const fresh = this.row(taskId);
    if (!fresh || fresh.state !== "waiting") return { ok: true, value: { state: fresh?.state ?? r.state } };
    if (parsed.taken) this.taken(fresh, parsed.outcome, now);
    else await this.failTask(fresh, parsed.outcome, now, true);
    this.soon(now);
    await this.host.save();
    return { ok: true, value: { state: this.row(taskId)?.state ?? "failed" } };
  }

  // ── events back ─────────────────────────────────────────────────────────

  /** `POST /bot/tasks/{id}/events`: write the event in the thread, then
   * record it. A `seq` already handled is answered as a duplicate. */
  async event(taskId: string, token: string, event: BotEvent, now = Date.now()): Promise<BotResult<{ duplicate: boolean }>> {
    const r = this.row(taskId);
    if (!r || !(await this.tokenMatches(r, token))) return fail(401, "bad_token", "That token isn't this task's.");
    if (r.last_seq !== null && event.seq <= r.last_seq) return { ok: true, value: { duplicate: true } };
    if (FINAL.has(r.state) || now >= r.token_expires_at) return fail(401, "token_expired", "This task is over; its token no longer works.");
    // A computer may report before its verdict reached the edge.
    if (r.state === "waiting") this.taken(r, "Accepted", now);
    const merged: BotEvent = {
      ...event,
      ...(event.sessionUrl ?? r.session_url ? { sessionUrl: event.sessionUrl ?? r.session_url! } : {}),
      ...(event.pullRequestUrl ?? r.pull_request_url ? { pullRequestUrl: event.pullRequestUrl ?? r.pull_request_url! } : {})
    };
    const linksChanged =
      (event.sessionUrl !== undefined && event.sessionUrl !== r.session_url) ||
      (event.pullRequestUrl !== undefined && event.pullRequestUrl !== r.pull_request_url);
    const written = await writeEvent(this.host.env, JSON.parse(r.reply) as ReplyTarget, merged, r.computer_name, linksChanged);
    if (!written.ok && written.retry) return fail(502, "thread_unavailable", "Couldn't write in the thread; try again.");
    const after = this.row(taskId);
    if (!after) return fail(404, "not_found", "No such task.");
    if (after.last_seq !== null && event.seq <= after.last_seq) return { ok: true, value: { duplicate: true } };
    const state: TaskState =
      event.type === "finished" ? "finished" : event.type === "failed" ? "failed" : event.type === "question" ? "asking" : "running";
    const final = state === "finished" || state === "failed";
    this.sql().exec(
      `UPDATE bot_tasks SET last_seq = ?, state = ?, chat_id = COALESCE(?, chat_id), session_url = COALESCE(?, session_url),
         pull_request_url = COALESCE(?, pull_request_url), reply = ?, updated_at = ?,
         done_at = CASE WHEN ? THEN ? ELSE done_at END, outcome = CASE WHEN ? THEN ? ELSE outcome END
       WHERE id = ?`,
      event.seq,
      FINAL.has(after.state) ? after.state : state,
      event.chatId ?? null,
      event.sessionUrl ?? null,
      event.pullRequestUrl ?? null,
      JSON.stringify(written.reply),
      now,
      final ? 1 : 0,
      now,
      event.type === "failed" ? 1 : 0,
      cutChars(event.text ?? "Failed", 300),
      taskId
    );
    // A conversation's next task may go now.
    if (final || state === "asking") this.soon(now);
    await this.host.save();
    return { ok: true, value: { duplicate: false } };
  }

  // ── the apps' list ──────────────────────────────────────────────────────

  list(owner: BotOwner): BotResult<{ tasks: BotTaskView[] }> {
    if (!this.host.bind(owner)) return fail(403, "forbidden", "Not your account.");
    this.prune(Date.now());
    const rows = [...this.sql().exec("SELECT * FROM bot_tasks ORDER BY created_at DESC, id LIMIT ?", MAX_LISTED_TASKS)] as unknown as TaskRow[];
    return { ok: true, value: { tasks: rows.map(view) } };
  }
}
