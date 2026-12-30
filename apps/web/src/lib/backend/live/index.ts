// The LiveBackend: the `Backend` contract over the registry socket, relay links to
// engines, and the app server's /auth and /api routes (docs/design/web-app.md §3).
//
//   core.ts       sign-in state, sockets, home engine, workspace snapshot, routing
//   workspace.ts  registry rows and engine streams → the input of `buildWorkspace`
//   session.ts    one session: transcript, queue, question, activity, sends, changes
//   create.ts     a new session and its first message
//   catalog.ts    what one computer offers
//   cloud.ts      Cloud computers and billing, through the home engine
//   files.ts      image upload and download; values fetched on demand
//   apis/         the surface APIs (backend.ts `SurfaceApis`), one file each
//
// The stores and handles live as long as the backend object. `start()` after `dispose()`
// (React StrictMode) dials again and every subscribed store picks its stream back up.

import type { ChangeRequestDetail, ChatConfig } from "../../model/types";
import { uuid } from "../../protocol/ids";
import { buildApis } from "../apis/build";
import { ACTION, BackendError, type Backend, type Org } from "../backend";
import * as LIVE_APIS from "./apis";
import { LiveCatalog } from "./catalog";
import { LiveCloud } from "./cloud";
import { Core, type LiveBackendOptions } from "./core";
import { createSession } from "./create";
import { readAttachment, uploadImage } from "./files";
import { Sessions } from "./session";

export type { LiveBackendOptions } from "./core";

/** The config as the chat row keeps it: `autoApprove` rides runs only. */
export function rowConfig(config: ChatConfig): ChatConfig {
  const { autoApprove: _run, ...row } = config;
  return row;
}

