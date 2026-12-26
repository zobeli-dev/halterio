/**
 * Outside calls to an automation's webhook (H15, the edge half: HB1 in
 * docs/design/halterio-bot.md). OFF unless `HOOKS_INTAKE` is `on`; with it
 * off every route here answers 404, as if it didn't exist.
 *
 *   POST /hooks/{hookId}    pre-bearer: anyone with the URL. The body (at
 *                           most 256 KiB) is kept until the computer has it.
 *
 * A hook id (`whk_` + 32 hex) is minted by the engine on the computer that
 * owns the automation. The person registers it with the edge for one of their
 * Cloud computers (hook-routes.ts); the edge then hands every call to that
 * computer by running the very command a person would run there:
 *
 *   halterio automations deliver <hookId> --body-file <file> --header '…'
 *
 * (`DeliverAutomationWebhook`, local only on the engine). A stopped computer
 * is started first, with the checks a person's own Start has. The edge never holds the signing key: the signature headers travel
 * with the body, byte for byte, and the engine checks them. The body goes in
 * as base64 written to a private temporary file, so no byte of it is ever
 * read by a shell; the header values are single-quoted.
 *
 * What this module holds is pure: the limits, the header filter, the commands
 * and how their output is read, and the tables. CloudAccount keeps the state
 * (cloud-account.ts, "outside calls"); CloudIndex maps a hook id to its
 * account.
 */
import type { Env } from "../env";
import type { ExecResult } from "./sandbox-provider";

/** The switch. Anything but `on` is off. */
export const hooksOn = (env: Pick<Env, "HOOKS_INTAKE">): boolean => env.HOOKS_INTAKE?.trim() === "on";

/** `whk_` and 32 lower-case hex digits: `valid_hook_id` in
 * crates/proto/src/automations/webhook.rs. */
export const HOOK_ID_RE = /^whk_[0-9a-f]{32}$/;

/** The engine's `MAX_WEBHOOK_BODY`. */
export const MAX_HOOK_BODY = 256 * 1024;

const DAY_MS = 86_400_000;

// ── Owner decisions, proposed defaults (docs/design/halterio-bot.md, HB1) ──
/** How long the edge keeps a call: a body that couldn't be handed over by
 * then is dropped, and a call's record (never its body) is forgotten. A
 * body handed to the computer is deleted at once. */
export const HOOK_RETENTION_MS = 30 * DAY_MS;
/** Starts of a stopped computer that outside calls may cause per account in
 * a day. Each costs the person at least the idle window at their cloud
 * provider. */
export const HOOK_WAKES_PER_DAY = 12;

/** Calls waiting for their computer, per account. More are refused (429). */
export const MAX_WAITING_CALLS = 20;
/** Webhooks one account may register. */
export const MAX_HOOKS = 50;
/** Calls the list shows, newest first. */
export const MAX_LISTED_CALLS = 50;
/** Waits before handing a call over again; the last repeats. */
export const DELIVERY_RETRY_MS = [30_000, 2 * 60_000, 10 * 60_000, 30 * 60_000, 60 * 60_000];
/** Tries on a running computer before a call is given up. */
export const MAX_DELIVERY_ATTEMPTS = 8;
/** While a call waits for its computer to start (or stop, then start). */
export const WAITING_RECHECK_MS = 2 * 60_000;
export const DELIVER_TIMEOUT_SECONDS = 60;

export const SIGNATURE_HEADER = "X-Halterio-Signature-256";
export const GITHUB_SIGNATURE_HEADER = "X-Hub-Signature-256";
export const DELIVERY_HEADER = "X-Halterio-Delivery";
export const GITHUB_DELIVERY_HEADER = "X-GitHub-Delivery";
export const GITHUB_EVENT_HEADER = "X-GitHub-Event";

/** The headers that reach the computer: what a run may see
 * (`PASSED_HEADERS` in proto) and the two signatures the engine checks.
 * Never `Authorization`, a cookie or anything else. */
export const HOOK_HEADERS = [
  "Content-Type",
  "User-Agent",
  GITHUB_EVENT_HEADER,
  GITHUB_DELIVERY_HEADER,
  DELIVERY_HEADER,
  SIGNATURE_HEADER,
  GITHUB_SIGNATURE_HEADER
] as const;
/** Longest header value passed on (the engine clips what a run sees to 200). */
const MAX_HEADER_CHARS = 256;
const DELIVERY_ID_RE = /^[A-Za-z0-9._-]{1,128}$/;

