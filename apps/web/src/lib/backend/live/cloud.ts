// Cloud through the home engine (docs/design/web-app.md §3.4, WA7). The engine calls the
// edge with its own bearer. With no computer online, the list, start, stop, add and update
// go to the edge through the app server's proxy instead (cloud-edge.ts); they and Delete also
// do when that engine doesn't let a browser ask. Connect, Delete, GitHub repositories and
// branches need an engine there: without one they reject with code `noComputer`. The cloud providers never pass through an engine, whatever is online.

import type { CloudComputers, CloudProviders, CloudUse, GithubRepo, RepoRef } from "../../model/types";
import { parseUse, type AgentUse, type AgentUseNow } from "../../model/cloud-use";
import { ACTION, BackendError, type CloudApi, type GithubRepoListing, type ProviderSignIn, type ProviderSignInState } from "../backend";
import { EdgeCloud } from "./cloud-edge";
import type { ReadableStore } from "../../store";
import type { Core } from "./core";
import { loadable, type LoadableStore } from "./files";

const TRANSITIONAL = new Set(["provisioning", "starting", "stopping", "updating", "deleting"]);
const POLL_BUSY_MS = 3_000;
const POLL_IDLE_MS = 30_000;
/** The connected accounts change rarely, and mostly from here. */
const POLL_PROVIDERS_MS = 60_000;
/** Starting a machine and pairing with it can take a while. */
const SLOW_MS = 120_000;
/** The vault pages through every installation's repositories. */
const REPOS_MS = 60_000;

/** `ListGithubRepos` without a GitHub grant fails with this prefix (crates/ui/src/cloud.rs). */
const GITHUB_NOT_CONNECTED = "github_not_connected:";

/** The readable part of a "GitHub isn't connected" failure, or undefined for any other error. */
export function githubNotConnected(error: unknown): string | undefined {
  const raw = error instanceof BackendError ? (error.raw ?? error.detail ?? "") : error instanceof Error ? error.message : typeof error === "string" ? error : "";
  const at = raw.indexOf(GITHUB_NOT_CONNECTED);
  if (at < 0) return undefined;
  const text = raw.slice(at + GITHUB_NOT_CONNECTED.length).trim().replace(/(\w)'(\w)/g, "$1’$2");
  return text !== "" ? text : "GitHub isn’t connected for Cloud.";
}

/** One wire repository, or undefined when it lacks a name. */
export function parseGithubRepo(value: unknown): GithubRepo | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const v = value as Record<string, unknown>;
  if (typeof v.fullName !== "string" || v.fullName === "") return undefined;
  return {
    fullName: v.fullName,
    cloneUrl: typeof v.cloneUrl === "string" ? v.cloneUrl : `https://github.com/${v.fullName}.git`,
    defaultBranch: typeof v.defaultBranch === "string" && v.defaultBranch !== "" ? v.defaultBranch : "main",
    private: v.private === true,
    ...(typeof v.description === "string" && v.description !== "" ? { description: v.description } : {}),
    pushedAt: typeof v.pushedAt === "number" && Number.isFinite(v.pushedAt) ? v.pushedAt : 0,
  };
}

/** What `createSession` needs from the Cloud list while it places a session (create.ts). */
export interface CloudPlacementHooks {
  /**
   * A send to a Cloud computer that is not up is in flight: poll the Cloud list at the
   * busy rate until the returned function is called. With `true` it looks once more then.
   * Only the first call of the returned function counts.
   */
  watchSend(): (refresh: boolean) => void;
  /** The device id the Cloud list gives a computer, read fresh; undefined when it has none. */
  deviceOf(computerId: string): Promise<string | undefined>;
  /** A placement named this device: it is a Cloud computer, before the list says so. */
  notePlaced(deviceId: string): void;
  /** Why the home engine wouldn't reach a Cloud computer for this browser, as the error to throw. */
  refusal(action: string, error: unknown): Promise<unknown>;
}

