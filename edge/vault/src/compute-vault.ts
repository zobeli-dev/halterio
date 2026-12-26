/**
 * The compute class's authorization layer (docs/design/cloud-providers.md
 * §3), the counterpart of vault.ts: plain code over an `Env`, so tests can
 * drive it with any env.
 *
 * A runner is refused everywhere: a machine never holds, reads or changes
 * the credential it is paid with. The kill switches (global and per person)
 * refuse everything that uses or adds access and still answer `cleanup`
 * leases and disconnects, so turning the vault off never leaves machines
 * running up a bill.
 */
import type {
  ComputeCandidate,
  ComputeConsent,
  ComputeFlowPoll,
  ComputeFlowResult,
  ComputeFlowStart,
  ComputeLease,
  ComputeLeaseRequest,
  ComputeProviderId,
  ComputeRpc,
  VaultCaller,
  VaultResult
} from "./api";
import { COMPUTE_PROVIDERS } from "./api";
import { EXPIRED, parseState } from "./compute-flow";
import { randomId } from "./encoding";
import type { Env } from "./env";
import { computeStub, devicesStub, flowStub } from "./names";
import { COMPUTE_OAUTH } from "./providers/compute-oauth";
import { fail, ok, type VaultFailure } from "./result";
import { isCaller, isComputeProvider, isFlowId, isId } from "./validate";

/** Longer than any provider's key; no spaces or control characters. */
const KEY_RE = /^[\x21-\x7e]{1,4096}$/;
const CODE_RE = /^[\x21-\x7e]{1,4096}$/;
const MAX_TEXT = 512;

const isText = (value: unknown, max = MAX_TEXT): value is string =>
  typeof value === "string" && value.length > 0 && value.length <= max;

export class ComputeVault implements ComputeRpc {
  constructor(private readonly env: Env) {}

  async computeSignIns(): Promise<VaultResult<readonly ComputeProviderId[]>> {
    return ok(COMPUTE_PROVIDERS.filter((provider) => COMPUTE_OAUTH[provider]?.client(this.env) !== undefined));
  }

  putComputeKey(caller: VaultCaller, provider: ComputeProviderId, key: string): Promise<VaultResult<ComputeCandidate>> {
    return this.run(caller, provider, "use", async () => {
      if (typeof key !== "string" || !KEY_RE.test(key)) return fail("bad_request", "That doesn’t look like a key.");
      return computeStub(this.env, caller.userId, provider).put(caller.userId, provider, caller.orgId, { kind: "key", key });
    });
  }

  startComputeFlow(
    caller: VaultCaller,
    provider: ComputeProviderId,
    request: { readonly redirectUri: string; readonly who: string; readonly returnTo?: string }
  ): Promise<VaultResult<ComputeFlowStart>> {
    return this.run(caller, provider, "use", async () => {
      if (!isText(request?.redirectUri) || !URL.canParse(request.redirectUri) || !isText(request.who)) {
        return fail("bad_request", "expected {redirectUri, who, returnTo?}");
      }
      if (request.returnTo !== undefined && !isText(request.returnTo)) return fail("bad_request", "malformed returnTo");
      const flowId = randomId(16);
      return flowStub(this.env, flowId).start(flowId, {
        userId: caller.userId,
        orgId: caller.orgId,
        provider,
        redirectUri: request.redirectUri,
        who: request.who,
        ...(request.returnTo ? { returnTo: request.returnTo } : {})
      });
    });
  }

  async computeFlow(caller: VaultCaller, flowId: string): Promise<VaultResult<ComputeFlowPoll>> {
    const refused = await this.refuse(caller, "use");
    if (refused) return refused;
    if (!isFlowId(flowId)) return fail("not_found", "No such sign-in.");
    return flowStub(this.env, flowId).poll(caller.userId, caller.orgId);
  }

  describeComputeFlow(request: {
    readonly provider: ComputeProviderId;
    readonly state: string;
    readonly code: string;
  }): Promise<VaultResult<ComputeConsent>> {
    return this.byState(request, async (stub, secret) => {
      if (typeof request.code !== "string" || !CODE_RE.test(request.code)) return fail("bad_request", EXPIRED);
      return stub.describe(request.provider, secret, request.code);
    });
  }

  finishComputeFlow(request: {
    readonly provider: ComputeProviderId;
    readonly state: string;
    readonly code: string;
    readonly confirm: string;
  }): Promise<VaultResult<ComputeFlowResult>> {
    return this.byState(request, async (stub, secret) => {
      if (typeof request.code !== "string" || !CODE_RE.test(request.code) || !isText(request.confirm)) {
        return fail("bad_request", EXPIRED);
      }
      return stub.finish(request.provider, secret, request.code, request.confirm);
    });
  }