/** The headers passed on, in `HOOK_HEADERS` order, one line each. */
export const hookHeaders = (headers: Headers): [string, string][] => {
  const out: [string, string][] = [];
  for (const name of HOOK_HEADERS) {
    const raw = headers.get(name);
    if (raw === null) continue;
    // eslint-disable-next-line no-control-regex
    const value = raw.replace(/[\u0000-\u001f\u007f]/g, " ").trim().slice(0, MAX_HEADER_CHARS);
    if (value) out.push([name, value]);
  }
  return out;
};

/** The sender's id for a call (GitHub's, else ours), when it is a plain
 * short name: the engine's `delivery_id`. A retried delivery is dropped. */
export const deliveryId = (headers: readonly (readonly [string, string])[]): string | undefined => {
  for (const name of [GITHUB_DELIVERY_HEADER, DELIVERY_HEADER]) {
    const value = headers.find(([n]) => n.toLowerCase() === name.toLowerCase())?.[1];
    if (value && DELIVERY_ID_RE.test(value)) return value;
  }
  return undefined;
};

/**
 * The headers handed to the computer for one call. When the sender gave no
 * usable delivery id (most senders but GitHub), the call's own id goes as
 * `X-Halterio-Delivery`, so every retry of one hand-over is the same event
 * to the engine (its `delivery_id`); without it an unsigned call's event is
 * the body's hash within the minute, and a retry a minute later would be a
 * second run. The signature covers the body only, so this changes nothing
 * the engine checks.
 */
export const handedHeaders = (
  callId: string,
  headers: readonly (readonly [string, string])[]
): [string, string][] => {
  const kept = headers.map(([n, v]) => [n, v] as [string, string]);
  if (deliveryId(headers) !== undefined) return kept;
  return [...kept.filter(([n]) => n.toLowerCase() !== DELIVERY_HEADER.toLowerCase()), [DELIVERY_HEADER, callId]];
};

export const githubEvent = (headers: readonly (readonly [string, string])[]): string | undefined =>
  headers.find(([n]) => n.toLowerCase() === GITHUB_EVENT_HEADER.toLowerCase())?.[1];

/** POSIX single quotes: nothing inside is special to the shell. */
export const shellQuote = (text: string): string => `'${text.replace(/'/g, `'\\''`)}'`;

const toBase64 = (bytes: Uint8Array): string => {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
};

/** Base64 characters per command: far below Linux's 128 KiB limit on one
 * argument, so a provider that runs the command as `sh -c <command>` can. */
export const CHUNK_CHARS = 48 * 1024;
const CALL_ID_RE = /^[a-z0-9]{1,64}$/;

/**
 * The commands that hand one call to the computer, run in order. Every one
 * but the last writes a piece of the body (base64) into a private temporary
 * folder; the last writes the rest, decodes the body into a file, delivers
 * it, removes the folder and exits with `deliver`'s status. Each is safe to
 * run again (a provider may still be running a command whose reply it lost),
 * and the engine drops a call it already took: a signed body once, an
 * unsigned call once per delivery id (`handedHeaders` gives every call one).
 */
export const deliveryCommands = (
  callId: string,
  hookId: string,
  body: Uint8Array,
  headers: readonly (readonly [string, string])[]
): string[] => {
  if (!CALL_ID_RE.test(callId)) throw new Error(`bad call id ${callId}`);
  if (!HOOK_ID_RE.test(hookId)) throw new Error(`bad hook id ${hookId}`);
  const flags = headers.map(([name, value]) => ` --header ${shellQuote(`${name}: ${value}`)}`).join("");
  return fileCommands(`halterio-hook-${callId}`, "body", body, `halterio automations deliver ${hookId} --body-file "$d/body"${flags}`);
};

const FOLDER_RE = /^[A-Za-z0-9_-]{1,100}$/;
const FILE_RE = /^[A-Za-z0-9_.-]{1,64}$/;

/**
 * The commands that write `bytes` to the computer as the file `"$d/<file>"`
 * and then run `run` (which names it so), in order. Every one but the last
 * writes a piece (base64) into the private temporary folder `folder`; the
 * last writes the rest, decodes the file, runs `run`, removes the folder and
 * exits with `run`'s status. Each is safe to run again. Webhook bodies
 * (`deliveryCommands`) and the bot's task files (bot/bot.ts) go this way.
 */
export const fileCommands = (folder: string, file: string, bytes: Uint8Array, run: string): string[] => {
  if (!FOLDER_RE.test(folder) || !FILE_RE.test(file)) throw new Error(`bad folder ${folder}/${file}`);
  const encoded = toBase64(bytes);
  const chunks: string[] = [];
  for (let i = 0; i < encoded.length; i += CHUNK_CHARS) chunks.push(encoded.slice(i, i + CHUNK_CHARS));
  if (chunks.length === 0) chunks.push("");
  const dir = `d="\${TMPDIR:-/tmp}/${folder}"; umask 077; mkdir -p "$d"`;
  const piece = (i: number) => `printf %s '${chunks[i]}' > "$d/${String(i).padStart(4, "0")}.b64"`;
  const commands = chunks.slice(0, -1).map((_, i) => `${dir} && ${piece(i)}`);
  commands.push(
    `${dir} && ${piece(chunks.length - 1)} && cat "$d"/*.b64 | base64 -d > "$d/${file}" && ` +
      `${run}; s=$?; rm -rf "$d"; exit $s`
  );
  return commands;
};

/** What became of a hand-over. `final`: the computer decided (or never
 * will); otherwise it is tried again later. */
