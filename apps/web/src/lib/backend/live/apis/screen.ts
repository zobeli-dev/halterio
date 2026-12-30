// The screen API over the edge, through the app server's allowlisted proxy (../edge.ts).
// No engine: the Cloud desktop and Cloud browser work with none of the person's computers
// online.
//
// The page's URL carries a secret. Nothing here logs, stores or rethrows it: errors carry
// the edge's own sentence and HTTP status only.

import type { CloudComputer } from "../../../model/types";
import { createStore } from "../../../store";
import type { ScreenApi, ScreenPage, ScreenTheme, ScreenView } from "../../apis/screen";
import { BackendError, type Loadable } from "../../backend";
import { EDGE_NEEDS_UPDATE, edgeCall, edgeFailure, field, nothingConnected } from "../edge";
import type { LiveApiDeps } from "./deps";

export { EDGE_NEEDS_UPDATE, edgeFailure };

const TRANSITIONAL = new Set(["provisioning", "starting", "stopping", "updating", "deleting"]);
const POLL_BUSY_MS = 3_000;
/** A list read this recently is used as it is when a pane mounts again (a session switch). */
const FRESH_MS = 60_000;
/** The edge waits up to 12 s for the host's page; the proxy gives up at 30 s. */
const PAGE_TIMEOUT_MS = 35_000;
const LIST_TIMEOUT_MS = 20_000;
/** The computer opens the link in a second or two; the edge gives it 25 s. */
const OPEN_TIMEOUT_MS = 35_000;
const OPEN_NEEDS_UPDATE = "Halterio’s servers can’t open links there yet. They need an update.";

export const SCREEN_ACTION = {
  list: "load your Cloud computers",
  start: "start the Cloud computer",
  open: "open the link in the Cloud browser",
  page: (view: ScreenView) => `show the Cloud computer’s ${view}`,
} as const;

/** A computer row as the edge lists it; undefined for anything that isn't one. */
export function parseComputer(raw: unknown): CloudComputer | undefined {
  if (typeof raw !== "object" || raw === null) return undefined;
  const r = raw as Record<string, unknown>;
  if (typeof r.id !== "string" || typeof r.state !== "string") return undefined;
  const str = (v: unknown) => (typeof v === "string" ? v : undefined);
  return {
    id: r.id,
    name: str(r.name) ?? "Cloud computer",
    state: r.state,
    machine: str(r.machine) ?? "",
    createdAt: typeof r.createdAt === "number" ? r.createdAt : 0,
    error: str(r.error),
    failedAction: str(r.failedAction),
    address: str(r.address),
    deviceId: str(r.deviceId),
    version: str(r.version),
    ...(typeof r.stoppedAt === "number" && Number.isFinite(r.stoppedAt) ? { stoppedAt: r.stoppedAt } : {}),
    ...(typeof r.provider === "string" && r.provider !== "" ? { provider: r.provider } : {}),
    ...(typeof r.screen === "boolean" ? { screen: r.screen } : {}),
    ...(typeof r.stoppedDiskDays === "number" && r.stoppedDiskDays > 0 ? { stoppedDiskDays: r.stoppedDiskDays } : {}),
  };
}

/** The edge's screen reply. Only an https page is ever handed on (the edge checks the host too). */
export function parsePage(body: unknown): ScreenPage | undefined {
  if (field(body, "pending") === true) return { kind: "pending" };
  const url = field(body, "url");
  const expiresAt = field(body, "expiresAt");
  if (typeof url !== "string" || !url.startsWith("https://")) return undefined;
  return { kind: "page", url, expiresAt: typeof expiresAt === "number" ? expiresAt : 0 };
}

