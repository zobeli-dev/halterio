// The demo's cloud providers (docs/design/cloud-providers.md §2): what the edge would list,
// and connecting, signing in, picking defaults and disconnecting, all in memory.
//
// `?demoProvider=` picks how the account starts:
//   (none given)  Boat is connected, with the demo's Cloud computer and sandboxes in it.
//   `none`        nothing connected, and no Cloud computer or sandbox yet.
//   `reconnect`   Boat no longer accepts the sign-in; its Cloud computer is stopped.
//   `refused`     Boat has a billing problem: starting and adding there is refused.
//   `several`     Boat, Fly.io Sprites and Daytona: there are defaults to pick.
//   `old`         an edge from before cloud providers: nothing about them shows.
// An API key with "bad" in it is turned down. A sign-in opens halterio.com and counts as
// done after a few seconds.

import { createStore, type Store } from "../../store";
import type { CloudConnection, CloudProvider, CloudProviders, CloudUse, MachineSize } from "../../model/types";
import { ACTION, BackendError, type CloudApi, type Loadable } from "../backend";
import { DAY, HOUR } from "./data";

export type DemoProviderState = "none" | "reconnect" | "refused" | "several" | "unoffered" | "old";
export const DEMO_PROVIDER_STATES: readonly DemoProviderState[] = ["none", "reconnect", "refused", "several", "unoffered", "old"];

const CATALOG: CloudProvider[] = [
  {
    id: "boat",
    name: "Boat",
    uses: ["computers", "sandboxes"],
    connect: ["browser", "key"],
    about: "Linux machines that sleep when idle. Leave Personal ticked at Boat’s sign-in.",
    costNote: "From $20 a month at Boat.",
    keyUrl: "https://boat.dev/dashboard?tab=api-keys",
    keyPlaceholder: "boat_…",
    billingUrl: "https://boat.dev/dashboard?tab=billing",
    agentsUrl: "https://boat.dev/dashboard?tab=agents",
    agentsHint: "At Boat, sign in to them under Personal, and leave “Safe for third parties” off in your environment.",
  },
  {
    id: "sprites",
    name: "Fly.io Sprites",
    uses: ["computers", "sandboxes"],
    connect: ["key"],
    about: "Machines at Fly.io that keep their disk and sleep between runs.",
    keyUrl: "https://fly.io/dashboard",
    billingUrl: "https://fly.io/dashboard",
  },
  {
    id: "freestyle",
    name: "Freestyle",
    uses: ["computers", "sandboxes"],
    connect: ["key"],
    about: "Linux machines that pause and resume with what was running.",
    keyUrl: "https://dash.freestyle.sh",
    billingUrl: "https://dash.freestyle.sh",
  },
  {
    id: "railway",
    name: "Railway",
    uses: ["sandboxes"],
    connect: ["browser", "key"],
    about: "Sandboxes next to what you already run on Railway.",
    keyUrl: "https://railway.com/account/tokens",
    billingUrl: "https://railway.com/account/billing",
  },
  {
    id: "daytona",
    name: "Daytona",
    uses: ["sandboxes"],
    connect: ["key"],
    about: "Sandboxes that start quickly.",
    keyUrl: "https://app.daytona.com/dashboard/keys",
    keyHint: "Allow sandboxes: write and delete.",
    billingUrl: "https://app.daytona.com/dashboard/billing",
  },
];

export const demoProviderName = (provider: string): string => CATALOG.find((p) => p.id === provider)?.name ?? provider;

/** The sizes a provider offers; the first is the default. */
const SIZES: Record<string, MachineSize[]> = {
  boat: [
    { id: "default", vcpu: 4, memoryGb: 8 },
    { id: "large", vcpu: 8, memoryGb: 16 },
  ],
  sprites: [{ id: "default", vcpu: 8, memoryGb: 8 }],
  freestyle: [
    { id: "default", vcpu: 4, memoryGb: 8 },
    { id: "large", vcpu: 8, memoryGb: 16 },
  ],
};

export const BOAT_PROBLEM = "Boat has paused starts in this account: the last payment didn’t go through.";

const connection = (provider: string, over: Partial<CloudConnection>): CloudConnection => ({
  id: `cx-demo-${provider}`,
  provider,
  account: "mara@fennel-labs.example",
  kind: "key",
  status: "connected",
  connectedAt: Date.now(),
  computers: 0,
  sandboxes: 0,
  machines: SIZES[provider] ?? [],
  ...over,
});

function seeded(t0: number, state: DemoProviderState | undefined): CloudProviders {
  if (state === "old") return { providers: [], connections: [], defaults: {}, available: false, supported: false };
  if (state === "unoffered") return { providers: [], connections: [], defaults: {}, available: false, supported: true };
  const boat = connection("boat", { kind: "browser", connectedAt: t0 - 6 * DAY });
  if (state === "reconnect") boat.status = "needsReconnect";
  if (state === "refused") boat.problem = BOAT_PROBLEM;
  const more = state === "several" ? [connection("sprites", { account: "fennel-labs", connectedAt: t0 - 3 * DAY }), connection("daytona", { account: "Fennel Labs", connectedAt: t0 - 2 * HOUR })] : [];
  const connections = state === "none" ? [] : [boat, ...more];
  return { providers: CATALOG, connections, defaults: connections.length > 0 ? { computers: boat.id, sandboxes: boat.id } : {}, available: true, supported: true };
}

