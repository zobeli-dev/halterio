/**
 * VaultFlow — one Durable Object per browser sign-in with a Cloud provider,
 * `flow1/{flowId}` (docs/design/cloud-providers.md §3, "Signing in").
 *
 * The provider's callback reaches the edge without a Halterio session, so
 * the flow is what knows whose account it is for. `state` is
 * `{flowId}{secret}`: the first half finds this object, the second proves the
 * caller has the link the person's own app opened. The code is exchanged
 * only by the POST of a page that named that Halterio account: `describe`
 * makes a one-time token bound to the code it was shown with, and `finish`
 * needs both back. Single use, 10 minutes.
 */
import { DurableObject } from "cloudflare:workers";
import type { ComputeConsent, ComputeFlowPoll, ComputeFlowResult, ComputeFlowStart, ComputeProviderId, VaultResult } from "./api";
import { loadKeyring, openJson, sealJson } from "./crypto";
import { randomId, toBase64Url, utf8 } from "./encoding";
import type { Env } from "./env";
import { computeStub } from "./names";
import { authorizeUrl, COMPUTE_OAUTH, exchangeCode } from "./providers/compute-oauth";
import type { FetchFn } from "./providers/types";
import { fail, ok } from "./result";

export const FLOW_TTL_MS = 10 * 60_000;
/** The outcome stays readable a while for the app's poll. */
const KEEP_MS = 60 * 60_000;
const POLL_SECS = 2;
/** Both halves of a `state` are 16 random bytes. */
const HALF = 22;

export const EXPIRED = "This sign-in has expired. Start again from Halterio.";

export const parseState = (state: unknown): { readonly flowId: string; readonly secret: string } | undefined =>
  typeof state === "string" && /^[A-Za-z0-9_-]{44}$/.test(state)
    ? { flowId: state.slice(0, HALF), secret: state.slice(HALF) }
    : undefined;

interface Flow {
  readonly flowId: string;
  readonly userId: string;
  readonly orgId: string;
  readonly provider: ComputeProviderId;
  readonly redirectUri: string;
  readonly who: string;
  readonly returnTo?: string;
  readonly expiresAt: number;
  readonly secretHash: string;
  /** The PKCE verifier, sealed. */
  readonly envelope: string;
  readonly phase: "waiting" | "exchanging" | "connected" | "failed";
  readonly confirmHash?: string;
  readonly codeHash?: string;
  readonly error?: string;
}

const sha256 = async (text: string): Promise<string> =>
  toBase64Url(new Uint8Array(await crypto.subtle.digest("SHA-256", utf8(text))));

export class VaultFlow extends DurableObject<Env> {
  /** Resolved at call time so tests can stub the global `fetch`. */
  private readonly fetchFn: FetchFn = (input, init) => fetch(input, init);

  async start(
    flowId: string,
    request: Pick<Flow, "userId" | "orgId" | "provider" | "redirectUri" | "who" | "returnTo">
  ): Promise<VaultResult<ComputeFlowStart>> {
    const config = COMPUTE_OAUTH[request.provider];
    const app = config?.client(this.env);
    if (!config || !app) return fail("unavailable", "Browser sign-in isn’t set up for this provider.");
    if (this.read()) return fail("forbidden", "flow already started");
    const secret = randomId(16);
    const verifier = randomId(48);
    const expiresAt = Date.now() + FLOW_TTL_MS;
    this.write({
      ...request,
      flowId,
      expiresAt,
      secretHash: await sha256(secret),
      envelope: await sealJson(await loadKeyring(this.env), verifier, this.aad(request.userId, flowId)),
      phase: "waiting"
    });
    await this.ctx.storage.setAlarm(expiresAt + KEEP_MS);
    const url = authorizeUrl(config, app.id, {
      redirectUri: request.redirectUri,
      state: `${flowId}${secret}`,
      challenge: await sha256(verifier)
    });
    return ok({ flowId, url, intervalSecs: POLL_SECS, expiresAt });
  }

  poll(userId: string, orgId: string): VaultResult<ComputeFlowPoll> {
    const flow = this.read();
    if (!flow || flow.userId !== userId || flow.orgId !== orgId) return fail("not_found", "No such sign-in.");
    if (flow.phase === "connected") return ok({ state: "connected" });
    if (flow.phase === "failed") return ok({ state: "failed", ...(flow.error ? { error: flow.error } : {}) });
    return Date.now() >= flow.expiresAt ? ok({ state: "failed", error: EXPIRED }) : ok({ state: "pending" });
  }