export class LiveCloud implements CloudApi, CloudPlacementHooks {
  readonly computers: LoadableStore<CloudComputers>;
  readonly providers: LoadableStore<CloudProviders>;
  readonly use: ReadableStore<AgentUseNow | undefined>;
  /** Sends waiting for a Cloud computer to come up (`watchSend`). */
  private sendsWaiting = 0;
  /** The list loaded once since a home engine was there, so `DeviceView.isCloud` is right everywhere. */
  private primed = false;
  /** The computers the list had last, so the provider rows' counts follow it. */
  private listed: string | undefined;
  private priming = false;
  private readonly edge: EdgeCloud;

  constructor(private readonly core: Core) {
    this.edge = new EdgeCloud(core);
    this.use = core.cloudUse;
    this.computers = loadable<CloudComputers>(core, {
      action: ACTION.loadCloud,
      fetch: async () => {
        const said = core.askingCloudUse();
        const reply = await this.either(() => core.homeCall<Partial<CloudComputers>>(ACTION.loadCloud, "CloudComputers"), () => this.edge.computers(ACTION.loadCloud));
        // An engine from before the setting drops it: that says nothing about the edge's.
        const use = parseUse((reply as { use?: unknown } | undefined)?.use);
        if (use) said(use);
        return {
          ...reply,
          computers: Array.isArray(reply?.computers) ? reply.computers : [],
          limit: typeof reply?.limit === "number" ? reply.limit : 0,
          machines: Array.isArray(reply?.machines) ? reply.machines : [],
          available: reply?.available === true,
        };
      },
      onData: (data) => this.noteReady(data),
      pollMs: (data) => (this.sendsWaiting > 0 || data.computers.some((c) => TRANSITIONAL.has(c.state)) ? POLL_BUSY_MS : POLL_IDLE_MS),
    });
    this.providers = loadable<CloudProviders>(core, {
      action: ACTION.loadProviders,
      fetch: () => this.edge.providers(ACTION.loadProviders),
      pollMs: (data) => (data.available ? POLL_PROVIDERS_MS : undefined),
    });
    // Which devices are Cloud computers comes only from this list: read it once as soon as
    // a home engine can answer, so the sidebar and sessions know without the canvas open.
    core.onRouting(() => this.prime());
  }

  /** The home engine refused this browser, not what was asked: over Direct Link a browser
   * holds no `cloud` scope there unless the person allowed it (`scope`), and adding, updating
   * and deleting are never a paired device's (`unsupported`). Nothing was done, and the
   * account's own Cloud routes at the edge need neither. */
  private static refusedHere(error: unknown): boolean {
    return error instanceof BackendError && (error.code === "scope" || error.code === "unsupported");
  }

  /**
   * The home engine first. With none (or when the call certainly never reached it) the
   * edge, which answers the same routes with the person's own sign-in. Also the edge when
   * the home engine doesn't let this browser ask (`refusedHere`).
   */
  private async either<T>(home: () => Promise<T>, edge: () => Promise<T>): Promise<T> {
    if (this.core.homeId === null) return edge();
    try {
      return await home();
    } catch (error) {
      if (error instanceof BackendError && (error.code === "noComputer" || error.code === "deviceOffline" || error.notSent)) return edge();
      if (LiveCloud.refusedHere(error)) return edge();
      throw error;
    }
  }

  private prime(): void {
    if (this.primed || this.priming || this.core.homeId === null) return;
    this.priming = true;
    void this.computers.refresh().finally(() => {
      this.priming = false;
      this.primed = this.computers.get().status === "ready";
    });
  }

  watchSend(): (refresh: boolean) => void {
    this.sendsWaiting++;
    void this.computers.refresh();
    let ended = false;
    return (refresh) => {
      if (ended) return;
      ended = true;
      this.sendsWaiting--;
      if (refresh) void this.computers.refresh();
    };
  }

  async deviceOf(computerId: string): Promise<string | undefined> {
    await this.computers.refresh();
    return this.computers.get().data?.computers.find((c) => c.id === computerId)?.deviceId;
  }

