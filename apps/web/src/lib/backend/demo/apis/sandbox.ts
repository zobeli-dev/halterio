// The demo's Cloud sandboxes (apis/sandbox.ts) over fixtures/sandboxes.ts: the records on
// sessions, their runs and output (the benchmark's live run grows while the demo plays),
// and the account's list as the edge would give it, with the sandboxes whose session this
// app doesn't list. A session may have several sandboxes (its first, and named ones): each
// call that takes `sandbox` acts on that one, and a run is found in whichever ran it.
//
// `?demoFail=` kinds:
//   sandbox        the host refuses: runs, output, stop, release, patch
//   sandboxPatch   the held changes no longer apply (Apply fails, the changes stay)
//   sandboxList    the edge's list fails
//   sandboxAction  the edge refuses Start, Stop and Delete
//   sandboxNoRoute the edge has no sandbox routes (an older edge): nothing shows

import { createStore } from "../../../store";
import { allSandboxes, findSandbox, portsShown, type SessionSandbox } from "../../../model/cloud-sandbox";
import { BackendError } from "../../errors";
import type { Loadable } from "../../backend";
import { NO_SANDBOXES, SANDBOX_ACTION, type AccountSandbox, type AccountSandboxes, type SandboxApi, type SandboxRun, type SandboxSettings } from "../../apis/sandbox";
import { BENCH_LIVE_MORE, HOST_NOTES, RUN, SANDBOX_LIMIT, SESSION_LIMIT, WORKSTATION, edgeView, runOutput, runSummary, slotKey } from "../fixtures/sandboxes";
import { CLOUD, MAC, S } from "../data";
import type { DemoApiDeps } from "./deps";

const TAIL = 16 * 1024;
const PAGE = 64 * 1024;
const enc = new TextEncoder();
const dec = new TextDecoder();

