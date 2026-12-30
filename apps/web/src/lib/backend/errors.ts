// Typed errors with user-facing messages. Re-exported from backend.ts; UI code imports
// from there.
//
// Every failure the UI shows is one sentence built from a lowercase verb phrase, as on the
// desktop (`crates/ui/src/user_error.rs`): "Couldn’t {action} because …". Raw RPC or
// transport text is never shown; it stays on `raw` for the console.

export type BackendErrorCode =
  /** The link dropped while the call was pending (`connection closed`, host_closed). */
  | "connection"
  /** A client-side deadline passed, or the host reported a timeout. */
  | "timeout"
  /** The target computer is offline (`host_offline`, no recent presence, unreachable). */
  | "deviceOffline"
  /** Halterio's servers cannot be reached (browser offline, 502 from the app server). */
  | "network"
  /** The session ended: sign in again. */
  | "signedOut"
  /** The host refused for lack of permission. */
  | "permission"
  /** `unknown method`: Halterio on that computer needs an update. */
  | "outdated"
  /** `ApplyUpdate {onlyIfIdle}`: sessions or terminal programs run there (`busy:`). Ask, then update anyway. */
  | "busy"
  /** The thing no longer exists. */
  | "notFound"
  /** Refused over the relay, or not available in the browser. */
  | "unsupported"
  /** The host answered with a readable reason (`BackendError.detail`). */
  | "rejected"
  /** No computer is online to carry this out. */
  | "noComputer"
  /** This browser can't hold a WebCrypto key, and the computer takes only Direct Link. */
  | "insecureBrowser"
  /** The computer turned this browser's Direct Link down (`detail`: `refused`, `revoked`, `unverified`). */
  | "browserNotAccepted"
  /** This browser lacks a scope on that computer (`detail`: the scope, or `forward`). */
  | "scope"
  | "notImplemented"
  | "unknown";

/** An edge refusal the UI acts on (docs/design/cloud-providers.md §6). */
export interface Refusal {
  /** `machines_left`, `provider_not_connected`, `provider_needs_reconnect`, `provider_refused`, … */
  code: string;
  /** Where the person sorts it out with the provider (`provider_refused`). */
  billingUrl?: string;
  /** What is still in the account (`machines_left`). */
  computers?: number;
  sandboxes?: number;
}

export class BackendError extends Error {
  readonly code: BackendErrorCode;
  /** The lowercase verb phrase, e.g. "rename the session". */
  readonly action: string;
  /** The host's own readable reason, when there is one. */
  readonly detail?: string;
  /** Raw transport or RPC text. For logs only; never render it. */
  readonly raw?: string;
  /** The computer the call went to, when known: names it in the sentence. */
  readonly deviceName?: string;
  /** The Halterio version that computer last reported (its `devices` row), for an `outdated` sentence. */
  readonly deviceVersion?: string;
  /** The edge's own code for a refusal, and what it said with it. */
  readonly refusal?: Refusal;
  /**
   * The request certainly never reached an engine (set by the live backend). Only such a
   * failure may be sent again on its own: one that was on the wire may have been taken.
   */
  notSent = false;

  constructor(code: BackendErrorCode, action: string, opts: { detail?: string; raw?: string; deviceName?: string; deviceVersion?: string; refusal?: Refusal } = {}) {
    super(sentence(code, action, opts.detail, opts.deviceName, opts.deviceVersion));
    this.name = "BackendError";
    this.code = code;
    this.action = action;
    this.detail = opts.detail;
    this.raw = opts.raw;
    if (opts.deviceName !== undefined) this.deviceName = opts.deviceName;
    if (opts.deviceVersion !== undefined) this.deviceVersion = opts.deviceVersion;
    if (opts.refusal !== undefined) this.refusal = opts.refusal;
  }

  /** The sentence to show. Same as `message`. */
  get userMessage(): string {
    return this.message;
  }

  /** Worth offering "Try again". */
  get retryable(): boolean {
    return this.code === "connection" || this.code === "timeout" || this.code === "network" || this.code === "deviceOffline";
  }
}