  notePlaced(deviceId: string): void {
    if (this.core.placedCloud.has(deviceId)) return;
    this.core.placedCloud.add(deviceId);
    this.core.cloudDevices = new Set([...this.core.cloudDevices, deviceId]);
    this.core.recomputeLocal();
  }

  /** A running Cloud computer is reachable through the home engine, whatever its last beat says. */
  private noteReady(data: CloudComputers): void {
    // The provider rows count what is in each account: one came up in the list, or is gone.
    const listed = data.computers.map((c) => c.id).sort().join();
    if (this.listed !== undefined && this.listed !== listed && this.providers.get().data !== undefined) void this.providers.refresh();
    this.listed = listed;
    const ready = new Set<string>();
    // Devices a placement named stay Cloud even before the list has them.
    const all = new Set<string>(this.core.placedCloud);
    for (const c of data.computers) {
      if (typeof c.deviceId !== "string") continue;
      all.add(c.deviceId);
      if (c.state === "ready") ready.add(c.deviceId);
    }
    const same = (a: ReadonlySet<string>, b: ReadonlySet<string>) => a.size === b.size && [...a].every((id) => b.has(id));
    if (same(this.core.cloudReady, ready) && same(this.core.cloudDevices, all)) return;
    this.core.cloudReady = ready;
    this.core.cloudDevices = all;
    this.core.recomputeLocal();
  }

  async refresh(): Promise<void> {
    await Promise.all([this.providers.refresh(), this.computers.refresh()]);
  }

  /** The computer list changed under us: look now, without failing the action that caused it. */
  private async after<T>(work: Promise<T>): Promise<void> {
    try {
      await work;
    } finally {
      void this.computers.refresh();
    }
  }

  startComputer(computerId: string): Promise<void> {
    return this.after(
      this.either(
        () => this.core.homeCall(ACTION.startComputer, "CloudComputerStart", { id: computerId }, { timeoutMs: SLOW_MS }),
        () => this.edge.computerAction(ACTION.startComputer, computerId, "start"),
      ),
    );
  }

  stopComputer(computerId: string): Promise<void> {
    return this.after(
      this.either(
        () => this.core.homeCall(ACTION.stopComputer, "CloudComputerStop", { id: computerId }, { timeoutMs: SLOW_MS }),
        () => this.edge.computerAction(ACTION.stopComputer, computerId, "stop"),
      ),
    );
  }

  addComputer(machine?: string, provider?: string): Promise<void> {
    if (provider !== undefined) return this.after(this.edge.addComputer(ACTION.addComputer, machine, provider));
    return this.after(
      this.either(
        () => this.core.homeCall(ACTION.addComputer, "CloudComputerAdd", machine !== undefined ? { machine } : {}, { timeoutMs: SLOW_MS }),
        () => this.edge.addComputer(ACTION.addComputer, machine),
      ),
    );
  }

  removeComputer(computerId: string): Promise<void> {
    // Through the edge (nothing online, or a browser that may not ask the engine for it), the
    // home computer keeps its pairing with it, like any other computer paired with one that is
    // deleted elsewhere (crates/engine/src/rpc/cloud_computer_delete.rs), until it is removed
    // there. The machine, which the person pays for, is gone.
    return this.after(
      this.either(
        () => this.core.homeCall(ACTION.removeComputer, "CloudComputerDelete", { id: computerId }, { timeoutMs: SLOW_MS }),
        () => this.edge.deleteComputer(ACTION.removeComputer, computerId),
      ),
    );
  }

  updateComputer(computerId: string): Promise<void> {
    // Through an engine, it also redials the computer once it is back; with none there is nothing to redial.
    return this.after(
      this.either(
        () => this.core.homeCall(ACTION.updateComputer, "CloudComputerUpdate", { id: computerId }, { timeoutMs: SLOW_MS }),
        () => this.edge.computerAction(ACTION.updateComputer, computerId, "update"),
      ),
    );
  }

