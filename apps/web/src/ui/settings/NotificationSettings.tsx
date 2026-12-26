// Settings → Notifications (WA12): browser notifications while the tab is in the
// background. Off by default; turning it on asks the browser for permission on that click.
// Only while a Halterio tab is open: there is no service worker.

import { useEffect, useState } from "react";
import { disableNotifications, enableNotifications, notifyPermission, useNotificationsEnabled, type NotifyPermission } from "../../app/notifications";
import { SettingsGroup, SettingsLayout, SettingsRow } from "./SettingsLayout";

function describe(on: boolean, permission: NotifyPermission): string {
  if (permission === "unsupported") return "This browser can’t show notifications.";
  if (permission === "denied") return "Notifications are blocked for this site. Allow them in your browser’s site settings, then turn this on.";
  if (on) return "You’ll get a notification when a session finishes or needs you while this tab is in the background. Click it to open the session.";
  return "Get a notification when a session finishes or needs you while this tab is in the background. Your browser asks for permission first.";
}

export function NotificationSettings() {
  const enabled = useNotificationsEnabled();
  const [permission, setPermission] = useState<NotifyPermission>(notifyPermission);
  const [asking, setAsking] = useState(false);
  // The person may change the site's permission in the browser while this page is open.
  useEffect(() => {
    const refresh = () => setPermission(notifyPermission());
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, []);
  const on = enabled && permission === "granted";
  const unavailable = permission === "unsupported" || permission === "denied";

  const toggle = () => {
    if (asking) return;
    if (on) {
      disableNotifications();
      return;
    }
    setAsking(true);
    void enableNotifications()
      .then(setPermission)
      .finally(() => setAsking(false));
  };

  return (
    <SettingsLayout section="notifications" title="Notifications" lede="Notifications in this browser, while Halterio is open in a tab. This choice isn’t shared with your other devices.">
      <SettingsGroup>
        <SettingsRow title="Notify me in this browser" description={describe(on, permission)}>
          <button
            type="button"
            role="switch"
            className="st-switch"
            aria-checked={on}
            aria-label="Notify me in this browser"
            aria-busy={asking || undefined}
            disabled={unavailable && !on}
            onClick={toggle}
          >
            <span className="st-switch-knob" />
          </button>
        </SettingsRow>
      </SettingsGroup>
    </SettingsLayout>
  );
}
