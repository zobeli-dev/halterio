/**
 * A machine's provider, as the CloudAccount and its Workflows use it: every
 * call leases the connection's credential from the vault, makes the one call
 * and forgets it (docs/design/cloud-providers.md §3). Workflows build one
 * outside their steps and call it inside them, so each step leases again and
 * no credential reaches a step's result, the instance's params or a log.
 *
 * A credential the provider rejects (401) is leased once more, fresh, and
 * the call made again; still rejected, the connection needs the person
 * (`onRejected`) and the call fails as `auth`.
 */
import type { ComputeLease, ComputeProviderId, VaultErrorCode, VaultRpc } from "../../vault/src/api";
import type { Env } from "../env";
import { providerDefinition, providerName, providerWith } from "./providers";
import { legacyBoat } from "./providers/boat";
import type { ProviderContext, VerifiedAccount } from "./providers/definition";
import {
  SandboxError,
  type CreatedSandbox,
  type CreateKey,
  type CreateSandbox,
  type ExecResult,
  type ResumeOptions,
  type SandboxCapabilities,
  type SandboxInfo,
  type SandboxProvider,
  type SandboxScreen,
  type ScreenTheme,
  type ScreenView
} from "./sandbox-provider";

/** What a machine's calls need of its connection. No secret: it travels in
 * workflow params. */
export interface ConnectionRef {
  readonly id: string;
  readonly provider: string;
  readonly capabilities: SandboxCapabilities;
  readonly context?: ProviderContext;
}

export interface CloudOwner {
  readonly orgId: string;
  readonly userId: string;
}

/** `cleanup` leases stay available behind the vault's kill switches: what
 * stops machines, so turning the vault off never leaves them running. */
export type LeasePurpose = "use" | "cleanup";

export interface LeaseOptions {
  readonly purpose?: LeasePurpose;
  /** The provider no longer takes the connection's credential. */
  readonly onRejected?: (connectionId: string) => void | Promise<void>;
}

const scrub = (text: string, token: string): string => (token ? text.replaceAll(token, "…") : text);

/** The error with no trace of the credential in it. */
const cleaned = (e: unknown, token: string): unknown => {
  if (e instanceof SandboxError) {
    if (!e.message.includes(token)) return e;
    return new SandboxError(e.kind, scrub(e.message, token), e.providerCode, e.provider, {
      ...(e.action ? { action: e.action } : {}),
      ...(e.billingUrl ? { billingUrl: e.billingUrl } : {})
    });
  }
  return new Error(scrub(e instanceof Error ? e.message : String(e), token));
};

export const rejected = (provider: string): SandboxError =>
  new SandboxError("auth", `${providerName(provider)} no longer accepts Halterio’s access.`, "unauthorized", provider);

const leaseError = (provider: string, error: VaultErrorCode, message: string): SandboxError => {
  switch (error) {
    case "not_found":
    case "needs_reconnect":
      return rejected(provider);
    case "upstream":
    case "unavailable":
      return new SandboxError("retryable", message, error, provider);
    default:
      return new SandboxError("fatal", message, error, provider);
  }
};

/** One lease, its failures as provider errors. */
export const leaseCredential = async (
  vault: VaultRpc | undefined,
  owner: CloudOwner,
  provider: string,
  request: { readonly connectionId: string; readonly purpose: LeasePurpose; readonly fresh?: boolean; readonly generation?: number }
): Promise<ComputeLease> => {
  if (!vault) throw new SandboxError("fatal", "This server can’t keep a cloud provider’s access.", "no_vault", provider);
  let result;
  try {
    result = await vault.leaseCompute({ userId: owner.userId, orgId: owner.orgId, kind: "user" }, provider as ComputeProviderId, request);
  } catch {
    // A dropped RPC. Its text is not ours to repeat.
    throw new SandboxError("retryable", "Couldn’t reach the store that keeps your cloud provider’s access.", "vault_unreachable", provider);
  }
  if (!result.ok) throw leaseError(provider, result.error, result.message);
  return result.value;
};

export class LeasedProvider implements SandboxProvider {
  readonly name: string;
  readonly capabilities: SandboxCapabilities;

  constructor(
    private readonly env: Env,
    private readonly owner: CloudOwner,
    private readonly connection: ConnectionRef,
    private readonly options: LeaseOptions = {}
  ) {
    this.name = connection.provider;
    this.capabilities = { ...providerDefinition(connection.provider)?.capabilities, ...connection.capabilities };
  }

  private call<T>(run: (provider: SandboxProvider) => Promise<T>, purpose?: LeasePurpose): Promise<T> {
    return this.withLease((lease) => run(providerWith(this.connection.provider, lease, this.env, this.connection)), purpose);
  }

