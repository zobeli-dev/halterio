// The browser side of WA12: the Notification API, the page title's "needs you" count and
// a click that opens the session. The rule is in src/lib/notify/rule.ts.

import { useEffect } from "react";
import type { Backend } from "../lib/backend/backend";
import { notificationsEnabled, setNotificationsEnabled, watchSessions } from "../lib/notify/notifier";
import { needsYouCount } from "../lib/notify/rule";
import { useStore } from "../lib/store";
import { useWorkspace } from "./hooks";
import { navigate } from "./router";

export type NotifyPermission = "unsupported" | NotificationPermission;

export function notifyPermission(): NotifyPermission {
  if (typeof window === "undefined" || !("Notification" in window)) return "unsupported";
  return Notification.permission;
}

/**
 * Turn notifications on from a click: asks the browser first when it hasn't been asked.
 * Resolves to the permission it ended with; the choice is kept only when granted.
 */
export async function enableNotifications(): Promise<NotifyPermission> {
  let permission = notifyPermission();
  if (permission === "default") {
    try {
      permission = await Notification.requestPermission();
    } catch {
      permission = notifyPermission();
    }
  }
  if (permission === "granted") setNotificationsEnabled(true);
  return permission;
}

export const disableNotifications = (): void => setNotificationsEnabled(false);

export function useNotificationsEnabled(): boolean {
  return useStore(notificationsEnabled);
}

/** Post notifications for the signed-in workspace while the tab is hidden. Mount once, in the shell. */
export function useBrowserNotifications(backend: Backend): void {
  useEffect(
    () =>
      watchSessions(backend.workspace, {
        allowed: () => notificationsEnabled.get() && notifyPermission() === "granted",
        hidden: () => document.visibilityState === "hidden",
        post: ({ chatId, title, body, ping }) => {
          try {
            // One per session, and one per bug's digest: a newer one replaces the last.
            const tag = ping === "digest" ? `halterio-hive-${chatId}` : `halterio-session-${chatId}`;
            const n = new Notification(title, { body, tag, icon: "/brand/icon-192.png" });
            n.onclick = () => {
              window.focus();
              navigate({ name: "session", chatId });
              n.close();
            };
          } catch {
            // Android Chrome allows notifications only from a service worker: nothing to show here.
          }
        },
      }),
    [backend],
  );
}

/** Sessions that need you, for the page title. */
export function useNeedsYouCount(): number {
  return useWorkspace(needsYouCount);
}
