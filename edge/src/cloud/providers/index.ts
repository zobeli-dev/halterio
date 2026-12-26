/**
 * The cloud providers a person can connect (docs/design/cloud-providers.md
 * §2). One entry per provider file; everything else here reads the registry.
 */
import type { Env } from "../../env";
import type { SandboxCapabilities, SandboxProvider } from "../sandbox-provider";
import { boat } from "./boat";
import { daytona } from "./daytona";
import type { ProviderContext, ProviderCredential, ProviderDefinition, ProviderId } from "./definition";
import { fake } from "./fake";
import { freestyle } from "./freestyle";
import { railway } from "./railway";
import { sprites } from "./sprites";

/** In the order Settings shows them. */
const REGISTRY: readonly ProviderDefinition[] = [boat, sprites, freestyle, railway, daytona, fake];

export const providerDefinition = (id: string): ProviderDefinition | undefined => REGISTRY.find((p) => p.info.id === id);

/** A provider's name for a sentence; its id if it isn't one of ours. */
export const providerName = (id: string): string => providerDefinition(id)?.info.name ?? id;

/** Whether a machine there can start with the person's own sign-ins. As the
 * provider is now: a connection's capabilities are from when it was made. */
export const givesSignIns = (id: string): boolean => providerDefinition(id)?.capabilities.signIns === true;

/** The providers this deployment offers for a new connection
 * (`CLOUD_PROVIDERS`; every one under dev auth). One left out still serves
 * the machines and connections it has. */
export const offeredProviders = (env: Pick<Env, "AUTH_MODE" | "CLOUD_PROVIDERS">): readonly ProviderDefinition[] => {
  if (env.AUTH_MODE === "dev") return REGISTRY;
  const named = new Set((env.CLOUD_PROVIDERS ?? "").split(/[\s,]+/).filter(Boolean));
  // The fake one is for dev alone, whatever the var says.
  return REGISTRY.filter((p) => p.info.id !== "fake" && named.has(p.info.id));
};

export const isOffered = (env: Pick<Env, "AUTH_MODE" | "CLOUD_PROVIDERS">, id: string): id is ProviderId =>
  offeredProviders(env).some((p) => p.info.id === id);

/** A provider's client for one leased credential. */
export const providerWith = (
  id: string,
  lease: ProviderCredential,
  env: Env,
  connection: { readonly capabilities?: SandboxCapabilities; readonly context?: ProviderContext } = {}
): SandboxProvider => {
  const definition = providerDefinition(id);
  if (!definition || (id === "fake" && env.AUTH_MODE !== "dev")) throw new Error(`no cloud provider "${id}"`);
  return definition.create({
    credential: { token: lease.token, kind: lease.kind },
    capabilities: { ...definition.capabilities, ...connection.capabilities },
    context: connection.context ?? {},
    env
  });
};
