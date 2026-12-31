/**
 * Opens an address in the browser that Boat's browser-only view streams.
 *
 * Why: that view has no clipboard ("It has no clipboard routes",
 * docs.boat.dev, desktop-streaming/urls-and-security), so a link copied
 * anywhere else can't be pasted into it. Here the machine is told instead.
 *
 * How (checked on a Boat machine, 2026-12-29: 0.3 s, the page came up in the
 * running window): the view is a Chrome of its own, run by the `browser` user
 * on display :10 inside `ascii-box-browser.service`'s mount namespace, where
 * its policies apply. Starting Chrome again there with the same profile hands
 * the address to the one that runs and exits. `localhost` in it is the
 * machine's own, so this is also how a page a session runs is shown.
 */

/** The script's exit when the view isn't set up or its Chrome isn't running yet. */
export const BOAT_OPEN_LINK_NOT_RUNNING = 3;
export const BOAT_OPEN_LINK_TIMEOUT_S = 25;

export const BOAT_OPEN_LINK_SCRIPT = `set -u
unit=ascii-box-browser.service
s=/var/lib/ascii-box-browser
url="$(printf %s "$1" | base64 -d)"
pid="$(systemctl show -p MainPID --value "$unit" 2>/dev/null)"
case "$pid" in ''|0|*[!0-9]*) exit ${BOAT_OPEN_LINK_NOT_RUNNING} ;; esac
pgrep -u browser -f -- '--user-data-dir=' >/dev/null || exit ${BOAT_OPEN_LINK_NOT_RUNNING}
profile="$(sudo -n cat "$s/chrome-profile-dir" 2>/dev/null)"
case "$profile" in /*) ;; *) profile="$s/profile" ;; esac
sudo -n timeout 15 nsenter -t "$pid" -m -- setpriv --reuid=browser --regid=browser --init-groups -- \\
  env HOME=/home/browser DISPLAY=:10 PULSE_SERVER=unix:/run/ascii-box-browser-audio/native \\
  /usr/bin/google-chrome-stable --user-data-dir="$profile" -- "$url" >/dev/null 2>&1
`;

/** One command; both the script and the address travel as base64, so nothing in either is read by a shell. */
export const boatOpenLinkCommand = (url: string): string => {
  const encoded = btoa(String.fromCharCode(...new TextEncoder().encode(url)));
  return `f="$(mktemp)" && printf %s '${btoa(BOAT_OPEN_LINK_SCRIPT)}' | base64 -d >"$f" && { sh "$f" '${encoded}'; r=$?; rm -f "$f"; exit $r; }`;
};
