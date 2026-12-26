/**
 * An in-memory Freestyle API, as its OpenAPI file and docs describe it (see
 * src/cloud/providers/freestyle.ts): accounts by key, unique slugs, a run
 * budget that keeps a machine off, grow-only sizes, addresses that start a
 * machine that isn't running, and commands that go to the background.
 */
import type { ProviderFetch } from "../../src/cloud/providers/http";

export interface FakeVm {
  id: string;
  slug: string;
  state: "starting" | "running" | "pausing" | "paused" | "stopped";
  metadata: Record<string, string>;
  resources: { cpu: number; memory: number; storage: number };
  totalRunSeconds: number;
  maxRunTotalSeconds: number | null;
  createdAt: string;
  boots: number;
  autoDeleteSeconds?: number;
}

interface Rule {
  id: string;
  domain: string;
  protocol?: string;
  destination: { vmId: string; port: number };
}

interface Account {
  readonly vms: Map<string, FakeVm>;
  readonly rules: Rule[];
}

export interface FakeFreestyleCall {
  readonly method: string;
  /** Without `/v5`. */
  readonly path: string;
  readonly body: Record<string, unknown> | undefined;
  readonly headers: Headers;
}

const json = (status: number, body: unknown, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json", ...headers } });
export const freestyleError = (status: number, code: string, message = `${code} happened`, headers: Record<string, string> = {}) =>
  json(status, { code, message }, headers);

const SIZES: Record<string, FakeVm["resources"]> = {
  "freestyle/ubuntu-sm": { cpu: 2, memory: 4096, storage: 16_384 },
  "freestyle/ubuntu": { cpu: 4, memory: 8192, storage: 32_768 },
  "freestyle/ubuntu-lg": { cpu: 8, memory: 16_384, storage: 65_536 },
  "freestyle/ubuntu-xl": { cpu: 16, memory: 32_768, storage: 131_072 }
};

export class FakeFreestyle {
  readonly calls: FakeFreestyleCall[] = [];
  readonly accounts = new Map<string, Account>();
  /** Answers instead of the API when it returns something. */
  before: (call: FakeFreestyleCall) => Response | undefined = () => undefined;
  /** What a command answers with. */
  run: (command: string) => { statusCode?: number | null; stdout?: string; stderr?: string } = () => ({ statusCode: 0, stdout: "", stderr: "" });
  /** How often a command in the background is still running. 0: answers at once. */
  pending = 0;
  /** The machine ignores `poweroff`. */
  hangs = false;
  /** The plan deletes a VM that hasn't run for this long. */
  reclaimsAfter?: number;
  private next = 0;
  private readonly background = new Map<string, { left: number; body: unknown }>();

  constructor(keys: readonly string[]) {
    for (const key of keys) this.accounts.set(key, { vms: new Map(), rules: [] });
  }

  readonly fetch: ProviderFetch = async (input, init = {}) => {
    const url = new URL(input);
    const headers = new Headers(init.headers);
    const call = {
      method: init.method ?? "GET",
      path: `${url.pathname.replace(/^\/v5/, "")}${url.search}`,
      body: init.body ? (JSON.parse(init.body as string) as Record<string, unknown>) : undefined,
      headers
    };
    this.calls.push(call);
    const account = this.accounts.get((headers.get("authorization") ?? "").replace(/^Bearer /, ""));
    if (!account) return freestyleError(401, "INVALID_API_KEY", "Invalid or unknown API key");
    return this.before(call) ?? this.answer(account, call, url);
  };

  /** Someone opens a public address: true when a machine answers. It starts
   * one that is off, unless its budget is spent. */
  visit(address: string): boolean {
    for (const { vms, rules } of this.accounts.values()) {
      const rule = rules.find((r) => `https://${r.domain}` === address);
      const vm = rule && vms.get(rule.destination.vmId);
      if (vm) return this.start(vm);
    }
    return false;
  }

  only(key: string): FakeVm {
    return [...this.accounts.get(key)!.vms.values()][0]!;
  }

  private start(vm: FakeVm): boolean {
    if (vm.state === "running") return true;
    if (vm.maxRunTotalSeconds !== null && vm.totalRunSeconds >= vm.maxRunTotalSeconds) return false;
    if (vm.state === "stopped") vm.boots++;
    vm.state = "running";
    // Each run lasts a while.
    vm.totalRunSeconds += 100;
    return true;
  }

  private answer(account: Account, { method, path, body = {}, headers }: FakeFreestyleCall, url: URL): Response {
    const { vms, rules } = account;
    if (path === "/vms" && method === "POST") return this.create(vms, body);
    if (url.pathname === "/v5/vms") return json(200, { vms: [], totalCount: 0, runningCount: 0, startingCount: 0, pausedCount: 0, stoppedCount: 0 });
    if (url.pathname === "/v5/tls") {
      if (method === "POST") {
        const rule = { id: `tls-${++this.next}`, ...(body as unknown as Omit<Rule, "id">) };
        rules.unshift(rule);
        return json(200, rule);
      }
      const [vmId, domain] = [url.searchParams.get("vmId"), url.searchParams.get("domain")];
      if (vmId && !vms.has(vmId)) return freestyleError(404, "NOT_FOUND");
      const found = rules.filter((r) => (!vmId || r.destination.vmId === vmId) && (!domain || r.domain === domain));
      return json(200, { rules: found, totalCount: found.length });
    }
    const [kind, id = "", action] = path.slice(1).split("/");
    if (kind === "background-requests") {
      const request = this.background.get(id);
      if (!request) return freestyleError(404, "NOT_FOUND", "No such request");
      return request.left-- > 0 ? json(202, { requestId: id, status: "pending" }) : json(200, request.body);
    }
    const vm = vms.get(id) ?? [...vms.values()].find((v) => v.slug === id);
    if (!vm) return freestyleError(404, "NOT_FOUND", "VM not found");
    switch (`${method} ${action ?? ""}`) {
      case "GET ":
        return json(200, vm);
      case "DELETE ":
        vms.delete(vm.id);
        rules.splice(0, rules.length, ...rules.filter((r) => r.destination.vmId !== vm.id));
        return new Response(null, { status: 204 });
      case "PATCH ": {
        const total = body.maxRunTotalSeconds as number;
        vm.maxRunTotalSeconds = total === -1 ? null : total;
        return json(200, vm);
      }
      case "POST pause":
        if (vm.state !== "running") return freestyleError(409, "CONFLICT", "The VM is not running");
        vm.state = "paused";
        return json(200, vm);
      case "POST start":
        return this.start(vm) ? json(200, vm) : freestyleError(409, "CONFLICT", "The VM has spent its run budget");
      case "POST resize": {
        const size = body as { cpu: number; memory: number };
        if (size.cpu < vm.resources.cpu || size.memory < vm.resources.memory) return freestyleError(400, "BAD_REQUEST", "Resizing is up-only");
        Object.assign(vm.resources, size);
        return json(200, vm);
      }
      case "POST exec-await": {
        if (vm.state !== "running") return freestyleError(409, "CONFLICT", "The VM is not running");
        const command = body.command as string;
        if (command.includes("poweroff")) {
          if (this.hangs) return json(200, { statusCode: 0, stdout: "", stderr: "" });
          vm.state = "stopped";
          return freestyleError(409, "VM_NON_RESPONSIVE", "The VM stopped responding");
        }
        if ((body.timeoutMs as number) > 300_000 && !headers.has("x-freestyle-background-after-secs")) return freestyleError(400, "BAD_REQUEST");
        if (this.pending === 0) return json(200, this.run(command));
        const requestId = `req-${++this.next}`;
        this.background.set(requestId, { left: this.pending - 1, body: this.run(command) });
        return json(202, { requestId, status: "pending" }, { "x-freestyle-background-request-id": requestId });
      }
    }
    return freestyleError(404, "NOT_FOUND");
  }

  private create(vms: Map<string, FakeVm>, body: Record<string, unknown>): Response {
    const slug = body.slug as string;
    if (!body.firewall || !/^[a-z0-9]+(-[a-z0-9]+)*$/.test(slug) || slug.length > 63) return freestyleError(400, "BAD_REQUEST");
    if ([...vms.values()].some((v) => v.slug === slug)) return freestyleError(409, "CONFLICT", "That slug is already used");
    const vm: FakeVm = {
      id: `vm-0a1b2c3d-0000-4000-8000-${String(++this.next).padStart(12, "0")}`,
      slug,
      state: "stopped",
      metadata: (body.metadata as Record<string, string>) ?? {},
      resources: { ...SIZES[body.snapshotId as string]! },
      totalRunSeconds: 0,
      maxRunTotalSeconds: (body.maxRunTotalSeconds as number | undefined) ?? null,
      createdAt: "2026-12-22T12:00:00Z",
      boots: 0,
      ...(this.reclaimsAfter === undefined ? {} : { autoDeleteSeconds: this.reclaimsAfter })
    };
    this.start(vm);
    vms.set(vm.id, vm);
    return json(201, { ...vm, state: "starting" });
  }
}
