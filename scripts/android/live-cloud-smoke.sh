#!/usr/bin/env bash
# End-to-end rig for Cloud on the Android app (MC1, docs/design/mobile-app.md
# §4.5a) with nothing real behind it, the counterpart of
# scripts/ios/live-cloud-smoke.sh: two headless engines on their own data
# dirs, HOMEs and ports, and a fake edge (scripts/ios/fake-cloud-edge.py) whose
# one Cloud computer is engine "cloud". Engine "desktop" is signed in to the
# fake edge, paired with "cloud" over loopback, and approves the phone with
# `cloud`. The app on the emulator pairs through `adb reverse`, signed in to
# the fake edge as the rig's account (Cloud is the account's: a phone that
# only paired shows none, whatever the grant); the rig also makes one empty
# session on the Cloud computer, as the desktop's composer does with the
# computer picked.
#
#   scripts/android/live-cloud-smoke.sh [rig-dir]
#
# Then, on the phone: Computers lists "Cloud computers"
# (Stop/Start reach the fake edge: `COMPUTER stop|start` in <rig>/edge.log);
# that session's row says "· Cloud computer", and a message sent there gets
# the mock agent's answer; New session → Run on → Cloud reaches the Cloud
# computer, which refuses the mock agent (never signed in there) in its own
# words on the row. The rig stays up for HALTERIO_RIG_HOLD seconds (600).
#
# Env: HALTERIO_BIN (default target/debug/halterio), WS_PATH (the `ws` module,
# default edge/node_modules/ws), ANDROID_SERIAL. Never touches ~/.halterio, the
# running apps or the default ports.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
rig="${1:-$(mktemp -d)}"
bin="${HALTERIO_BIN:-$root/target/debug/halterio}"
adb="${ANDROID_HOME:-$HOME/Library/Android/sdk}/platform-tools/adb"
export WS_PATH="${WS_PATH:-$root/edge/node_modules/ws}"
[ -x "$bin" ] || { echo "FAIL: no $bin (cargo build -p halterio)"; exit 1; }
port() { python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])'; }
pids=()
reversed=""
cleanup() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  [ -n "$reversed" ] && "$adb" reverse --remove "tcp:$reversed" >/dev/null 2>&1 || true
  [ -n "$reversed" ] && "$adb" reverse --remove "tcp:$edge_port" >/dev/null 2>&1 || true
}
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
ipc() { # ipc <name> <ipc-port> <method> <params-json>: one call over the engine's IPC
  node -e '
const WebSocket = require(process.env.WS_PATH);
const [port, token, method, params] = process.argv.slice(1);
const ws = new WebSocket(`ws://127.0.0.1:${port}`, { headers: { Authorization: `Bearer ${token}` } });
ws.on("open", () => ws.send(JSON.stringify({ id: 1, method, params: JSON.parse(params) })));
ws.on("message", (raw) => { const f = JSON.parse(raw.toString()); if (f.id !== 1) return;
  if (f.err) { console.error(f.err); process.exit(1); } console.log(JSON.stringify(f.ok)); process.exit(0); });
ws.on("error", (e) => { console.error(String(e)); process.exit(1); });
' "$2" "$(cat "$rig/$1/data/ipc/ipc-token")" "$3" "$4"
}

cloud_ipc="$(port)"; cloud_link="$(port)"; desktop_ipc="$(port)"; desktop_link="$(port)"
mkdir -p "$rig/cloud" "$rig/desktop"
start cloud "$cloud_ipc"
cli cloud "$cloud_ipc" remote enable --bind 127.0.0.1 --port "$cloud_link" --json >/dev/null
cloud_id="$(cat "$rig/cloud/data/device-id")"
python3 -I "$root/scripts/ios/fake-cloud-edge.py" "$edge_port" "$org" "$cloud_id" >"$rig/edge.log" 2>&1 &
pids+=($!)
start desktop "$desktop_ipc" edge
echo "PASS: engines up (cloud $cloud_id), fake edge on :$edge_port, rig in $rig"

# The desktop pairs with its Cloud computer, as Settings → Cloud does.
link="$(offer cloud "$cloud_ipc" observe,drive,review,workspace,terminal,admin "$rig/cloud-pair.jsonl")"
cli desktop "$desktop_ipc" remote connect "$link" --address "127.0.0.1:$cloud_link" --json | tail -1 | grep -q '"paired"' \
  || { echo "FAIL: desktop didn't pair with the Cloud computer"; exit 1; }
echo "PASS: desktop paired with the Cloud computer"

# A session on the Cloud computer, which the phone drives by chat id through the desktop.
ipc cloud "$cloud_ipc" Mutate "{\"op\":\"createChat\",\"chatId\":\"$(uuidgen | tr 'A-Z' 'a-z')\",\"deviceId\":\"$cloud_id\",\"config\":{\"harness\":\"mock\",\"sandbox\":\"workspace-write\",\"modelOptions\":{}}}" >/dev/null
echo "PASS: a session on the Cloud computer"

# The phone pairs with the desktop, which grants it cloud.
cli desktop "$desktop_ipc" remote enable --bind 127.0.0.1 --port "$desktop_link" --json >/dev/null
phone_offer="$(offer desktop "$desktop_ipc" observe,drive,review,cloud "$rig/phone-pair.jsonl")"
"$adb" reverse "tcp:$desktop_link" "tcp:$desktop_link" >/dev/null
"$adb" reverse "tcp:$edge_port" "tcp:$edge_port" >/dev/null
reversed="$desktop_link"
(cd "$root/apps/android" && ./gradlew -q :app:installDebug)
"$adb" shell am force-stop com.halterio.debug
# Quoted for the device's shell: the link is full of `&`.
"$adb" shell am start -W -a android.intent.action.VIEW -d "'$phone_offer'" \
  --es edgeURL "http://127.0.0.1:$edge_port" --es devAccount "rig-user@$org" \
  -n com.halterio.debug/dev.halterio.android.app.MainActivity >/dev/null
for _ in $(seq 1 150); do grep -q '"event":"paired"' "$rig/phone-pair.jsonl" && break; sleep 0.2; done
grep -q '"event":"paired"' "$rig/phone-pair.jsonl" || { echo "FAIL: the phone never paired"; exit 1; }
grep '"event":"paired"' "$rig/phone-pair.jsonl" | sed 's/^/PASS: phone /' | cut -c1-200
echo "Rig up for ${HALTERIO_RIG_HOLD:-600} s (Ctrl-C ends it). Fake edge log: $rig/edge.log"
sleep "${HALTERIO_RIG_HOLD:-600}"
