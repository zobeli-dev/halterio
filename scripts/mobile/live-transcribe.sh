#!/usr/bin/env bash
# Phone voice mode end to end without a phone: a local engine transcribes a
# recording sent over Direct Link the way the apps send it
# (crates/mobile-link/examples/transcribe-live.rs). The engine needs the
# speech model in <data-dir>/models/parakeet-tdt-0.6b-v3-int8 (desktop
# Settings → Voice downloads it) and the `halterio` executable beside
# `halterio-engine` (or HALTERIO_APP) to run its worker.
#
#   scripts/mobile/live-transcribe.sh <data-dir> <ipc-port> [wav] [remote-port]
#
# Without a WAV it speaks a sentence with `say` (macOS).
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
data_dir="${1:?data dir}"; ipc_port="${2:?ipc port}"; wav="${3:-}"; remote_port="${4:-28778}"
export WS_PATH="${WS_PATH:-$root/edge/node_modules/ws}"
if [ -z "$wav" ]; then
  wav="$(mktemp -d)/speech.wav"
  say -o "$wav" --data-format=LEI16@16000 "Please add a retry to the upload step and run the tests again."
fi
log="$(mktemp)"
node "$root/scripts/ios/live-host.cjs" "$ipc_port" "$(cat "$data_dir/ipc/ipc-token")" "$remote_port" > "$log" 2>&1 &
host_pid=$!
trap 'kill $host_pid 2>/dev/null || true; rm -f "$log"' EXIT
for _ in $(seq 1 50); do grep -q "^OFFER \|^FAIL" "$log" && break; sleep 0.2; done
grep "^FAIL" "$log" && exit 1
offer="$(sed -n 's/^OFFER //p' "$log")"
[ -n "$offer" ] || { echo "FAIL: no offer"; cat "$log"; exit 1; }
cargo run -q -p halterio-mobile-link --example transcribe-live -- "$offer" "$wav"
