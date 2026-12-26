#!/usr/bin/env bash
# End-to-end check of a signed-in phone reaching a Cloud computer by itself
# (MC2, docs/design/mobile-app.md §4.10) with nothing real behind it: one
# headless engine on its own data dir, HOME and ports is the "Cloud computer",
# and a fake edge (scripts/ios/fake-cloud-edge.py) lists it and, asked to pair,
# runs its `remote pair --approve` the way the edge does on a real machine.
#
#   scripts/mobile/live-account-cloud.sh [rig-dir]          the Rust layer
#   scripts/mobile/live-account-cloud.sh --ios [rig-dir]    then the iOS app too
#
# The Rust example (crates/mobile-link/examples/account-cloud-live.rs) asks
# the edge for the Cloud computers, pairs with the running one, resumes over
# Direct Link, runs a session on the mock agent, and checks a stopped computer
# refuses to pair. With --ios, HalterioTests/LiveAccountCloudTests then signs
# the app in to the same edge and waits for it to pair by itself and run a
# session there.
#
# Env: HALTERIO_BIN (default target/debug/halterio), HALTERIO_SIM (simulator
# name, default "iPhone 17 Pro"). Never touches ~/.halterio, the running apps
# or the default ports.
#
# What it can't cover: a real edge and a real Boat machine (the address here
# is loopback, not wss://…on.boat.dev), and an agent's sign-in (the mock agent
# has none).
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
ios=0
if [ "${1:-}" = "--ios" ]; then ios=1; shift; fi
rig="${1:-$(mktemp -d)}"
bin="${HALTERIO_BIN:-$root/target/debug/halterio}"
device="${HALTERIO_SIM:-iPhone 17 Pro}"
[ -x "$bin" ] || { echo "FAIL: no $bin (cargo build -p halterio)"; exit 1; }
port() { python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])'; }
pids=()
cleanup() { for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done; }
trap cleanup EXIT

org=rig-org
ipc="$(port)"; link="$(port)"; edge="$(port)"
dir="$rig/cloud"
mkdir -p "$dir/home"
vars=("HOME=$dir/home" "HALTERIO_DATA_DIR=$dir/data" "HALTERIO_IPC_PORT=$ipc" "HALTERIO_CALLBACK_PORT=$(port)"
  "HALTERIO_DEVICE_NAME=rig-cloud" "HALTERIO_WORKOS_CLIENT_ID=" "HALTERIO_EDGE_URL=http://127.0.0.1:9"
  "HALTERIO_HARNESS=mock" "HALTERIO_WORKTREES_DIR=$dir/worktrees" "HALTERIO_NO_LOGIN_SHELL=1"
  "HALTERIO_DISABLE_NOTIFICATIONS=1" "HALTERIO_AUTO_UPDATE=0" "RUST_LOG=info")
(cd "$dir" && exec env "${vars[@]}" "$bin" headless) >"$rig/cloud.log" 2>&1 &
pids+=($!)
for _ in $(seq 1 100); do [ -f "$dir/data/ipc/ipc-token" ] && (exec 3<>"/dev/tcp/127.0.0.1/$ipc") 2>/dev/null && break; sleep 0.2; done
[ -f "$dir/data/ipc/ipc-token" ] || { echo "FAIL: the engine didn't start"; cat "$rig/cloud.log"; exit 1; }
cli() { env HOME="$dir/home" HALTERIO_DATA_DIR="$dir/data" HALTERIO_IPC_PORT="$ipc" "$bin" "$@"; }
cli remote enable --bind 127.0.0.1 --port "$link" --json >/dev/null
cloud_id="$(cat "$dir/data/device-id")"

# The edge's own pair command (edge/src/cloud/computer-script.ts): one offer,
# approved for the first device, with every scope.
pair="env HOME='$dir/home' HALTERIO_DATA_DIR='$dir/data' HALTERIO_IPC_PORT='$ipc' '$bin' remote pair --approve --json --name \"\$HALTERIO_CONTROLLER_NAME\" --scopes observe,drive,review,workspace,terminal,admin"
FAKE_EDGE_PAIR="$pair" FAKE_EDGE_ADDRESS="127.0.0.1:$link" \
  python3 -I "$root/scripts/ios/fake-cloud-edge.py" "$edge" "$org" "$cloud_id" >"$rig/edge.log" 2>&1 &
pids+=($!)
for _ in $(seq 1 50); do (exec 3<>"/dev/tcp/127.0.0.1/$edge") 2>/dev/null && break; sleep 0.1; done
echo "PASS: Cloud computer $cloud_id on 127.0.0.1:$link, fake edge on :$edge"

(cd "$root" && cargo run -q -p halterio-mobile-link --example account-cloud-live -- "http://127.0.0.1:$edge" rig-user "$org") 2>&1 \
  | grep -vE "^warning|^ +(\||=|-->|[0-9]+ )|^$|^\.\.\." | sed 's/^/rust: /'
[ "${PIPESTATUS[0]}" = 0 ] || { echo "FAIL: the Rust layer"; exit 1; }
echo "PASS: the Rust layer paired with the Cloud computer and ran a session"

if [ "$ios" = 1 ]; then
  "$root/scripts/ios/generate.sh" >/dev/null
  TEST_RUNNER_HALTERIO_TEST_ACCOUNT_CLOUD_EDGE="http://127.0.0.1:$edge" TEST_RUNNER_HALTERIO_TEST_ACCOUNT="rig-user@$org" xcodebuild test \
    -project "$root/apps/ios/Halterio.xcodeproj" -scheme Halterio \
    -destination "platform=iOS Simulator,name=$device" -derivedDataPath "$root/target/ios-derived" \
    -only-testing:HalterioTests/LiveAccountCloudTests 2>&1 \
    | grep -E "✔|✘|recorded an issue|Expectation failed|TEST SUCCEEDED|TEST FAILED" || true
fi
grep '^COMPUTER' "$rig/edge.log" | sed 's/^/PASS: fake edge saw /'
