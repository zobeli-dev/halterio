#!/usr/bin/env bash
# Two-device e2e smoke: real edge (wrangler dev), two headless engines, and the
# halterio-rpc e2e_driver example proving the doc-queued cross-device command path:
#
#   B queues a Run into the chat doc -> nudge -> A (host) executes via the mock
#   harness -> transcript + session status sync A -> edge -> B.
#
# Both engines run as the SAME user (alice@org1) on different devices — halterio's
# one-user-many-devices model; chat/device rooms are claim-on-first-join per user.
#
# Usage: scripts/e2e-smoke.sh
# Env:   HALTERIO_E2E_EDGE_PORT (default 27640), HALTERIO_E2E_KEEP_LOGS=1 to keep logs.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
EDGE_PORT="${HALTERIO_E2E_EDGE_PORT:-27640}"
EDGE_URL="http://localhost:${EDGE_PORT}"
TOKEN="alice@org1"
ORG="org1"
A_PORT=27801
B_PORT=27802
A_DIR=/tmp/e2e-a
B_DIR=/tmp/e2e-b
LOG_DIR="$(mktemp -d /tmp/halterio-e2e-logs.XXXXXX)"

EDGE_PID=""
A_PID=""
B_PID=""
STATUS=1

cleanup() {
  for pid in "$A_PID" "$B_PID"; do
    if [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null; then
      kill "$pid" 2>/dev/null || true
    fi
  done
  # The edge runs in its own process group — kill the whole wrangler group
  # (npx → wrangler → workerd children).
  [[ -n "$EDGE_PID" ]] && kill -- -"$EDGE_PID" 2>/dev/null || true
  sleep 1
  for pid in "$A_PID" "$B_PID"; do
    [[ -n "$pid" ]] && kill -9 "$pid" 2>/dev/null || true
  done
  [[ -n "$EDGE_PID" ]] && kill -9 -- -"$EDGE_PID" 2>/dev/null || true
  rm -rf "$A_DIR" "$B_DIR"
  if [[ "$STATUS" -ne 0 ]]; then
    echo "--- engine A log (tail) ---"; tail -n 40 "$LOG_DIR/engine-a.log" 2>/dev/null || true
    echo "--- engine B log (tail) ---"; tail -n 40 "$LOG_DIR/engine-b.log" 2>/dev/null || true
    echo "--- edge log (tail) ---"; tail -n 40 "$LOG_DIR/edge.log" 2>/dev/null || true
  fi
  if [[ "${HALTERIO_E2E_KEEP_LOGS:-0}" != "1" ]]; then
    rm -rf "$LOG_DIR"
  else
    echo "logs kept in $LOG_DIR"
  fi
}
trap cleanup EXIT

wait_for() { # wait_for <description> <timeout_s> <command...>
  local what="$1" timeout="$2"; shift 2
  local waited=0
  until "$@" >/dev/null 2>&1; do
    sleep 1
    waited=$((waited + 1))
    if [[ "$waited" -ge "$timeout" ]]; then
      echo "FAIL: timed out waiting for $what" >&2
      exit 1
    fi
  done
}

# ── 1. Edge worker (wrangler dev, dev auth: bearer == user@org) ────────────────
if curl -sf -m 3 "$EDGE_URL/health" | grep -q '"auth":"dev"'; then
  echo "edge: reusing healthy dev-mode worker on :$EDGE_PORT"
else
  # The edge's own pinned wrangler, never one npx fetches: on a fresh checkout
  # `npx wrangler` downloaded the latest release, which failed to bundle the
  # worker without its dependencies, and the smoke waited out the 90 s.
  if [[ ! -x "$ROOT/edge/node_modules/.bin/wrangler" ]]; then
    echo "edge: installing its dependencies (npm ci)"
    (cd "$ROOT/edge" && npm ci --no-audit --no-fund >"$LOG_DIR/edge-npm.log" 2>&1) || {
      echo "FAIL: npm ci in edge/ failed" >&2; tail -n 40 "$LOG_DIR/edge-npm.log" >&2; exit 1;
    }
  fi
  echo "edge: starting wrangler dev on :$EDGE_PORT"
  # Monitor mode gives the background job its own process group on both macOS
  # and Linux, without depending on the Linux-only `setsid` utility.
  set -m
  bash -c "cd '$ROOT/edge' && exec ./node_modules/.bin/wrangler dev --port '$EDGE_PORT' --var AUTH_MODE:dev" \
    >"$LOG_DIR/edge.log" 2>&1 &
  EDGE_PID=$!
  set +m
  # Stop at once when wrangler exits instead of waiting out the timeout.
  edge_up() {
    kill -0 "$EDGE_PID" 2>/dev/null || { echo "FAIL: wrangler dev exited" >&2; exit 1; }
    curl -sf -m 3 "$EDGE_URL/health" >/dev/null 2>&1
  }
  waited=0
  until edge_up; do
    sleep 1
    waited=$((waited + 1))
    if [[ "$waited" -ge 90 ]]; then
      echo "FAIL: timed out waiting for edge /health" >&2
      exit 1
    fi
  done
fi

# ── 2. Build the binaries (workspace target is warm in CI/dev) ─────────────────
echo "build: halterio + e2e_driver"
# Two invocations: a single one with `--example` builds ONLY the example
# (the target filter applies across every -p), silently skipping the halterio
# bin — the smoke then dies on "No such file or directory".
(cd "$ROOT" && cargo build -q -p halterio)
(cd "$ROOT" && cargo build -q -p halterio-rpc --example e2e_driver)
HALTERIO="$ROOT/target/debug/halterio"
DRIVER="$ROOT/target/debug/examples/e2e_driver"

# ── 3. Two headless engines, one user, two devices ─────────────────────────────
rm -rf "$A_DIR" "$B_DIR"
mkdir -p "$A_DIR" "$B_DIR"

start_engine() { # start_engine <data_dir> <ipc_port> <name> <log>
  HALTERIO_DATA_DIR="$1" HALTERIO_IPC_PORT="$2" HALTERIO_DEVICE_NAME="$3" \
    HALTERIO_EDGE_URL="$EDGE_URL" HALTERIO_EDGE_TOKEN="$TOKEN" HALTERIO_ORG_ID="$ORG" \
    HALTERIO_HARNESS=mock RUST_LOG=info \
    "$HALTERIO" headless >"$4" 2>&1 &
}

start_engine "$A_DIR" "$A_PORT" "e2e-device-a" "$LOG_DIR/engine-a.log"; A_PID=$!
start_engine "$B_DIR" "$B_PORT" "e2e-device-b" "$LOG_DIR/engine-b.log"; B_PID=$!

wait_for "engine A ipc :$A_PORT" 60 bash -c "exec 3<>/dev/tcp/127.0.0.1/$A_PORT"
wait_for "engine B ipc :$B_PORT" 60 bash -c "exec 3<>/dev/tcp/127.0.0.1/$B_PORT"
echo "engines: A pid=$A_PID ipc=:$A_PORT  B pid=$B_PID ipc=:$B_PORT"

# ── 4. Drive the cross-device flow through both IPCs ───────────────────────────
"$DRIVER" "$A_PORT" "$B_PORT" "$A_DIR" "$B_DIR"
STATUS=$?
exit "$STATUS"
