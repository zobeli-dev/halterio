// One session: its live stores and the actions on it (relay-surface §4.8–§4.15, §5.3).
//
// Where a call goes:
//   - `doc` calls (transcript, queue, commands) go to the session's own computer when its
//     link is up, else to the home engine, which syncs the session's doc: a command sent
//     there is durable and the host runs it when it comes online.
//   - `host` calls (diff, checkout, stop-adjacent queue actions, pull request watch) can
//     only be answered by the session's computer.
// Every stream follows its route: it moves when the home engine changes or the host comes
// online, and starts again after a reconnect.

import { applyTranscriptUpdate, EMPTY_TRANSCRIPT, KNOWN_DOC_PARTS, normalizeTranscriptUpdate, pendingInput, withOptimisticEntries, type Transcript } from "../../model/transcript";
import {
  CAP,
  type Chat,
  type ChatCheckout,
  type ChatConfig,
  type CheckoutChangeRequestStatus,
  type CheckoutDiff,
  type CheckoutDiffStat,
  type Command,
  type CommandStatus,
  type CommandStatusValue,
  type FileDiffText,
  type HarnessDescriptor,
  type LimitResumeAction,
  type QueuedMessage,
  type RunRequest,
  type SecretRequest,
  type SessionMessageEntry,
  type UserInputAnswer,
} from "../../model/types";
import { deviceDisplayName, isCloudDevice, steersMidTurn, withAttachments, type DevicePresence, type SendState, type SessionView } from "../../model/view";
import { systemClock, type Clock } from "../../protocol/clock";
import { uuid } from "../../protocol/ids";
import { createStore, type Listener, type ReadableStore, type Store } from "../../store";
import {
  ACTION,
  BackendError,
  WORKING_TREE,
  type DiffScope,
  type LastCommand,
  type Loadable,
  type MessageInput,
  type PendingQuestion,
  type PendingSend,
  type QueueState,
  type SessionActivity,
  type SessionHandle,
  type TranscriptState,
} from "../backend";
import type { Core, Route, RouteKind } from "./core";
import { uploadImage } from "./files";
import { dialable } from "./workspace";

export const NONE_ONLINE = "None of your computers is online. Messages can be sent when one is.";
export const QUEUE_NEEDS_UPDATE = "Update Halterio on the session’s computer to queue messages during a response.";

/** Starting a stopped Cloud computer before the command lands. */
const WAKE_TIMEOUT_MS = 120_000;
const STREAM_LINGER_MS = 3_000;
const ANSWER_HIDE_MS = 2_000;
const STATUS_POLLS = 400;

const TERMINAL: ReadonlySet<CommandStatusValue> = new Set(["applied", "rejected", "expired", "superseded", "cancelled"]);

const list = <T>(value: unknown): T[] => (Array.isArray(value) ? (value as T[]) : []);

/** The host's reason for a refused command, as a sentence. */
function asSentence(text: string | null | undefined): string | undefined {
  const t = text?.trim();
  if (!t) return undefined;
  const head = t.charAt(0).toUpperCase() + t.slice(1);
  return /[.!?…]$/.test(head) ? head : `${head}.`;
}

// ───────────────────────────── a store computed from live sources ─────────────────────────────

/**
 * A store whose value is `compute()`. While it has listeners it runs `watch` (start
 * streams, subscribe to other stores) and recomputes whenever `changed` is called;
 * without listeners `get` recomputes on demand. The work stops `lingerMs` after the last
 * listener left, so a remount does not reopen a stream.
 */
export function computed<T>(
  compute: () => T,
  watch: (changed: () => void) => () => void,
  equals: (a: T, b: T) => boolean = Object.is,
  lingerMs = 0,
  clock: Clock = systemClock,
): ReadableStore<T> {
  let value = compute();
  const listeners = new Set<Listener>();
  let stop: (() => void) | undefined;
  let linger: unknown;
  const refresh = (): boolean => {
    const next = compute();
    if (equals(value, next)) return false;
    value = next;
    return true;
  };
  return {
    get() {
      if (!stop) refresh();
      return value;
    },
    subscribe(listener) {
      if (linger !== undefined) {
        clock.clearTimeout(linger);
        linger = undefined;
      }
      if (!stop) {
        stop = watch(() => {
          if (refresh()) for (const l of [...listeners]) l();
        });
        refresh();
      }
      listeners.add(listener);
      return () => {
        if (!listeners.delete(listener) || listeners.size > 0) return;
        const end = () => {
          linger = undefined;
          if (listeners.size > 0) return;
          const fn = stop;
          stop = undefined;
          fn?.();
        };
        if (lingerMs > 0) linger = clock.setTimeout(end, lingerMs);
        else end();
      };
    },
  };
}

// ───────────────────────────── transcript feed ─────────────────────────────

/** `WatchDocMessages` through the reducer. Keeps what it loaded across reconnects and remounts. */
/** How many transcripts of sessions nobody is looking at stay in memory, newest first. */
const KEEP_IDLE_TRANSCRIPTS = 8;
/** Stopped feeds and their eviction callbacks, oldest first, for this workspace. */
const idleFeeds = new WeakMap<Core, Map<TranscriptFeed, () => void>>();

export class TranscriptFeed {
  model: Transcript = EMPTY_TRANSCRIPT;
  /** A reset arrived at least once. */
  loaded = false;
  /** Why the stream is down, while it is. */
  error: BackendError | undefined;
  /** An engine can be asked right now. */
  routed = false;

