#!/usr/bin/env bash
# End-to-end check of the iOS app's Direct Link stack against a running engine,
# like scripts/remote-smoke.sh for the desktop. Over the engine's IPC it turns
# on loopback remote access and the mock harness, opens a pairing offer and
# approves it; the simulator runs HalterioTests/LiveHostTests with the offer.
#
#   scripts/ios/live-smoke.sh <data-dir> <ipc-port> [remote-port]
#
# Start the host with HALTERIO_HARNESS=mock so runs cost nothing. Leaves remote
# access on loopback; turn it off in Settings → Remote access. HALTERIO_LIVE_TEST picks
# the suite: LiveHostTests (default), LiveComposerTests (files, "/", model options), or
# LiveProjectTests (browse folders, add a project, clone one; the script
# makes the folders under <data-dir>/live-projects and pairs with `workspace`.
# HALTERIO_LIVE_SCOPES=none pairs without it, for the refusal).
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
data_dir="${1:?data dir}"; ipc_port="${2:?ipc port}"; remote_port="${3:-28777}"
device="${HALTERIO_SIM:-iPhone 17 Pro}"
export WS_PATH="${WS_PATH:-$root/edge/node_modules/ws}"
log="$(mktemp)"
projects=""
if [ "${HALTERIO_LIVE_TEST:-}" = "LiveProjectTests" ]; then
  # What the phone browses: a repository, a plain folder, a hidden one, and
  # a bare repository the live host serves read-only over loopback.
  projects="$(cd "$data_dir" && pwd -P)/live-projects"
  rm -rf "$projects"; mkdir -p "$projects/repo-a" "$projects/plain" "$projects/.hidden"
  git -C "$projects/repo-a" init -q -b main
  echo "live" > "$projects/repo-a/README.md"
  git -C "$projects/repo-a" add README.md
  git -C "$projects/repo-a" -c user.name=live -c user.email=live@example.invalid commit -q -m "first"
  git clone -q --bare "$projects/repo-a" "$projects/origin.git"
  export HALTERIO_LIVE_SCOPES="${HALTERIO_LIVE_SCOPES:-workspace}"
  [ "$HALTERIO_LIVE_SCOPES" = "none" ] && HALTERIO_LIVE_SCOPES=""
fi
node "$root/scripts/ios/live-host.cjs" "$ipc_port" "$(cat "$data_dir/ipc/ipc-token")" "$remote_port" "$projects" > "$log" 2>&1 &
host_pid=$!
trap 'kill $host_pid 2>/dev/null || true; rm -f "$log"' EXIT
for _ in $(seq 1 50); do grep -q "^OFFER \|^FAIL" "$log" && break; sleep 0.2; done
grep "^FAIL" "$log" && exit 1
offer="$(sed -n 's/^OFFER //p' "$log")"
origin="$(sed -n 's/^ORIGIN //p' "$log")"
[ -n "$offer" ] || { echo "FAIL: no offer"; cat "$log"; exit 1; }
echo "PASS: host listening on 127.0.0.1:$remote_port, offer open"
"$root/scripts/ios/generate.sh" >/dev/null
TEST_RUNNER_HALTERIO_TEST_OFFER="$offer" TEST_RUNNER_HALTERIO_TEST_PROJECTS="$projects" \
  TEST_RUNNER_HALTERIO_TEST_ORIGIN="$origin" xcodebuild test \
  -project "$root/apps/ios/Halterio.xcodeproj" -scheme Halterio \
  -destination "platform=iOS Simulator,name=$device" -derivedDataPath "$root/target/ios-derived" \
  -only-testing:"HalterioTests/${HALTERIO_LIVE_TEST:-LiveHostTests}" 2>&1 \
  | grep -E "✔|✘|↳|recorded an issue|Expectation failed|TEST SUCCEEDED|TEST FAILED"
grep "^APPROVED" "$log" | sed 's/^/PASS: /'
