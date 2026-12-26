// Hooks shared by feature folders.

import { useCallback, useEffect, useRef, useState } from "react";
import type { Loadable, SessionHandle } from "../lib/backend/backend";
import { BackendError, userError } from "../lib/backend/backend";
import type { SessionView, WorkspaceSnapshot } from "../lib/model/view";
import { useStore } from "../lib/store";
import { useBackend } from "./backend-context";

/** The workspace snapshot. Prefer `useWorkspace(selector)` in rows, so they re-render only for their slice. */
export function useWorkspace(): WorkspaceSnapshot;
export function useWorkspace<T>(selector: (ws: WorkspaceSnapshot) => T, equals?: (a: T, b: T) => boolean): T;
export function useWorkspace<T>(selector?: (ws: WorkspaceSnapshot) => T, equals?: (a: T, b: T) => boolean) {
  const backend = useBackend();
  // eslint-disable-next-line react-hooks/rules-of-hooks -- the overload is fixed per call site
  return selector ? useStore(backend.workspace, selector, equals) : useStore(backend.workspace);
}

/** One session's row, or undefined when it does not exist (yet). */
export function useSessionView(chatId: string | undefined): SessionView | undefined {
  return useWorkspace((ws) => (chatId !== undefined ? ws.byId.get(chatId) : undefined));
}

export function useSession(chatId: string): SessionHandle {
  return useBackend().session(chatId);
}

/** A clock that ticks every `intervalMs` (default 30 s), for relative times. */
export function useNow(intervalMs = 30_000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(timer);
  }, [intervalMs]);
  return now;
}

/** Every mounted `useLocalStorageState` by key, so a change made through one reaches the others in this tab. */
const storagePeers = new Map<string, Set<(value: unknown) => void>>();

/**
 * State kept in localStorage (per browser). Storage failures are ignored: the state still works for the visit.
 * Instances with the same key share it: the new-session canvas follows the sidebar's project filter.
 */
export function useLocalStorageState<T>(key: string, initial: T, validate?: (value: unknown) => value is T): [T, (next: T | ((prev: T) => T)) => void] {
  const self = useRef<(value: unknown) => void>(undefined);
  const [value, setValue] = useState<T>(() => {
    try {
      const raw = window.localStorage.getItem(key);
      if (raw !== null) {
        const parsed: unknown = JSON.parse(raw);
        if (!validate || validate(parsed)) return parsed as T;
      }
    } catch {
      // Unreadable or blocked: use the initial value.
    }
    return initial;
  });
  const set = useCallback(
    (next: T | ((prev: T) => T)) => {
      setValue((prev) => {
        const resolved = typeof next === "function" ? (next as (p: T) => T)(prev) : next;
        try {
          window.localStorage.setItem(key, JSON.stringify(resolved));
        } catch {
          // Not persisted; fine.
        }
        // After this render pass: never set another component's state from inside an updater.
        if (!Object.is(resolved, prev)) {
          queueMicrotask(() => {
            for (const peer of storagePeers.get(key) ?? []) if (peer !== self.current) peer(resolved);
          });
        }
        return resolved;
      });
    },
    [key],
  );
  useEffect(() => {
    const peer = (next: unknown) => {
      if (!validate || validate(next)) setValue(next as T);
    };
    self.current = peer;
    let peers = storagePeers.get(key);
    if (!peers) storagePeers.set(key, (peers = new Set()));
    peers.add(peer);
    return () => {
      peers.delete(peer);
      if (peers.size === 0) storagePeers.delete(key);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `validate` is a module-level guard at every call site
  }, [key]);
  return [value, set];
}

/**
 * Run a one-shot backend call and track it as a `Loadable`. Re-runs when `deps` change;
 * `reload()` runs it again. A stale result never overwrites a newer one.
 */
export function useLoadable<T>(action: string, load: (() => Promise<T>) | null, deps: readonly unknown[]): Loadable<T> & { reload: () => void } {
  const [state, setState] = useState<Loadable<T>>({ status: load ? "loading" : "idle" });
  const [nonce, setNonce] = useState(0);
  const loadRef = useRef(load);
  loadRef.current = load;
  useEffect(() => {
    const run = loadRef.current;
    if (!run) {
      setState({ status: "idle" });
      return;
    }
    let live = true;
    setState((prev) => ({ status: "loading", data: prev.data }));
    run().then(
      (data) => live && setState({ status: "ready", data }),
      (cause: unknown) => live && setState((prev) => ({ status: "error", data: prev.data, error: cause instanceof BackendError ? cause : userError(action, cause) })),
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the caller lists what the call depends on
  }, [...deps, nonce]);
  const reload = useCallback(() => setNonce((n) => n + 1), []);
  return { ...state, reload };
}

// The rest of what feature folders may use from src/app, gathered here so one import does.
export { useBackend } from "./backend-context";
export { setLayout, useLayout } from "./layout";
export type { LayoutState } from "./layout";
export { resolveTheme, setTheme, useTheme } from "./theme";
export type { ThemeChoice } from "./theme";
export {
  SIDEBAR_ORGANIZE,
  TRANSCRIPT_WIDTH,
  clampTranscriptWidth,
  setSidebarView,
  setSimpleInterface,
  setTranscriptWidth,
  showsContextRing,
  useSidebarView,
  useSimpleInterface,
  useTranscriptWidth,
  widthProperties,
} from "./appearance";
export type { SidebarViewOptions } from "./appearance";

// What the account menu ends with: Sign out, or Exit demo in the demo.
export { accountExit } from "./gate";
