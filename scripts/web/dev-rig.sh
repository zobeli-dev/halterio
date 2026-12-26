#!/usr/bin/env bash
# Local end-to-end rig for the web app (app.halterio.com): the edge in dev
# auth (wrangler dev, AUTH_MODE=dev) plus one or two headless engines signed in
# to it as the same dev user, on the mock harness, each hosting a scratch git
# project as a space.
#
# Nothing here touches ~/.halterio, the running Halterio apps or the default
# ports (28654 IPC, 28655 Direct Link, 27640 edge, 27641 callback): every
# engine gets its own HOME, data dir and ports under the rig directory.
#
# Usage: scripts/web/dev-rig.sh start|stop|status|restart|env|logs
#        scripts/web/dev-rig.sh stop-engine <a|b> | stop-edge  stop one piece (`start` brings it back)
#        scripts/web/dev-rig.sh cli <a|b> <halterio args...>   one-shot CLI call
#        scripts/web/dev-rig.sh offer <a|b>                    Direct Link pairing offer
#
# Env (all optional):
#   HALTERIO_RIG_DIR      state root (default: ${TMPDIR:-/tmp}/halterio-web-rig)
#   HALTERIO_RIG_BIN      the `halterio` CLI binary (default: first existing of
#                         target/release/halterio, target/debug/halterio)
#   HALTERIO_RIG_ENGINES  1 or 2 (default 2)
#   HALTERIO_RIG_EDGE_PORT (27740), HALTERIO_RIG_INSPECTOR_PORT (27741)
#   HALTERIO_RIG_IPC_BASE (27751: engine a = base, b = base + 1)
#   HALTERIO_RIG_CALLBACK_BASE (27761), HALTERIO_RIG_LINK_BASE (27771)
#   HALTERIO_RIG_USER (rig-user), HALTERIO_RIG_ORG (rig-org)
#   HALTERIO_RIG_APP_PORT (5190, or 5190 + the edge port's offset from 27740 when
#                         HALTERIO_RIG_EDGE_PORT is set: 27800 -> 5250): where you serve
#                         the app server against this rig; `env` prints it as
#                         HALTERIO_RIG_APP_URL for rig-proof.ts
#   HALTERIO_RIG_DIRECT_LINK=1  also turn Direct Link on (loopback) per engine
#   HALTERIO_RIG_FRESH=1        `start` wipes the rig directory first (keeps bin/)
#   HALTERIO_MOCK_*             passed to the engines (mock harness knobs)
#
# scripts/web/rig.local.env, when present, is sourced first: a machine-local
# file (do not commit it) that sets the variables above, usually
# HALTERIO_RIG_DIR and HALTERIO_RIG_BIN.

set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
# shellcheck disable=SC1091
[[ -f "$HERE/rig.local.env" ]] && source "$HERE/rig.local.env"

RIG="${HALTERIO_RIG_DIR:-${TMPDIR:-/tmp}/halterio-web-rig}"
RIG="${RIG%/}"
# The physical path: engines report real paths (/tmp is /private/tmp on macOS, and so is
# $TMPDIR under /var), and `reap_port` matches a process's working directory against it.
mkdir -p "$RIG"
RIG="$(cd "$RIG" && pwd -P)"
ENGINES="${HALTERIO_RIG_ENGINES:-2}"
EDGE_PORT="${HALTERIO_RIG_EDGE_PORT:-27740}"
INSPECTOR_PORT="${HALTERIO_RIG_INSPECTOR_PORT:-27741}"
IPC_BASE="${HALTERIO_RIG_IPC_BASE:-27751}"
CALLBACK_BASE="${HALTERIO_RIG_CALLBACK_BASE:-27761}"
LINK_BASE="${HALTERIO_RIG_LINK_BASE:-27771}"
# A private rig (its own edge port) never defaults to the default rig's app port.
APP_PORT="${HALTERIO_RIG_APP_PORT:-$((5190 + EDGE_PORT - 27740))}"
RIG_USER="${HALTERIO_RIG_USER:-rig-user}"
RIG_ORG="${HALTERIO_RIG_ORG:-rig-org}"
EDGE_URL="http://127.0.0.1:${EDGE_PORT}"
TOKEN="${RIG_USER}@${RIG_ORG}"
RUN="$RIG/run"
LOGS="$RIG/logs"
NAMES=(a b)

