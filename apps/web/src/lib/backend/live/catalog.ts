// What one computer offers: agents, models, commands, files, folders, repositories
// (relay-surface §4.2–§4.6). Every call runs on that computer: over its own link when it
// is online, else through the home engine with `targetDeviceId`.

import type { FileSearchMatch, FolderListing, HarnessDescriptor, HarnessId, Model, Repo, RepoRef, Skill, SlashCommand } from "../../model/types";
import { ACTION, type CatalogScope, type DeviceCatalog } from "../backend";
import type { Core } from "./core";
import { loadable, type LoadableStore } from "./files";

/** The host answers `ListModels` and `ListCommands` slowly on a cold agent. */
const SLOW_MS = 100_000;

const list = <T>(value: unknown): T[] => (Array.isArray(value) ? (value as T[]) : []);

function scoped(scope: CatalogScope | undefined): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (scope?.chatId !== undefined) out.chatId = scope.chatId;
  if (scope?.spaceId !== undefined) out.spaceId = scope.spaceId;
  if (scope?.path !== undefined) out.path = scope.path;
  return out;
}

export class LiveCatalog implements DeviceCatalog {
  readonly agents: LoadableStore<HarnessDescriptor[]>;
  private readonly modelStores = new Map<string, LoadableStore<Model[]>>();
  private readonly forced = new Set<string>();

  constructor(
    private readonly core: Core,
    readonly deviceId: string,
  ) {
    this.agents = loadable<HarnessDescriptor[]>(core, {
      action: ACTION.loadAgents,
      fetch: async () => {
        // A connected link already asked: its readiness probe is this very call.
        const known = core.linkHarnesses(deviceId);
        if (known) return known as HarnessDescriptor[];
        return list<HarnessDescriptor>(await core.hostCall(deviceId, ACTION.loadAgents, "ListHarnesses", { readinessProbe: true }));
      },
    });
  }

  /** The agent list if it is known without asking. */
  knownAgents(): HarnessDescriptor[] | undefined {
    return this.agents.get().data ?? (this.core.linkHarnesses(this.deviceId) as HarnessDescriptor[] | undefined);
  }

  models(agent: HarnessId): LoadableStore<Model[]> {
    let store = this.modelStores.get(agent);
    if (!store) {
      store = loadable<Model[]>(this.core, {
        action: ACTION.loadModels,
        fetch: async () => {
          const force = this.forced.delete(agent);
          const reply = await this.core.hostCall(this.deviceId, ACTION.loadModels, "ListModels", force ? { harness: agent, force: true } : { harness: agent }, { timeoutMs: SLOW_MS });
          return list<Model>(reply).map((m) => ({ ...m, reasoningLevels: list(m.reasoningLevels), options: list(m.options) }));
        },
      });
      this.modelStores.set(agent, store);
    }
    return store;
  }

  async refreshModels(agent: HarnessId): Promise<void> {
    this.forced.add(agent);
    const store = this.models(agent);
    await store.refresh();
    const after = store.get();
    if (after.status === "error" && after.error) throw after.error;
  }

  async listSkills(agent: HarnessId, scope?: CatalogScope): Promise<Skill[]> {
    return list(await this.core.hostCall(this.deviceId, ACTION.loadCommands, "ListSkills", { harness: agent, ...scoped(scope) }, { timeoutMs: SLOW_MS }));
  }

  async listCommands(agent: HarnessId, scope?: CatalogScope): Promise<SlashCommand[]> {
    return list(await this.core.hostCall(this.deviceId, ACTION.loadCommands, "ListCommands", { harness: agent, ...scoped(scope) }, { timeoutMs: SLOW_MS }));
  }

  async searchFiles(query: string, scope?: CatalogScope): Promise<FileSearchMatch[]> {
    return list(await this.core.hostCall(this.deviceId, ACTION.searchFiles, "SearchFiles", { query: query.slice(0, 256), ...scoped(scope) }, { timeoutMs: 10_000 }));
  }

  async listFolders(path?: string): Promise<FolderListing> {
    const reply = await this.core.hostCall<FolderListing>(this.deviceId, ACTION.listFolders, "ListFolders", path !== undefined ? { path } : {});
    return { path: typeof reply?.path === "string" ? reply.path : (path ?? ""), entries: list(reply?.entries), truncated: reply?.truncated === true };
  }

  async listRepos(): Promise<Repo[]> {
    return list(await this.core.hostCall(this.deviceId, ACTION.listFolders, "ListRepos", {}));
  }

  async listRefs(repoPath: string): Promise<RepoRef[]> {
    return list(await this.core.hostCall(this.deviceId, ACTION.listBranches, "ListRefs", { repoPath }));
  }

  async listBranches(repoPath: string): Promise<string[]> {
    return list(await this.core.hostCall(this.deviceId, ACTION.listBranches, "ListBranches", { repoPath }));
  }
}