  constructor(
    private readonly core: Core,
    private readonly docId: string,
    private readonly hostId: () => string | undefined,
    private readonly kind: RouteKind,
  ) {}

  /** Forget what was loaded (the session has not been looked at for a while); the next open loads it again. */
  release(): void {
    this.model = EMPTY_TRANSCRIPT;
    this.loaded = false;
    this.error = undefined;
  }

  /** The session is new and this tab made it: there is nothing to load. */
  seedEmpty(): void {
    if (!this.loaded) this.loaded = true;
  }

  start(changed: () => void): () => void {
    // Capture this workspace's cache before the stream starts. Its last
    // listener can leave after the person has already changed workspaces.
    let idle = idleFeeds.get(this.core);
    if (!idle) idleFeeds.set(this.core, (idle = new Map()));
    idle.delete(this);
    const stream = this.core.stream<unknown>({
      method: "WatchDocMessages",
      // knownParts: this build draws a bug's proposal of another bug; a host sends it only then, and an older host ignores the param.
      params: () => ({ chatId: this.docId, openingTail: true, knownParts: KNOWN_DOC_PARTS }),
      route: () => {
        const host = this.hostId();
        const route = host === undefined ? undefined : this.core.routeTo(host, this.kind);
        if (this.routed !== (route !== undefined)) {
          this.routed = route !== undefined;
          changed();
        }
        return route;
      },
      onOpen: () => {
        if (!this.error) return;
        this.error = undefined;
        changed();
      },
      onItem: (item) => {
        const update = normalizeTranscriptUpdate(item);
        // A new stream opens with the last 128 entries (`historyPending`), then the full
        // reset. With the full history already here, that tail would only shrink it for a
        // moment: skip it, as the desktop does (ui/src/state.rs).
        if (this.loaded && !this.model.historyPending && update.historyPending === true && "reset" in update) return;
        const result = applyTranscriptUpdate(this.model, update);
        if (!result.ok) {
          // A tripwire: the new stream's reset heals.
          stream.restart();
          return;
        }
        this.model = result.transcript;
        this.loaded = true;
        this.error = undefined;
        changed();
      },
      onDown: (error) => {
        this.error = this.core.toError(ACTION.loadTranscript, error, this.hostId());
        changed();
      },
    });
    return () => {
      stream.stop();
      const evict = () => {
        this.release();
        // A stopped store won't be read again until the chat reopens. Drop
        // its snapshot and the optimistic merge's references to the old rows now.
        changed();
      };
      if (idleFeeds.get(this.core) !== idle) return evict();
      idle.set(this, evict);
      for (const [oldest, release] of idle) {
        if (idle.size <= KEEP_IDLE_TRANSCRIPTS) break;
        idle.delete(oldest);
        release();
      }
    };
  }
}

function transcriptState(core: Core, feed: TranscriptFeed, hostId: string | undefined, view: SessionView | undefined, extra: { entries: readonly SessionMessageEntry[]; pendingSends: readonly PendingSend[]; waking: boolean }): TranscriptState {
  const ws = core.workspace.get();
  const presence: DevicePresence = view?.devicePresence ?? (hostId !== undefined ? core.presenceOf(hostId) : "unknown");
  let error: BackendError | undefined;
  let phase: TranscriptState["phase"] = "loading";
  if (feed.loaded) phase = "ready";
  else if (feed.error) {
    phase = "unavailable";
    error = feed.error;
  } else if (!feed.routed && ws.loaded && core.connection.get().home.status !== "connecting") {
    phase = "unavailable";
    error = hostId === undefined ? new BackendError("notFound", ACTION.loadTranscript) : core.noRoute(ACTION.loadTranscript, hostId);
  }
  return {
    phase,
    entries: extra.entries,
    pendingSends: extra.pendingSends,
    historyPending: feed.model.historyPending,
    hostOffline: presence === "offline" || presence === "asleep",
    hostName: view?.deviceName ?? core.deviceName(hostId) ?? deviceDisplayName(undefined, hostId),
    hostPresence: presence,
    hostWaking: extra.waking,
    contextUsage: feed.model.contextUsage,
    replayBaseline: feed.model.replayBaseline,
    error,
  };
}

function sameTranscriptState(a: TranscriptState, b: TranscriptState): boolean {
  return (
    a.phase === b.phase &&
    a.entries === b.entries &&
    a.pendingSends === b.pendingSends &&
    a.historyPending === b.historyPending &&
    a.hostOffline === b.hostOffline &&
    a.hostName === b.hostName &&
    a.hostPresence === b.hostPresence &&
    a.hostWaking === b.hostWaking &&
    a.contextUsage === b.contextUsage &&
    a.replayBaseline === b.replayBaseline &&
    a.error?.message === b.error?.message
  );
}

// ───────────────────────────── the session ─────────────────────────────

interface Pending {
  send: PendingSend;
  entry: SessionMessageEntry;
  input: MessageInput;
  /** Paths of `input.images` once uploaded, so a retry does not upload twice. */
  uploaded?: string[];
  commandId?: string;
  /** The host took the command; the entry stays until the transcript echoes it. */
  applied?: boolean;
}

interface Local {
  /** `startedAt` of the turn a stop was sent for (0 when the row has none). */
  stoppingTurn?: number;
  lastCommand?: LastCommand;
}

export interface SessionDeps {
  core: Core;
  /** Agents of a device when they are known without asking, and a way to hear when they change. */
  agents(deviceId: string): { known(): HarnessDescriptor[] | undefined; store: ReadableStore<unknown> };
  setSessionConfig(chatId: string, config: ChatConfig): Promise<void>;
  refreshCloud(): void;
}