say() { printf '%s\n' "$*"; }
die() { printf 'dev-rig: %s\n' "$*" >&2; exit 1; }

[[ "$ENGINES" == 1 || "$ENGINES" == 2 ]] || die "HALTERIO_RIG_ENGINES must be 1 or 2"
(( APP_PORT >= 1024 && APP_PORT <= 65535 )) || die "app port $APP_PORT is out of range; set HALTERIO_RIG_APP_PORT"

resolve_bin() {
  if [[ -n "${HALTERIO_RIG_BIN:-}" ]]; then
    [[ -x "$HALTERIO_RIG_BIN" ]] || die "HALTERIO_RIG_BIN is not executable: $HALTERIO_RIG_BIN"
    printf '%s' "$HALTERIO_RIG_BIN"
    return
  fi
  local candidate
  for candidate in "$RIG/bin/halterio" "$ROOT/target/release/halterio" "$ROOT/target/debug/halterio"; do
    if [[ -x "$candidate" ]]; then printf '%s' "$candidate"; return; fi
  done
  die "no halterio binary; set HALTERIO_RIG_BIN or run: cargo build -p halterio"
}

port_open() { (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; }
port_pid() { { lsof -nP -t -iTCP:"$1" -sTCP:LISTEN 2>/dev/null || true; } | head -n 1; }
alive() { [[ -n "${1:-}" ]] && kill -0 "$1" 2>/dev/null; }
pid_of() { [[ -f "$RUN/$1.pid" ]] && cat "$RUN/$1.pid" || true; }

ipc_port() { echo $((IPC_BASE + $1)); }
callback_port() { echo $((CALLBACK_BASE + $1)); }
link_port() { echo $((LINK_BASE + $1)); }
engine_dir() { echo "$RIG/engine-$1"; }

# The exact environment of one rig engine and of every CLI call against it.
# HOME is the rig's: `~/.halterio/{scratch,worktrees}` and every agent
# credential path resolve inside the rig, never in the user's home.
engine_env() { # engine_env <index>
  local name="${NAMES[$1]}" dir
  dir="$(engine_dir "$name")"
  printf '%s\n' \
    "HOME=$dir/home" \
    "HALTERIO_DATA_DIR=$dir/data" \
    "HALTERIO_IPC_PORT=$(ipc_port "$1")" \
    "HALTERIO_CALLBACK_PORT=$(callback_port "$1")" \
    "HALTERIO_DEVICE_NAME=rig-$name" \
    "HALTERIO_EDGE_URL=$EDGE_URL" \
    "HALTERIO_EDGE_TOKEN=$TOKEN" \
    "HALTERIO_WORKOS_CLIENT_ID=" \
    "HALTERIO_ORG_ID=$RIG_ORG" \
    "HALTERIO_HARNESS=mock" \
    "HALTERIO_WORKTREES_DIR=$dir/worktrees" \
    "HALTERIO_NO_LOGIN_SHELL=1" \
    "HALTERIO_DISABLE_NOTIFICATIONS=1" \
    "HALTERIO_DISABLE_SOUND=1" \
    "HALTERIO_AUTO_UPDATE=0" \
    "RUST_LOG=${RUST_LOG:-info,loro_internal=warn,loro=warn}"
}

# `env -u` arguments that drop every HALTERIO_* variable the caller's shell
# carries (a stray HALTERIO_USER_ID or HALTERIO_DATA_DIR would break the
# isolation), appended to the array named by $1. HALTERIO_MOCK_* passes through
# on purpose: `HALTERIO_MOCK_DELAY_MS=40 HALTERIO_MOCK_CHARS=24 dev-rig.sh
# restart` paces the mock harness (crates/harness/src/mock.rs).
scrub_args() {
  local name
  while IFS= read -r name; do
    [[ "$name" == HALTERIO_RIG_* || "$name" == HALTERIO_MOCK_* || -z "$name" ]] && continue
    eval "$1+=(-u \"\$name\")"
  done < <(env | sed -n 's/^\(HALTERIO_[A-Za-z0-9_]*\)=.*/\1/p')
}

# Run the halterio CLI against rig engine <index>: engine_cli 0 remote status
engine_cli() {
  local index="$1"; shift
  local vars=()
  scrub_args vars
  while IFS= read -r line; do vars+=("$line"); done < <(engine_env "$index")
  env "${vars[@]}" "$BIN" "$@"
}

wait_until() { # wait_until <what> <seconds> <pid-or-empty> <command...>
  local what="$1" limit="$2" pid="$3"; shift 3
  local waited=0
  until "$@" >/dev/null 2>&1; do
    if [[ -n "$pid" ]] && ! alive "$pid"; then die "$what: the process exited (see $LOGS)"; fi
    sleep 0.25
    waited=$((waited + 1))
    [[ "$waited" -lt $((limit * 4)) ]] || die "timed out after ${limit}s waiting for $what (see $LOGS)"
  done
}

edge_healthy() { curl -sf -m 2 "$EDGE_URL/health" | grep -q '"auth":"dev"'; }

start_edge() {
  if alive "$(pid_of edge)" && edge_healthy; then
    say "edge: already up on $EDGE_URL (pid $(pid_of edge))"
    return
  fi
  local holder
  holder="$(port_pid "$EDGE_PORT")"
  [[ -z "$holder" ]] || die "port $EDGE_PORT is held by pid $holder, which this rig did not start"
  [[ -d "$ROOT/edge/node_modules/wrangler" ]] || die "edge deps missing; run: (cd $ROOT/edge && npm ci)"
  say "edge: starting wrangler dev on $EDGE_URL"
  # Monitor mode gives the job its own process group (pgid == pid), so `stop`
  # can signal npx → wrangler → workerd together. --persist-to keeps Durable
  # Object and R2 state out of edge/.wrangler/state, which a developer's own
  # `npm run dev` uses.
  set -m
  (
    cd "$ROOT/edge"
    WRANGLER_SEND_METRICS=false WRANGLER_LOG_PATH="$LOGS/wrangler" CI=1 FORCE_COLOR=0 \
      exec npx wrangler dev \
        --ip 127.0.0.1 --port "$EDGE_PORT" --inspector-port "$INSPECTOR_PORT" \
        --persist-to "$RIG/edge-state" \
        --var AUTH_MODE:dev \
        --show-interactive-dev-session=false
  ) >>"$LOGS/edge.log" 2>&1 </dev/null &
  local pid=$!
  set +m
  echo "$pid" >"$RUN/edge.pid"
  wait_until "edge /health" 90 "$pid" edge_healthy
  say "edge: up (pid $pid)"
}

make_project() { # make_project <dir> <name>
  [[ -d "$1/.git" ]] && return
  mkdir -p "$1"
  git -C "$1" init -q -b main
  git -C "$1" config user.name "Rig"
  git -C "$1" config user.email "rig@example.invalid"
  git -C "$1" config commit.gpgsign false
  printf '# %s\n\nScratch project for the Halterio web rig.\n' "$2" >"$1/README.md"
  printf 'export const hello = () => "hello";\n' >"$1/index.ts"
  git -C "$1" add -A
  git -C "$1" commit -q -m "Initial commit"
}

start_engine() { # start_engine <index>
  local index="$1" name="${NAMES[$1]}" dir port pid holder
  dir="$(engine_dir "$name")"
  port="$(ipc_port "$index")"
  pid="$(pid_of "engine-$name")"
  if alive "$pid" && port_open "$port"; then
    say "engine $name: already up (pid $pid, ipc :$port)"
    return
  fi
  holder="$(port_pid "$port")"
  [[ -z "$holder" ]] || die "port $port is held by pid $holder, which this rig did not start"
  mkdir -p "$dir/home" "$dir/data" "$dir/worktrees"
  make_project "$dir/project" "rig-$name"
  local vars=()
  scrub_args vars
  while IFS= read -r line; do vars+=("$line"); done < <(engine_env "$index")
  (
    cd "$dir"
    exec env "${vars[@]}" "$BIN" headless
  ) >>"$LOGS/engine-$name.log" 2>&1 </dev/null &
  pid=$!
  echo "$pid" >"$RUN/engine-$name.pid"
  wait_until "engine $name ipc :$port" 60 "$pid" port_open "$port"
  say "engine $name: up (pid $pid, ipc :$port, data $dir/data)"
}

write_manifest() {
  local file="$RIG/rig.json" index name comma=""
  {
    printf '{\n  "rigDir": "%s",\n  "edgeUrl": "%s",\n  "edgeWsUrl": "ws://127.0.0.1:%s",\n' "$RIG" "$EDGE_URL" "$EDGE_PORT"
    printf '  "token": "%s",\n  "userId": "%s",\n  "orgId": "%s",\n  "bin": "%s",\n  "engines": [\n' "$TOKEN" "$RIG_USER" "$RIG_ORG" "$BIN"
    for ((index = 0; index < ENGINES; index++)); do
      name="${NAMES[$index]}"
      printf '%s    {"name": "rig-%s", "ipcPort": %s, "linkPort": %s, "dataDir": "%s/data", "home": "%s/home", "project": "%s/project", "deviceId": "%s"}' \
        "$comma" "$name" "$(ipc_port "$index")" "$(link_port "$index")" "$(engine_dir "$name")" "$(engine_dir "$name")" \
        "$(engine_dir "$name")" "$(cat "$(engine_dir "$name")/data/device-id" 2>/dev/null || true)"
      comma=$',\n'
    done
    printf '\n  ]\n}\n'
  } >"$file"
}

cmd_start() {
  BIN="$(resolve_bin)"
  if [[ "${HALTERIO_RIG_FRESH:-0}" == 1 ]]; then
    cmd_stop
    local entry
    for entry in "$RIG"/* "$RIG"/.[!.]*; do
      [[ -e "$entry" && "$entry" != "$RIG/bin" ]] && rm -rf "$entry"
    done
  fi
  mkdir -p "$RUN" "$LOGS"
  local started=$SECONDS index
  start_edge
  for ((index = 0; index < ENGINES; index++)); do start_engine "$index"; done
  write_manifest
  # Wait for readiness, register each scratch project as a space on its own
  # engine, and record the ids (idempotent).
  node "$HERE/rig-seed.mjs" "$RIG/rig.json"
  if [[ "${HALTERIO_RIG_DIRECT_LINK:-0}" == 1 ]]; then
    for ((index = 0; index < ENGINES; index++)); do
      enable_link "$index"
      say "engine ${NAMES[$index]}: Direct Link on 127.0.0.1:$(link_port "$index")"
    done
  fi
  say "rig: up in $((SECONDS - started))s; manifest $RIG/rig.json"
}

# Turn Direct Link on for engine <index> (loopback only) and record its status.
enable_link() {
  local name="${NAMES[$1]}"
  engine_cli "$1" remote enable --bind 127.0.0.1 --port "$(link_port "$1")" --json >"$RUN/remote-$name.json"
}

# dev-rig.sh offer <a|b> [remote pair args]: a fresh pairing offer for a Direct
# Link (Noise) client. `halterio remote pair --approve --json` stays running in
# the background (it approves the first device that pairs with the link, then
# exits; `stop` ends it) and its events go to logs/pair-<name>.jsonl. Prints
# the `offer` event: {uri, code, expiresAt, hostFingerprint, addresses}.
cmd_offer() {
  local index="$1" name="${NAMES[$1]}" pid log waited=0; shift
  alive "$(pid_of "engine-$name")" || die "engine $name is not running"
  enable_link "$index"
  pid="$(pid_of "pair-$name")"
  stop_target "pair $name" "$pid" "$pid" >/dev/null
  log="$LOGS/pair-$name.jsonl"
  : >"$log"
  local vars=()
  scrub_args vars
  while IFS= read -r line; do vars+=("$line"); done < <(engine_env "$index")
  env "${vars[@]}" "$BIN" remote pair --approve --json "$@" >>"$log" 2>&1 </dev/null &
  pid=$!
  echo "$pid" >"$RUN/pair-$name.pid"
  until grep -q '"event":"offer"' "$log"; do
    alive "$pid" || die "remote pair exited: $(cat "$log")"
    sleep 0.1
    waited=$((waited + 1))
    [[ "$waited" -lt 300 ]] || die "no pairing offer after 30s (see $log)"
  done
  grep -m 1 '"event":"offer"' "$log"
}

# TERM, wait up to ~10 s, then KILL. <target> is a pid, or -pgid for a group.
stop_target() { # stop_target <label> <pid> <signal-target>
  local label="$1" pid="$2" target="$3" waited=0
  if ! alive "$pid"; then return; fi
  kill -TERM -- "$target" 2>/dev/null || kill -TERM "$pid" 2>/dev/null || true
  while alive "$pid" && [[ "$waited" -lt 40 ]]; do sleep 0.25; waited=$((waited + 1)); done
  if alive "$pid"; then
    kill -KILL -- "$target" 2>/dev/null || kill -KILL "$pid" 2>/dev/null || true
    say "$label: killed (pid $pid ignored SIGTERM)"
  else
    say "$label: stopped (pid $pid)"
  fi
}

# A leftover listener on a rig port whose pid file is gone: stop it only when
# it is provably the rig's (its working directory or arguments name the rig).
reap_port() { # reap_port <label> <port>
  local pid cwd args
  pid="$(port_pid "$2")"
  [[ -n "$pid" ]] || return 0
  cwd="$(lsof -a -p "$pid" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p' | head -n 1)"
  args="$(ps -o command= -p "$pid" 2>/dev/null || true)"
  if [[ "$cwd" == "$RIG"/* || "$args" == *"$RIG"* || ( "$1" == edge && "$cwd" == "$ROOT/edge"* ) ]]; then
    stop_target "$1 (orphan on :$2)" "$pid" "$pid"
  else
    say "$1: port $2 is held by pid $pid, not started by this rig; left alone"
    return 1
  fi
}

cmd_stop() {
  local index name pid status=0
  for ((index = 1; index >= 0; index--)); do
    name="${NAMES[$index]}"
    pid="$(pid_of "pair-$name")"
    stop_target "pair $name" "$pid" "$pid"
    rm -f "$RUN/pair-$name.pid"
    pid="$(pid_of "engine-$name")"
    stop_target "engine $name" "$pid" "$pid"
    rm -f "$RUN/engine-$name.pid"
    reap_port "engine $name" "$(ipc_port "$index")" || status=1
  done
  pid="$(pid_of edge)"
  stop_target "edge" "$pid" "-$pid"
  # workerd can outlive a killed wrangler; it is in the same process group.
  if [[ -n "$pid" ]]; then kill -KILL -- "-$pid" 2>/dev/null || true; fi
  rm -f "$RUN/edge.pid"
  local waited=0
  while [[ -n "$(port_pid "$EDGE_PORT")" && "$waited" -lt 12 ]]; do sleep 0.25; waited=$((waited + 1)); done
  reap_port edge "$EDGE_PORT" || status=1
  [[ "$status" == 0 ]] && say "rig: stopped"
  return "$status"
}

# Stop one piece and leave the rest running: for tests of "the host went offline" and
# "the edge restarted". `start` afterwards brings back only what is down.
cmd_stop_engine() { # cmd_stop_engine <index>
  local name="${NAMES[$1]}" pid
  pid="$(pid_of "pair-$name")"
  stop_target "pair $name" "$pid" "$pid"
  rm -f "$RUN/pair-$name.pid"
  pid="$(pid_of "engine-$name")"
  stop_target "engine $name" "$pid" "$pid"
  rm -f "$RUN/engine-$name.pid"
  reap_port "engine $name" "$(ipc_port "$1")"
}

cmd_stop_edge() {
  local pid waited=0
  pid="$(pid_of edge)"
  stop_target "edge" "$pid" "-$pid"
  if [[ -n "$pid" ]]; then kill -KILL -- "-$pid" 2>/dev/null || true; fi
  rm -f "$RUN/edge.pid"
  while [[ -n "$(port_pid "$EDGE_PORT")" && "$waited" -lt 12 ]]; do sleep 0.25; waited=$((waited + 1)); done
  reap_port edge "$EDGE_PORT"
}

cmd_status() {
  local index name pid port up=0 want=$((ENGINES + 1))
  pid="$(pid_of edge)"
  if alive "$pid" && edge_healthy; then
    say "edge      up    pid $pid  $EDGE_URL  $(curl -s -m 2 "$EDGE_URL/health")"
    up=$((up + 1))
  else
    say "edge      down  $EDGE_URL"
  fi
  for ((index = 0; index < ENGINES; index++)); do
    name="${NAMES[$index]}"; pid="$(pid_of "engine-$name")"; port="$(ipc_port "$index")"
    if alive "$pid" && port_open "$port"; then
      say "engine $name  up    pid $pid  ipc :$port  device $(cat "$(engine_dir "$name")/data/device-id" 2>/dev/null || echo '?')"
      up=$((up + 1))
    else
      say "engine $name  down  ipc :$port"
    fi
  done
  say "rig dir   $RIG"
  say "bearer    $TOKEN   (org $RIG_ORG, user $RIG_USER)"
  [[ "$up" == "$want" ]]
}

cmd_env() {
  say "export HALTERIO_RIG_DIR='$RIG'"
  say "export HALTERIO_RIG_MANIFEST='$RIG/rig.json'"
  say "export HALTERIO_RIG_EDGE_URL='$EDGE_URL'"
  say "export HALTERIO_RIG_TOKEN='$TOKEN'"
  say "export HALTERIO_RIG_ORG='$RIG_ORG'"
  say "export HALTERIO_RIG_APP_URL='http://localhost:$APP_PORT'"
}

case "${1:-}" in
  start) cmd_start ;;
  stop) cmd_stop ;;
  restart) cmd_stop || true; cmd_start ;;
  stop-engine)
    [[ "${2:-}" == a || "${2:-}" == b ]] || die "usage: dev-rig.sh stop-engine <a|b>"
    index=0; [[ "$2" == b ]] && index=1
    cmd_stop_engine "$index"
    ;;
  stop-edge) cmd_stop_edge ;;
  status) cmd_status ;;
  env) cmd_env ;;
  logs) tail -n "${2:-40}" "$LOGS"/*.log ;;
  cli) # dev-rig.sh cli <a|b> <halterio args...>, e.g. `cli a remote status --json`
    BIN="$(resolve_bin)"
    [[ "${2:-}" == a || "${2:-}" == b ]] || die "usage: dev-rig.sh cli <a|b> <halterio args...>"
    index=0; [[ "$2" == b ]] && index=1
    shift 2
    [[ "${1:-}" != headless && "${1:-}" != engine && $# -gt 0 ]] || die "cli runs one-shot subcommands only"
    engine_cli "$index" "$@"
    ;;
  offer)
    BIN="$(resolve_bin)"
    [[ "${2:-}" == a || "${2:-}" == b ]] || die "usage: dev-rig.sh offer <a|b> [remote pair args]"
    index=0; [[ "$2" == b ]] && index=1
    shift 2
    cmd_offer "$index" "$@"
    ;;
  *) die "usage: dev-rig.sh start|stop|restart|status|env|logs [lines]|stop-engine <a|b>|stop-edge|cli <a|b> <args...>|offer <a|b>" ;;
esac