  async describe(provider: ComputeProviderId, secret: string, code: string): Promise<VaultResult<ComputeConsent>> {
    if (!(await this.waiting(provider, secret))) return fail("stale", EXPIRED);
    const confirm = randomId(24);
    const [confirmHash, codeHash] = [await sha256(confirm), await sha256(code)];
    const flow = this.read();
    if (flow?.phase !== "waiting") return fail("stale", EXPIRED);
    this.write({ ...flow, confirmHash, codeHash });
    return ok({ provider, who: flow.who, confirm });
  }

  async finish(
    provider: ComputeProviderId,
    secret: string,
    code: string,
    confirm: string
  ): Promise<VaultResult<ComputeFlowResult>> {
    if (!(await this.waiting(provider, secret))) return fail("stale", EXPIRED);
    const [confirmHash, codeHash] = [await sha256(confirm), await sha256(code)];
    // Read and spent in one step: a second POST finds it taken.
    const flow = this.read();
    if (flow?.phase !== "waiting") return fail("stale", EXPIRED);
    if (!flow.confirmHash || flow.confirmHash !== confirmHash || flow.codeHash !== codeHash) {
      return fail("forbidden", EXPIRED);
    }
    this.write({ ...flow, phase: "exchanging" });
    const failed = (message: string) => {
      this.write({ ...flow, phase: "failed", error: message });
      return fail("upstream", message);
    };
    try {
      const config = COMPUTE_OAUTH[provider]!;
      const app = config.client(this.env);
      if (!app) return failed("Browser sign-in isn’t set up for this provider.");
      const aad = this.aad(flow.userId, flow.flowId);
      const verifier = (await openJson<string>(await loadKeyring(this.env), flow.envelope, aad)).value;
      const outcome = await exchangeCode(config, app, { code, redirectUri: flow.redirectUri, verifier }, Date.now(), this.fetchFn);
      if (outcome.kind !== "ok") {
        console.warn(JSON.stringify({ event: "vault.compute.exchange", provider, ok: false, reason: outcome.reason }));
        return failed("The provider didn’t finish the sign-in. Try again.");
      }
      const stored = await computeStub(this.env, flow.userId, provider).put(flow.userId, provider, flow.orgId, {
        kind: "browser",
        ...outcome.tokens
      });
      if (!stored.ok) return failed("Halterio couldn’t save the sign-in. Try again.");
      const granted = outcome.scope;
      return ok({
        userId: flow.userId,
        orgId: flow.orgId,
        provider,
        credentialId: stored.value.credentialId,
        // No list in the answer: everything asked for (RFC 6749 §5.1).
        missing: granted ? config.scopes.filter((scope) => !granted.includes(scope)) : [],
        ...(flow.returnTo ? { returnTo: flow.returnTo } : {})
      });
    } catch (error) {
      console.error(JSON.stringify({ event: "vault.compute.exchange", provider, name: (error as Error)?.name }));
      return failed("Halterio couldn’t finish the sign-in. Try again.");
    }
  }

  async settle(provider: ComputeProviderId, secret: string, error: string | undefined): Promise<VaultResult<null>> {
    const hash = await sha256(secret);
    const flow = this.read();
    if (!flow || flow.provider !== provider || flow.secretHash !== hash) return fail("stale", EXPIRED);
    // `connected` is only for a flow whose code was exchanged.
    if (error === undefined && flow.phase !== "exchanging") return fail("stale", EXPIRED);
    if (flow.phase === "connected" || flow.phase === "failed") return ok(null);
    this.write(error === undefined ? { ...flow, phase: "connected" } : { ...flow, phase: "failed", error });
    return ok(null);
  }

  override async alarm(): Promise<void> {
    await this.ctx.storage.deleteAll();
  }

  private async waiting(provider: ComputeProviderId, secret: string): Promise<boolean> {
    const hash = await sha256(secret);
    const flow = this.read();
    return (
      flow !== undefined &&
      flow.provider === provider &&
      flow.secretHash === hash &&
      flow.phase === "waiting" &&
      Date.now() < flow.expiresAt
    );
  }

  private aad(userId: string, flowId: string): string {
    return `${userId}|compute-flow|${flowId}`;
  }

  private read(): Flow | undefined {
    return this.ctx.storage.kv.get<Flow>("flow");
  }

  private write(flow: Flow): void {
    this.ctx.storage.kv.put("flow", flow);
  }
}
