#!/usr/bin/env bash
# Direct Link smoke (docs/design/remote-control.md §9): one headless engine on a
# temp data dir with the mock harness. The host side is the `halterio remote`
# CLI, like a person at a headless host; the paired device is the
# halterio-remote `remote_smoke` example. It turns remote access on (loopback),
# pairs, drives one run over Direct Link, checks the audit, revokes the device,
# and cleans up. Then a second headless engine pairs with the host as a
# controller (`halterio remote connect`, RC3) and sees it connected.
#
# No network: the engine gets an unroutable edge URL and dev auth, and every
# port is ephemeral. Nothing touches ~/.halterio.
#
# Usage: scripts/remote-smoke.sh
# Env:   HALTERIO_SMOKE_KEEP_LOGS=1 keeps the engine log.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/halterio-remote-smoke.XXXXXX")"
DATA_DIR="$WORK/data"
CWD="$WORK/project"
DEVICE_DIR="$WORK/device"
LOG="$WORK/engine.log"
PAIR_LOG="$WORK/pair.jsonl"
CONTROLLER_DIR="$WORK/controller"
CONTROLLER_LOG="$WORK/controller.log"
CONNECT_LOG="$WORK/connect.jsonl"
ENGINE_PID=""
CONTROLLER_PID=""
PAIR_PID=""
STATUS=1

free_port() {
  python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'
}

# The first `event` line of `halterio remote pair --json` output, as JSON.
pair_event() {
  event_in "$PAIR_LOG" "$1"
}

# The first line of ndjson file $1 whose `event` is $2.
event_in() {
  python3 -c '
import json, sys
for line in open(sys.argv[1]):
    try:
        event = json.loads(line)
    except ValueError:
        continue
    if event.get("event") == sys.argv[2]:
        print(json.dumps(event))
        break
' "$1" "$2"
}

field() {
  python3 -c 'import json, sys; v = json.loads(sys.argv[1]); [v := v[int(k) if k.isdigit() else k] for k in sys.argv[2].split(".")]; print(v)' "$1" "$2"
}

