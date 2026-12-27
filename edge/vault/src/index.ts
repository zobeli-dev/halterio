/**
 * halterio-vault — the credential vault Worker (docs/design/cloud-device.md,
 * "Credential vault"). Holds users' provider credentials encrypted under a
 * KEK kept in Worker secrets (crypto.ts) and hands out short-lived grants
 * (access tokens, never refresh tokens) to enrolled, authorized devices.
 *
 * There is deliberately no HTTP surface: `fetch` is a constant 404 and the
 * Worker has no routes or workers.dev URL. The main edge Worker reaches it
 * through the `VAULT` service binding (`entrypoint: "VaultApi"`), passing the
 * identity it already verified; `VaultApi` implements `VaultRpc` (api.ts).
 */
import { WorkerEntrypoint } from "cloudflare:workers";
import type {
  ComputeCandidate,
  ComputeConsent,
  ComputeFlowPoll,
  ComputeFlowResult,
  ComputeFlowStart,
  ComputeLease,
  ComputeLeaseRequest,
  ComputeProviderId,
  EnrollDeviceRequest,
  BotGithubToken,
  GithubDevicePoll,
  GithubIdentityView,
  OpenedSystemSecret,
  GithubDeviceStart,
  GithubRepoView,
  Grant,
  GrantRequest,
  PurgeRetiredView,
  PutCredentialRequest,
  VaultCaller,
  VaultProviderId,
  VaultResult,
  VaultRpc,
  VaultStatusView,
  VaultAccountView
} from "./api";
import { runCanary } from "./canary";
import { ComputeVault } from "./compute-vault";
import type { Env } from "./env";
import { Vault } from "./vault";

export { VaultAccount } from "./account";
export { VaultCompute } from "./compute";
export { VaultFlow } from "./compute-flow";
export { VaultDevices } from "./devices";

export class VaultApi extends WorkerEntrypoint<Env> implements VaultRpc {
  private vault(): Vault {
    return new Vault(this.env);
  }

  status(caller: VaultCaller): Promise<VaultResult<VaultStatusView>> {
    return this.vault().status(caller);
  }

  putCredential(
    caller: VaultCaller,
    provider: VaultProviderId,
    request: PutCredentialRequest
  ): Promise<VaultResult<VaultStatusView>> {
    return this.vault().putCredential(caller, provider, request);
  }

  authorize(
    caller: VaultCaller,
    provider: VaultProviderId,
    authorizedDevices: readonly string[]
  ): Promise<VaultResult<VaultStatusView>> {
    return this.vault().authorize(caller, provider, authorizedDevices);
  }

  disconnect(caller: VaultCaller, provider: VaultProviderId): Promise<VaultResult<VaultStatusView>> {
    return this.vault().disconnect(caller, provider);
  }

  enrollDevice(caller: VaultCaller, request: EnrollDeviceRequest): Promise<VaultResult<VaultStatusView>> {
    return this.vault().enrollDevice(caller, request);
  }

  revokeDevice(caller: VaultCaller, deviceId: string): Promise<VaultResult<VaultStatusView>> {
    return this.vault().revokeDevice(caller, deviceId);
  }

  setDisabled(caller: VaultCaller, disabled: boolean): Promise<VaultResult<VaultStatusView>> {
    return this.vault().setDisabled(caller, disabled);
  }

  grant(caller: VaultCaller, request: GrantRequest): Promise<VaultResult<Grant>> {
    return this.vault().grant(caller, request);
  }

  githubDeviceStart(caller: VaultCaller, authorizedDevices: readonly string[]): Promise<VaultResult<GithubDeviceStart>> {
    return this.vault().githubDeviceStart(caller, authorizedDevices);
  }

  githubDevicePoll(caller: VaultCaller, flowId: string): Promise<VaultResult<GithubDevicePoll>> {
    return this.vault().githubDevicePoll(caller, flowId);
  }

  githubRepos(caller: VaultCaller, query?: string): Promise<VaultResult<readonly GithubRepoView[]>> {
    return this.vault().githubRepos(caller, query);
  }

  githubBranches(caller: VaultCaller, repo: string): Promise<VaultResult<readonly string[]>> {
    return this.vault().githubBranches(caller, repo);
  }

