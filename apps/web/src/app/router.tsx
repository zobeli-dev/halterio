// A tiny History-API router. Routes:
//   /                      the new-session canvas
//   /s/:chatId             a session
//   /hive                  every bug and what needs you (docs/design/hive.md §4)
//   /computers             computers and Cloud
//   /computers/:id/desktop   a Cloud computer's desktop, filling the window (id: `cc-…`)
//   /computers/:id/browser   its browser, the same way: where the desktop app's
//                            "Open in your browser" goes
//   /settings/account      the account: badge, plan, devices, account lock (also /settings)
//   /settings/appearance   appearance settings
//   /settings/notifications  browser notifications
//   /settings/integrations   Linear and GitHub tasks (the Halterio bot)
// The query string (`?demo=1&demoSpeed=0`) is kept across navigation.

import type { AnchorHTMLAttributes, MouseEvent } from "react";
import { createStore, useStore } from "../lib/store";

export type Route =
  | { name: "new" }
  | { name: "session"; chatId: string }
  | { name: "hive" }
  | { name: "computers" }
  /** A Cloud computer's screen, full-window: `computerId` is its own id (`cc-…`), not a device's. */
  | { name: "screen"; computerId: string; view: "desktop" | "browser" }
  | { name: "settings"; section: "account" | "appearance" | "notifications" | "integrations" }
  | { name: "notFound"; path: string };

export function parseRoute(pathname: string): Route {
  const path = pathname.replace(/\/+$/, "") || "/";
  if (path === "/") return { name: "new" };
  const session = /^\/s\/([^/]+)$/.exec(path);
  if (session?.[1]) return { name: "session", chatId: decodeURIComponent(session[1]) };
  if (path === "/hive") return { name: "hive" };
  if (path === "/computers") return { name: "computers" };
  const screen = /^\/computers\/([^/]+)\/(desktop|browser)$/.exec(path);
  if (screen?.[1] && (screen[2] === "desktop" || screen[2] === "browser")) return { name: "screen", computerId: decodeURIComponent(screen[1]), view: screen[2] };
  if (path === "/settings" || path === "/settings/account") return { name: "settings", section: "account" };
  if (path === "/settings/appearance") return { name: "settings", section: "appearance" };
  if (path === "/settings/notifications") return { name: "settings", section: "notifications" };
  if (path === "/settings/integrations") return { name: "settings", section: "integrations" };
  return { name: "notFound", path };
}

export function routePath(route: Route): string {
  switch (route.name) {
    case "new":
      return "/";
    case "session":
      return `/s/${encodeURIComponent(route.chatId)}`;
    case "hive":
      return "/hive";
    case "computers":
      return "/computers";
    case "screen":
      return `/computers/${encodeURIComponent(route.computerId)}/${route.view}`;
    case "settings":
      return `/settings/${route.section}`;
    case "notFound":
      return route.path;
  }
}

const hasWindow = typeof window !== "undefined";
const routeStore = createStore<Route>(hasWindow ? parseRoute(window.location.pathname) : { name: "new" }, {
  equals: (a, b) => routePath(a) === routePath(b) && a.name === b.name,
});

if (hasWindow) {
  window.addEventListener("popstate", () => routeStore.set(parseRoute(window.location.pathname)));
}

/** The URL for a route, keeping the current query string. */
export function href(route: Route): string {
  return routePath(route) + (hasWindow ? window.location.search : "");
}

export function navigate(route: Route, opts: { replace?: boolean } = {}): void {
  const url = href(route);
  if (hasWindow && url !== window.location.pathname + window.location.search) {
    if (opts.replace) window.history.replaceState(null, "", url);
    else window.history.pushState(null, "", url);
  }
  routeStore.set(route);
}

/**
 * Leave the demo for the real app. In-app navigation keeps the query string, so the demo's
 * `?demo=1` would follow every link and the next sign-in would land in the demo again. This
 * loads the app's root with no query: the live backend, which shows the person's own
 * sessions if they are signed in and the sign-in page if they are not.
 */
export function leaveDemo(): void {
  window.location.assign("/");
}

export const goBack = (): void => window.history.back();
export const goForward = (): void => window.history.forward();

export const getRoute = (): Route => routeStore.get();

export function useRoute(): Route {
  return useStore(routeStore);
}

/** The open session's id, or undefined on any other route. */
export function useOpenChatId(): string | undefined {
  return useStore(routeStore, (r) => (r.name === "session" ? r.chatId : undefined));
}

export interface LinkProps extends Omit<AnchorHTMLAttributes<HTMLAnchorElement>, "href"> {
  to: Route;
  replace?: boolean;
}

/** An in-app link: a real `<a href>` (middle-click and copy work) that navigates without a reload. */
export function Link({ to, replace, onClick, children, ...rest }: LinkProps) {
  const click = (e: MouseEvent<HTMLAnchorElement>) => {
    onClick?.(e);
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    navigate(to, { replace });
  };
  return (
    <a href={href(to)} onClick={click} {...rest}>
      {children}
    </a>
  );
}