stop_engine() {
  local pid="$1"
  if [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null; then
    kill "$pid" 2>/dev/null || true
    for _ in 1 2 3 4 5 6 7 8 9 10; do
      kill -0 "$pid" 2>/dev/null || break
      sleep 0.5
    done
    kill -9 "$pid" 2>/dev/null || true
  fi
}

cleanup() {
  if [[ -n "$PAIR_PID" ]]; then kill "$PAIR_PID" 2>/dev/null || true; fi
  stop_engine "$CONTROLLER_PID"
  stop_engine "$ENGINE_PID"
  if [[ "$STATUS" -ne 0 ]]; then
    echo "--- engine log (tail) ---"
    tail -n 60 "$LOG" 2>/dev/null || true
    echo "--- remote pair ---"
    cat "$PAIR_LOG" 2>/dev/null || true
    if [[ -n "$CONTROLLER_PID" ]]; then
      echo "--- controller log (tail) ---"
      tail -n 40 "$CONTROLLER_LOG" 2>/dev/null || true
      echo "--- remote connect ---"
      cat "$CONNECT_LOG" 2>/dev/null || true
    fi
  fi
  if [[ "${HALTERIO_SMOKE_KEEP_LOGS:-0}" == "1" ]]; then
    echo "engine logs kept in $LOG and $CONTROLLER_LOG"
    rm -rf "$DATA_DIR" "$CWD" "$DEVICE_DIR" "$CONTROLLER_DIR"
  else
    rm -rf "$WORK"
  fi
}
trap cleanup EXIT

# ── 1. Build (two invocations: `--example` with several -p builds only the example)
echo "build: halterio + remote_smoke"
(cd "$ROOT" && cargo build -q -p halterio)
(cd "$ROOT" && cargo build -q -p halterio-remote --example remote_smoke)
HALTERIO="$TARGET/debug/halterio"
DRIVER="$TARGET/debug/examples/remote_smoke"

# ── 2. A headless engine on its own data dir and ports ─────────────────────────
mkdir -p "$DATA_DIR" "$CWD" "$DEVICE_DIR" "$CONTROLLER_DIR"

# start_engine <data dir> <ipc port> <name> <log>: prints the pid.
start_engine() {
  HALTERIO_DATA_DIR="$1" HALTERIO_IPC_PORT="$2" \
    HALTERIO_CALLBACK_PORT="$(free_port)" HALTERIO_DEVICE_NAME="$3" \
    HALTERIO_EDGE_URL="http://127.0.0.1:9" HALTERIO_WORKOS_CLIENT_ID="" \
    HALTERIO_HARNESS=mock RUST_LOG="${RUST_LOG:-info}" \
    "$HALTERIO" headless >"$4" 2>&1 &
  echo $!
}

# wait_for_ipc <port> <pid>
wait_for_ipc() {
  local waited=0
  until bash -c "exec 3<>/dev/tcp/127.0.0.1/$1" 2>/dev/null; do
    kill -0 "$2" 2>/dev/null || { echo "FAIL: the engine exited" >&2; exit 1; }
    sleep 0.5
    waited=$((waited + 1))
    [[ "$waited" -lt 120 ]] || { echo "FAIL: no IPC on :$1 after 60s" >&2; exit 1; }
  done
}

IPC_PORT="$(free_port)"
ENGINE_PID="$(start_engine "$DATA_DIR" "$IPC_PORT" remote-smoke-host "$LOG")"
wait_for_ipc "$IPC_PORT" "$ENGINE_PID"
echo "engine: pid=$ENGINE_PID ipc=:$IPC_PORT data=$DATA_DIR"

# ── 3. The host: remote access on, loopback only, and a pairing offer ─────────
remote() {
  HALTERIO_DATA_DIR="$DATA_DIR" HALTERIO_IPC_PORT="$IPC_PORT" "$HALTERIO" remote "$@"
}
status="$(remote enable --bind 127.0.0.1 --port "$(free_port)" --json)"
ADDR="$(field "$status" addresses.0)"
echo "PASS: remote access listening on $ADDR"

# open_offer: `remote pair --approve` in the background, until it shows the offer.
open_offer() {
  : >"$PAIR_LOG"
  remote pair --approve --json >"$PAIR_LOG" 2>&1 &
  PAIR_PID=$!
  local waited=0
  until offer="$(pair_event offer)" && [[ -n "$offer" ]]; do
    kill -0 "$PAIR_PID" 2>/dev/null || { echo "FAIL: remote pair exited" >&2; exit 1; }
    sleep 0.2
    waited=$((waited + 1))
    [[ "$waited" -lt 150 ]] || { echo "FAIL: no pairing offer after 30s" >&2; exit 1; }
  done
}
open_offer

# ── 4. The device pairs and drives one run over Direct Link ───────────────────
"$DRIVER" drive "$ADDR" "$(field "$offer" uri)" "$CWD" "$DEVICE_DIR"
wait "$PAIR_PID"
PAIR_PID=""
DEVICE_ID="$(field "$(pair_event paired)" device.id)"
echo "PASS: the host approved $DEVICE_ID"

# ── 5. The host saw it all, then revokes the device ───────────────────────────
audit="$(remote audit "$DEVICE_ID" --json)"
python3 -c '
import json, sys
calls = {(e.get("method"), e.get("outcome")) for e in json.loads(sys.argv[1])["entries"]}
for want in [("QueueCommand", "ok"), ("Mutate", "ok"), ("Mutate", "denied")]:
    if want not in calls:
        sys.exit(f"FAIL: the audit lacks {want}: {sorted(c for c in calls if c[0])}")
' "$audit"
remote revoke "$DEVICE_ID" >/dev/null
"$DRIVER" resume "$ADDR" "$DEVICE_DIR"
echo "PASS: audited and revoked"

# ── 6. Another engine pairs with the host as a controller (RC3) ──────────────
CONTROLLER_IPC="$(free_port)"
CONTROLLER_PID="$(start_engine "$CONTROLLER_DIR" "$CONTROLLER_IPC" remote-smoke-controller "$CONTROLLER_LOG")"
wait_for_ipc "$CONTROLLER_IPC" "$CONTROLLER_PID"
controller() {
  HALTERIO_DATA_DIR="$CONTROLLER_DIR" HALTERIO_IPC_PORT="$CONTROLLER_IPC" "$HALTERIO" remote "$@"
}
open_offer
controller connect "$(field "$offer" uri)" --json >"$CONNECT_LOG"
wait "$PAIR_PID"
PAIR_PID=""
HOST_ID="$(field "$(event_in "$CONNECT_LOG" paired)" host.id)"
echo "PASS: the controller paired with $HOST_ID"
waited=0
until [[ "$(field "$(controller hosts --json)" hosts.0.state)" == "connected" ]]; do
  sleep 0.5
  waited=$((waited + 1))
  [[ "$waited" -lt 30 ]] || { echo "FAIL: the controller never connected" >&2; exit 1; }
done
controller disconnect "$HOST_ID" >/dev/null
[[ "$(field "$(controller hosts --json)" hosts)" == "[]" ]] \
  || { echo "FAIL: the host is still listed after disconnect" >&2; exit 1; }
echo "PASS: the controller connected, then forgot the host"

remote disable >/dev/null
echo "PASS: remote access off"
echo "PASS: remote smoke complete"
STATUS=0
