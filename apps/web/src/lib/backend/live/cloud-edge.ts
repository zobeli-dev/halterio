// Cloud through the edge, for when none of the person's computers is online (WA7,
// docs/design/web-app.md §3.4), and always for the cloud providers and the account's
// sandboxes. The same routes the home engine calls (crates/engine/src/cloud_client.rs),
// through the app server's allowlisted proxy. A read the edge can't route (404, 501), or
// that it answers with "nothing is connected", is "Cloud isn't offered here", not a failure.
// Pairing (Connect) stays with an engine: it changes what that engine is paired with.
//
// A provider's API key goes out in one request body. Nothing here keeps, logs or rethrows it.

import type { CloudComputers, CloudConnection, CloudProvider, CloudProviders, CloudUse, MachineSize } from "../../model/types";
import { parseUse, type AgentUse } from "../../model/cloud-use";
import { BackendError, type ProviderSignIn, type ProviderSignInState } from "../backend";
import type { Core } from "./core";
import { edgeCall, edgeFailure, field, httpsUrl, nothingConnected, signInPage, type EdgeReply } from "./edge";
import { parseComputer } from "./apis/screen";
import { NO_SANDBOXES, parseAccountSandboxes, type AccountSandboxes } from "../apis/sandbox";

const READ_MS = 20_000;
/** Starting a machine can take a while at the edge (Boat's resume). */
const ACTION_MS = 120_000;

/** Cloud isn't offered to this account. Any other 503 is the edge in trouble, and says nothing about that. */
const missing = (reply: EdgeReply) => reply.status === 404 || reply.status === 501 || nothingConnected(reply);
const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);
const str = (v: unknown): string | undefined => (typeof v === "string" ? v : undefined);
/** A string with something in it. */
const text = (v: unknown): string | undefined => (typeof v === "string" && v.trim() !== "" ? v.trim() : undefined);
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

export const UNAVAILABLE_COMPUTERS: CloudComputers = { computers: [], limit: 0, machines: [], available: false };
export const NO_PROVIDERS: CloudProviders = { providers: [], connections: [], defaults: {}, available: false, supported: false };

function parseMachine(raw: unknown): MachineSize | undefined {
  const id = str(field(raw, "id"));
  if (id === undefined) return undefined;
  const price = text(field(raw, "price"));
  return { id, vcpu: num(field(raw, "vcpu")), memoryGb: num(field(raw, "memoryGb")), ...(price !== undefined ? { price } : {}) };
}

/** `GET /cloud/{org}/computers` as the engine's `CloudComputers` reply. */
export function parseComputers(body: unknown): CloudComputers {
  const latestVersion = str(field(body, "latestVersion"));
  return {
    computers: arr(field(body, "computers")).flatMap((r) => parseComputer(r) ?? []),
    limit: num(field(body, "limit")),
    machines: arr(field(body, "machines")).flatMap((m) => parseMachine(m) ?? []),
    ...(latestVersion !== undefined ? { latestVersion } : {}),
    available: true,
  };
}

const USES: readonly CloudUse[] = ["computers", "sandboxes"];

function parseProvider(raw: unknown): CloudProvider | undefined {
  const id = text(field(raw, "id"));
  if (id === undefined) return undefined;
  const uses = arr(field(raw, "uses"));
  const ways = arr(field(raw, "connect"));
  const optional = {
    costNote: text(field(raw, "costNote")),
    keyUrl: httpsUrl(field(raw, "keyUrl")),
    keyHint: text(field(raw, "keyHint")),
    keyPlaceholder: text(field(raw, "keyPlaceholder")),
    billingUrl: httpsUrl(field(raw, "billingUrl")),
    agentsUrl: httpsUrl(field(raw, "agentsUrl")),
    agentsHint: text(field(raw, "agentsHint")),
  };
  return {
    id,
    name: text(field(raw, "name")) ?? id,
    uses: USES.filter((use) => uses.includes(use)),
    connect: (["browser", "key"] as const).filter((way) => ways.includes(way)),
    about: text(field(raw, "about")) ?? "",
    ...Object.fromEntries(Object.entries(optional).filter(([, value]) => value !== undefined)),
  };
}

