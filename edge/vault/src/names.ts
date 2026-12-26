/** Durable Object naming. Both are versioned prefixes so a future layout can
 * live beside this one without colliding. */
import type { ComputeProviderId, RetiredProviderId, VaultProviderId } from "./api";
import type { Env } from "./env";

export const devicesName = (userId: string): string => `dev1/${userId}`;
/** Retired providers keep their old names: `purgeRetired` reaches the
 * objects an earlier vault wrote, to empty them. */
export const accountName = (userId: string, provider: VaultProviderId | RetiredProviderId): string =>
  `acct1/${userId}/${provider}`;

export const devicesStub = (env: Env, userId: string) =>
  env.VAULT_DEVICES.get(env.VAULT_DEVICES.idFromName(devicesName(userId)));

export const accountStub = (env: Env, userId: string, provider: VaultProviderId | RetiredProviderId) =>
  env.VAULT_ACCOUNTS.get(env.VAULT_ACCOUNTS.idFromName(accountName(userId, provider)));

/** A person's credentials on one Cloud provider (compute.ts). */
export const computeStub = (env: Env, userId: string, provider: ComputeProviderId) =>
  env.VAULT_COMPUTE.get(env.VAULT_COMPUTE.idFromName(`compute1/${userId}/${provider}`));

/** One browser sign-in (compute-flow.ts). */
export const flowStub = (env: Env, flowId: string) => env.VAULT_FLOWS.get(env.VAULT_FLOWS.idFromName(`flow1/${flowId}`));