  /** Whose account the credential is for now, and what it can start. */
  verify(): Promise<VerifiedAccount> {
    const definition = providerDefinition(this.connection.provider);
    if (!definition) return Promise.reject(new SandboxError("fatal", "Unknown cloud provider.", "unknown_provider", this.connection.provider));
    return this.withLease(({ token, kind }) => definition.verify({ token, kind }, this.env, this.connection.context));
  }

  private async withLease<T>(run: (lease: ComputeLease) => Promise<T>, purpose: LeasePurpose = this.options.purpose ?? "use"): Promise<T> {
    const { id, provider } = this.connection;
    const ask = { connectionId: id, purpose };
    let lease: ComputeLease;
    try {
      lease = await leaseCredential(this.env.VAULT, this.owner, provider, ask);
    } catch (e) {
      return this.failed(e);
    }
    try {
      return await run(lease);
    } catch (e) {
      if (!(e instanceof SandboxError && e.kind === "auth")) throw cleaned(e, lease.token);
    }
    // Again with a fresh one. The generation says which was refused: the
    // vault hands out one that was refreshed, or connected again, meanwhile.
    let again: ComputeLease;
    try {
      again = await leaseCredential(this.env.VAULT, this.owner, provider, { ...ask, fresh: true, generation: lease.generation });
    } catch (e) {
      return this.failed(e);
    }
    // A key has no fresher one.
    if (again.generation !== lease.generation) {
      try {
        return await run(again);
      } catch (e) {
        if (!(e instanceof SandboxError && e.kind === "auth")) throw cleaned(e, again.token);
      }
    }
    return this.failed(rejected(provider));
  }

  private async failed(e: unknown): Promise<never> {
    if (e instanceof SandboxError && e.kind === "auth") {
      try {
        await this.options.onRejected?.(this.connection.id);
      } catch (report) {
        console.warn("cloud provider: couldn't note a rejected credential", this.connection.id, String(report));
      }
    }
    throw e;
  }

  create(request: CreateSandbox): Promise<CreatedSandbox> {
    return this.call((p) => p.create(request));
  }
  /** `cleanup`: what it finds is there to be deleted, or kept in the books. */
  lookup(key: CreateKey): Promise<string | undefined> {
    return this.call((p) => p.lookup(key), "cleanup");
  }
  claim(sandboxId: string): Promise<void> {
    return this.call(async (p) => p.claim?.(sandboxId));
  }
  get(sandboxId: string): Promise<SandboxInfo> {
    return this.call((p) => p.get(sandboxId));
  }
  stop(sandboxId: string): Promise<void> {
    return this.call((p) => p.stop(sandboxId), "cleanup");
  }
  resume(sandboxId: string, options: ResumeOptions): Promise<void> {
    return this.call((p) => p.resume(sandboxId, options));
  }
  delete(sandboxId: string): Promise<{ readonly operationId?: string }> {
    return this.call((p) => p.delete(sandboxId), "cleanup");
  }
  extendTtl(sandboxId: string, ttlSeconds: number | null): Promise<void> {
    return this.call((p) => p.extendTtl(sandboxId, ttlSeconds));
  }
  exec(sandboxId: string, options: { readonly command: string; readonly timeoutSeconds: number }): Promise<ExecResult> {
    return this.call((p) => p.exec(sandboxId, options));
  }
  hostPort(sandboxId: string, port: number, options?: { readonly localhost?: boolean }): Promise<string> {
    return this.call((p) => p.hostPort(sandboxId, port, options));
  }
  screen(sandboxId: string, options: { readonly view: ScreenView; readonly theme: ScreenTheme }): Promise<SandboxScreen> {
    return this.call((p) => {
      if (!p.screen) throw new SandboxError("refused", `${providerName(p.name)} can’t show a screen.`, "no_screen", p.name);
      return p.screen(sandboxId, options);
    });
  }
  openLink(sandboxId: string, url: string): Promise<void> {
    return this.call((p) => {
      if (!p.openLink) throw new SandboxError("refused", `${providerName(p.name)} can’t open a link for you.`, "no_screen", p.name);
      return p.openLink(sandboxId, url);
    });
  }
}

/**
 * The provider of a machine made on `connection`, or, without one, of a
 * machine from before connections: Halterio's own Boat account, while its
 * key is set here. Undefined: this server can't reach the machine.
 */
export const machineProvider = (
  env: Env,
  owner: CloudOwner,
  machine: { readonly provider: string; readonly connection?: ConnectionRef },
  options: LeaseOptions = {}
): SandboxProvider | undefined => {
  if (machine.connection) return new LeasedProvider(env, owner, machine.connection, options);
  return machine.provider === "boat" ? legacyBoat(env) : undefined;
};
