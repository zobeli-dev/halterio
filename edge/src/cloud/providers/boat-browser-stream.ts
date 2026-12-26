/**
 * A repair the edge runs on a Boat machine before it asks Boat for the
 * browser-only view (`POST …/browser`).
 *
 * Why (measured on a production Cloud computer, 2026-11-11): Boat prepares that
 * view with a setup script it uploads and runs on every ask. The script
 * writes a new password for the stream's Sunshine with `sunshine --creds`
 * whenever it finds no `sunshine_state.json` beside the stream's config, in
 * `/var/lib/ascii-box-browser/sunshine/`. Sunshine keeps that file in the
 * `browser` user's home instead, so the script writes a new password on every
 * ask, and it never restarts a Sunshine that is already running. After a stop
 * long enough for the machine to be removed, Sunshine comes up at boot with no
 * credentials (its state file is not there yet); the script then writes
 * credentials the running Sunshine never loads, its PIN call is refused
 * ("Web UI: not authorized" in Sunshine's journal), and the ask ends in
 * `browser_not_ready`: "browser Moonlight-Web did not pair with browser
 * Sunshine". Every later ask fails the same way until the service restarts.
 * The first ask on a new machine works, because Sunshine starts after the
 * credentials are written; so does a resume within minutes, because the
 * processes and their pairing are kept.
 *
 * What it does, only when the stream was set up before and its Sunshine runs:
 * 1. asks Sunshine's own API whether it accepts the stored password. If not,
 *    it writes the stored password as Sunshine's credentials (the script's own
 *    command) and restarts that one service, then waits until it accepts them;
 * 2. links Sunshine's real state file to where the setup script looks, so the
 *    script stops writing new passwords.
 * A machine whose stream works is left alone: no restart, so a stream that is
 * playing is never cut. One run at a time (a lock), since asks overlap while a
 * stream starts. Idempotent, quiet, and it always exits 0: it is a
 * courtesy before the ask, never a reason to fail it. The desktop view has
 * its own Sunshine and is not touched.
 *
 * This works around a defect in Boat's script; when Boat fixes it (restart
 * Sunshine after writing credentials, or look for the state file where
 * Sunshine keeps it), every branch here becomes "unchanged" and the module
 * can go.
 */
export const BOAT_BROWSER_STREAM_REPAIR_SCRIPT = `set -u
s=/var/lib/ascii-box-browser
unit=ascii-box-browser-sunshine.service
conf="$s/sunshine/sunshine.conf"
state=/home/browser/.config/sunshine/sunshine_state.json
sudo -n true 2>/dev/null || { echo "browser-stream skip no-sudo"; exit 0; }
# One repair at a time: asks overlap while a stream starts, and a second run
# that wrote credentials during the first one's restart would undo it.
if command -v flock >/dev/null 2>&1; then exec 9>"\${TMPDIR:-/tmp}/halterio-browser-stream.lock" && flock -w 30 9 || true; fi
sudo -n test -s "$conf" && sudo -n test -s "$s/sunshine.password" || { echo "browser-stream skip not-set-up"; exit 0; }
systemctl is-active --quiet "$unit" || { echo "browser-stream skip not-running"; exit 0; }
port="$(sudo -n sed -n 's/^port *= *\\([0-9][0-9]*\\) *$/\\1/p' "$conf" | head -n 1)"
[ -n "$port" ] || { echo "browser-stream skip no-port"; exit 0; }
accepts() {
  [ "$(sudo -n sh -c 'curl -ks -o /dev/null -w "%{http_code}" --max-time 4 -u "admin:$(cat "$1")" "https://127.0.0.1:$2/api/apps"' _ "$s/sunshine.password" "$((port + 1))" 2>/dev/null)" = 200 ]
}
did=""
if ! accepts; then
  sudo -n sh -c 'runuser -u browser -- env HOME=/home/browser sunshine --creds admin "$(cat "$1")" "$2" >/dev/null 2>&1' _ "$s/sunshine.password" "$conf" || { echo "browser-stream skip creds-failed"; exit 0; }
  sudo -n systemctl restart --no-block "$unit"
  did="$did creds restart"
  i=0; while [ "$i" -lt 30 ]; do sleep 0.5; i=$((i + 1)); accepts && break; done
  accepts || did="$did not-accepted"
fi
if [ "$(sudo -n readlink "$s/sunshine/sunshine_state.json" 2>/dev/null)" != "$state" ]; then
  sudo -n ln -sfn "$state" "$s/sunshine/sunshine_state.json" && did="$did link"
fi
echo "browser-stream ok\${did:- unchanged}"
`;

/** Seconds the repair may take: a restart and the wait for Sunshine to accept the password. */
export const BOAT_BROWSER_STREAM_REPAIR_TIMEOUT_S = 40;

/** The script as one command (base64, so no quoting survives or breaks on the way). */
export const boatBrowserStreamRepairCommand = (): string =>
  `f="$(mktemp)" && printf %s '${btoa(BOAT_BROWSER_STREAM_REPAIR_SCRIPT)}' | base64 -d >"$f" && { sh "$f"; rm -f "$f"; exit 0; }`;