export function screen(deps: LiveApiDeps): ScreenApi {
  const { core } = deps;
  let timer: unknown;
  let active = false;
  let seq = 0;
  let inflight: Promise<readonly CloudComputer[]> | undefined;
  let loadedAt = Number.NEGATIVE_INFINITY;

  const clearTimer = () => {
    if (timer !== undefined) core.clock.clearTimeout(timer);
    timer = undefined;
  };

  const load = (): Promise<readonly CloudComputer[]> => {
    if (inflight) return inflight;
    const mine = ++seq;
    clearTimer();
    const before = store.get();
    if (before.status !== "ready") store.set({ status: "loading", data: before.data });
    const run = (async () => {
      const reply = await edgeCall(core, SCREEN_ACTION.list, "GET", (org) => `/cloud/${encodeURIComponent(org)}/computers`, undefined, LIST_TIMEOUT_MS);
      // Cloud isn't offered to this account (the edge's 404 "Cloud isn't available for this
      // account"): it has no Cloud computers. Any other failure leaves the list unknown.
      if (reply.status === 404 && field(reply.body, "error") === "not_found") return [];
      if (nothingConnected(reply)) return [];
      if (reply.status !== 200) throw edgeFailure(SCREEN_ACTION.list, reply, "list");
      const rows = field(reply.body, "computers");
      return (Array.isArray(rows) ? rows : []).flatMap((r) => parseComputer(r) ?? []);
    })().then(
      (list) => {
        if (mine === seq) {
          loadedAt = core.clock.now();
          store.set({ status: "ready", data: list });
          if (active && list.some((c) => TRANSITIONAL.has(c.state))) timer = core.clock.setTimeout(() => void load().catch(() => undefined), POLL_BUSY_MS);
        }
        return list;
      },
      (error: unknown) => {
        const e = error instanceof BackendError ? error : new BackendError("unknown", SCREEN_ACTION.list, { raw: String(error) });
        if (mine === seq) store.set({ status: "error", data: store.get().data, error: e });
        throw e;
      },
    );
    const tracked = run.finally(() => {
      if (inflight === tracked) inflight = undefined;
    });
    inflight = tracked;
    return tracked;
  };

  const store = createStore<Loadable<readonly CloudComputer[]>>(
    { status: "idle" },
    {
      lingerMs: 2_000,
      clock: core.clock,
      onActive: () => {
        active = true;
        const current = store.get();
        const settled = current.status === "ready" && !current.data?.some((c) => TRANSITIONAL.has(c.state));
        if (!settled || core.clock.now() - loadedAt >= FRESH_MS) void load().catch(() => undefined);
        return () => {
          active = false;
          clearTimer();
        };
      },
    },
  );

  return {
    computers: store,
    refresh: load,
    async start(computerId) {
      const reply = await edgeCall(core, SCREEN_ACTION.start, "POST", (org) => `/cloud/${encodeURIComponent(org)}/computers/${encodeURIComponent(computerId)}/start`, {}, LIST_TIMEOUT_MS);
      if (reply.status < 200 || reply.status >= 300) throw edgeFailure(SCREEN_ACTION.start, reply, "start");
      void load().catch(() => undefined);
    },
    async page(computerId: string, view: ScreenView, theme: ScreenTheme) {
      const action = SCREEN_ACTION.page(view);
      const reply = await edgeCall(core, action, "POST", (org) => `/cloud/${encodeURIComponent(org)}/computers/${encodeURIComponent(computerId)}/screen`, { view, theme }, PAGE_TIMEOUT_MS);
      if (reply.status !== 200) throw edgeFailure(action, reply, "page");
      const page = parsePage(reply.body);
      if (!page) throw new BackendError("rejected", action, { detail: "The Cloud computer’s screen came back without a secure address.", raw: "no https url" });
      return page;
    },
    async open(computerId, url) {
      const reply = await edgeCall(core, SCREEN_ACTION.open, "POST", (org) => `/cloud/${encodeURIComponent(org)}/computers/${encodeURIComponent(computerId)}/open`, { url }, OPEN_TIMEOUT_MS);
      if (reply.status === 200) return;
      // An edge from before the route.
      if (reply.status === 404 && field(reply.body, "error") !== "unknown_computer") throw new BackendError("rejected", SCREEN_ACTION.open, { detail: OPEN_NEEDS_UPDATE, raw: "HTTP 404" });
      throw edgeFailure(SCREEN_ACTION.open, reply, "other");
    },
  };
}
