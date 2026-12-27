import { handleBlobRoute } from "../../src/blob-route";
import { chatRoute } from "../../src/chat-route";
import { DurableObject, WorkerEntrypoint } from "cloudflare:workers";
import { authenticate, unlessUnchecked } from "../../src/auth";
import { accountRoute, pushTargetRoute } from "../../src/account-route";
import { ticketRoute } from "../../src/tickets";
import {
  nudgeDevice,
  handleCloudRoute,
  handleRunnerPublicRoute
} from "../../src/cloud/routes";
import { handleHookPublicRoute } from "../../src/cloud/hook-routes";
import { maintenanceRoute } from "../../src/owned-rooms";
import { deletionRoute, deletionStatusRoute } from "../../src/account-deletion";
export { AccountDeletionWorkflow } from "../../src/deletion-workflow";
import { fakeSignInPage, handleProviderCallback } from "../../src/cloud/provider-routes";
import { handleBotPublicRoute, handleBotRoute } from "../../src/bot/routes";
import type { Env } from "../../src/env";
import { deviceParam, forward } from "../../src/forward";
import { runnerChatGate, runnerDeviceGate } from "../../src/runner-access";
import { previewRoute } from "../../src/preview-route";
import { runnerRefusal } from "../../src/runner-policy";
import { handleVaultRoute } from "../../src/vault-routes";
export { DeviceRoom } from "../../src/device-room";
export { ChatRoom } from "../../src/chat-room";
export { PreviewRoom } from "../../src/preview-room";
export { RegistryRoom } from "../../src/registry-room";
export { CloudAccount } from "../../src/cloud/cloud-account";
export { CloudIndex } from "../../src/cloud/cloud-index";
export { BotIndex } from "../../src/bot/bot-index";
export { ComputerWorkflow, DeleteWorkflow, ProvisionWorkflow, SleepWorkflow, WakeWorkflow } from "../../src/cloud/workflows";
export { SandboxWorkflow } from "../../src/cloud/sandbox-workflow";

/** Bare SQLite-backed DO; tests reach its real `ctx.storage.sql` via
 * `runInDurableObject` (the cloudflare-os TEST_OVERSEER pattern). */
export class TestLogRoom extends DurableObject {}

// ── VAULT stand-in: the `VaultApi` RPC surface, recording every call.
//    Behavior keys off the caller's user id so tests can pick an outcome.
type Caller = { userId: string; orgId: string; kind: string; deviceId?: string };
const vaultCalls: { method: string; args: unknown[] }[] = [];
const STATUS = { connections: [], devices: [], available: true };
const rebindConnections = new Map<string, Map<string, string[]>>();
const ACCOUNTS = [{ slot: "a1", status: "connected", active: true, kind: "api-key", account: "…abcd", authorizedDevices: ["cloud-1"], createdAt: 1, updatedAt: 1 }];