function parseConnection(raw: unknown): CloudConnection | undefined {
  const id = text(field(raw, "id"));
  const provider = text(field(raw, "provider"));
  if (id === undefined || provider === undefined) return undefined;
  const problem = text(field(raw, "problem"));
  return {
    id,
    provider,
    account: text(field(raw, "account")) ?? "",
    kind: field(raw, "kind") === "key" ? "key" : "browser",
    status: field(raw, "status") === "needsReconnect" ? "needsReconnect" : "connected",
    connectedAt: num(field(raw, "connectedAt")),
    ...(problem !== undefined ? { problem } : {}),
    computers: num(field(raw, "computers")),
    sandboxes: num(field(raw, "sandboxes")),
    machines: arr(field(raw, "machines")).flatMap((m) => parseMachine(m) ?? []),
  };
}

/** `GET /cloud/{org}/providers`, and the answer of every change to them. */
export function parseProviders(body: unknown): CloudProviders {
  const defaults = field(body, "defaults");
  const computers = text(field(defaults, "computers"));
  const sandboxes = text(field(defaults, "sandboxes"));
  const providers = arr(field(body, "providers")).flatMap((p) => parseProvider(p) ?? []);
  const connections = arr(field(body, "connections")).flatMap((c) => parseConnection(c) ?? []);
  return {
    providers,
    connections,
    defaults: { ...(computers !== undefined ? { computers } : {}), ...(sandboxes !== undefined ? { sandboxes } : {}) },
    // A server may offer none (`CLOUD_PROVIDERS` is empty).
    available: providers.length > 0 || connections.length > 0,
    supported: true,
  };
}

/** How long a sign-in lasts when the edge doesn't say (the vault's flow). */
const SIGN_IN_MS = 10 * 60_000;

const cloudPath = (org: string, ...rest: string[]) => ["", "cloud", org, ...rest].map(encodeURIComponent).join("/");

export type EdgeComputerAction = "start" | "stop" | "update";

export class EdgeCloud {
  constructor(private readonly core: Core) {}

  private async read<T>(action: string, rest: string[], parse: (body: unknown) => T, unavailable: T, nothingLeft = unavailable): Promise<T> {
    const said = this.core.askingCloudUse();
    const reply = await edgeCall(this.core, action, "GET", (org) => cloudPath(org, ...rest), undefined, READ_MS);
    // The edge's own word: without `use` it is an older one, or has no Cloud for this account.
    if (reply.status === 200 || missing(reply)) said(parseUse(field(reply.body, "use")));
    if (reply.status === 200) return parse(reply.body);
    if (missing(reply)) return nothingConnected(reply) ? nothingLeft : unavailable;
    throw edgeFailure(action, reply, "list");
  }

  computers(action: string): Promise<CloudComputers> {
    return this.read(action, ["computers"], parseComputers, UNAVAILABLE_COMPUTERS);
  }

  /** An edge from before cloud providers has no such route: nothing is said about them. */
  async providers(action: string): Promise<CloudProviders> {
    const reply = await edgeCall(this.core, action, "GET", (org) => cloudPath(org, "providers"), undefined, READ_MS);
    if (reply.status === 200) return parseProviders(reply.body);
    if (reply.status === 404) return NO_PROVIDERS;
    throw edgeFailure(action, reply, "other");
  }

  private async changeProviders(action: string, method: "PUT" | "POST" | "DELETE", rest: string[], body: Record<string, unknown> | undefined, search = ""): Promise<CloudProviders> {
    const reply = await edgeCall(this.core, action, method, (org) => cloudPath(org, "providers", ...rest) + search, body, ACTION_MS);
    if (reply.status !== 200) throw edgeFailure(action, reply, "other");
    return parseProviders(reply.body);
  }

  connectProvider(action: string, provider: string, key: string): Promise<CloudProviders> {
    return this.changeProviders(action, "PUT", [provider], { key });
  }

  setDefaultProvider(action: string, use: CloudUse, connectionId: string): Promise<CloudProviders> {
    return this.changeProviders(action, "POST", ["default"], { use, connectionId });
  }

  disconnectProvider(action: string, provider: string, forget: boolean): Promise<CloudProviders> {
    return this.changeProviders(action, "DELETE", [provider], undefined, forget ? "?forget=1" : "");
  }