export class LiveSession implements SessionHandle {
  readonly transcript: ReadableStore<TranscriptState>;
  readonly queue: ReadableStore<QueueState>;
  readonly question: ReadableStore<PendingQuestion | null>;
  readonly activity: ReadableStore<SessionActivity>;
  readonly diffStat: ReadableStore<CheckoutDiffStat | null>;
  readonly pullRequest: ReadableStore<Loadable<CheckoutChangeRequestStatus>>;
  readonly secretRequests: ReadableStore<readonly SecretRequest[]>;

  private readonly core: Core;
  private readonly feed: TranscriptFeed;
  private readonly pending = new Map<string, Pending>();
  private pendingSends: readonly PendingSend[] = [];
  private optimistic: readonly SessionMessageEntry[] = [];
  private merged: { base: readonly SessionMessageEntry[]; optimistic: readonly SessionMessageEntry[]; out: readonly SessionMessageEntry[] } | undefined;
  private readonly local: Store<Local> = createStore<Local>({});
  private readonly answering: Store<ReadonlySet<string>> = createStore<ReadonlySet<string>>(new Set());
  private waking = 0;
  private transcriptActive = false;
  private poke: (() => void) | undefined;

  constructor(
    readonly chatId: string,
    private readonly deps: SessionDeps,
  ) {
    const core = (this.core = deps.core);
    this.feed = new TranscriptFeed(core, chatId, () => this.hostId(), "doc");

    this.transcript = computed<TranscriptState>(
      () => this.transcriptNow(),
      (changed) => {
        this.transcriptActive = true;
        this.poke = changed;
        const stopFeed = this.feed.start(() => {
          this.adopt();
          changed();
        });
        const unWorkspace = core.workspace.subscribe(changed);
        const unConnection = core.connection.subscribe(changed);
        return () => {
          this.transcriptActive = false;
          this.poke = undefined;
          // Handed off and waiting only for the echo: nothing will echo it now.
          for (const [id, p] of this.pending) if (p.applied) this.pending.delete(id);
          stopFeed();
          unWorkspace();
          unConnection();
        };
      },
      sameTranscriptState,
      STREAM_LINGER_MS,
      core.clock,
    );

    this.queue = this.makeQueue();
    // Keep only the question. Memoizing the inputs of this view would pin
    // the whole transcript after the last subscriber leaves.
    this.question = computed<PendingQuestion | null>(
      () => {
        const found = pendingInput(this.transcript.get().entries);
        if (!found) return null;
        return { entryId: found.entryId, requestId: found.part.requestId, part: found.part, answering: this.answering.get().has(found.part.requestId) };
      },
      (changed) => {
        const stopTranscript = this.transcript.subscribe(changed);
        const stopAnswering = this.answering.subscribe(changed);
        return () => {
          stopTranscript();
          stopAnswering();
        };
      },
      (a, b) => a?.part === b?.part && a?.answering === b?.answering && a?.entryId === b?.entryId,
    );
    this.activity = this.makeActivity();
    this.diffStat = this.makeDiffStat();
    this.pullRequest = this.makePullRequest();
    this.secretRequests = this.makeSecretRequests();
  }

  // ── who and where ──

  private view(): SessionView | undefined {
    return this.core.workspace.get().byId.get(this.chatId);
  }

  private chat(): Chat | undefined {
    return this.view()?.chat ?? this.core.localChats.get(this.chatId);
  }

  private hostId(): string | undefined {
    return this.chat()?.deviceId;
  }

  private need(action: string): { chat: Chat; host: string } {
    const chat = this.chat();
    if (!chat) {
      if (this.core.auth.get().status !== "signedIn") throw new BackendError("signedOut", action);
      throw new BackendError("notFound", action);
    }
    return { chat, host: chat.deviceId };
  }

  private isCloud(host: string): boolean {
    return this.core.deviceView(host)?.isCloud ?? (isCloudDevice(host) || this.core.cloudDevices.has(host));
  }

  // ── transcript ──

  private transcriptNow(): TranscriptState {
    const base = this.feed.model.entries;
    let merged = this.merged;
    if (!merged || merged.base !== base || merged.optimistic !== this.optimistic) {
      merged = this.merged = { base, optimistic: this.optimistic, out: withOptimisticEntries(base, this.optimistic) };
    }
    return transcriptState(this.core, this.feed, this.hostId(), this.view(), { entries: merged.out, pendingSends: this.pendingSends, waking: this.waking > 0 });
  }

  /** Drop the optimistic entries the host has echoed. */
  private adopt(): void {
    if (this.pending.size === 0) return;
    let dropped = false;
    for (const entry of this.feed.model.entries) {
      if (this.pending.delete(entry.id)) dropped = true;
    }
    if (dropped) this.pendingChanged();
  }

  private pendingChanged(): void {
    const all = [...this.pending.values()];
    this.pendingSends = all.map((p) => p.send);
    this.optimistic = all.map((p) => p.entry);
    let overlay: SendState | undefined;
    for (const p of all) {
      if (p.applied) continue;
      const s = p.send.state;
      if (s === "sending" || s === "startingCloud" || s === "wakingCloud") overlay = "pending";
      else if (s === "queued" && overlay !== "pending") overlay = "queued";
      else if (s === "failed" && overlay === undefined) overlay = "failed";
    }
    this.core.setSend(this.chatId, overlay);
    this.local.set({ ...this.local.get() });
    this.poke?.();
  }

