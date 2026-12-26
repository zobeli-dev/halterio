/**
 * Static credentials the user uploads once (`anthropic-key`, `openai-key`):
 * their own API key, or, for `anthropic-key`, a Claude plan token (below).
 * Nothing to refresh; grants still expire hourly so a revoke or disconnect
 * reaches consumers within the hour.
 *
 * A Claude plan token is what `claude setup-token` prints on the user's own
 * computer (`sk-ant-oat…`, good for one year, inference only). The vault
 * keeps it like a key and Cloud machines pass it to Claude Code as
 * `CLAUDE_CODE_OAUTH_TOKEN` (docs/design/agent-sign-in.md §3.6). It is the
 * one subscription credential the vault holds, and it never refreshes it.
 */
import type { VaultAccountView, VaultProviderId } from "../api";
import { DAY_MS, HOUR_MS, type ParseResult, type ProviderAdapter } from "./types";

export interface KeySecret {
  readonly key: string;
  /** Plan tokens: the plan the user's computer reported (`max`, `pro`, …).
   * Claude Code can't read it with the token, and hides plan-only models
   * without it. */
  readonly plan?: string;
  /** Plan tokens: when Anthropic stops accepting it (Unix ms). */
  readonly expiresAt?: number;
}

/** Real keys are ~100 printable chars; the bounds only reject garbage. */
const KEY_RE = /^[\x21-\x7e]{8,512}$/;
const PLAN_RE = /^[a-z_]{1,32}$/;

/** `claude setup-token` says one year; the vault stops a little before. */
export const PLAN_TOKEN_LIFETIME_MS = 360 * DAY_MS;

/** A Claude plan token (`claude setup-token`), not a Console API key. */
export const isClaudePlanToken = (key: string): boolean => key.startsWith("sk-ant-oat");

export const keyLabel = (key: string): string => `…${key.slice(-4)}`;

const keyAdapter = (id: VaultProviderId): ProviderAdapter<KeySecret> => ({
  id,
  parseUpload: (material, now): ParseResult<KeySecret> => {
    if (!("key" in material) || typeof material.key !== "string") {
      return { ok: false, message: `${id} material must be {key}` };
    }
    const key = material.key.trim();
    if (!KEY_RE.test(key)) return { ok: false, message: `${id} key is malformed` };
    if (!isClaudePlanToken(key)) return { ok: true, secret: { key } };
    if (id !== "anthropic-key") return { ok: false, message: `${id} doesn't take a Claude plan token` };
    const plan = material.plan;
    if (plan !== undefined && (typeof plan !== "string" || !PLAN_RE.test(plan))) {
      return { ok: false, message: "plan is malformed" };
    }
    return { ok: true, secret: { key, ...(plan ? { plan } : {}), expiresAt: now + PLAN_TOKEN_LIFETIME_MS } };
  },
  account: (secret) => keyLabel(secret.key),
  kind: (secret): VaultAccountView["kind"] => (isClaudePlanToken(secret.key) ? "claude-plan" : "api-key"),
  refreshable: () => false,
  refreshDue: () => false,
  hardExpiresAt: (secret) => secret.expiresAt,
  grant: (secret, now) => {
    const grant = { accessToken: secret.key, expiresAt: now + HOUR_MS, account: keyLabel(secret.key) };
    if (!isClaudePlanToken(secret.key)) return grant;
    return { ...grant, kind: "claude-plan" as const, ...(secret.plan ? { plan: secret.plan } : {}) };
  }
});

export const anthropicKeyAdapter = keyAdapter("anthropic-key");
export const openaiKeyAdapter = keyAdapter("openai-key");
