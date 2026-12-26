#!/usr/bin/env bash
# End-to-end check of Cloud on the phone (MC1, docs/design/mobile-app.md §4.5a)
# with nothing real behind it: two headless engines on their own data dirs,
# HOMEs and ports, and a fake edge (fake-cloud-edge.py) whose one Cloud
# computer is engine "cloud". Engine "desktop" is signed in to the fake edge,
# paired with "cloud" over loopback (every scope, as a real Cloud computer
# pairs), and approves the phone with `cloud`. The simulator then runs
# HalterioTests/LiveCloudTests.
#
#   scripts/ios/live-cloud-smoke.sh [rig-dir]
#
# Env: HALTERIO_BIN (default target/debug/halterio), HALTERIO_SIM (simulator
# name, default "iPhone 17 Pro"), WS_PATH is not needed. Never touches
# ~/.halterio, the running apps or the default ports.
#
# What it can't cover: a real edge, a real Boat machine (start/stop only flip
# the fake's state), and a Cloud session's happy path: the mock agent is never
# "signed in" on a Cloud computer, so the test checks the computer's refusal
# and drives a session made on the Cloud computer directly.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
rig="${1:-$(mktemp -d)}"
bin="${HALTERIO_BIN:-$root/target/debug/halterio}"
device="${HALTERIO_SIM:-iPhone 17 Pro}"
[ -x "$bin" ] || { echo "FAIL: no $bin (cargo build -p halterio)"; exit 1; }
port() { python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])'; }
pids=()
cleanup() { for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done; }
trap cleanup EXIT

org=rig-org
edge_port="$(port)"
engine() { # engine <name> <ipc-port> [edge]: env for an isolated engine
  local dir="$rig/$1"
  mkdir -p "$dir/home"
  printf '%s\n' "HOME=$dir/home" "HALTERIO_DATA_DIR=$dir/data" "HALTERIO_IPC_PORT=$2" \
    "HALTERIO_CALLBACK_PORT=$(port)" "HALTERIO_DEVICE_NAME=rig-$1" "HALTERIO_WORKOS_CLIENT_ID=" \
    "HALTERIO_HARNESS=mock" "HALTERIO_WORKTREES_DIR=$dir/worktrees" "HALTERIO_NO_LOGIN_SHELL=1" \
    "HALTERIO_DISABLE_NOTIFICATIONS=1" "HALTERIO_AUTO_UPDATE=0" "RUST_LOG=info"
  if [ "${3:-}" = edge ]; then
    printf '%s\n' "HALTERIO_EDGE_URL=http://127.0.0.1:$edge_port" "HALTERIO_EDGE_TOKEN=rig-user@$org" "HALTERIO_ORG_ID=$org"
  else
    printf '%s\n' "HALTERIO_EDGE_URL=http://127.0.0.1:9"
  fi
}
start() { # start <name> <ipc-port> [edge]
  local vars=(); while IFS= read -r line; do vars+=("$line"); done < <(engine "$@")
  (cd "$rig/$1" && exec env "${vars[@]}" "$bin" headless) >"$rig/$1.log" 2>&1 &
  pids+=($!)
  for _ in $(seq 1 100); do [ -f "$rig/$1/data/ipc/ipc-token" ] && (exec 3<>"/dev/tcp/127.0.0.1/$2") 2>/dev/null && return; sleep 0.2; done
  echo "FAIL: engine $1 didn't start"; cat "$rig/$1.log"; exit 1
}
cli() { # cli <name> <ipc-port> <halterio args…>
  local name="$1" ipc="$2"; shift 2
  env HOME="$rig/$name/home" HALTERIO_DATA_DIR="$rig/$name/data" HALTERIO_IPC_PORT="$ipc" "$bin" "$@"
}
offer() { # offer <name> <ipc-port> <scopes> <log>: prints the link; approves in the background
  cli "$1" "$2" remote pair --approve --json --scopes "$3" >"$4" 2>&1 &
  pids+=($!)
  for _ in $(seq 1 100); do grep -q '"event":"offer"' "$4" && break; sleep 0.1; done
  python3 -c 'import json,sys
for l in open(sys.argv[1]):
    try: e = json.loads(l)
    except ValueError: continue
    if e.get("event") == "offer": print(e["uri"]); break' "$4"
}

cloud_ipc="$(port)"; cloud_link="$(port)"; desktop_ipc="$(port)"; desktop_link="$(port)"
mkdir -p "$rig/cloud" "$rig/desktop"
start cloud "$cloud_ipc"
cli cloud "$cloud_ipc" remote enable --bind 127.0.0.1 --port "$cloud_link" --json >/dev/null
cloud_id="$(cat "$rig/cloud/data/device-id")"
python3 -I "$root/scripts/ios/fake-cloud-edge.py" "$edge_port" "$org" "$cloud_id" >"$rig/edge.log" 2>&1 &
pids+=($!)
start desktop "$desktop_ipc" edge
echo "PASS: engines up (cloud $cloud_id), fake edge on :$edge_port"

# The desktop pairs with its Cloud computer, as Settings → Cloud does.
link="$(offer cloud "$cloud_ipc" observe,drive,review,workspace,terminal,admin "$rig/cloud-pair.jsonl")"
cli desktop "$desktop_ipc" remote connect "$link" --address "127.0.0.1:$cloud_link" --json | tail -1 | grep -q '"paired"' \
  || { echo "FAIL: desktop didn't pair with the Cloud computer"; exit 1; }
echo "PASS: desktop paired with the Cloud computer"

# The phone pairs with the desktop, which grants it cloud.
cli desktop "$desktop_ipc" remote enable --bind 127.0.0.1 --port "$desktop_link" --json >/dev/null
phone_offer="$(offer desktop "$desktop_ipc" observe,drive,review,cloud "$rig/phone-pair.jsonl")"
"$root/scripts/ios/generate.sh" >/dev/null
# Cloud is the signed-in account's: the test signs in to the fake edge too.
TEST_RUNNER_HALTERIO_TEST_CLOUD_OFFER="$phone_offer" TEST_RUNNER_HALTERIO_TEST_CLOUD_EDGE="http://127.0.0.1:$edge_port" xcodebuild test \
  -project "$root/apps/ios/Halterio.xcodeproj" -scheme Halterio \
  -destination "platform=iOS Simulator,name=$device" -derivedDataPath "$root/target/ios-derived" \
  -only-testing:HalterioTests/LiveCloudTests 2>&1 \
  | grep -E "✔|✘|recorded an issue|Expectation failed|TEST SUCCEEDED|TEST FAILED" || true
grep '"event":"paired"' "$rig/phone-pair.jsonl" | sed 's/^/PASS: phone /' | cut -c1-200
grep '^COMPUTER' "$rig/edge.log" | sed 's/^/PASS: fake edge saw /'
