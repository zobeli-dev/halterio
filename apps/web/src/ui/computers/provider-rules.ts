// The words and rules of the cloud providers (docs/design/cloud-providers.md §1): where the
// person's Cloud computers and sandboxes run, who bills for them, and how a sign-in at a
// provider is followed. Pure, apart from the calls `followSignIn` is given.

import { BackendError, type ProviderSignIn, type ProviderSignInState } from "../../lib/backend/backend";
import type { CloudConnection, CloudProvider, CloudProviders, CloudUse } from "../../lib/model/types";

type Known = CloudProviders | undefined;

export const providerOf = (providers: Known, id: string | undefined): CloudProvider | undefined => providers?.providers.find((p) => p.id === id);

/** A provider's name; its id with a capital when the edge no longer offers it. */
export const providerName = (providers: Known, id: string): string => providerOf(providers, id)?.name ?? id.charAt(0).toUpperCase() + id.slice(1);

export const connectionTo = (providers: Known, provider: string | undefined): CloudConnection | undefined => providers?.connections.find((c) => c.provider === provider);

/** The connections that can do this, in the order they were connected. */
export const connectionsFor = (providers: Known, use: CloudUse): CloudConnection[] => (providers?.connections ?? []).filter((c) => providerOf(providers, c.provider)?.uses.includes(use));

/** Whether a Cloud computer can be had here at all. Yes until the edge says otherwise: one from before cloud providers makes them without. */
export const computersOffered = (providers: Known): boolean => !providers?.supported || providers.providers.some((p) => p.uses.includes("computers"));

/** The connection new ones go to: the default, else the first that can. */
export function connectionFor(providers: Known, use: CloudUse): CloudConnection | undefined {
  const able = connectionsFor(providers, use);
  return able.find((c) => c.id === providers?.defaults[use]) ?? able[0];
}

/** "Boat’s", "Fly.io Sprites’". */
export const ofName = (name: string): string => (name.endsWith("s") ? `${name}’` : `${name}’s`);

/** "Boat", "Boat or Freestyle", "Boat, Freestyle or Railway". */
export function orList(names: readonly string[]): string {
  if (names.length < 2) return names[0] ?? "";
  return `${names.slice(0, -1).join(", ")} or ${names[names.length - 1]}`;
}

// ───────────────────────────── words ─────────────────────────────

/** Said before connecting. */
export const makesText = (name: string): string => `Halterio makes machines in your account and stops them when they’re idle. ${name} bills you for them.`;

/** Under things that run: whose account they are in. */
export function billedText(providers: Known, provider: string | undefined): string {
  if (provider === undefined) return "They run in your cloud provider account, which bills you for them.";
  const name = providerName(providers, provider);
  return `They run in your ${name} account, and ${name} bills you for them.`;
}

export function usesText(provider: Pick<CloudProvider, "uses">): string {
  const words = provider.uses.map((use) => (use === "computers" ? "Cloud computers" : "sandboxes")).join(" and ");
  return words.charAt(0).toUpperCase() + words.slice(1);
}

const count = (n: number, one: string, many: string): string | undefined => (n > 0 ? `${n} ${n === 1 ? one : many}` : undefined);

/** "1 Cloud computer and 2 sandboxes"; undefined for nothing. */
export function machinesText(left: { computers?: number; sandboxes?: number }): string | undefined {
  const parts = [count(left.computers ?? 0, "Cloud computer", "Cloud computers"), count(left.sandboxes ?? 0, "sandbox", "sandboxes")].filter((p) => p !== undefined);
  return parts.length > 0 ? parts.join(" and ") : undefined;
}

/** What a connection's row says is wrong, and what helps: connect again, or the provider's billing page. */
export function connectionNote(connection: CloudConnection, name: string): { text: string; fix: "reconnect" | "billing" } | undefined {
  if (connection.status === "needsReconnect") {
    return { text: connection.problem ?? `${name} no longer accepts this ${connection.kind === "key" ? "API key" : "sign-in"}. Reconnect to start what’s in it.`, fix: "reconnect" };
  }
  return connection.problem !== undefined ? { text: connection.problem, fix: "billing" } : undefined;
}

/** The disconnect step while Halterio still has machines in the account. */
export const leftText = (name: string, left: { computers?: number; sandboxes?: number }): string =>
  `Halterio has ${machinesText(left) ?? "machines"} in your ${name} account. Delete them first, or disconnect and leave them there: Halterio forgets them, and ${name} keeps billing you for them until you delete them at ${name}.`;

/** A failure's own sentence: the provider's or the edge's words, without "Couldn’t …" in front of them. */
export const failureText = (cause: unknown, fallback: string): string => (cause instanceof BackendError ? (cause.detail ?? cause.message) : cause instanceof Error && cause.message !== "" ? cause.message : fallback);

// ───────────────────────────── a sign-in ─────────────────────────────

/**
 * Ask how a sign-in is going until it settles or runs out. A question that fails to arrive
 * is asked again; one the edge refuses ends it. `aborted` ends it quietly (undefined).
 */
export async function followSignIn(
  flow: Pick<ProviderSignIn, "flowId" | "intervalSecs" | "expiresAt">,
  env: { ask: (flowId: string) => Promise<ProviderSignInState>; wait: (ms: number) => Promise<void>; now: () => number; aborted: () => boolean },
): Promise<{ connected: true } | { connected: false; error: string } | undefined> {
  const every = Math.max(1, flow.intervalSecs) * 1000;
  for (;;) {
    await env.wait(every);
    if (env.aborted()) return undefined;
    try {
      const { state, error } = await env.ask(flow.flowId);
      if (env.aborted()) return undefined;
      if (state === "connected") return { connected: true };
      if (state === "failed") return { connected: false, error: error ?? "The sign-in didn’t finish. Try again." };
    } catch (cause) {
      if (env.aborted()) return undefined;
      if (!(cause instanceof BackendError && cause.retryable)) return { connected: false, error: failureText(cause, "The sign-in didn’t finish. Try again.") };
    }
    if (env.now() >= flow.expiresAt) return { connected: false, error: "The sign-in took too long. Try again." };
  }
}
