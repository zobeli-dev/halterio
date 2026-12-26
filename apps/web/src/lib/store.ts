// Small observable stores. Everything live in the app is one of these, read in React with
// `useStore`. No state library.
//
// Rules:
//   - A store's value is immutable. `set` with an identical value (Object.is) does nothing.
//   - `subscribe` never calls the listener synchronously; read the current value with `get`.
//   - A store made with `onActive` runs that callback when its first listener arrives and
//     the returned cleanup when the last one leaves (after `lingerMs`, so a remount does
//     not tear a stream down and reopen it). Backends use this to open RPC streams lazily.

import { useCallback, useRef, useSyncExternalStore } from "react";
import { systemClock, type Clock } from "./protocol/clock";

export type Listener = () => void;
export type Unsubscribe = () => void;

export interface ReadableStore<T> {
  get(): T;
  subscribe(listener: Listener): Unsubscribe;
}

export interface Store<T> extends ReadableStore<T> {
  set(value: T): void;
  update(fn: (current: T) => T): void;
}

export interface StoreOptions<T> {
  /** Runs when the first listener subscribes. Return a cleanup for when the last one leaves. */
  onActive?: (store: Store<T>) => void | (() => void);
  /** How long to wait after the last listener leaves before running the cleanup. Default 0. */
  lingerMs?: number;
  /** Use the owner's clock when cleanup and polling share a timeline. */
  clock?: Clock;
  /** Custom equality; defaults to Object.is. */
  equals?: (a: T, b: T) => boolean;
}

export function createStore<T>(initial: T, options: StoreOptions<T> = {}): Store<T> {
  let value = initial;
  const listeners = new Set<Listener>();
  const equals = options.equals ?? Object.is;
  let cleanup: void | (() => void);
  let active = false;
  const clock = options.clock ?? systemClock;
  let lingerTimer: unknown;

  const store: Store<T> = {
    get: () => value,
    set(next) {
      if (equals(value, next)) return;
      value = next;
      for (const listener of [...listeners]) listener();
    },
    update(fn) {
      store.set(fn(value));
    },
    subscribe(listener) {
      listeners.add(listener);
      if (lingerTimer !== undefined) {
        clock.clearTimeout(lingerTimer);
        lingerTimer = undefined;
      }
      if (!active && options.onActive) {
        active = true;
        cleanup = options.onActive(store);
      }
      return () => {
        if (!listeners.delete(listener)) return;
        if (listeners.size > 0 || !active) return;
        const stop = () => {
          lingerTimer = undefined;
          if (listeners.size > 0 || !active) return;
          active = false;
          const fn = cleanup;
          cleanup = undefined;
          if (fn) fn();
        };
        const linger = options.lingerMs ?? 0;
        if (linger > 0) lingerTimer = clock.setTimeout(stop, linger);
        else stop();
      };
    },
  };
  return store;
}

/** A store that never changes. */
export function constantStore<T>(value: T): ReadableStore<T> {
  return { get: () => value, subscribe: () => () => {} };
}

/**
 * A store computed from other stores. It subscribes to its sources only while it has
 * listeners; `get` without listeners recomputes when a source value changed.
 */
export function derive<const S extends readonly ReadableStore<unknown>[], T>(
  sources: S,
  compute: (...values: { [K in keyof S]: S[K] extends ReadableStore<infer V> ? V : never }) => T,
  equals: (a: T, b: T) => boolean = Object.is,
): ReadableStore<T> {
  type Values = { [K in keyof S]: S[K] extends ReadableStore<infer V> ? V : never };
  let lastInputs: unknown[] | undefined;
  let lastValue!: T;
  const read = (): T => {
    const inputs = sources.map((s) => s.get());
    if (lastInputs && inputs.every((v, i) => Object.is(v, lastInputs![i]))) return lastValue;
    const next = compute(...(inputs as unknown as Values));
    if (lastInputs === undefined || !equals(lastValue, next)) lastValue = next;
    lastInputs = inputs;
    return lastValue;
  };
  const listeners = new Set<Listener>();
  let unsubs: Unsubscribe[] = [];
  const onSource = () => {
    const before = lastValue;
    const after = read();
    if (!Object.is(before, after)) for (const l of [...listeners]) l();
  };
  return {
    get: read,
    subscribe(listener) {
      if (listeners.size === 0) {
        read();
        unsubs = sources.map((s) => s.subscribe(onSource));
      }
      listeners.add(listener);
      return () => {
        if (!listeners.delete(listener)) return;
        if (listeners.size === 0) {
          for (const u of unsubs) u();
          unsubs = [];
        }
      };
    },
  };
}

/** Shallow equality for flat objects and arrays; handy as a selector `equals`. */
export function shallowEqual<T>(a: T, b: T): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const ka = Object.keys(a as object);
  const kb = Object.keys(b as object);
  if (ka.length !== kb.length) return false;
  for (const k of ka) {
    if (!Object.is((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k])) return false;
  }
  return true;
}

/**
 * Read a store in a component. With a selector, the component re-renders only when the
 * selected value changes (`equals`, default Object.is). A selector that builds a new object
 * or array each call must pass `shallowEqual` (or its own equality), or it will loop.
 */
export function useStore<T>(store: ReadableStore<T>): T;
export function useStore<T, U>(store: ReadableStore<T>, selector: (value: T) => U, equals?: (a: U, b: U) => boolean): U;
export function useStore<T, U>(
  store: ReadableStore<T>,
  selector?: (value: T) => U,
  equals: (a: U, b: U) => boolean = Object.is,
): T | U {
  const cache = useRef<{ source: T; select: (value: T) => U; selected: U } | undefined>(undefined);
  const selectorRef = useRef(selector);
  selectorRef.current = selector;
  const equalsRef = useRef(equals);
  equalsRef.current = equals;

  const getSnapshot = useCallback((): T | U => {
    const source = store.get();
    const select = selectorRef.current;
    if (!select) return source;
    const prev = cache.current;
    if (prev && Object.is(prev.source, source) && prev.select === select) return prev.selected;
    const selected = select(source);
    if (prev && equalsRef.current(prev.selected, selected)) {
      cache.current = { source, select, selected: prev.selected };
      return prev.selected;
    }
    cache.current = { source, select, selected };
    return selected;
  }, [store]);

  const subscribe = useCallback((listener: Listener) => store.subscribe(listener), [store]);
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