function sentence(code: BackendErrorCode, action: string, detail?: string, deviceName?: string, deviceVersion?: string): string {
  const head = `Couldn’t ${action}`;
  switch (code) {
    case "connection":
      return `${head} because the connection dropped. Try again in a moment.`;
    case "timeout":
      return `${head} because it took too long. Try again.`;
    case "deviceOffline":
      return deviceName ? `${head} because ${deviceName} is offline.` : `${head} because that computer is offline.`;
    case "network":
      return `${head} because Halterio’s servers can’t be reached. Check your internet connection.`;
    case "signedOut":
      return `${head}. Sign in and try again.`;
    case "permission":
      return `${head} because Halterio doesn’t have permission.`;
    case "outdated":
      // A detail names which computer needs it (the one this browser works through, say).
      if (detail) return `${head}. ${withPeriod(curly(detail))}`;
      if (!deviceName) return `${head}. Halterio on that computer needs an update.`;
      return deviceVersion ? `${head}. ${deviceName} runs Halterio ${deviceVersion.replace(/^v/, "")}, which needs an update.` : `${head}. Halterio on ${deviceName} needs an update.`;
    case "busy":
      return `${head} because sessions or terminal programs are running on ${deviceName ?? "that computer"}.`;
    case "notFound":
      return `${head} because it wasn’t found.`;
    case "unsupported":
      return `${head}. This can only be done on the computer itself.`;
    case "noComputer":
      return `${head} because none of your computers is online.`;
    case "insecureBrowser":
      return `${head} because this browser can’t connect securely. Use a recent version of Chrome, Edge, Firefox or Safari.`;
    case "browserNotAccepted": {
      const on = deviceName ?? "that computer";
      if (detail === "revoked") return `${head} because this browser was removed on ${on}.`;
      if (detail === "unverified") return `${head} because Halterio couldn’t check ${on}’s key. Try again in a moment.`;
      return `${head} because ${on} doesn’t accept this browser yet. Try again in a moment.`;
    }
    case "scope":
      return scopeSentence(head, detail, deviceName);
    case "rejected":
      if (!detail) return `${head}. Try again.`;
      return startsLikeFailure(detail) || /^(failed|you |this |that |no )/i.test(detail) ? withPeriod(curly(detail)) : `${head}. ${withPeriod(curly(detail))}`;
    case "notImplemented":
      return `${head}. This isn’t available in the web app yet.`;
    case "unknown":
      return `${head}. Try again.`;
  }
}

/** What a scope lets a device do, and its name in Settings → Remote access (crates/ui remote_access.rs `scope_label`). */
const SCOPES: Record<string, { does: string; label: string }> = {
  observe: { does: "see sessions", label: "Observe" },
  drive: { does: "start or steer agents", label: "Drive" },
  review: { does: "review changes", label: "Review" },
  workspace: { does: "read or change files", label: "Workspace" },
  terminal: { does: "open terminals", label: "Terminal" },
  admin: { does: "change its settings", label: "Admin" },
  cloud: { does: "use Cloud", label: "Cloud" },
};

/** A refusal for a missing scope says what to turn on, and where. */
function scopeSentence(head: string, scope: string | undefined, deviceName: string | undefined): string {
  const on = deviceName ?? "that computer";
  if (scope === "forward") return `${head} because this browser can’t reach ${on} through another computer.`;
  const s = scope !== undefined ? SCOPES[scope] : undefined;
  if (!s) return `${head} because this browser isn’t allowed to do that on ${on}.`;
  return `${head} because this browser isn’t allowed to ${s.does} on ${on}. To allow it, open Settings → Remote access on that computer and turn on ${s.label} in this browser’s row.`;
}