export class VaultStub extends WorkerEntrypoint {
  private answer(method: string, args: unknown[], value: unknown) {
    vaultCalls.push({ method, args });
    const caller = args[0] as Caller;
    if (caller.userId.startsWith("vault-throw")) throw new Error("vault exploded");
    if (caller.userId.startsWith("vault-fail")) {
      return { ok: false, error: "needs_reconnect", message: "Reconnect GitHub.", status: 409 };
    }
    if (caller.userId.startsWith("vault-weird")) return { ok: false, error: "upstream", message: "odd", status: 200 };
    if (caller.userId.startsWith("vault-down")) return { ok: false, error: "unavailable", message: "KMS down", status: 503 };
    return { ok: true, value };
  }
  /** `rebind*` users have connections that remember what they're authorized for. */
  private connections(caller: Caller) {
    if (!caller.userId.startsWith("rebind")) return STATUS;
    const mine = rebindConnections.get(caller.userId) ?? new Map<string, string[]>();
    return {
      ...STATUS,
      connections: [...mine].map(([provider, authorizedDevices]) => ({ provider, status: "connected", authorizedDevices, updatedAt: 1 }))
    };
  }
  status(caller: Caller) { return this.answer("status", [caller], this.connections(caller)); }
  putCredential(caller: Caller, provider: string, req: unknown) { return this.answer("putCredential", [caller, provider, req], STATUS); }
  authorize(caller: Caller, provider: string, devices: string[]) {
    if (caller.userId.startsWith("rebind")) {
      const mine = rebindConnections.get(caller.userId) ?? new Map<string, string[]>();
      mine.set(provider, devices);
      rebindConnections.set(caller.userId, mine);
    }
    return this.answer("authorize", [caller, provider, devices], this.connections(caller));
  }
  disconnect(caller: Caller, provider: string) { return this.answer("disconnect", [caller, provider], STATUS); }
  enrollDevice(caller: Caller, req: unknown) { return this.answer("enrollDevice", [caller, req], STATUS); }
  revokeDevice(caller: Caller, deviceId: string) { return this.answer("revokeDevice", [caller, deviceId], STATUS); }
  setDisabled(caller: Caller, disabled: boolean) { return this.answer("setDisabled", [caller, disabled], STATUS); }
  grant(caller: Caller, req: { provider: string }) {
    return this.answer("grant", [caller, req], { provider: req.provider, accessToken: "tok", expiresAt: 1, generation: 1 });
  }
  githubDeviceStart(caller: Caller, devices: string[]) {
    return this.answer("githubDeviceStart", [caller, devices], { flowId: "f1", userCode: "ABCD-1234", verificationUri: "https://github.com/login/device", intervalSecs: 5, expiresAt: 1 });
  }
  githubDevicePoll(caller: Caller, flowId: string) { return this.answer("githubDevicePoll", [caller, flowId], { state: "pending" }); }
  githubRepos(caller: Caller, query?: string) {
    return this.answer("githubRepos", [caller, query], [
      { fullName: "acme/app", cloneUrl: "https://github.com/acme/app.git", defaultBranch: "main", private: true, pushedAt: 2 }
    ]);
  }
  githubBranches(caller: Caller, repo: string) {
    return this.answer("githubBranches", [caller, repo], ["main", "dev"]);
  }
  accounts(caller: Caller, provider: string) { return this.answer("accounts", [caller, provider], ACCOUNTS); }
  activateAccount(caller: Caller, provider: string, slot: string | null) {
    return this.answer("activateAccount", [caller, provider, slot], ACCOUNTS);
  }
  forgetAccount(caller: Caller, provider: string, slot: string) { return this.answer("forgetAccount", [caller, provider, slot], []); }
  purgeRetired(caller: Caller) { return this.answer("purgeRetired", [caller], { removed: 2 }); }
  forgetPerson(caller: Caller) {
    for (const [id, c] of credentials) if (c.userId === caller.userId) credentials.delete(id);
    return this.answer("forgetPerson", [caller], null);
  }
  /** The GitHub user of a person's connection: a stable id from their user id. */
  githubIdentity(caller: Caller) {
    let id = 7;
    for (const ch of caller.userId) id = (id * 31 + ch.charCodeAt(0)) % 1_000_000_007;
    return this.answer("githubIdentity", [caller], { id, login: `gh-${caller.userId}` });
  }
  // System calls (no caller): recorded, never refused.
  sealSystem(purpose: string, plaintext: string) {
    vaultCalls.push({ method: "sealSystem", args: [purpose] });
    return { ok: true, value: `sealed.${btoa(JSON.stringify([purpose, plaintext]))}` };
  }
  openSystem(purpose: string, envelope: string) {
    vaultCalls.push({ method: "openSystem", args: [purpose] });
    const [sealedFor, plaintext] = JSON.parse(atob(envelope.replace(/^sealed\./, ""))) as [string, string];
    return sealedFor === purpose ? { ok: true, value: { plaintext } } : { ok: false, error: "bad_request", message: "wrong purpose", status: 400 };
  }
  botGithubToken(installationId: number, repository: string) {
    vaultCalls.push({ method: "botGithubToken", args: [installationId, repository] });
    return { ok: true, value: { token: `ghs_reply_${installationId}`, expiresAt: Date.now() + 3_600_000 } };
  }
  calls() { return vaultCalls; }

