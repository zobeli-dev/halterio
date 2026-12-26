#!/usr/bin/env bash
# End-to-end check of the Android app's Direct Link stack against a running
# engine, like scripts/ios/live-smoke.sh. Over the engine's IPC it turns on
# loopback remote access, opens a pairing offer and approves it; the app,
# installed on an emulator (or phone) over adb, opens the offer and pairs.
#
#   scripts/android/live-smoke.sh <data-dir> <ipc-port> [remote-port]
#
# Start the host with HALTERIO_HARNESS=mock so runs cost nothing. `adb reverse`
# carries the device's 127.0.0.1:<remote-port> to the computer. Leaves remote
# access on loopback; turn it off in Settings → Remote access.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
data_dir="${1:?data dir}"; ipc_port="${2:?ipc port}"; remote_port="${3:-28777}"
adb="${ANDROID_HOME:-$HOME/Library/Android/sdk}/platform-tools/adb"
export WS_PATH="${WS_PATH:-$root/edge/node_modules/ws}"
log="$(mktemp)"
node "$root/scripts/ios/live-host.cjs" "$ipc_port" "$(cat "$data_dir/ipc/ipc-token")" "$remote_port" > "$log" 2>&1 &
host_pid=$!
trap 'kill $host_pid 2>/dev/null || true; rm -f "$log"' EXIT
for _ in $(seq 1 50); do grep -q "^OFFER \|^FAIL" "$log" && break; sleep 0.2; done
grep "^FAIL" "$log" && exit 1
offer="$(sed -n 's/^OFFER //p' "$log")"
[ -n "$offer" ] || { echo "FAIL: no offer"; cat "$log"; exit 1; }
echo "PASS: host listening on 127.0.0.1:$remote_port, offer open"
"$adb" reverse "tcp:$remote_port" "tcp:$remote_port" >/dev/null
(cd "$root/apps/android" && ./gradlew -q :app:installDebug)
"$adb" shell am force-stop com.halterio.debug
# Quoted for the device's shell: the link is full of `&`.
"$adb" shell am start -W -a android.intent.action.VIEW -d "'$offer'" -n com.halterio.debug/dev.halterio.android.app.MainActivity >/dev/null
for _ in $(seq 1 150); do grep -q "^APPROVED" "$log" && break; sleep 0.2; done
grep "^APPROVED" "$log" | sed 's/^/PASS: /' || { echo "FAIL: the phone never asked to pair"; exit 1; }
echo "Paired. Start a session from the app; the mock harness answers."