export type DeliveryOutcome =
  | { readonly final: true; readonly ok: boolean; readonly outcome: string }
  | { readonly final: false; readonly why: string };

/** The lines `halterio automations deliver` prints for a call it took
 * (`call_line` in apps/halterio/src/automations_cli.rs). */
const VERDICT_RE = /^(Ran\b|Skipped:|Already received$|Refused:|Ignored:|Received$)/;
// "Skipped:" is final but not run: the call closes as failed, so the
// sender's redelivery is taken again and the computer decides (it gives a
// call skipped for a passing reason back, and answers "Already received"
// for the rest).
const RAN_RE = /^(Ran\b|Already received$)/;

export const OUTCOME_NO_HOOK = "No automation on the Cloud computer has this webhook";
export const OUTCOME_OUTDATED = "Halterio on the Cloud computer is too old for webhooks; update it in Settings → Cloud";

/** Read one hand-over's result. */
export const readDelivery = (result: ExecResult): DeliveryOutcome => {
  const lines = result.stdout
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);
  const verdict = [...lines].reverse().find((l) => VERDICT_RE.test(l));
  if (verdict) return { final: true, ok: RAN_RE.test(verdict), outcome: verdict.slice(0, 200) };
  if (result.stderr.includes("No automation has that webhook")) return { final: true, ok: false, outcome: OUTCOME_NO_HOOK };
  // clap, on an engine from before H15 (v0.8.0 and older).
  if (/unrecognized subcommand '?deliver/.test(result.stderr)) return { final: true, ok: false, outcome: OUTCOME_OUTDATED };
  const why = result.timedOut ? "timed out" : `exit ${result.exitCode ?? "?"}: ${result.stderr.trim().slice(-200)}`;
  return { final: false, why };
};

export const retryDelay = (attempts: number): number =>
  DELIVERY_RETRY_MS[Math.min(Math.max(attempts - 1, 0), DELIVERY_RETRY_MS.length - 1)]!;

/** The URL a sender calls. */
export const hookUrl = (edgeUrl: string, hookId: string): string => `${edgeUrl.replace(/\/+$/, "")}/hooks/${hookId}`;

// ── storage (CloudAccount's SQLite) ─────────────────────────────────────────

export const ensureHookTables = (sql: SqlStorage): void => {
  sql.exec(`CREATE TABLE IF NOT EXISTS hooks (
    hook_id TEXT PRIMARY KEY, computer_id TEXT NOT NULL, created_at INTEGER NOT NULL)`);
  // state: waiting | delivered | failed. body/headers only while waiting.
  sql.exec(`CREATE TABLE IF NOT EXISTS hook_calls (
    id TEXT PRIMARY KEY, hook_id TEXT NOT NULL, computer_id TEXT NOT NULL,
    received_at INTEGER NOT NULL, bytes INTEGER NOT NULL, delivery TEXT, event TEXT,
    body BLOB, headers TEXT, state TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
    next_at INTEGER, outcome TEXT, done_at INTEGER)`);
  sql.exec("CREATE INDEX IF NOT EXISTS hook_calls_waiting ON hook_calls (state, next_at)");
  sql.exec("CREATE TABLE IF NOT EXISTS hook_wakes (at INTEGER NOT NULL)");
};

export interface HookView {
  readonly hookId: string;
  readonly computerId: string;
  readonly createdAt: number;
  readonly url: string;
}

/** One call as the list shows it: never its body or a header's value. */
export interface HookCallView {
  readonly id: string;
  readonly hookId: string;
  readonly receivedAt: number;
  readonly bytes: number;
  readonly event?: string;
  readonly state: "waiting" | "delivered" | "failed";
  readonly outcome?: string;
  readonly doneAt?: number;
}

export interface HookCallRow {
  readonly id: string;
  readonly hookId: string;
  readonly computerId: string;
  readonly attempts: number;
  readonly body: Uint8Array;
  readonly headers: [string, string][];
}

export const newCallId = (): string => crypto.randomUUID().replace(/-/g, "");
