// LiveBackend: Cloud sandboxes (../../apis/sandbox.ts). A session's calls go to its
// record's host (the session's computer), straight or forwarded by the home engine; the
// account's list and its start, stop and delete go to the edge, which answers with
// none of the person's computers online.

import { BackendError } from "../../errors";
import {
  SANDBOX_ACTION,
  edgeSandboxBusy,
  parseOutputPage,
  parseSandboxRun,
  parseSandboxRuns,
  parseSettings,
  parseWatchItem,
  type AccountSandboxes,
  type SandboxApi,
} from "../../apis/sandbox";
import { parseChangedFile, parseSessionSandbox } from "../../../model/cloud-sandbox";
import { EdgeCloud } from "../cloud-edge";
import { loadable } from "../files";
import type { LiveApiDeps } from "./deps";

const POLL_BUSY_MS = 3_000;
const POLL_IDLE_MS = 30_000;
/** Release waits for the edge's stop; a stop of a run waits up to 15 s on the host. */
const SLOW_MS = 60_000;
const OUTPUT_LIMIT = 64 * 1024;

const hidden = (): boolean => typeof document !== "undefined" && document.visibilityState === "hidden";

export function sandbox({ core }: LiveApiDeps): SandboxApi {
  const edge = new EdgeCloud(core);

  /** Where a session's sandbox calls go: its record's host, else the session's computer. */
  const hostOf = (chatId: string): string | undefined => {
    const view = core.workspace.get().byId.get(chatId);
    return view?.sandbox?.hostDeviceId ?? view?.deviceId ?? core.localChats.get(chatId)?.deviceId;
  };
  const call = <T>(chatId: string, action: string, method: string, params: Record<string, unknown>, timeoutMs?: number): Promise<T> => {
    const host = hostOf(chatId);
    if (host === undefined) {
      if (core.auth.get().status !== "signedIn") return Promise.reject(new BackendError("signedOut", action));
      return Promise.reject(new BackendError("notFound", action));
    }
    return core.hostCall<T>(host, action, method, params, timeoutMs !== undefined ? { timeoutMs } : {});
  };

  // ── the account's ──
  let wakeOnShow: (() => void) | undefined;
  const list = loadable<AccountSandboxes>(core, {
    action: SANDBOX_ACTION.list,
    fetch: () => edge.sandboxes(SANDBOX_ACTION.list),
    pollMs: (data) => {
      if (!data.available) return undefined;
      // A hidden page doesn't poll; it looks again when it shows.
      if (hidden()) {
        if (!wakeOnShow && typeof document !== "undefined") {
          const onShow = () => {
            if (hidden()) return;
            document.removeEventListener("visibilitychange", onShow);
            wakeOnShow = undefined;
            void list.refresh();
          };
          wakeOnShow = onShow;
          document.addEventListener("visibilitychange", onShow);
        }
        return undefined;
      }
      return data.sandboxes.some((s) => edgeSandboxBusy(s.state)) ? POLL_BUSY_MS : POLL_IDLE_MS;
    },
  });
  const after = async (work: Promise<void>): Promise<void> => {
    try {
      await work;
    } finally {
      void list.refresh();
    }
  };

  /** `{sandbox}` for one the session added by name; nothing for its first (§10.4). */
  const which = (sandbox: string | undefined): { sandbox?: string } => (sandbox !== undefined ? { sandbox } : {});

  return {
    async runs(chatId, sandbox) {
      return parseSandboxRuns(await call<unknown>(chatId, SANDBOX_ACTION.runs, "CloudSandboxRuns", { chatId, ...which(sandbox) }), chatId);
    },

    async output(chatId, runId, at, limit = OUTPUT_LIMIT, sandbox) {
      const read = async (offset: number, fromEnd: boolean) =>
        parseOutputPage(await call<unknown>(chatId, SANDBOX_ACTION.output, "CloudSandboxOutput", { chatId, runId, ...which(sandbox), offset, limit, ...(fromEnd ? { fromEnd: true } : {}) }), runId, offset);
      if (at !== "end") return read(at, false);
      const page = await read(0, true);
      // An older host doesn't know `fromEnd` and read from the start: ask for the end.
      if (page.offset === 0 && page.total > limit) return read(page.total - limit, false);
      return page;
    },

    watchRun(chatId, runId, offset, handlers, sandbox) {
      let ended = false;
      // Where the host said the next item starts: a dropped watch resumes there.
      let resume: number | undefined;
      const stream = core.stream<unknown>({
        method: "WatchCloudSandboxRun",
        params: () => ({ chatId, runId, ...which(sandbox), offset: resume ?? offset() }),
        route: () => {
          const host = hostOf(chatId);
          return host === undefined ? undefined : core.routeTo(host, "host");
        },
        onOpen: handlers.onOpen,
        onItem: (raw) => {
          const item = parseWatchItem(raw);
          if (!item || ended) return;
          if (item.event === "output") {
            if (item.nextOffset !== undefined) resume = item.nextOffset;
            handlers.onOutput(item.offset, item.data, item.nextOffset);
            return;
          }
          ended = true;
          handlers.onEnd(item.run);
          stream.stop();
        },
        onDown: (error, willRetry) => {
          if (ended) return;
          handlers.onDown?.(core.toError(SANDBOX_ACTION.watch, error, hostOf(chatId)), willRetry);
        },
        onNoRoute: () => handlers.onDown?.(core.noRoute(SANDBOX_ACTION.watch, hostOf(chatId)), true),
      });
      return { stop: () => stream.stop() };
    },

    async stopRun(chatId, runId, sandbox) {
      const reply = await call<unknown>(chatId, SANDBOX_ACTION.stopRun, "CloudSandboxStopRun", { chatId, runId, ...which(sandbox) }, SLOW_MS);
      const run = parseSandboxRun(reply);
      if (!run) throw new BackendError("unknown", SANDBOX_ACTION.stopRun, { raw: "CloudSandboxStopRun answered without a run" });
      return run;
    },

    async patch(chatId, action, sandbox) {
      const reply = await call<{ applied?: unknown; files?: unknown }>(chatId, action === "apply" ? SANDBOX_ACTION.apply : SANDBOX_ACTION.drop, "CloudSandboxPatch", { chatId, ...which(sandbox), action });
      const files = Array.isArray(reply?.files) ? reply.files.flatMap((f) => parseChangedFile(f) ?? []) : [];
      return { applied: reply?.applied === true, files };
    },

    async release(chatId, options = {}) {
      const remove = options.delete === true;
      const reply = await call<{ sandbox?: unknown }>(chatId, remove ? SANDBOX_ACTION.delete : SANDBOX_ACTION.stop, "CloudSandboxRelease", { chatId, ...which(options.sandbox), delete: remove }, SLOW_MS);
      void list.refresh();
      return parseSessionSandbox(chatId, reply?.sandbox) ?? null;
    },

    async settings(deviceId) {
      return parseSettings(await core.hostCall<unknown>(deviceId, SANDBOX_ACTION.settings, "GetCloudSandboxSettings", {}));
    },

    async setSettings(deviceId, patch) {
      const params: Record<string, unknown> = {};
      if (patch.enabled !== undefined) params.enabled = patch.enabled;
      if (patch.localSessions !== undefined) params.localSessions = patch.localSessions;
      return parseSettings(await core.hostCall<unknown>(deviceId, SANDBOX_ACTION.setSettings, "SetCloudSandboxSettings", params));
    },

    list,
    refresh: () => list.refresh(),
    start: (id) => after(edge.sandboxAction(SANDBOX_ACTION.start, id, "start")),
    stop: (id) => after(edge.sandboxAction(SANDBOX_ACTION.stop, id, "stop")),
    remove: (id) => after(edge.deleteSandbox(SANDBOX_ACTION.delete, id)),
  };
}