  accounts(caller: VaultCaller, provider: VaultProviderId): Promise<VaultResult<readonly VaultAccountView[]>> {
    return this.vault().accounts(caller, provider);
  }

  activateAccount(
    caller: VaultCaller,
    provider: VaultProviderId,
    slot: string | null
  ): Promise<VaultResult<readonly VaultAccountView[]>> {
    return this.vault().activateAccount(caller, provider, slot);
  }

  forgetAccount(caller: VaultCaller, provider: VaultProviderId, slot: string): Promise<VaultResult<readonly VaultAccountView[]>> {
    return this.vault().forgetAccount(caller, provider, slot);
  }

  purgeRetired(caller: VaultCaller): Promise<VaultResult<PurgeRetiredView>> {
    return this.vault().purgeRetired(caller);
  }

  forgetPerson(caller: VaultCaller): Promise<VaultResult<null>> {
    return this.vault().forgetPerson(caller);
  }

  // ── the person's own Cloud provider accounts (compute-vault.ts) ──────────

  private compute(): ComputeVault {
    return new ComputeVault(this.env);
  }

  computeSignIns(): Promise<VaultResult<readonly ComputeProviderId[]>> {
    return this.compute().computeSignIns();
  }

  putComputeKey(caller: VaultCaller, provider: ComputeProviderId, key: string): Promise<VaultResult<ComputeCandidate>> {
    return this.compute().putComputeKey(caller, provider, key);
  }

  startComputeFlow(
    caller: VaultCaller,
    provider: ComputeProviderId,
    request: { readonly redirectUri: string; readonly who: string; readonly returnTo?: string }
  ): Promise<VaultResult<ComputeFlowStart>> {
    return this.compute().startComputeFlow(caller, provider, request);
  }

  computeFlow(caller: VaultCaller, flowId: string): Promise<VaultResult<ComputeFlowPoll>> {
    return this.compute().computeFlow(caller, flowId);
  }

  describeComputeFlow(request: {
    readonly provider: ComputeProviderId;
    readonly state: string;
    readonly code: string;
  }): Promise<VaultResult<ComputeConsent>> {
    return this.compute().describeComputeFlow(request);
  }

  finishComputeFlow(request: {
    readonly provider: ComputeProviderId;
    readonly state: string;
    readonly code: string;
    readonly confirm: string;
  }): Promise<VaultResult<ComputeFlowResult>> {
    return this.compute().finishComputeFlow(request);
  }

  settleComputeFlow(request: {
    readonly provider: ComputeProviderId;
    readonly state: string;
    readonly error?: string;
  }): Promise<VaultResult<null>> {
    return this.compute().settleComputeFlow(request);
  }

  commitCompute(
    caller: VaultCaller,
    provider: ComputeProviderId,
    request: { readonly credentialId: string; readonly connectionId: string; readonly signIn?: string }
  ): Promise<VaultResult<null>> {
    return this.compute().commitCompute(caller, provider, request);
  }

  leaseCompute(
    caller: VaultCaller,
    provider: ComputeProviderId,
    request: ComputeLeaseRequest
  ): Promise<VaultResult<ComputeLease>> {
    return this.compute().leaseCompute(caller, provider, request);
  }

  disconnectCompute(caller: VaultCaller, provider: ComputeProviderId, id: string): Promise<VaultResult<null>> {
    return this.compute().disconnectCompute(caller, provider, id);
  }

  githubIdentity(caller: VaultCaller): Promise<VaultResult<GithubIdentityView>> {
    return this.vault().githubIdentity(caller);
  }

  sealSystem(purpose: string, plaintext: string): Promise<VaultResult<string>> {
    return this.vault().sealSystem(purpose, plaintext);
  }

  openSystem(purpose: string, envelope: string): Promise<VaultResult<OpenedSystemSecret>> {
    return this.vault().openSystem(purpose, envelope);
  }

  botGithubToken(installationId: number, repository: string): Promise<VaultResult<BotGithubToken>> {
    return this.vault().botGithubToken(installationId, repository);
  }
}

export default {
  fetch: () => new Response("not found", { status: 404 }),
  scheduled: (_controller, env, ctx) => {
    ctx.waitUntil(runCanary(env));
  }
} satisfies ExportedHandler<Env>;