export function sandbox(deps: DemoApiDeps): SandboxApi {
  const { world } = deps.sandboxes;
  /** Output so far, by run, as bytes (offsets are bytes). */
  const outputs = new Map<string, Uint8Array>();
  const outputOf = (runId: string): Uint8Array => {
    let bytes = outputs.get(runId);
    if (!bytes) {
      bytes = enc.encode(runOutput(runId));
      outputs.set(runId, bytes);
    }
    return bytes;
  };
  /** Watchers of live runs, by run. */
  const watchers = new Map<string, Set<{ push(offset: number, data: string): void; end(run: SandboxRun | undefined): void }>>();
  const settings = new Map<string, SandboxSettings>([
    [CLOUD, { enabled: true, localSessions: false }],
    [MAC, { enabled: true, localSessions: true }],
    [WORKSTATION, { enabled: true, localSessions: true }],
  ]);
  /** Edge states this demo moved (start, stop), by sandbox id; the orphans' too. */
  const edgeStates = new Map<string, string>();
  const removed = new Set<string>();

  /** One sandbox's runs: the session's first (`name` undefined) or a named one. */
  const runsOf = (chatId: string, name?: string): SandboxRun[] => world.runs.get(slotKey(chatId, name)) ?? [];
  /** The session's sandboxes' names (undefined: its first). */
  const namesOf = (chatId: string): (string | undefined)[] => {
    const rec = record(chatId);
    return rec ? allSandboxes(rec).map((s) => s.name) : [undefined];
  };
  /** A run, in whichever of the session's sandboxes ran it (§10.4). */
  const findRun = (chatId: string, runId: string, action: string): { run: SandboxRun; name: string | undefined } => {
    for (const name of namesOf(chatId)) {
      const run = runsOf(chatId, name).find((r) => r.id === runId);
      if (run) return { run, name };
    }
    throw new BackendError("notFound", action, { detail: "That run isn’t this session’s." });
  };
  const withOutput = (run: SandboxRun): SandboxRun => {
    const bytes = outputOf(run.id);
    const tail = bytes.length > TAIL ? dec.decode(bytes.subarray(bytes.length - TAIL)) : dec.decode(bytes);
    return { ...run, outputBytes: bytes.length, tail };
  };
  const record = (chatId: string): SessionSandbox | undefined => deps.sandboxes.get(chatId);
  /** One of the session's sandboxes, without its others. */
  const one = (chatId: string, name: string | undefined): SessionSandbox | undefined => {
    const rec = record(chatId);
    return rec ? findSandbox(rec, name) : undefined;
  };
  /** Write one sandbox back into the session's record, as its host would. */
  const setOne = (chatId: string, name: string | undefined, next: SessionSandbox) => {
    const rec = record(chatId);
    if (!rec) return;
    const { others: _others, ...bare } = next;
    if (rec.name === name) {
      deps.sandboxes.set(chatId, { ...bare, ...(rec.others ? { others: rec.others } : {}) });
      return;
    }
    deps.sandboxes.set(chatId, { ...rec, others: (rec.others ?? []).map((o) => (o.name === name ? bare : o)), updatedAt: next.updatedAt });
  };
  const hostCheck = (chatId: string, action: string) => {
    deps.check(action, "sandbox");
    deps.checkHost(chatId, action);
  };
  /** Put a run's new shape in its sandbox's runs and record. */
  const updateRun = (chatId: string, name: string | undefined, next: SandboxRun) => {
    const runs = runsOf(chatId, name).map((r) => (r.id === next.id ? next : r));
    world.runs.set(slotKey(chatId, name), runs);
    const rec = one(chatId, name);
    if (!rec) return;
    const summaries = runs.slice(0, 10).map(runSummary);
    const live = summaries.find((r) => r.endedAt === undefined && !r.background) ?? summaries.find((r) => r.endedAt === undefined);
    setOne(chatId, name, {
      ...rec,
      state: live ? "running" : rec.state === "running" ? "idle" : rec.state,
      rawState: live ? "running" : rec.state === "running" ? "idle" : rec.rawState,
      runs: summaries,
      ...(live ?? summaries[0] ? { run: live ?? summaries[0] } : {}),
      liveRuns: summaries.filter((r) => r.background && r.endedAt === undefined).length,
      updatedAt: deps.now(),
    });
  };
  const endRun = (chatId: string, name: string | undefined, run: SandboxRun, how: { stopped?: boolean }) => {
    if (run.endedAt !== undefined) return run;
    const at = deps.now();
    const ended: SandboxRun = { ...run, endedAt: at, durationMs: at - run.startedAt, stopped: how.stopped === true, patch: run.background ? "skipped" : "none" };
    updateRun(chatId, name, ended);
    for (const w of watchers.get(run.id) ?? []) w.end(withOutput(ended));
    watchers.delete(run.id);
    return ended;
  };

  // The benchmark's live run grows while the demo plays (frozen at `demoSpeed=0`).
  void (async () => {
    for (const line of BENCH_LIVE_MORE) {
      if (!(await deps.sleep(2_400))) return;
      const run = runsOf(S.bench).find((r) => r.id === RUN.benchLive);
      if (!run || run.endedAt !== undefined) return;
      const before = outputOf(RUN.benchLive);
      const add = enc.encode(`${line}\n`);
      const next = new Uint8Array(before.length + add.length);
      next.set(before);
      next.set(add, before.length);
      outputs.set(RUN.benchLive, next);
      for (const w of watchers.get(RUN.benchLive) ?? []) w.push(before.length, `${line}\n`);
    }
  })();

  // ── the account's list, as the edge gives it ──
  const titleOf = (chatId: string) => deps.chat(chatId)?.title;
  const hostNameOf = (deviceId: string) => deps.devices().find((d) => d.id === deviceId)?.name;
  const accountList = (): AccountSandboxes => {
    // No cloud provider connected: the edge has none to list.
    const providers = deps.cloud.providers.get().data;
    if (providers?.supported && providers.connections.length === 0) {
      deps.use.running("sandboxes", []);
      return NO_SANDBOXES;
    }
    const fromRecords = deps.sandboxes
      .list()
      .flatMap((r) => allSandboxes(r))
      .flatMap((r) => edgeView(r, titleOf(r.sessionId), hostNameOf(r.hostDeviceId), deps.t0) ?? []);
    const all: AccountSandbox[] = [...fromRecords, ...world.orphans]
      .filter((s) => !removed.has(s.id))
      .map((s) => (edgeStates.has(s.id) ? { ...s, state: edgeStates.get(s.id) as string } : s));
    const running = all.filter((s) => s.state === "provisioning" || s.state === "starting" || s.state === "ready");
    deps.use.running("sandboxes", running.map((s) => s.provider ?? "boat"));
    // The edge names no limit any more, but still sends one for released apps.
    const use = deps.use.store.get();
    return {
      sandboxes: all,
      limit: use ? (use.maxRunning ?? 1000) : SANDBOX_LIMIT,
      running: running.length,
      sessionLimit: use ? (use.maxRunning ?? 1000) : SESSION_LIMIT,
      machines: [
        { id: "small", vcpu: 2, memoryGb: 4 },
        { id: "default", vcpu: 4, memoryGb: 8 },
        { id: "large", vcpu: 8, memoryGb: 16 },
      ],
      gpu: false,
      available: true,
    };
  };
  const list = createStore<Loadable<AccountSandboxes>>(
    { status: "idle" },
    {
      onActive(store) {
        let live = true;
        const load = async () => {
          if (store.get().status !== "ready") store.set({ status: "loading", ...(store.get().data ? { data: store.get().data } : {}) });
          try {
            // The edge needs no computer online.
            if (deps.failing("sandboxList")) throw new BackendError("rejected", SANDBOX_ACTION.list, { detail: "Halterio’s servers didn’t answer. Try again in a minute." });
            const data = deps.failing("sandboxNoRoute") ? NO_SANDBOXES : await deps.later(accountList, 200);
            if (live) store.set({ status: "ready", data });
          } catch (cause) {
            if (live) store.set({ status: "error", ...(store.get().data ? { data: store.get().data } : {}), error: cause instanceof BackendError ? cause : new BackendError("unknown", SANDBOX_ACTION.list) });
          }
        };
        void load();
        // The workspace changes the records: the list follows, as a poll would.
        const off = setInterval(() => {
          if (live && store.get().status === "ready" && !deps.failing("sandboxNoRoute")) store.set({ status: "ready", data: accountList() });
        }, 1_000);
        return () => {
          live = false;
          clearInterval(off);
        };
      },
    },
  );
  const relist = () => {
    if (list.get().status === "ready" && !deps.failing("sandboxNoRoute")) list.set({ status: "ready", data: accountList() });
  };
  /** The session and sandbox name of an edge id. */
  const sandboxOf = (id: string): { chatId: string; name: string | undefined } | undefined => {
    for (const rec of deps.sandboxes.list()) {
      const found = allSandboxes(rec).find((s) => s.sandboxId === id);
      if (found) return { chatId: rec.sessionId, name: found.name };
    }
    return undefined;
  };
  const setRecordState = (at: { chatId: string; name: string | undefined } | undefined, state: SessionSandbox["state"]) => {
    if (at === undefined) return;
    const rec = one(at.chatId, at.name);
    // A stopped sandbox lists no ports (§10.2).
    if (rec) setOne(at.chatId, at.name, { ...rec, state, rawState: state, ...(portsShown(state) ? {} : { ports: [] }), updatedAt: deps.now() });
  };
  const endAll = (chatId: string, name: string | undefined) => {
    for (const run of runsOf(chatId, name)) if (run.endedAt === undefined) endRun(chatId, name, run, { stopped: true });
  };
  /** What a host leaves of a deleted sandbox (§10.3): the old id, the message, the runs; no ports or held changes. */
  const tombstone = (chatId: string, name: string | undefined, message: string) => {
    if (!one(chatId, name)) return;
    endAll(chatId, name);
    const rec = one(chatId, name);
    if (!rec) return;
    const { heldPatch: _held, ...rest } = rec;
    setOne(chatId, name, { ...rest, state: "deleted", rawState: "deleted", message, ports: [], liveRuns: 0, updatedAt: deps.now() });
  };
  const edgeAction = (id: string, action: string) => {
    if (deps.failing("sandboxAction")) throw new BackendError("rejected", action, { detail: "Boat refused the start: too many starts this minute; try again later." });
    if (!accountList().sandboxes.some((s) => s.id === id)) throw new BackendError("rejected", action, { detail: "That sandbox isn’t on your account any more." });
  };

  return {
    async runs(chatId, name) {
      hostCheck(chatId, SANDBOX_ACTION.runs);
      return deps.later(() => {
        const rec = one(chatId, name);
        // Asked without a name: the session's named ones too, without their runs.
        const top = record(chatId);
        const others = name === undefined && top ? allSandboxes(top).flatMap(({ others: _o, ...s }) => (s.name !== undefined ? [{ ...s, runs: [] }] : [])) : [];
        return { sandbox: rec ?? null, hoursUsed: rec ? rec.seconds / 3600 : null, runs: runsOf(chatId, name).map(withOutput), others, ...(deps.use.store.get() ? {} : { sessionLimit: SESSION_LIMIT }) };
      }, 240);
    },

    async output(chatId, runId, at, limit = PAGE) {
      hostCheck(chatId, SANDBOX_ACTION.output);
      const { run, name } = findRun(chatId, runId, SANDBOX_ACTION.output);
      // A deleted sandbox's logs went with it (the host drops them): nothing to read.
      const bytes = one(chatId, name)?.state === "deleted" ? new Uint8Array() : outputOf(runId);
      const size = Math.max(1, Math.min(limit, 1024 * 1024));
      // `fromEnd`: the last `limit` bytes, starting after a character cut at the start.
      let from = at === "end" ? Math.max(0, bytes.length - size) : Math.max(0, Math.min(at, bytes.length));
      if (at === "end") while (from > 0 && from < bytes.length && ((bytes[from] ?? 0) & 0xc0) === 0x80) from++;
      const to = Math.min(bytes.length, from + size);
      return deps.later(() => ({ runId, data: dec.decode(bytes.subarray(from, to)), offset: from, nextOffset: to, total: bytes.length, done: to >= bytes.length && run.endedAt !== undefined, exitCode: run.exitCode ?? null, live: run.endedAt === undefined }), 120);
    },

    watchRun(chatId, runId, offset, handlers) {
      let stopped = false;
      const watcher = {
        push: (at: number, data: string) => {
          if (!stopped) handlers.onOutput(at, data, at + enc.encode(data).length);
        },
        end: (run: SandboxRun | undefined) => {
          if (stopped) return;
          stopped = true;
          handlers.onEnd(run);
        },
      };
      void (async () => {
        try {
          hostCheck(chatId, SANDBOX_ACTION.watch);
        } catch (cause) {
          handlers.onDown?.(cause instanceof BackendError ? cause : new BackendError("unknown", SANDBOX_ACTION.watch), true);
          return;
        }
        await deps.sleep(150);
        if (stopped) return;
        handlers.onOpen?.();
        const run = namesOf(chatId)
          .flatMap((name) => runsOf(chatId, name))
          .find((r) => r.id === runId);
        const bytes = outputOf(runId);
        // The backlog, in 64 KiB items as the host sends it, each saying where the next starts.
        for (let at = Math.max(0, offset()); at < bytes.length && !stopped; at += PAGE) {
          const to = Math.min(bytes.length, at + PAGE);
          handlers.onOutput(at, dec.decode(bytes.subarray(at, to)), to);
        }
        if (!run || run.endedAt !== undefined) {
          watcher.end(run ? withOutput(run) : undefined);
          return;
        }
        let set = watchers.get(runId);
        if (!set) watchers.set(runId, (set = new Set()));
        set.add(watcher);
      })();
      return {
        stop: () => {
          stopped = true;
          watchers.get(runId)?.delete(watcher);
        },
      };
    },

    async stopRun(chatId, runId) {
      hostCheck(chatId, SANDBOX_ACTION.stopRun);
      const { run, name } = findRun(chatId, runId, SANDBOX_ACTION.stopRun);
      await deps.sleep(700);
      return withOutput(endRun(chatId, name, run, { stopped: true }));
    },

    async patch(chatId, action, name) {
      hostCheck(chatId, action === "apply" ? SANDBOX_ACTION.apply : SANDBOX_ACTION.drop);
      const rec = one(chatId, name);
      const held = rec?.heldPatch;
      if (!rec || !held) throw new BackendError("rejected", SANDBOX_ACTION.apply, { detail: "There are no held changes." });
      await deps.sleep(500);
      if (action === "apply" && deps.failing("sandboxPatch")) {
        throw new BackendError("rejected", SANDBOX_ACTION.apply, { detail: "They no longer apply: benches/fixtures/README.md changed in the session’s folder since." });
      }
      const { heldPatch: _gone, ...rest } = rec;
      setOne(chatId, name, { ...rest, updatedAt: deps.now() });
      return { applied: action === "apply", files: action === "apply" ? held.files : [] };
    },

    async release(chatId, options = {}) {
      const remove = options.delete === true;
      const name = options.sandbox;
      hostCheck(chatId, remove ? SANDBOX_ACTION.delete : SANDBOX_ACTION.stop);
      const rec = one(chatId, name);
      if (!rec) return record(chatId) ?? null;
      endAll(chatId, name);
      if (remove) {
        await deps.sleep(600);
        if (rec.sandboxId) removed.add(rec.sandboxId);
        tombstone(chatId, name, HOST_NOTES.deletedHere);
        relist();
        return record(chatId) ?? null;
      }
      const at = { chatId, name };
      setRecordState(at, "stopping");
      relist();
      await deps.sleep(900);
      setRecordState(at, "stopped");
      relist();
      return record(chatId) ?? null;
    },

    async settings(deviceId) {
      deps.check(SANDBOX_ACTION.settings, "sandboxSettings");
      if (deps.presence(deviceId) !== "online") throw new BackendError("deviceOffline", SANDBOX_ACTION.settings, { deviceName: hostNameOf(deviceId) });
      return deps.later(() => settings.get(deviceId) ?? { enabled: true, localSessions: false }, 160);
    },

    async setSettings(deviceId, patch) {
      deps.check(SANDBOX_ACTION.setSettings, "sandboxSettings");
      if (deps.presence(deviceId) !== "online") throw new BackendError("deviceOffline", SANDBOX_ACTION.setSettings, { deviceName: hostNameOf(deviceId) });
      const next = { ...(settings.get(deviceId) ?? { enabled: true, localSessions: false }), ...patch };
      settings.set(deviceId, next);
      return deps.later(next, 220);
    },

    list,
    async refresh() {
      relist();
    },
    async start(id) {
      edgeAction(id, SANDBOX_ACTION.start);
      deps.use.startCheck(SANDBOX_ACTION.start);
      const at = sandboxOf(id);
      edgeStates.set(id, "starting");
      setRecordState(at, "starting");
      relist();
      await deps.sleep(1_400);
      edgeStates.delete(id);
      if (at === undefined) edgeStates.set(id, "ready");
      setRecordState(at, "idle");
      relist();
    },
    async stop(id) {
      edgeAction(id, SANDBOX_ACTION.stop);
      const at = sandboxOf(id);
      if (at !== undefined) endAll(at.chatId, at.name);
      edgeStates.set(id, "stopping");
      setRecordState(at, "stopping");
      relist();
      await deps.sleep(1_000);
      edgeStates.delete(id);
      if (at === undefined) edgeStates.set(id, "stopped");
      setRecordState(at, "stopped");
      relist();
    },
    async remove(id) {
      edgeAction(id, SANDBOX_ACTION.delete);
      const at = sandboxOf(id);
      edgeStates.set(id, "deleting");
      relist();
      await deps.sleep(900);
      removed.add(id);
      edgeStates.delete(id);
      // The host hears it from the edge and keeps a record that says so for a day.
      if (at !== undefined) tombstone(at.chatId, at.name, HOST_NOTES.deletedElsewhere);
      relist();
    },
  };
}

