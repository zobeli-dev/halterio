/**
 * What a cloud provider's file exports for the registry (providers/index.ts):
 * what the person reads about it, what it can do, how to make a
 * `SandboxProvider` from a leased credential, and how to check one.
 */
import type { ComputeProviderId } from "../../../vault/src/api";
import type { Env } from "../../env";
import type { SandboxCapabilities, SandboxProvider } from "../sandbox-provider";

export type ProviderId = ComputeProviderId;

/** What new machines go to a provider for. */
export type ProviderUse = "computers" | "sandboxes";

/** Its row in Settings (`GET /cloud/{org}/providers`). */
export interface ProviderInfo {
  readonly id: ProviderId;
  readonly name: string;
  readonly uses: readonly ProviderUse[];
  /** `browser` is only offered where the vault has its OAuth client. */
  readonly connect: readonly ("browser" | "key")[];
  /** One line. */
  readonly about: string;
  readonly costNote?: string;
  /** Where a key is made. */
  readonly keyUrl: string;
  readonly keyHint?: string;
  readonly keyPlaceholder?: string;
  readonly billingUrl: string;
  /** Where the person signs in to agents at the provider, for machines that
   * start with those (`SandboxCapabilities.signIns`). */
  readonly agentsUrl?: string;
  /** What to mind there. One sentence. */
  readonly agentsHint?: string;
}

/** A leased credential: used for the call at hand, kept nowhere. */
export interface ProviderCredential {
  readonly token: string;
  readonly kind: "browser" | "key";
}

/** Settings of one connection beside its credential, found by `verify` and
 * not secret (which organization or project to work in). Kept with the
 * connection and in workflow params. */
export type ProviderContext = Readonly<Record<string, string>>;

export interface ProviderSetup {
  readonly credential: ProviderCredential;
  readonly capabilities: SandboxCapabilities;
  readonly context: ProviderContext;
  readonly env: Env;
}

export interface VerifiedAccount {
  /** The provider's stable id for the account, never the key's. Decides
   * whether a new credential is for the account already connected. Leave it
   * out when the provider has none: the edge then looks for a machine it
   * already has there. */
  readonly accountKey?: string;
  /** Whose sign-in the credential is, where one opens several accounts (Boat:
   * a login and its organizations): the vault ends a sign-in at the provider
   * only when nothing else it keeps lives on it. */
  readonly signIn?: string;
  /** What the person knows the account by (an email, an organization). */
  readonly account: string;
  /** As this account has them: its sizes, its longest auto-stop. */
  readonly capabilities: SandboxCapabilities;
  /** Why it can't start machines now, as a sentence. The account still
   * connects. */
  readonly problem?: { readonly message: string; readonly billingUrl?: string };
  readonly context?: ProviderContext;
}

export interface ProviderDefinition {
  readonly info: ProviderInfo;
  /** What the provider can do before an account is asked. */
  readonly capabilities: SandboxCapabilities;
  create(setup: ProviderSetup): SandboxProvider;
  /** Read-only: whose credential this is, and what it may do. Throws a
   * `SandboxError`: `auth` for a credential the provider doesn't take,
   * `refused` naming a missing permission, `retryable` when it can't say.
   * `context` is the connection's: where one credential opens several
   * accounts, ask about the one it works in, not the one that is default now. */
  verify(credential: ProviderCredential, env: Env, context?: ProviderContext): Promise<VerifiedAccount>;
}

/** A link to pay the provider, from its answer: https, on one of its own
 * `hosts` (or their subdomains), else `fallback`. */
export const billingLink = (raw: unknown, hosts: readonly string[], fallback: string): string => {
  if (typeof raw !== "string" || raw.length > 2_048) return fallback;
  try {
    const url = new URL(raw);
    const known = hosts.some((host) => url.hostname === host || url.hostname.endsWith(`.${host}`));
    return url.protocol === "https:" && known && !url.username && !url.password ? url.toString() : fallback;
  } catch {
    return fallback;
  }
};