  // The compute class (docs/design/cloud-providers.md §3), as far as the edge
  // sees it: what is kept, whose it is, and who may have it. The vault's own
  // tests hold the rest.
  private compute(method: string, args: unknown[], value: unknown = null) {
    vaultCalls.push({ method, args });
    return { ok: true, value };
  }
  computeSignIns() { return { ok: true, value: ["boat", "fake"] }; }
  putComputeKey(caller: Caller, provider: string, key: string) {
    return this.compute("putComputeKey", [caller, provider, key], { credentialId: keep(caller, provider, key, "key") });
  }
  commitCompute(caller: Caller, provider: string, request: { credentialId: string; connectionId: string }) {
    const answer = this.compute("commitCompute", [caller, provider, request]);
    const mine = credentials.get(request.credentialId);
    if (!mine || !owns(mine, caller, provider)) return NO_CREDENTIAL;
    for (const [id, c] of credentials) if (c !== mine && c.committed && owns(c, caller, provider)) credentials.delete(id);
    credentials.delete(request.credentialId);
    credentials.set(request.connectionId, { ...mine, committed: true });
    return answer;
  }
  leaseCompute(caller: Caller, provider: string, request: { connectionId: string; purpose: string; fresh?: boolean; generation?: number }) {
    this.compute("leaseCompute", [caller, provider, request]);
    if (caller.kind !== "user") return { ok: false, error: "forbidden", message: "Not for a machine.", status: 403 };
    const mine = credentials.get(request.connectionId);
    if (!mine || !owns(mine, caller, provider)) return NO_CREDENTIAL;
    const switches = compute.get(caller.userId);
    if (switches?.off && request.purpose !== "cleanup") return { ok: false, error: "disabled", message: "The vault is turned off.", status: 403 };
    if (request.fresh && switches?.fresh && request.generation === mine.generation) {
      mine.token = switches.fresh;
      mine.generation++;
      switches.fresh = undefined;
    }
    return { ok: true, value: { token: mine.token, kind: mine.kind, generation: mine.generation } };
  }
  disconnectCompute(caller: Caller, provider: string, id: string) {
    const answer = this.compute("disconnectCompute", [caller, provider, id]);
    for (const [key, c] of credentials) if (key === id && owns(c, caller, provider)) credentials.delete(key);
    return answer;
  }
  startComputeFlow(caller: Caller, provider: string, request: { redirectUri: string; who: string; returnTo?: string }) {
    const flowId = crypto.randomUUID();
    const state = `st-${flowId}`;
    flows.set(state, { caller, provider, ...request, flowId, phase: "pending" });
    const url = `https://provider.test/authorize?${new URLSearchParams({ state, redirect_uri: request.redirectUri })}`;
    return this.compute("startComputeFlow", [caller, provider, request], { flowId, url, intervalSecs: 2, expiresAt: Date.now() + 600_000 });
  }
  computeFlow(caller: Caller, flowId: string) {
    const flow = [...flows.values()].find((f) => f.flowId === flowId && f.caller.userId === caller.userId && f.caller.orgId === caller.orgId);
    if (!flow) return { ok: false, error: "not_found", message: "No such sign-in.", status: 404 };
    return { ok: true, value: { state: flow.phase === "exchanging" ? "pending" : flow.phase, ...(flow.error ? { error: flow.error } : {}) } };
  }
  describeComputeFlow(request: { provider: string; state: string; code: string }) {
    const flow = flows.get(request.state);
    if (flow?.phase !== "pending" || flow.provider !== request.provider) return EXPIRED_FLOW;
    flow.code = request.code;
    flow.confirm = crypto.randomUUID();
    return { ok: true, value: { provider: flow.provider, who: flow.who, confirm: flow.confirm } };
  }
  /** The code is the token it is exchanged for; `partial-…` leaves a
   * permission unticked. */
  finishComputeFlow(request: { provider: string; state: string; code: string; confirm: string }) {
    const flow = flows.get(request.state);
    if (flow?.phase !== "pending" || flow.provider !== request.provider || flow.code !== request.code || flow.confirm !== request.confirm) return EXPIRED_FLOW;
    flow.phase = "exchanging";
    const { caller, provider, returnTo } = flow;
    return {
      ok: true,
      value: {
        userId: caller.userId,
        orgId: caller.orgId,
        provider,
        credentialId: keep(caller, provider, request.code, "browser"),
        missing: request.code.startsWith("partial-") ? ["sandbox.stop"] : [],
        ...(returnTo ? { returnTo } : {})
      }
    };
  }
  settleComputeFlow(request: { state: string; error?: string }) {
    const flow = flows.get(request.state);
    if (!flow) return EXPIRED_FLOW;
    flow.phase = request.error === undefined ? "connected" : "failed";
    flow.error = request.error;
    return { ok: true, value: null };
  }
  /** Test control: the credential a `fresh` lease gets, the kill switch, or a
   * credential the vault lost. */
  setCompute(userId: string, change: { fresh?: string; off?: boolean; gone?: boolean }) {
    compute.set(userId, { ...compute.get(userId), ...change });
    if (change.gone) for (const [id, c] of credentials) if (c.userId === userId) credentials.delete(id);
  }
}