  /** The app server says where the provider returns to; the page never does. */
  async startProviderSignIn(action: string, provider: string): Promise<ProviderSignIn> {
    const body = await this.post(action, ["providers", provider, "connect"], {});
    const flowId = text(field(body, "flowId"));
    const url = signInPage(field(body, "url"));
    if (flowId === undefined || url === undefined) throw new BackendError("unknown", action, { raw: "the sign-in answered without a page" });
    return { flowId, url, intervalSecs: num(field(body, "intervalSecs")) || 2, expiresAt: num(field(body, "expiresAt")) || this.core.clock.now() + SIGN_IN_MS };
  }

  async providerSignInState(action: string, flowId: string): Promise<ProviderSignInState> {
    const reply = await edgeCall(this.core, action, "GET", (org) => cloudPath(org, "providers", "flows", flowId), undefined, READ_MS);
    // The edge in trouble, or asked too often, says nothing about the sign-in: worth asking again.
    if (reply.status === 429 || reply.status >= 500) throw new BackendError("network", action, { raw: `HTTP ${reply.status}` });
    if (reply.status !== 200) throw edgeFailure(action, reply, "other");
    const state = field(reply.body, "state");
    const error = text(field(reply.body, "error"));
    return { state: state === "connected" || state === "failed" ? state : "pending", ...(error !== undefined ? { error } : {}) };
  }

  /** The answer is the whole setting; how many run, the warning and the note come from the list asked right after. */
  async setUse(action: string, patch: Partial<AgentUse>): Promise<void> {
    const reply = await edgeCall(this.core, action, "PUT", (org) => cloudPath(org, "use"), patch, READ_MS);
    if (reply.status !== 200) throw edgeFailure(action, reply, "other");
    const { running, warning, note } = this.core.cloudUse.get() ?? { running: 0 };
    const saved = parseUse(reply.body);
    if (saved) this.core.cloudUseSaved({ ...saved, running, ...(warning !== undefined ? { warning } : {}), ...(note !== undefined ? { note } : {}) });
    await this.computers(action).catch(() => undefined);
  }

  private async post(action: string, rest: string[], body: Record<string, unknown>): Promise<unknown> {
    const reply = await edgeCall(this.core, action, "POST", (org) => cloudPath(org, ...rest), body, ACTION_MS);
    if (reply.status < 200 || reply.status >= 300) throw edgeFailure(action, reply, rest[0] === "computers" && rest[2] === "start" ? "start" : "other");
    return reply.body;
  }

  async addComputer(action: string, machine?: string, provider?: string): Promise<void> {
    await this.post(action, ["computers"], { ...(machine !== undefined ? { machine } : {}), ...(provider !== undefined ? { provider } : {}) });
  }

  async computerAction(action: string, computerId: string, what: EdgeComputerAction): Promise<void> {
    await this.post(action, ["computers", computerId, what], {});
  }

  /** One that is gone already is no failure. */
  async deleteComputer(action: string, computerId: string): Promise<void> {
    const reply = await edgeCall(this.core, action, "DELETE", (org) => cloudPath(org, "computers", computerId), undefined, ACTION_MS);
    if (reply.status === 404 && field(reply.body, "error") === "unknown_computer") return;
    if (reply.status < 200 || reply.status >= 300) throw edgeFailure(action, reply, "other");
  }

  /** The account's Cloud sandboxes. An edge without the route has none to show. */
  sandboxes(action: string): Promise<AccountSandboxes> {
    return this.read(action, ["sandboxes"], (body) => ({ ...parseAccountSandboxes(body), available: true }), NO_SANDBOXES, { ...NO_SANDBOXES, nothingLeft: true });
  }

  async sandboxAction(action: string, sandboxId: string, what: "start" | "stop"): Promise<void> {
    await this.post(action, ["sandboxes", sandboxId, what], {});
  }

  /** Deleting one that is gone already is no failure (the edge answers 204 for an unknown id). */
  async deleteSandbox(action: string, sandboxId: string): Promise<void> {
    const reply = await edgeCall(this.core, action, "DELETE", (org) => cloudPath(org, "sandboxes", sandboxId), undefined, ACTION_MS);
    if (reply.status === 404 && field(reply.body, "error") === "unknown_sandbox") return;
    if (reply.status < 200 || reply.status >= 300) throw edgeFailure(action, reply, "other");
  }
}