  settleComputeFlow(request: {
    readonly provider: ComputeProviderId;
    readonly state: string;
    readonly error?: string;
  }): Promise<VaultResult<null>> {
    return this.byState(request, async (stub, secret) =>
      stub.settle(request.provider, secret, request.error === undefined ? undefined : String(request.error).slice(0, MAX_TEXT))
    );
  }

  commitCompute(
    caller: VaultCaller,
    provider: ComputeProviderId,
    request: { readonly credentialId: string; readonly connectionId: string; readonly signIn?: string }
  ): Promise<VaultResult<null>> {
    return this.run(caller, provider, "use", async () => {
      if (!isId(request?.credentialId) || !isId(request.connectionId)) return fail("bad_request", "malformed id");
      if (request.signIn !== undefined && !isText(request.signIn)) return fail("bad_request", "malformed signIn");
      return computeStub(this.env, caller.userId, provider).commit(
        caller.userId,
        provider,
        caller.orgId,
        request.credentialId,
        request.connectionId,
        request.signIn
      );
    });
  }

  leaseCompute(
    caller: VaultCaller,
    provider: ComputeProviderId,
    request: ComputeLeaseRequest
  ): Promise<VaultResult<ComputeLease>> {
    const purpose = request?.purpose === "cleanup" ? "cleanup" : "use";
    return this.run(caller, provider, purpose, async () => {
      if (!isId(request?.connectionId)) return fail("bad_request", "malformed connection id");
      return computeStub(this.env, caller.userId, provider).lease(caller.userId, provider, caller.orgId, {
        connectionId: request.connectionId,
        purpose,
        ...(request.fresh === true ? { fresh: true } : {}),
        ...(Number.isSafeInteger(request.generation) ? { generation: request.generation } : {})
      });
    });
  }

  disconnectCompute(caller: VaultCaller, provider: ComputeProviderId, id: string): Promise<VaultResult<null>> {
    return this.run(caller, provider, "cleanup", async () => {
      if (!isId(id)) return fail("bad_request", "malformed connection id");
      return computeStub(this.env, caller.userId, provider).disconnect(caller.userId, provider, caller.orgId, id);
    });
  }

  // ── internals ────────────────────────────────────────────────────────────

  private async run<T>(
    caller: VaultCaller,
    provider: ComputeProviderId,
    purpose: "use" | "cleanup",
    body: () => Promise<VaultResult<T>>
  ): Promise<VaultResult<T>> {
    const refused = await this.refuse(caller, purpose);
    if (refused) return refused;
    if (!isComputeProvider(provider)) return fail("bad_request", "unknown Cloud provider");
    return this.guard(body);
  }

  private async refuse(caller: VaultCaller, purpose: "use" | "cleanup"): Promise<VaultFailure | undefined> {
    if (this.env.VAULT_DISABLED === "1" && purpose === "use") return fail("disabled", "the vault is disabled", 503);
    if (!isCaller(caller) || !isId(caller.orgId)) return fail("bad_request", "malformed caller identity");
    if (caller.kind !== "user") return fail("forbidden", "runner tokens may not reach a Cloud provider account");
    if (purpose === "cleanup") return undefined;
    const disabled = await this.guard(async () => devicesStub(this.env, caller.userId).isDisabled(caller.userId));
    if (!disabled.ok) return disabled;
    return disabled.value ? fail("disabled", "the vault is disabled for this user", 403) : undefined;
  }

  private async byState<T>(
    request: { readonly provider: ComputeProviderId; readonly state: string },
    body: (stub: ReturnType<typeof flowStub>, secret: string) => Promise<VaultResult<T>>
  ): Promise<VaultResult<T>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    const state = parseState(request?.state);
    if (!isComputeProvider(request?.provider) || !state) return fail("stale", EXPIRED);
    return this.guard(() => body(flowStub(this.env, state.flowId), state.secret));
  }

  /** A bug answers `unavailable` instead of throwing across the binding. */
  private async guard<T>(body: () => Promise<VaultResult<T>>): Promise<VaultResult<T>> {
    try {
      return await body();
    } catch (error) {
      console.error(JSON.stringify({ event: "vault.compute.error", name: (error as Error)?.name }));
      return fail("unavailable", "internal vault error", 500);
    }
  }
}