interface Credential { userId: string; orgId: string; provider: string; token: string; kind: "browser" | "key"; generation: number; committed?: boolean }
interface FlowRow { caller: Caller; provider: string; flowId: string; who: string; returnTo?: string; phase: "pending" | "exchanging" | "connected" | "failed"; code?: string; confirm?: string; error?: string }
const credentials = new Map<string, Credential>();
const flows = new Map<string, FlowRow>();
const compute = new Map<string, { fresh?: string; off?: boolean }>();
const NO_CREDENTIAL = { ok: false, error: "not_found", message: "No such connection.", status: 404 };
const EXPIRED_FLOW = { ok: false, error: "stale", message: "This sign-in has expired. Start again from Halterio.", status: 409 };
const owns = (c: Credential, caller: Caller, provider: string) => c.userId === caller.userId && c.orgId === caller.orgId && c.provider === provider;
const keep = (caller: Caller, provider: string, token: string, kind: "browser" | "key") => {
  const id = `cred-${crypto.randomUUID()}`;
  credentials.set(id, { userId: caller.userId, orgId: caller.orgId, provider, token, kind, generation: 1 });
  return id;
};

const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });

/**
 * The production routing seam, in src/index.ts's order, minus the routes
 * that need loro's WASM (which cannot load in this tier): the cloud
 * provider callback and runner pre-bearer routes, bearer gate, runner policy, /cloud, /vault, preview,
 * /device (with Cloud auto-wake), /registry, /chat2 and /blob (with the
 * runner chat gate) — all through the production `forward`.
 */