/** The scope a host's refusal names (policy.rs `Denied`), `forward`, or undefined. */
export function deniedScope(raw: string): string | undefined {
  const needs = /needs the (observe|drive|review|workspace|terminal|admin|cloud) scope/i.exec(raw);
  if (needs) return needs[1]!.toLowerCase();
  if (/paired devices can['’]t forward calls/i.test(raw)) return "forward";
  return undefined;
}

const curly = (text: string): string => text.replace(/(\w)'(\w)/g, "$1’$2");
const withPeriod = (text: string): string => (/[.!?…]$/.test(text.trim()) ? text.trim() : `${text.trim()}.`);

/** user_error.rs `starts_like_failure`: the sentence already says what went wrong. */
export const startsLikeFailure = (text: string): boolean => /^(couldn[’']t|could not|can[’']t|cannot|unable to)\b/i.test(text.trim());

/** Marks of a Rust, OS or transport error, never of a sentence for people (user_error.rs `is_readable`). */
const TECHNICAL = ["::", "{", "}", "<", ">", "os error", "error:", "error(", " at line ", "panicked", "errno", "0x"];

/**
 * user_error.rs `is_readable`: a sentence for people. It starts with a capital letter,
 * is one line of 3–240 characters and carries none of the marks of a technical error.
 * A colon is allowed: "Couldn’t open acme/app: GitHub isn’t connected…".
 */
export function isReadable(text: string): boolean {
  const len = [...text].length;
  if (len < 3 || len > 240 || text.includes("\n")) return false;
  if (!/^\p{Lu}/u.test(text)) return false;
  const lower = text.toLowerCase();
  return !TECHNICAL.some((mark) => lower.includes(mark));
}

/** RpcError's own prefixes say how the error travelled, not what happened (user_error.rs `strip_prefixes`). */
function stripPrefixes(text: string): string {
  let out = text.trim();
  for (const prefix of ["transport: ", "capability error: ", "workspace request failed: "]) if (out.startsWith(prefix)) out = out.slice(prefix.length).trimStart();
  return out;
}

/**
 * Classify a raw failure (an RPC `err` string, a thrown Error, a fetch failure) into a
 * `BackendError` for `action`. Substring rules follow `user_error.rs:159-275`.
 */
export function userError(action: string, cause: unknown, ctx: { deviceName?: string; deviceVersion?: string } = {}): BackendError {
  if (cause instanceof BackendError) {
    if (cause.action === action) return cause;
    const deviceName = ctx.deviceName ?? cause.deviceName;
    const deviceVersion = ctx.deviceVersion ?? cause.deviceVersion;
    return new BackendError(cause.code, action, { detail: cause.detail, raw: cause.raw, ...(deviceName !== undefined ? { deviceName } : {}), ...(deviceVersion !== undefined ? { deviceVersion } : {}) });
  }
  const raw = cause instanceof Error ? cause.message : typeof cause === "string" ? cause : String(cause);
  const lower = raw.toLowerCase();
  const make = (code: BackendErrorCode, detail?: string) => new BackendError(code, action, { raw, detail, ...ctx });
  // `ApplyUpdate {onlyIfIdle: true}` while something runs there (crates/update UPDATE_BUSY).
  if (/(^|: )busy: /.test(lower)) return make("busy");

  // Direct Link through the relay (relay-link.ts): before the transport words below,
  // which these reasons also carry.
  if (lower.includes("insecure_browser")) return make("insecureBrowser");
  if (lower.includes("old_computer")) return make("outdated");
  if (lower.includes("secure_revoked")) return make("browserNotAccepted", "revoked");
  if (lower.includes("secure_refused")) return make("browserNotAccepted", "refused");
  if (lower.includes("secure_unavailable") || lower.includes("isn’t the one the account lists")) return make("browserNotAccepted", "unverified");
  const scope = deniedScope(raw);
  if (scope !== undefined) return make("scope", scope);
  if (lower.includes("is not available to paired devices")) return make("unsupported");
  if (lower.startsWith("unknown method")) return make("outdated");
  // An engine older than a `Mutate` op refuses its tagged request (`unknown variant
  // `setHivePaused``): it needs the update (user_error.rs `classify`).
  if (lower.includes("unknown variant")) return make("outdated");
  if (lower.includes("signed_out") || lower.includes("unauthenticated") || lower.endsWith(".authentication")) return make("signedOut");
  if (lower.includes("only available on the device itself") || lower.includes("only managed on the device itself") || lower.includes("end-to-end encrypted")) {
    return make("unsupported");
  }
  // An engine's own refusal, written for people ("Couldn’t open acme/app: GitHub isn’t
  // connected…", "Couldn’t start the chat: that Cloud computer is no longer on your
  // account."): shown as it is, colons and all.
  const stripped = stripPrefixes(raw);
  if (startsLikeFailure(stripped) && isReadable(stripped)) return make("rejected", stripped);
  // The socket to the edge never opened: the network or the edge, not the computer.
  if (lower.includes("connect timed out")) return make("network");
  // Offline only when the edge said so (no live host) or the engine did not answer; a
  // socket that could not be opened or was lost says nothing about the computer.
  if (lower.includes("host_offline") || lower.includes("device is offline") || lower.includes("readiness check")) {
    return make("deviceOffline");
  }
  if (lower.includes("connection closed") || lower.includes("host_closed") || lower.includes("connection lost") || lower.includes("host echo silent") || lower.includes("unreachable") || lower.includes("cannot reach device")) {
    return make("connection");
  }
  if (lower.includes("timed out") || lower.includes("no reply from device") || lower.endsWith(".timeout") || lower.includes("took too long")) {
    return make("timeout");
  }
  if (lower.includes("failed to fetch") || lower.includes("networkerror") || lower.includes("servers can't be reached")) return make("network");
  if (lower.includes("permission denied") || lower.includes("forbidden")) return make("permission");
  if (lower.includes("no such") || lower.includes("not found") || lower.includes("no longer exists")) return make("notFound");
  if (lower.includes("not implemented")) return make("notImplemented");
  // A sentence a person can read: no Rust paths or error chains, starts with a capital.
  if (isReadable(stripped)) return make("rejected", stripped);
  return make("unknown");
}

/** Action phrases, so the same mutation reads the same everywhere. */
export const ACTION = {
  loadSessions: "load your sessions",
  loadTranscript: "load the session",
  send: "send the message",
  queue: "queue the message",
  steer: "steer the agent",
  stop: "stop the agent",
  answer: "send your answer",
  editQueued: "update the queued message",
  removeQueued: "remove the queued message",
  startSession: "start the session",
  renameSession: "rename the session",
  regenerateTitle: "write a new title",
  changeSection: "change the section",
  deleteSession: "delete the session",
  settleSession: "archive the session",
  reopenSession: "restore the session",
  snoozeSession: "snooze the session",
  wakeSession: "wake the session",
  dismissContinuation: "dismiss the line",
  changeAgent: "change the agent",
  changePin: "change the pin",
  addProject: "add the project",
  renameProject: "rename the project",
  removeProject: "remove the project",
  loadAgents: "load the agents",
  loadModels: "load the models",
  loadCommands: "load commands and skills",
  searchFiles: "search files",
  listFolders: "list folders",
  listBranches: "list branches",
  listGithubRepos: "list your GitHub repositories",
  loadDiff: "load the changes",
  loadFileDiff: "load the file",
  loadPullRequest: "load the pull request",
  attach: "attach the file",
  loadImage: "load the image",
  loadOutput: "load the full output",
  loadCloud: "load Cloud",
  startComputer: "start the Cloud computer",
  stopComputer: "stop the Cloud computer",
  addComputer: "add a Cloud computer",
  removeComputer: "remove the Cloud computer",
  updateComputer: "update the Cloud computer",
  connectComputer: "connect to the Cloud computer",
  wakeComputer: "wake the Cloud computer",
  renameComputer: "rename the computer",
  forgetComputer: "remove the computer",
  resumeTurn: "resume the turn",
  createWorkspace: "create the workspace",
  loadProviders: "load your cloud providers",
  connectProvider: "connect the cloud provider",
  setProvider: "change the cloud provider",
  disconnectProvider: "disconnect the cloud provider",
  setUse: "change how agents use Cloud",
  signOut: "sign out",
  switchWorkspace: "switch workspace",
  loadWorkspaces: "load your workspaces",
} as const;