  private setPending(p: Pending, state: PendingSend["state"], error?: BackendError): void {
    if (this.pending.get(p.send.messageId) !== p) return;
    if (p.send.state === state && p.send.error === error) return;
    p.send = error ? { messageId: p.send.messageId, state, error } : { messageId: p.send.messageId, state };
    this.pendingChanged();
  }

  private setWaking(delta: 1 | -1): void {
    this.waking += delta;
    this.poke?.();
  }

  // ── commands ──

  private noteCommand(command: LastCommand): void {
    this.local.set({ ...this.local.get(), lastCommand: command });
  }

  /** Follow a command on the engine that took it, until the host has dealt with it. */
  private track(commandId: string, route: Route, messageId?: string): void {
    const core = this.core;
    let polls = 0;
    const cares = () => this.local.get().lastCommand?.commandId === commandId || (messageId !== undefined && this.pending.get(messageId)?.commandId === commandId);
    const poll = () => {
      if (!core.running || !core.isCurrent(route) || !cares()) return;
      route.link.call<CommandStatus>("GetCommandStatus", { chatId: this.chatId, commandId }, { timeoutMs: 10_000 }).then(
        (reply) => this.onCommandStatus(commandId, messageId, reply?.status ?? null, reply?.resolution),
        () => null,
      ).then((status) => {
        if (status !== null && TERMINAL.has(status)) return;
        if (++polls >= STATUS_POLLS) {
          // Gave up following it: do not leave the session reading "sending" forever.
          const p = messageId !== undefined ? this.pending.get(messageId) : undefined;
          if (p && p.commandId === commandId && p.send.state !== "failed") {
            this.pending.delete(messageId!);
            this.pendingChanged();
          }
          return;
        }
        core.clock.setTimeout(poll, Math.min(10_000, Math.round(300 * 1.5 ** polls)));
      });
    };
    core.clock.setTimeout(poll, 250);
  }

  private onCommandStatus(commandId: string, messageId: string | undefined, status: CommandStatusValue | null, resolution: string | null | undefined): CommandStatusValue | null {
    const last = this.local.get().lastCommand;
    const reason = asSentence(resolution);
    if (last?.commandId === commandId && (last.status !== status || last.resolution !== reason)) {
      this.noteCommand({ ...last, status, ...(reason !== undefined ? { resolution: reason } : {}) });
    }
    const p = messageId !== undefined ? this.pending.get(messageId) : undefined;
    if (!p || p.commandId !== commandId || status === null) return status;
    if (status === "applied") {
      p.applied = true;
      // With the transcript closed nothing will echo the entry: the next open loads it.
      if (!this.transcriptActive || this.feed.model.entries.some((e) => e.id === messageId)) this.pending.delete(p.send.messageId);
      this.pendingChanged();
    } else if (status === "pending") {
      if (p.send.state === "sending" || p.send.state === "queued") this.setPending(p, this.deliveryState(this.hostId()));
    } else {
      const detail =
        reason ??
        (status === "expired" ? "It waited a day for the session’s computer and was not sent." : status === "cancelled" ? "It was cancelled before it was sent." : "Another message took its place.");
      this.setPending(p, "failed", new BackendError("rejected", ACTION.send, { detail }));
    }
    return status;
  }

  /** `sending` when the host can take the command now, `queued` when it waits for the host. */
  private deliveryState(host: string | undefined): "sending" | "queued" {
    if (host === undefined) return "sending";
    const presence = this.core.presenceOf(host);
    return presence === "offline" ? "queued" : "sending";
  }

  private async command(action: string, command: Command, options: { timeoutMs?: number } = {}): Promise<{ commandId: string; route: Route }> {
    const { host } = this.need(action);
    const { value, route } = await this.core.docCall<{ commandId?: unknown }>(host, action, "QueueCommand", { chatId: this.chatId, command }, options);
    if (typeof value?.commandId !== "string") throw new BackendError("unknown", action, { raw: "QueueCommand answered without a command id" });
    return { commandId: value.commandId, route };
  }

  // ── send ──

  send(input: MessageInput): Promise<void> {
    return this.begin(uuid(), input);
  }

  /** Show a message as sent and deliver it. Also the first message of a session this tab created. */
  begin(messageId: string, input: MessageInput, prepared?: { request: RunRequest; fresh?: boolean; state?: PendingSend["state"] }): Promise<void> {
    const text = withAttachments(input.text, input.attachments ?? []);
    const entry: SessionMessageEntry = {
      id: messageId,
      role: "user",
      parts: [{ kind: "text", id: "t0", text }],
      createdAt: this.core.clock.now(),
      deviceId: this.hostId() ?? "",
    };
    const p: Pending = { send: { messageId, state: prepared?.state ?? "sending" }, entry, input };
    if (prepared?.fresh) this.feed.seedEmpty();
    this.pending.set(messageId, p);
    this.pendingChanged();
    return this.deliver(p, prepared?.request);
  }

