/**
 * The HTTP call every cloud provider adapter makes: a deadline, no redirects
 * (the bearer must not follow one), and failures as `SandboxError`s that
 * never carry the request. What a status or code means is the adapter's.
 */
import { SandboxError } from "../sandbox-provider";

export type ProviderFetch = (input: string, init?: RequestInit) => Promise<Response>;

/** Never call the global `fetch` as a method of another object: workerd
 * rejects a foreign `this` ("Illegal invocation"). */
export const globalFetch: ProviderFetch = (input, init) => fetch(input, init);

export interface ProviderReply {
  readonly status: number;
  readonly ok: boolean;
  readonly headers: Headers;
  readonly text: string;
  /** The parsed JSON body; `{}` for an empty one, undefined when it isn't JSON. */
  readonly json: unknown;
}

export const DEFAULT_TIMEOUT_MS = 60_000;

export const providerFetch = async (
  provider: { readonly id: string; readonly name: string },
  doFetch: ProviderFetch,
  url: string,
  init: RequestInit,
  timeoutMs = DEFAULT_TIMEOUT_MS
): Promise<ProviderReply> => {
  try {
    const response = await doFetch(url, { ...init, redirect: "manual", signal: AbortSignal.timeout(timeoutMs) });
    const text = await response.text();
    let json: unknown;
    try {
      json = text ? JSON.parse(text) : {};
    } catch {
      json = undefined;
    }
    return { status: response.status, ok: response.ok, headers: response.headers, text, json };
  } catch (e) {
    const late = e instanceof Error && (e.name === "TimeoutError" || e.name === "AbortError");
    throw new SandboxError("retryable", late ? `${provider.name} didn’t answer in time.` : `Couldn’t reach ${provider.name}.`, "network", provider.id);
  }
};

/** The provider's own words, fit to show: one line, not endless. */
export const providerWords = (text: string, max = 300): string => {
  const line = text.replace(/[\u0000-\u001f\u007f]+/g, " ").replace(/\s+/g, " ").trim();
  return line.length > max ? `${line.slice(0, max - 1)}…` : line;
};