export interface DemoProviderDeps {
  t0: number;
  now(): number;
  sleep(ms: number): Promise<unknown>;
  /** Throws when the edge can't be asked. */
  check(action: string): void;
  /** What Halterio has in the account at `provider` now. */
  machines(provider: string): { computers: number; sandboxes: number };
  /** Forget what is in it (disconnected anyway). */
  forget(provider: string): void;
}

type ProviderCalls = Pick<CloudApi, "connectProvider" | "signInToProvider" | "providerSignInState" | "setDefaultProvider" | "disconnectProvider">;

export interface DemoProviders extends ProviderCalls {
  store: Store<Loadable<CloudProviders>>;
  /** Count the machines again: the list of either changed. */
  recount(): void;
  /** Throw what the edge would when `provider` (or, without one, where new Cloud computers go) can't start a machine. */
  startCheck(action: string, provider?: string): void;
}

export function demoProviders(deps: DemoProviderDeps, state: DemoProviderState | undefined): DemoProviders {
  const counted = (data: CloudProviders): CloudProviders => ({ ...data, connections: data.connections.map((c) => ({ ...c, ...deps.machines(c.provider) })) });
  let data = seeded(deps.t0, state);
  const store = createStore<Loadable<CloudProviders>>({ status: "ready", data: counted(data) });
  const set = (next: CloudProviders) => {
    // A use without a default (or whose connection went) goes to the oldest that can do it.
    const first = (use: CloudUse) => {
      const able = next.connections.filter((c) => CATALOG.find((p) => p.id === c.provider)?.uses.includes(use));
      return (able.find((c) => c.id === next.defaults[use]) ?? able[0])?.id;
    };
    const [computers, sandboxes] = [first("computers"), first("sandboxes")];
    data = { ...next, defaults: { ...(computers ? { computers } : {}), ...(sandboxes ? { sandboxes } : {}) } };
    store.set({ status: "ready", data: counted(data) });
  };
  const nameOf = demoProviderName;
  const connect = (provider: string, kind: CloudConnection["kind"]) => {
    const had = data.connections.find((c) => c.provider === provider);
    const fresh = connection(provider, { kind, connectedAt: deps.now(), ...(had ? { id: had.id, account: had.account } : {}) });
    set({ ...data, connections: had ? data.connections.map((c) => (c === had ? fresh : c)) : [...data.connections, fresh] });
  };
  /** Sign-ins going on: the provider, and how often each was asked about. */
  const flows = new Map<string, { provider: string; asked: number }>();

  return {
    store,
    recount: () => store.set({ status: "ready", data: counted(data) }),
    startCheck(action, provider) {
      if (!data.supported) return;
      const at = data.connections.find((c) => (provider ? c.provider === provider : c.id === data.defaults.computers));
      if (!at) throw new BackendError("rejected", action, { detail: "Connect a cloud provider first.", refusal: { code: "provider_not_connected" } });
      const name = nameOf(at.provider);
      if (at.status === "needsReconnect") throw new BackendError("rejected", action, { detail: `${name} no longer accepts the sign-in. Reconnect ${name} and try again.`, refusal: { code: "provider_needs_reconnect" } });
      if (at.problem !== undefined) throw new BackendError("rejected", action, { detail: at.problem, refusal: { code: "provider_refused", billingUrl: CATALOG.find((p) => p.id === at.provider)?.billingUrl } });
    },
    async connectProvider(provider, key) {
      deps.check(ACTION.connectProvider);
      await deps.sleep(900);
      if (key.includes("bad")) throw new BackendError("rejected", ACTION.connectProvider, { detail: `${nameOf(provider)} doesn’t accept this API key. Check it, or make a new one.`, refusal: { code: "key_rejected" } });
      connect(provider, "key");
    },
    async signInToProvider(provider) {
      deps.check(ACTION.connectProvider);
      await deps.sleep(400);
      const flowId = `flow-demo-${flows.size + 1}`;
      flows.set(flowId, { provider, asked: 0 });
      return { flowId, url: "https://halterio.com/", intervalSecs: 2, expiresAt: deps.now() + 10 * 60_000 };
    },
    async providerSignInState(flowId) {
      deps.check(ACTION.connectProvider);
      const flow = flows.get(flowId);
      if (!flow) return { state: "failed", error: "This sign-in ran out. Try again." };
      if (++flow.asked < 3) return { state: "pending" };
      connect(flow.provider, "browser");
      return { state: "connected" };
    },
    async setDefaultProvider(use, connectionId) {
      deps.check(ACTION.setProvider);
      await deps.sleep(250);
      set({ ...data, defaults: { ...data.defaults, [use]: connectionId } });
    },
    async disconnectProvider(provider, options = {}) {
      deps.check(ACTION.disconnectProvider);
      await deps.sleep(500);
      const left = deps.machines(provider);
      if (left.computers + left.sandboxes > 0) {
        if (!options.forget) throw new BackendError("rejected", ACTION.disconnectProvider, { detail: `Halterio still has machines in your ${nameOf(provider)} account.`, refusal: { code: "machines_left", ...left } });
        deps.forget(provider);
      }
      set({ ...data, connections: data.connections.filter((c) => c.provider !== provider) });
    },
  };
}