  private async deliver(p: Pending, prepared?: RunRequest): Promise<void> {
    const action = ACTION.send;
    const messageId = p.send.messageId;
    let woke = false;
    try {
      const { chat, host } = this.need(action);
      const asleep = this.isCloud(host) && this.core.presenceOf(host) !== "online";
      if (!prepared) this.setPending(p, asleep ? "wakingCloud" : "sending");
      if (asleep) {
        woke = true;
        this.setWaking(1);
      }

      let request = prepared;
      if (!request) {
        const images = p.input.images ?? [];
        if (images.length > 0 && !p.uploaded) {
          const paths: string[] = [];
          for (const image of images) paths.push((await uploadImage(this.core, host, image.file, image.name)).path);
          p.uploaded = paths;
        }
        const attachments = [...(p.input.attachments ?? []), ...(p.uploaded ?? [])];
        const prompt = withAttachments(p.input.text, attachments);
        const shown = p.entry.parts[0];
        if (shown?.kind === "text" && shown.text !== prompt) {
          p.entry = { ...p.entry, parts: [{ ...shown, text: prompt }] };
          this.pendingChanged();
        }
        const config = p.input.config ?? chat.config;
        if (p.input.config && JSON.stringify({ ...p.input.config, autoApprove: undefined }) !== JSON.stringify({ ...chat.config, autoApprove: undefined })) {
          // Saved so the pickers stay in step; the run carries the values either way.
          void this.deps.setSessionConfig(this.chatId, p.input.config).catch(() => undefined);
        }
        request = {
          prompt,
          ...(config?.harness !== undefined ? { harness: config.harness } : {}),
          model: config?.model ?? null,
          reasoning: config?.reasoning ?? null,
          modelOptions: config?.modelOptions ?? {},
          cwd: chat.cwd ?? ".",
          sandbox: config?.sandbox ?? "workspace-write",
          autoApprove: p.input.config?.autoApprove === true,
          resume: null,
          ...(attachments.length > 0 ? { attachments } : {}),
          ...(config?.account !== undefined ? { account: config.account } : {}),
        };
      }

      const { commandId, route } = await this.command(action, { kind: "run", messageId, request }, { timeoutMs: asleep ? WAKE_TIMEOUT_MS : 30_000 });
      p.commandId = commandId;
      this.noteCommand({ commandId, kind: "run", messageId, status: "pending" });
      // Echoed already (a fast host): nothing left to show.
      if (this.pending.get(messageId) === p) {
        const viaHost = route.via === host || route.target !== undefined;
        this.setPending(p, viaHost ? "sending" : this.deliveryState(host));
      }
      if (route.target !== undefined) {
        // Forwarded to a host the home engine holds no doc for (a paired Cloud computer):
        // the command id is the host's, and GetCommandStatus is not forwardable, so it
        // cannot be followed. The host has it: from here the session's own status says
        // what happens. Keep the bubble only until the transcript echoes it.
        p.applied = true;
        if (!this.transcriptActive) this.pending.delete(messageId);
        this.pendingChanged();
      } else {
        this.track(commandId, route, messageId);
      }
      if (woke) this.deps.refreshCloud();
    } catch (error) {
      const e = this.core.toError(action, error, this.hostId());
      this.setPending(p, "failed", e);
      throw e;
    } finally {
      if (woke) this.setWaking(-1);
    }
  }

  async retrySend(messageId: string): Promise<void> {
    const p = this.pending.get(messageId);
    if (!p || p.send.state !== "failed") return;
    // A send that failed after it was on the wire may have been taken after all: when the
    // message is in the transcript, it was. Sending it again would run it twice.
    if (this.feed.model.entries.some((e) => e.id === messageId)) {
      this.pending.delete(messageId);
      this.pendingChanged();
      return;
    }
    p.commandId = undefined;
    p.applied = false;
    await this.deliver(p);
  }

  discardSend(messageId: string): string | undefined {
    const p = this.pending.get(messageId);
    if (!p || p.send.state !== "failed") return undefined;
    this.pending.delete(messageId);
    this.pendingChanged();
    return p.input.text;
  }

  /** Forget a pending send without a trace (a session whose creation failed). */
  dropPending(messageId: string): void {
    if (this.pending.delete(messageId)) this.pendingChanged();
  }

  async queueMessage(input: Pick<MessageInput, "text" | "attachments">): Promise<{ id: string }> {
    const action = ACTION.queue;
    const { host } = this.need(action);
    const blocked = this.queueBlocked(host, (input.attachments?.length ?? 0) > 0);
    if (blocked) throw new BackendError("rejected", action, { detail: blocked });
    const params: Record<string, unknown> = { chatId: this.chatId, text: input.text, holdForTurnEnd: true };
    if (input.attachments && input.attachments.length > 0) params.attachments = input.attachments;
    const { value } = await this.core.docCall<{ id?: unknown }>(host, action, "QueueMessage", params);
    if (typeof value?.id !== "string") throw new BackendError("unknown", action, { raw: "QueueMessage answered without an id" });
    return { id: value.id };
  }

  async steer(text: string): Promise<void> {
    const messageId = uuid();
    const { commandId, route } = await this.command(ACTION.steer, { kind: "steer", prompt: text, messageId });
    this.noteCommand({ commandId, kind: "steer", messageId, status: "pending" });
    this.track(commandId, route);
  }

  async stop(): Promise<void> {
    const action = ACTION.stop;
    const { host } = this.need(action);
    // Only the host can stop its agent: a queued interrupt would stop some later turn.
    if (this.core.presenceOf(host) === "offline" && dialable(this.core.deviceView(host)?.device)) {
      throw new BackendError("deviceOffline", action, { deviceName: this.core.deviceName(host) });
    }
    const turn = this.view()?.session?.startedAt ?? 0;
    this.local.set({ ...this.local.get(), stoppingTurn: turn });
    try {
      const { commandId, route } = await this.command(action, { kind: "interrupt" });
      this.noteCommand({ commandId, kind: "interrupt", status: "pending" });
      this.track(commandId, route);
    } catch (error) {
      this.local.set({ ...this.local.get(), stoppingTurn: undefined });
      throw error;
    }
  }