  connectComputer(computerId: string): Promise<void> {
    const connect = this.core.homeCall(ACTION.connectComputer, "CloudComputerConnect", { id: computerId }, { timeoutMs: SLOW_MS });
    return this.after(connect.catch(async (error: unknown) => Promise.reject(await this.refusal(ACTION.connectComputer, error))));
  }

  /**
   * Over Direct Link only the person at the home computer connects it to a Cloud computer, by
   * the button or by the first send to one (crates/remote/src/policy.rs `cloudComputerId`).
   * "This can only be done on the computer itself" doesn't say which, or what: a browser not
   * allowed to use Cloud there, which also can't tell that one is connected, is told how to
   * allow it, any other where to connect the computer.
   */
  async refusal(action: string, error: unknown): Promise<unknown> {
    if (!(error instanceof BackendError) || error.code !== "unsupported" || this.core.homeId === null) return error;
    try {
      await this.core.homeCall(action, "CloudComputers");
    } catch (why) {
      if (why instanceof BackendError && why.code === "scope") return why;
    }
    const on = this.core.deviceName(this.core.homeId) ?? "your computer";
    return new BackendError("rejected", action, { raw: error.raw, detail: `Connect the Cloud computer in Halterio on ${on} first, in Settings → Cloud.` });
  }

  /** The edge's answer is the new state; what runs in the account may have changed with it. */
  private async providersChanged(work: Promise<CloudProviders>): Promise<void> {
    this.providers.set({ status: "ready", data: await work });
    void this.computers.refresh();
  }

  connectProvider(provider: string, key: string): Promise<void> {
    return this.providersChanged(this.edge.connectProvider(ACTION.connectProvider, provider, key));
  }

  signInToProvider(provider: string): Promise<ProviderSignIn> {
    return this.edge.startProviderSignIn(ACTION.connectProvider, provider);
  }

  async providerSignInState(flowId: string): Promise<ProviderSignInState> {
    const flow = await this.edge.providerSignInState(ACTION.connectProvider, flowId);
    if (flow.state === "connected") await Promise.all([this.providers.refresh(), this.computers.refresh()]);
    return flow;
  }

  setDefaultProvider(use: CloudUse, connectionId: string): Promise<void> {
    return this.providersChanged(this.edge.setDefaultProvider(ACTION.setProvider, use, connectionId));
  }

  disconnectProvider(provider: string, options: { forget?: boolean } = {}): Promise<void> {
    return this.providersChanged(this.edge.disconnectProvider(ACTION.disconnectProvider, provider, options.forget === true));
  }

  setUse(patch: Partial<AgentUse>): Promise<void> {
    return this.edge.setUse(ACTION.setUse, patch);
  }

  async githubRepos(query?: string): Promise<GithubRepoListing> {
    try {
      const reply = await this.core.homeCall<{ repos?: unknown }>(ACTION.listGithubRepos, "ListGithubRepos", query !== undefined && query.trim() !== "" ? { query: query.trim() } : {}, { timeoutMs: REPOS_MS });
      const repos = (Array.isArray(reply?.repos) ? reply.repos : []).map(parseGithubRepo).filter((r): r is GithubRepo => r !== undefined);
      return { status: "ok", repos: repos.sort((a, b) => b.pushedAt - a.pushedAt || a.fullName.localeCompare(b.fullName)) };
    } catch (error) {
      const message = githubNotConnected(error);
      if (message !== undefined) return { status: "notConnected", message };
      throw error;
    }
  }

  async cloudBranches(repo: string, defaultBranch?: string): Promise<RepoRef[]> {
    const reply = await this.core.homeCall<unknown>(ACTION.listBranches, "ListCloudBranches", defaultBranch !== undefined ? { repo, defaultBranch } : { repo }, { timeoutMs: REPOS_MS });
    if (!Array.isArray(reply)) return [];
    return reply.filter((r): r is RepoRef => typeof r === "object" && r !== null && typeof (r as RepoRef).name === "string").map((r) => ({ name: r.name, current: r.current === true }));
  }
}