export function createLiveBackend(options: LiveBackendOptions = {}): Backend {
  const core = new Core(options);
  const catalogs = new Map<string, LiveCatalog>();
  const catalog = (deviceId: string): LiveCatalog => {
    let c = catalogs.get(deviceId);
    if (!c) catalogs.set(deviceId, (c = new LiveCatalog(core, deviceId)));
    return c;
  };
  const cloud = new LiveCloud(core);

  const setSessionConfig = async (chatId: string, config: ChatConfig): Promise<void> => {
    await core.mutate(ACTION.changeAgent, { op: "setChatConfig", chatId, config: rowConfig(config) });
  };

  const sessions = new Sessions({
    core,
    agents: (deviceId) => {
      const c = catalog(deviceId);
      return { known: () => c.knownAgents(), store: c.agents };
    },
    setSessionConfig,
    refreshCloud: () => void cloud.computers.refresh(),
  });

  const mutate = async (action: string, op: Record<string, unknown>): Promise<void> => {
    await core.mutate(action, op);
  };

  return {
    ...buildApis(LIVE_APIS, { core, sessions, catalog, cloud }),
    kind: "live",
    start: () => core.start(),
    dispose: () => core.dispose(),

    auth: core.auth,
    signIn: (opts) => core.signIn(opts),
    async signOut() {
      await core.signOut();
      sessions.clear();
    },
    async selectWorkspace(orgId) {
      await core.chooseWorkspace(ACTION.switchWorkspace, { organizationId: orgId });
      sessions.clear();
    },
    async createWorkspace(name) {
      await core.chooseWorkspace(ACTION.createWorkspace, { name: name.trim() });
      sessions.clear();
    },

    connection: core.connection,
    accountLock: {
      view: core.accountLock,
      approve: (id, code) => core.lockDevice().approve(id, code),
      deny: (id) => core.lockDevice().deny(id),
      recover: (code) => core.lockDevice().recover(code),
      enable: () => core.lockDevice().enable(),
      disable: () => core.lockDevice().disable(),
      acceptLock: (sig) => core.lockDevice().acceptLock(sig),
    },
    setHomeEngine: (deviceId) => core.setHomeEngine(deviceId),
    reconnect: () => core.reconnect(),

    workspace: core.workspace,

    session: (chatId) => sessions.get(chatId),
    async readToolBlob(blobRef) {
      const reply = await core.homeCall<{ text?: unknown } | string>(ACTION.loadOutput, "FetchToolBlob", { blobRef }, { timeoutMs: 60_000 });
      const text = typeof reply === "string" ? reply : reply?.text;
      if (typeof text !== "string") throw new BackendError("notFound", ACTION.loadOutput);
      return text;
    },
    subagentTranscript: (chatId, subagentRef) => sessions.subagent(chatId, subagentRef),
    createSession: (input) => createSession(core, sessions, input, cloud),

    catalog,

    async createProject(input) {
      const spaceId = uuid();
      await mutate(ACTION.addProject, { op: "createSpace", spaceId, deviceId: input.deviceId, path: input.path, name: input.name?.trim() || null, gitDetected: input.gitDetected === true });
      return { spaceId };
    },
    renameProject: (spaceId, name) => mutate(ACTION.renameProject, { op: "renameSpace", spaceId, name: name?.trim() || null }),
    removeProject: (spaceId) => mutate(ACTION.removeProject, { op: "deleteSpace", spaceId }),

    listWorkspaces: async () => {
      if (options.tokens) return { orgs: [], current: null };
      const body = await core.api<{ orgs?: Org[]; current?: string | null }>(ACTION.loadWorkspaces, "/api/workspaces");
      return { orgs: Array.isArray(body?.orgs) ? body.orgs : [], current: typeof body?.current === "string" ? body.current : null };
    },

    renameSession: (chatId, title) => mutate(ACTION.renameSession, { op: "renameChat", chatId, title }),
    async regenerateTitle(chatId) {
      const host = core.workspace.get().byId.get(chatId)?.deviceId;
      if (host === undefined) throw new BackendError("notFound", ACTION.regenerateTitle);
      // A model run on the session's host, where its conversation is.
      await core.hostCall(host, ACTION.regenerateTitle, "RegenerateChatTitle", { chatId }, { timeoutMs: 120_000 });
    },
    changeSection: (change) => mutate(ACTION.changeSection, { op: "changeSidebarPin", change: { action: "section", change } }),
    async setSettled(chatId, settled) {
      const action = settled ? ACTION.settleSession : ACTION.reopenSession;
      // The registry op works with nothing online; the engine's is the one a session on
      // a paired Cloud computer needs.
      const direct = core.setArchivedDirect(chatId, settled);
      if (core.homeId === null) {
        if (!direct) throw core.noRoute(action);
        return;
      }
      try {
        await mutate(action, { op: "setChatArchived", chatId, archived: settled });
      } catch (error) {
        if (!direct) throw error;
      }
    },
    setSnooze: (chatId, until) => mutate(until === null ? ACTION.wakeSession : ACTION.snoozeSession, until === null ? { op: "setChatSnooze", chatId } : { op: "setChatSnooze", chatId, until }),
    dismissContinuation: (chatId, link) => {
      const at = (ms: number) => new Date(ms).toISOString();
      return mutate(ACTION.dismissContinuation, { op: "setChatContinuedTo", chatId, to: { ...link, at: at(link.at), dismissedAt: at(core.clock.now()) } });
    },
    markSeen(chatId) {
      const view = core.workspace.get().byId.get(chatId);
      if (!view || (!view.unseen && view.chat.lastSeenAt !== undefined)) return;
      // At least the newest time the host wrote: with the browser's clock behind the
      // host's, `now` alone would leave the session reading Done.
      const at = Math.max(core.clock.now(), view.chat.lastMessageAt ?? 0, view.session?.terminalActivity?.updatedAt ?? 0);
      if (core.markSeenDirect(chatId, at)) return;
      // A session the registry does not hold (on a paired Cloud computer). Never wakes it.
      if (core.homeId !== null) void core.mutate(ACTION.loadSessions, { op: "markChatSeen", chatId }).catch(() => undefined);
    },
    setSessionConfig,
    setPinned: (chatId, pinned) => mutate(ACTION.changePin, { op: "changeSidebarPin", change: { action: pinned ? "pin" : "unpin", sessionId: chatId } }),
    deleteSession: (chatId) => mutate(ACTION.deleteSession, { op: "deleteChat", chatId }),

    renameComputer: (deviceId, name) => mutate(ACTION.renameComputer, { op: "renameDevice", deviceId, name: name.trim() }),
    forgetComputer: (deviceId) => mutate(ACTION.forgetComputer, { op: "removeDevice", deviceId }),

    getPullRequest: (deviceId, url, opts) =>
      core.hostCall<ChangeRequestDetail>(deviceId, ACTION.loadPullRequest, "GetChangeRequest", opts?.refresh ? { url, refresh: true } : { url }, { timeoutMs: 60_000 }),

    uploadImage: (deviceId, file, fileName) => uploadImage(core, deviceId, file, fileName),
    readAttachment: (deviceId, path) => readAttachment(core, deviceId, path),

    cloud,
  };
}