  async respond(requestId: string, answers: UserInputAnswer[]): Promise<void> {
    const hide = (on: boolean) => {
      const next = new Set(this.answering.get());
      if (on) next.add(requestId);
      else next.delete(requestId);
      this.answering.set(next);
    };
    hide(true);
    try {
      const { commandId, route } = await this.command(ACTION.answer, { kind: "respondInput", requestId, answers });
      this.noteCommand({ commandId, kind: "respondInput", status: "pending" });
      this.track(commandId, route);
      // Shown again if the host has not resolved it by then.
      this.core.clock.setTimeout(() => hide(false), ANSWER_HIDE_MS);
    } catch (error) {
      hide(false);
      throw error;
    }
  }

  async limitResume(action: LimitResumeAction): Promise<void> {
    const { host } = this.need(ACTION.resumeTurn);
    await this.core.hostCall(host, ACTION.resumeTurn, "LimitResume", { chatId: this.chatId, action });
  }

  async wakeHost(): Promise<void> {
    const action = ACTION.wakeComputer;
    const { host } = this.need(action);
    if (!this.isCloud(host)) throw new BackendError("unsupported", action);
    this.setWaking(1);
    try {
      await this.core.homeCall(action, "ListHarnesses", { targetDeviceId: host, wakeCloudComputer: true, readinessProbe: true }, { timeoutMs: WAKE_TIMEOUT_MS });
      this.core.noteReachable(host);
      this.deps.refreshCloud();
    } finally {
      this.setWaking(-1);
    }
  }

  // ── queue ──

  async updateQueued(id: string, text: string): Promise<void> {
    const { host } = this.need(ACTION.editQueued);
    await this.core.docCall(host, ACTION.editQueued, "UpdateQueuedMessage", { chatId: this.chatId, id, text });
  }

  async removeQueued(id: string): Promise<void> {
    const { host } = this.need(ACTION.removeQueued);
    await this.core.hostCall(host, ACTION.removeQueued, "RemoveQueuedMessage", { chatId: this.chatId, id });
  }

  async moveQueued(id: string, toIndex: number): Promise<void> {
    const { host } = this.need(ACTION.editQueued);
    await this.core.docCall(host, ACTION.editQueued, "MoveQueuedMessage", { chatId: this.chatId, id, toIndex });
  }

  async sendQueuedNow(id: string): Promise<void> {
    const { host } = this.need(ACTION.send);
    await this.core.hostCall(host, ACTION.send, "SendQueuedMessageNow", { chatId: this.chatId, id });
  }

  async steerQueuedNow(id: string): Promise<void> {
    const { host } = this.need(ACTION.steer);
    await this.core.hostCall(host, ACTION.steer, "SteerQueuedMessageNow", { chatId: this.chatId, id });
  }

  // ── changes ──

  async getCheckout(): Promise<ChatCheckout> {
    const { host } = this.need(ACTION.loadDiff);
    return this.core.hostCall<ChatCheckout>(host, ACTION.loadDiff, "GetChatCheckout", { chatId: this.chatId });
  }

  async getDiff(scope: DiffScope = WORKING_TREE): Promise<CheckoutDiff> {
    const action = ACTION.loadDiff;
    const { chat, host } = this.need(action);
    const cwd = chat.cwd ?? (await this.getCheckout()).path;
    const params: Record<string, unknown> = { cwd, mode: scope.mode, chatId: this.chatId };
    if (scope.baseRef !== undefined) params.baseRef = scope.baseRef;
    if (scope.commitSha !== undefined) params.commitSha = scope.commitSha;
    const diff = await this.core.hostCall<CheckoutDiff>(host, action, "GetCheckoutDiff", params, { timeoutMs: 60_000 });
    return { ...diff, patch: typeof diff?.patch === "string" ? diff.patch : "", files: list(diff?.files) };
  }

  async getFileDiffText(req: { path: string; diff: Pick<CheckoutDiff, "checkoutId" | "cwd" | "checksum">; scope?: DiffScope }): Promise<FileDiffText> {
    const action = ACTION.loadFileDiff;
    const { host } = this.need(action);
    const scope = req.scope ?? WORKING_TREE;
    const params: Record<string, unknown> = {
      checkoutId: req.diff.checkoutId,
      cwd: req.diff.cwd,
      path: req.path,
      mode: scope.mode,
      chatId: this.chatId,
      diffChecksum: req.diff.checksum,
    };
    if (scope.baseRef !== undefined) params.baseRef = scope.baseRef;
    if (scope.commitSha !== undefined) params.commitSha = scope.commitSha;
    return this.core.hostCall<FileDiffText>(host, action, "GetCheckoutFileDiffText", params, { timeoutMs: 60_000 });
  }

  // ── stores ──

  private hostRoute(kind: RouteKind): Route | undefined {
    const host = this.hostId();
    return host === undefined ? undefined : this.core.routeTo(host, kind);
  }

  private makeQueue(): ReadableStore<QueueState> {
    let items: readonly QueuedMessage[] = [];
    let loaded = false;
    let down = false;
    return computed<QueueState>(
      () => ({ status: loaded ? "ready" : down ? "unavailable" : "loading", items }),
      (changed) => {
        const stream = this.core.stream<{ items?: unknown }>({
          method: "WatchQueue",
          params: () => ({ chatId: this.chatId }),
          route: () => {
            const route = this.hostRoute("doc");
            const lost = route === undefined && this.core.workspace.get().loaded;
            if (lost !== down && !loaded) {
              down = lost;
              changed();
            }
            return route;
          },
          onItem: (item) => {
            items = list<QueuedMessage>(item?.items);
            loaded = true;
            down = false;
            changed();
          },
          onDown: () => {
            if (loaded) return;
            down = true;
            changed();
          },
        });
        return () => stream.stop();
      },
      (a, b) => a.status === b.status && a.items === b.items,
      STREAM_LINGER_MS,
      this.core.clock,
    );
  }

