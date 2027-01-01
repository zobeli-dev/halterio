// Theme switching: Halterio Dark (default), Halterio Light, or follow the system.
// The choice is kept in localStorage; every access is guarded because storage can throw
// (private mode, blocked site data).

import { createStore, useStore } from "../lib/store";

export type ThemeChoice = "dark" | "light" | "system";
const KEY = "halterio.theme";

function read(): ThemeChoice {
  try {
    const v = window.localStorage.getItem(KEY);
    if (v === "dark" || v === "light" || v === "system") return v;
  } catch {
    // Storage unavailable: fall through to the default.
  }
  return "dark";
}

const media = typeof window !== "undefined" && "matchMedia" in window ? window.matchMedia("(prefers-color-scheme: light)") : undefined;
const choice = createStore<ThemeChoice>(typeof window !== "undefined" ? read() : "dark");

export const resolveTheme = (c: ThemeChoice): "dark" | "light" => (c === "system" ? (media?.matches ? "light" : "dark") : c);

function apply(): void {
  const resolved = resolveTheme(choice.get());
  const root = document.documentElement;
  // tokens.css: `:root` is dark, `[data-theme="light"]` overrides.
  if (resolved === "light") root.dataset.theme = "light";
  else delete root.dataset.theme;
  root.style.colorScheme = resolved;
  document.querySelector('meta[name="color-scheme"]')?.setAttribute("content", resolved);
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", getComputedStyle(root).getPropertyValue("--bg-app").trim());
}

/** Call once before the first render. */
export function initTheme(): void {
  apply();
  choice.subscribe(apply);
  media?.addEventListener("change", apply);
}

export function setTheme(next: ThemeChoice): void {
  try {
    window.localStorage.setItem(KEY, next);
  } catch {
    // The choice still applies for this visit.
  }
  choice.set(next);
}

export function useTheme(): ThemeChoice {
  return useStore(choice);
}
