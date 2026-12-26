/** Provider registry. Secrets are opaque JSON to everything outside the
 * adapter that owns them, hence the one `unknown` cast below. */
import type { VaultProviderId } from "../api";
import { githubAdapter } from "./github";
import { anthropicKeyAdapter, openaiKeyAdapter } from "./keys";
import type { ProviderAdapter } from "./types";

const ADAPTERS = {
  github: githubAdapter,
  "anthropic-key": anthropicKeyAdapter,
  "openai-key": openaiKeyAdapter
} satisfies Record<VaultProviderId, { readonly id: VaultProviderId }>;

export const adapterFor = (provider: VaultProviderId): ProviderAdapter<unknown> =>
  ADAPTERS[provider] as unknown as ProviderAdapter<unknown>;

/** Providers the daily canary exercises: the ones with a refresh contract. */
export const CANARY_PROVIDERS: readonly VaultProviderId[] = ["github"];