  private queueBlocked(host: string, withAttachments = false): string | undefined {
    const needs = withAttachments ? CAP.messageQueueAttachments : CAP.messageQueue;
    const hostCaps = this.core.deviceView(host)?.device.capabilities;
    // A computer the app knows nothing about is taken at its word when asked.
    if (hostCaps && !hostCaps.includes(needs)) return QUEUE_NEEDS_UPDATE;
    const route = this.core.routeTo(host, "doc");
    if (route && route.via !== host) {
      const viaCaps = this.core.deviceView(route.via)?.device.capabilities;
      if (viaCaps && !viaCaps.includes(needs)) return QUEUE_NEEDS_UPDATE;
    }
    return undefined;
  }

  private activityNow(): SessionActivity {
    const core = this.core;
    const view = this.view();
    const host = this.hostId();
    const local = this.local.get();
    const live = view?.nativeIndicator === "working" || view?.nativeIndicator === "awaitingInput";
    let sending = false;
    for (const p of this.pending.values()) {
      if (!p.applied && p.send.state !== "failed" && p.send.state !== "queued") sending = true;
    }
    let sendBlocked: string | undefined;
    const ws = core.workspace.get();
    if (ws.loaded && core.auth.get().status === "signedIn" && (host === undefined ? core.homeId === null : core.routeTo(host, "doc") === undefined)) sendBlocked = NONE_ONLINE;
    const queueBlocked = host !== undefined ? this.queueBlocked(host) : undefined;
    const agents = host !== undefined ? this.deps.agents(host).known() : undefined;
    const agent = agents?.find((a) => a.id === view?.harness);
    const out: SessionActivity = {
      busy: live || sending,
      sending,
      stopping: live && local.stoppingTurn !== undefined && local.stoppingTurn === (view?.session?.startedAt ?? 0),
      canQueue: queueBlocked === undefined,
      canSteer: steersMidTurn(agent),
    };
    if (sendBlocked !== undefined) out.sendBlocked = sendBlocked;
    if (queueBlocked !== undefined) out.queueBlocked = queueBlocked;
    if (live && view?.session?.startedAt !== undefined) out.turnStartedAt = view.session.startedAt;
    if (local.lastCommand) out.lastCommand = local.lastCommand;
    return out;
  }

  private makeActivity(): ReadableStore<SessionActivity> {
    return computed<SessionActivity>(
      () => this.activityNow(),
      (changed) => {
        const core = this.core;
        let host: string | undefined;
        let unAgents: (() => void) | undefined;
        const follow = () => {
          const next = this.hostId();
          if (next !== host) {
            unAgents?.();
            host = next;
            unAgents = next !== undefined ? this.deps.agents(next).store.subscribe(changed) : undefined;
          }
          changed();
        };
        const un = [core.workspace.subscribe(follow), core.connection.subscribe(changed), this.local.subscribe(changed), core.onRouting(changed)];
        follow();
        return () => {
          for (const u of un) u();
          unAgents?.();
        };
      },
      (a, b) =>
        a.busy === b.busy &&
        a.sending === b.sending &&
        a.sendBlocked === b.sendBlocked &&
        a.stopping === b.stopping &&
        a.canQueue === b.canQueue &&
        a.queueBlocked === b.queueBlocked &&
        a.canSteer === b.canSteer &&
        a.turnStartedAt === b.turnStartedAt &&
        a.lastCommand === b.lastCommand,
    );
  }

  private makeDiffStat(): ReadableStore<CheckoutDiffStat | null> {
    let stats: CheckoutDiffStat[] = [];
    const pick = (): CheckoutDiffStat | null => {
      const chat = this.chat();
      if (!chat) return null;
      const found =
        (chat.checkoutId !== undefined ? stats.find((s) => s.checkoutId === chat.checkoutId) : undefined) ?? (chat.cwd !== undefined ? stats.find((s) => s.cwd === chat.cwd) : undefined);
      return found && found.files > 0 ? found : null;
    };
    return computed<CheckoutDiffStat | null>(
      pick,
      (changed) => {
        const stream = this.core.stream<unknown>({
          method: "WatchCheckoutDiffStats",
          params: () => ({}),
          route: () => this.hostRoute("host"),
          onItem: (item) => {
            stats = list<CheckoutDiffStat>(item);
            changed();
          },
        });
        const un = this.core.workspace.subscribe(changed);
        return () => {
          stream.stop();
          un();
        };
      },
      (a, b) => a === b || (a !== null && b !== null && a.checkoutId === b.checkoutId && a.additions === b.additions && a.deletions === b.deletions && a.files === b.files),
      STREAM_LINGER_MS,
      this.core.clock,
    );
  }

