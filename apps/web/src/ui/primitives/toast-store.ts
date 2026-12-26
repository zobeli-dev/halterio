// The toasts' store and `toast()`, apart from the host component (./Toast.tsx), so modules
// that only report (the surface store) load without the component tree (icons need Vite).

import { navigate, getRoute } from "../../app/router";
import { BackendError } from "../../lib/backend/errors";
import { createStore } from "../../lib/store";

export interface ToastSpec {
  id: number;
  message: string;
  tone: "neutral" | "danger";
  action?: { label: string; run: () => void };
}

export const toasts = createStore<readonly ToastSpec[]>([]);
let nextId = 1;

/** Show a toast. Errors: `toast(error.message, { tone: "danger" })`. Returns a dismiss function. */
export function toast(message: string, opts: { tone?: ToastSpec["tone"]; action?: ToastSpec["action"]; durationMs?: number } = {}): () => void {
  const id = nextId++;
  const dismiss = () => toasts.update((list) => list.filter((t) => t.id !== id));
  toasts.update((list) => [...list.slice(-2), { id, message, tone: opts.tone ?? "neutral", action: opts.action }]);
  setTimeout(dismiss, opts.durationMs ?? (opts.action ? 8000 : 5000));
  return dismiss;
}

/** Report a failed action. Accepts anything thrown; shows `BackendError.message` as written. */
export function toastError(error: unknown): void {
  toast(error instanceof Error ? error.message : "Something went wrong. Try again.", { tone: "danger", action: outdatedAction(error) });
}

/** A computer that needs an update: the computers page shows its version and updates it. */
export function outdatedAction(error: unknown): ToastSpec["action"] {
  if (!(error instanceof BackendError) || error.code !== "outdated" || getRoute().name === "computers") return undefined;
  return { label: "See computers", run: () => navigate({ name: "computers" }) };
}