const edge = {
  async fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    const url = new URL(request.url);
    const provider = await handleProviderCallback(request, env, url);
    if (provider) return provider;
    if (url.pathname === "/dev/cloud/fake-oauth") return fakeSignInPage(env, url);
    const runner = await handleRunnerPublicRoute(request, env, url);
    if (runner) return runner;
    // Webhooks are off for this tier's routes, as on every deployment; a
    // test turns them on for one request with this header. (The binding is
    // on so the Durable Objects' alarms hand calls over: vitest.workerd.config.ts.)
    const hooksEnv: Env =
      request.headers.get("x-test-hooks-intake") === "on" ? { ...env, HOOKS_INTAKE: "on" } : { ...env, HOOKS_INTAKE: undefined };
    const deletionStatus = await deletionStatusRoute(request, env, url);
    if (deletionStatus) return deletionStatus;
    const maintained = await maintenanceRoute(request, env, url);
    if (maintained) return maintained;
    const hook = await handleHookPublicRoute(request, hooksEnv, url);
    if (hook) return hook;
    // The bot, the same way: off for the routes unless `x-test-bot-intake: on`.
    const botEnv: Env =
      request.headers.get("x-test-bot-intake") === "on" ? { ...env, BOT_INTAKE: "on" } : { ...env, BOT_INTAKE: undefined };
    const botPublic = await handleBotPublicRoute(request, botEnv, url, ctx);
    if (botPublic) return botPublic;
    const auth = await authenticate(env, request);
    if (!auth) return new Response("Unauthorized", { status: 401 });
    const refused = runnerRefusal(auth, request.method, url);
    if (refused) return json({ error: "forbidden", message: refused }, 403);
    const ticketed = await ticketRoute(request, env, auth, url);
    if (ticketed) return ticketed;
    const deletion = await deletionRoute(request, env, auth, url);
    if (deletion) return deletion;
    const account = accountRoute(request, env, auth, url);
    if (account) return account;
    const bot = await handleBotRoute(request, botEnv, auth, url);
    if (bot) return bot;
    const cloud = await handleCloudRoute(request, hooksEnv, auth, url);
    if (cloud) return cloud;
    const vault = await handleVaultRoute(request, env, auth, url);
    if (vault) return vault;
    const preview = previewRoute(request, env, auth);
    if (preview) return preview;
    const parts = url.pathname.split("/").filter(Boolean);
    const id = /^[A-Za-z0-9_-]{1,128}$/;
    if (parts[0] === "device" && parts[1] && id.test(parts[1])) {
      const deviceId = parts[1];
      const room = `d2/${deviceId}`;
      if (parts[2] === "ws" || parts[2] === "nudge") {
        const refusedDevice = await runnerDeviceGate(env, auth, deviceId);
        if (refusedDevice) return refusedDevice;
      }
      if (parts[2] === "ws") {
        const role = url.searchParams.get("role") === "host" ? "host" : "client";
        return forward(env.DEVICE_ROOMS, room, request, auth, "/ws", `?role=${role}&connId=${crypto.randomUUID()}`);
      }
      if (parts[2] === "nudge" && request.method === "POST") {
        return nudgeDevice(env, ctx, auth, deviceId, () => forward(env.DEVICE_ROOMS, room, request, auth, "/nudge", ""));
      }
      if (parts[2] === "status") return forward(env.DEVICE_ROOMS, room, request, auth, "/status", "");
      if (parts[2] === "sidecar" && parts[3]) return forward(env.DEVICE_ROOMS, room, request, auth, `/sidecar/${parts[3]}`, "");
    }
    if (parts[0] === "registry" && parts[1] === auth.orgId) {
      const room = `reg1/${parts[1]}/${auth.userId}`;
      if (parts[2] === "ws") return forward(env.REGISTRY_ROOMS, room, request, auth, "/ws", `?${deviceParam(url).replace(/^&/, "")}`);
      if (parts[2] === "rows" || parts[2] === "push" || parts[2] === "stats") {
        return forward(env.REGISTRY_ROOMS, room, request, auth, `/${parts[2]}`, url.search);
      }
      if (parts[2] === "push-target" && (request.method === "POST" || request.method === "DELETE")) {
        return pushTargetRoute(request, env, auth, url, room);
      }
    }
    if (parts[0] === "chat2" && parts[1] && id.test(parts[1])) {
      const notHost = await runnerChatGate(env, auth, parts[1]);
      if (notHost) return notHost;
    }
    const chat = chatRoute(request, env, auth);
    if (chat) return chat;
    const blob = await handleBlobRoute(request, env, auth, parts);
    if (blob) return blob;
    return new Response("test fixture", { status: 404 });
  }
};

export default { fetch: (request: Request, env: Env, ctx: ExecutionContext) => unlessUnchecked(edge.fetch(request, env, ctx)) };