  private makePullRequest(): ReadableStore<Loadable<CheckoutChangeRequestStatus>> {
    let live: CheckoutChangeRequestStatus | undefined;
    let liveKey = "";
    let phase: "idle" | "loading" | "ready" | "error" = "idle";
    let error: BackendError | undefined;
    let cache: { key: string; value: Loadable<CheckoutChangeRequestStatus> } | undefined;
    const target = () => {
      const chat = this.chat();
      return chat?.cwd !== undefined ? { cwd: chat.cwd, branch: chat.branch?.trim() || undefined, key: `${chat.deviceId}\n${chat.cwd}\n${chat.branch ?? ""}` } : undefined;
    };
    const now = (): Loadable<CheckoutChangeRequestStatus> => {
      const view = this.view();
      const t = target();
      let data = live && t && liveKey === t.key ? live : undefined;
      // What the registry knows, when the session's computer cannot be asked.
      if (!data && view?.pullRequest) {
        data = { checkoutId: view.chat.checkoutId ?? "", deviceId: view.deviceId, cwd: view.chat.cwd ?? "", branch: view.branch ?? "", changeRequest: view.pullRequest, updatedAt: new Date(view.sortAt).toISOString() };
      }
      const status = data ? (live === data || phase !== "loading" ? "ready" : "loading") : phase === "ready" ? "idle" : phase;
      const key = `${status}|${data ? JSON.stringify(data) : ""}|${error?.message ?? ""}`;
      if (cache?.key === key) return cache.value;
      const value: Loadable<CheckoutChangeRequestStatus> = { status, ...(data ? { data } : {}), ...(status === "error" && error ? { error } : {}) };
      cache = { key, value };
      return value;
    };
    return computed<Loadable<CheckoutChangeRequestStatus>>(
      now,
      (changed) => {
        const stream = this.core.stream<CheckoutChangeRequestStatus>({
          method: "WatchCheckoutChangeRequest",
          params: () => {
            const t = target();
            return t ? { cwd: t.cwd, ...(t.branch !== undefined ? { branch: t.branch } : {}) } : {};
          },
          route: () => {
            const t = target();
            const route = t ? this.hostRoute("host") : undefined;
            return route && t ? { ...route, key: `${route.key}|${t.key}` } : undefined;
          },
          onOpen: () => {
            if (phase === "ready") return;
            phase = "loading";
            changed();
          },
          onItem: (item) => {
            live = item;
            liveKey = target()?.key ?? "";
            phase = "ready";
            error = undefined;
            changed();
          },
          onDown: (cause, willRetry) => {
            if (live && willRetry) return;
            phase = "error";
            error = this.core.toError(ACTION.loadPullRequest, cause, this.hostId());
            changed();
          },
          onNoRoute: () => {
            phase = live ? "ready" : "idle";
            changed();
          },
        });
        const un = this.core.workspace.subscribe(changed);
        return () => {
          stream.stop();
          un();
        };
      },
      Object.is,
      STREAM_LINGER_MS,
      this.core.clock,
    );
  }

  private makeSecretRequests(): ReadableStore<readonly SecretRequest[]> {
    let requests: readonly SecretRequest[] = [];
    const clear = (changed: () => void) => {
      if (requests.length === 0) return;
      requests = [];
      changed();
    };
    return computed<readonly SecretRequest[]>(
      () => requests,
      (changed) => {
        const stream = this.core.stream<{ requests?: unknown } | unknown[]>({
          method: "WatchSecretRequests",
          params: () => ({ chatId: this.chatId }),
          route: () => this.hostRoute("host"),
          onItem: (item) => {
            const next = list<SecretRequest>(Array.isArray(item) ? item : item?.requests).filter((r) => r.chatId === this.chatId);
            if (next.length === 0 && requests.length === 0) return;
            requests = next;
            changed();
          },
          onDown: () => clear(changed),
          onNoRoute: () => clear(changed),
        });
        return () => stream.stop();
      },
      Object.is,
      STREAM_LINGER_MS,
      this.core.clock,
    );
  }
}

// ───────────────────────────── all sessions ─────────────────────────────

export class Sessions {
  private readonly handles = new Map<string, LiveSession>();
  private readonly subagents = new Map<string, ReadableStore<TranscriptState>>();

  constructor(private readonly deps: SessionDeps) {}

  get(chatId: string): LiveSession {
    let handle = this.handles.get(chatId);
    if (!handle) this.handles.set(chatId, (handle = new LiveSession(chatId, this.deps)));
    return handle;
  }

  /** A subagent's transcript: its own doc, watched on the parent session's computer. */
  subagent(chatId: string, subagentRef: string): ReadableStore<TranscriptState> {
    const key = `${chatId}\n${subagentRef}`;
    let store = this.subagents.get(key);
    if (!store) {
      const core = this.deps.core;
      const hostId = () => core.workspace.get().byId.get(chatId)?.deviceId ?? core.localChats.get(chatId)?.deviceId;
      const feed = new TranscriptFeed(core, subagentRef, hostId, "host");
      const none: readonly PendingSend[] = [];
      store = computed<TranscriptState>(
        () => transcriptState(core, feed, hostId(), core.workspace.get().byId.get(chatId), { entries: feed.model.entries, pendingSends: none, waking: false }),
        (changed) => {
          const stopFeed = feed.start(changed);
          const un = core.workspace.subscribe(changed);
          return () => {
            stopFeed();
            un();
          };
        },
        sameTranscriptState,
        STREAM_LINGER_MS,
        core.clock,
      );
      this.subagents.set(key, store);
    }
    return store;
  }

  /** Signed out or switched workspace: nothing a session held belongs to the next one. */
  clear(): void {
    const idle = idleFeeds.get(this.deps.core);
    idleFeeds.delete(this.deps.core);
    if (idle) {
      for (const release of idle.values()) release();
      idle.clear();
    }
    this.handles.clear();
    this.subagents.clear();
  }
}
