#!/usr/bin/env bash
# Cloud computer POC (docs/design/cloud-computer.md): one persistent Boat
# machine that runs this checkout's Halterio engine and pairs with your
# computer over Direct Link, so it shows up as one more device. You sign in to
# Claude Code (or Codex) on it from Settings → Providers like any other device:
# the CLI's own sign-in runs on the machine and no token leaves it.
#
#   scripts/cloud-computer.sh up        create + install + pair, in one go
#   scripts/cloud-computer.sh create    a new machine (default 4 vCPU / 8 GB)
#   scripts/cloud-computer.sh install   build this checkout on the machine and start the engine
#   scripts/cloud-computer.sh pair      pair the running Halterio on this computer with it
#   scripts/cloud-computer.sh status    machine state, URL, engine and Direct Link status
#   scripts/cloud-computer.sh exec CMD  run a shell command on the machine (as `user`)
#   scripts/cloud-computer.sh stop | resume | delete
#
# Env:
#   BOAT_API_KEY         required (boat_…); or BOAT_API_KEY_FILE pointing at it
#   BOAT_TYPE            machine size for `create` (default `default`)
#   CLOUD_COMPUTER_DIR   where the machine id is kept (default ~/.halterio-cloud-computer)
#   HALTERIO_BIN         the local `halterio` CLI that pairs (default: on PATH, then
#                        target/debug/halterio). HALTERIO_DATA_DIR / HALTERIO_IPC_PORT
#                        pass through, to pair an isolated engine instead of the app's.
#
# The machine never auto-stops: `stop` it when you're done, `resume` brings
# the engine back (systemd starts it, and Boat re-hosts the port). Direct Link
# rides Boat's public HTTPS URL (wss://…on.boat.dev); Noise encrypts end to end
# and only paired keys get a session, so the URL itself grants nothing.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
API="${BOAT_API_BASE:-https://boat.dev/api/v1}"
DIR="${CLOUD_COMPUTER_DIR:-$HOME/.halterio-cloud-computer}"
STATE="$DIR/machine.json"
PORT=28655
mkdir -p "$DIR"
chmod 700 "$DIR"

if [[ -z "${BOAT_API_KEY:-}" && -n "${BOAT_API_KEY_FILE:-}" ]]; then
  BOAT_API_KEY="$(tr -d '[:space:]' < "$BOAT_API_KEY_FILE")"
fi
for tool in curl jq git tar; do
  command -v "$tool" >/dev/null || { echo "needs $tool" >&2; exit 1; }
done

die() { echo "cloud-computer: $*" >&2; exit 1; }
log() { echo "· $*" >&2; }

boat() { # boat METHOD PATH [JSON]
  [[ -n "${BOAT_API_KEY:-}" ]] || die "set BOAT_API_KEY (or BOAT_API_KEY_FILE)"
  local method="$1" path="$2" body="${3:-}" out code
  out="$(mktemp)"
  if [[ -n "$body" ]]; then
    code="$(curl -sS -o "$out" -w '%{http_code}' -X "$method" "$API$path" \
      -H "authorization: Bearer $BOAT_API_KEY" -H 'content-type: application/json' \
      --data "$body")"
  else
    code="$(curl -sS -o "$out" -w '%{http_code}' -X "$method" "$API$path" \
      -H "authorization: Bearer $BOAT_API_KEY")"
  fi
  if [[ "$code" != 2* ]]; then
    echo "Boat $method $path → HTTP $code: $(head -c 600 "$out")" >&2
    rm -f "$out"
    return 1
  fi
  cat "$out"
  rm -f "$out"
}

machine_id() {
  [[ -f "$STATE" ]] || die "no machine yet; run: $0 create"
  jq -r .id "$STATE"
}

link_address() { jq -r .address "$STATE"; }

# Run a command on the machine and print its stdout; fails with its stderr.
# Commands longer than 600 s go through `detached` (see install).
remote() {
  local id reply
  id="$(machine_id)"
  reply="$(boat POST "/sandboxes/$id/commands" \
    "$(jq -nc --arg c "export PATH=\"\$HOME/.local/bin:\$HOME/.cargo/bin:\$PATH\"; $1" \
      --argjson t "${2:-120}" '{command: $c, timeoutSeconds: $t}')")" || return 1
  printf '%s' "$(jq -r .stdout <<<"$reply")"
  if [[ "$(jq -r .exitCode <<<"$reply")" != 0 ]]; then
    jq -r .stderr <<<"$reply" >&2
    return 1
  fi
}

wait_ready() {
  local id state
  id="$(machine_id)"
  for _ in $(seq 1 120); do
    state="$(boat GET "/sandboxes/$id" | jq -r .sandbox.state)"
    case "$state" in
      ready | idle | running) return 0 ;;
      error | cancelled) die "machine $id is in state $state" ;;
    esac
    sleep 5
  done
  die "machine $id isn't ready after 10 minutes (state $state)"
}

cmd_create() {
  [[ ! -f "$STATE" ]] || die "a machine exists already ($(machine_id)); delete it first or set CLOUD_COMPUTER_DIR"
  local type="${BOAT_TYPE:-default}" reply id url
  log "creating a $type machine"
  # noEnv: nothing of the Boat account (its environments, AI credentials)
  # reaches the machine. The Direct Link port is hosted at create: public
  # (Noise is the gate, not Boat's URL token) and relayed to the engine's
  # loopback listener, so no raw port is opened on the machine's IP.
  local body
  body() {
    jq -nc --arg t "$type" --argjson p "$PORT" --argjson ttl "$1" '{
      type: $t, name: "Halterio Cloud computer", ttlSeconds: $ttl, noEnv: true,
      labels: {app: "halterio", role: "cloud-computer"},
      hostedPorts: [{port: $p, public: true, localhost: true, title: "Halterio Direct Link"}]
    }'
  }
  # Never auto-stop, except on a Boat trial, which requires an auto-stop of at
  # most 2 h: then the machine stops after 2 h and `resume` brings it back.
  if ! reply="$(boat POST /sandboxes "$(body "${BOAT_TTL_SECONDS:-null}")" 2> "$DIR/create.err")"; then
    if grep -q trial_auto_stop_required "$DIR/create.err"; then
      log "Boat trial: the machine auto-stops after 2 hours"
      reply="$(boat POST /sandboxes "$(body 7200)")"
    else
      cat "$DIR/create.err" >&2
      rm -f "$DIR/create.err"
      exit 1
    fi
  fi
  rm -f "$DIR/create.err"
  id="$(jq -r .sandbox.id <<<"$reply")"
  url="$(jq -r --argjson p "$PORT" '[.hostedPorts[]? | select(.port == $p) | .url][0] // empty' <<<"$reply")"
  [[ -n "$id" && "$id" != null ]] || die "Boat answered without a sandbox id: $reply"
  if [[ -z "$url" ]]; then
    url="$(boat POST "/sandboxes/$id/host" \
      "$(jq -nc --argjson p "$PORT" '{port: $p, public: true, localhost: true}')" | jq -r .url)"
  fi
  url="${url%%\?*}"
  jq -n --arg id "$id" --arg url "$url" --arg type "$type" \
    '{id: $id, url: $url, address: ($url | sub("^https://"; "wss://")), type: $type}' > "$STATE"
  log "machine $id, Direct Link at ${url/https:/wss:}"
  wait_ready
  log "ready"
}

# The source the machine builds: this checkout's tracked and untracked files
# (not ignored ones).
bundle_source() { "$ROOT/scripts/base-image/bundle-source.sh" "$ROOT" "$1"; }

upload() { # upload LOCAL REMOTE_PATH
  local id url
  id="$(machine_id)"
  url="$(boat POST "/sandboxes/$id/files/upload-url" "$(jq -nc --arg p "$2" '{path: $p}')" | jq -r .url)"
  curl -sS --fail -X PUT --upload-file "$1" "$url" > /dev/null
}

# Runs on the machine as `user` (passwordless sudo), from a detached command.
read -r -d '' MACHINE_INSTALL <<'SH' || true
set -euo pipefail
exec > >(tee -a "$HOME/halterio-install.log") 2>&1
echo "== $(date -u +%FT%TZ) install start"
export DEBIAN_FRONTEND=noninteractive
sudo apt-get update -qq
# The release workflow's gpui system deps (.github/workflows/release.yml),
# plus git/gh for agents.
sudo apt-get install -y -qq build-essential curl git ca-certificates pkg-config cmake clang \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev libxcb1-dev libx11-xcb-dev \
  libfontconfig1-dev libfreetype-dev libasound2-dev libvulkan-dev \
  libwebkit2gtk-4.1-dev libjson-glib-dev libssl-dev gh jq > /dev/null
if ! command -v cargo > /dev/null && [[ ! -x "$HOME/.cargo/bin/cargo" ]]; then
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
fi
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
# A preinstalled toolchain (Boat's image has one) can be older than the
# workspace needs.
rustup update stable --no-self-update > /dev/null
rm -rf "$HOME/halterio-src"
mkdir -p "$HOME/halterio-src" "$HOME/.local/bin"
tar -xzf /tmp/halterio-src.tar.gz -C "$HOME/halterio-src"
cd "$HOME/halterio-src"
echo "== $(date -u +%FT%TZ) cargo build"
# A dev-speed release: no LTO (the release profile's fat LTO takes far longer).
LUAU_CXXFLAGS="-include limits" CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo build --release -p halterio
install -m 755 target/release/halterio target/release/halterio-engine "$HOME/.local/bin/"
if ! command -v claude > /dev/null; then
  echo "== $(date -u +%FT%TZ) installing Claude Code"
  curl -fsSL https://claude.ai/install.sh | bash
fi
# A system unit run as `user`: starts at every resume, with no login session
# (a systemd --user unit would need lingering and a runtime dir).
sudo tee /etc/systemd/system/halterio.service > /dev/null <<UNIT
[Unit]
Description=Halterio engine (Cloud computer)
After=network-online.target
Wants=network-online.target

[Service]
User=$(id -un)
WorkingDirectory=$HOME
Environment=HOME=$HOME
Environment=PATH=$HOME/.local/bin:$HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin
Environment="HALTERIO_DEVICE_NAME=Cloud computer"
Environment=RUST_LOG=info
ExecStart=$HOME/.local/bin/halterio headless
Restart=always
RestartSec=3

[Install]
WantedBy=multi-user.target
UNIT
sudo systemctl daemon-reload
sudo systemctl enable halterio > /dev/null 2>&1
sudo systemctl restart halterio
# Until its IPC port answers (`halterio status` exits 0 either way).
for _ in $(seq 1 120); do
  (exec 3<> /dev/tcp/127.0.0.1/28654) 2> /dev/null && break
  sleep 1
done
# Loopback only: Boat's HTTPS URL relays to it.
halterio remote enable --bind 127.0.0.1 --port 28655
echo "== $(date -u +%FT%TZ) install done"
SH

cmd_install() {
  local id bundle reply pid
  id="$(machine_id)"
  wait_ready
  bundle="$(mktemp -t halterio-src).tar.gz"
  bundle_source "$bundle"
  log "uploading"
  upload "$bundle" /tmp/halterio-src.tar.gz
  rm -f "$bundle"
  printf '%s\n' "$MACHINE_INSTALL" > "$DIR/install.sh"
  upload "$DIR/install.sh" /tmp/halterio-install.sh
  rm -f "$DIR/install.sh"
  log "building on the machine (a first build takes 15–30 minutes; log: ~/halterio-install.log there)"
  reply="$(boat POST "/sandboxes/$id/commands" \
    '{"command":"rm -f ~/halterio-install.log; bash /tmp/halterio-install.sh","detached":true}')"
  pid="$(jq -r .processId <<<"$reply")"
  local last=""
  while :; do
    sleep 20
    local status
    status="$(boat GET "/sandboxes/$id/commands/$pid" 2>/dev/null || true)"
    local line
    line="$(remote 'tail -n 1 ~/halterio-install.log 2>/dev/null' 30 2>/dev/null || true)"
    if [[ -n "$line" && "$line" != "$last" ]]; then
      echo "  $line" | cut -c1-160 >&2
      last="$line"
    fi
    if grep -q "install done" <<<"$line"; then
      break
    fi
    if [[ -n "$status" ]] && [[ "$(jq -r '.running' <<<"$status")" == false ]]; then
      remote 'tail -n 40 ~/halterio-install.log' 30 >&2 || true
      die "the install stopped before it finished (log above)"
    fi
  done
  log "engine running; $(remote 'halterio remote status 2>&1 | head -n 3' 30 | tr '\n' ' ')"
}

halterio_cli() {
  if [[ -n "${HALTERIO_BIN:-}" ]]; then
    "$HALTERIO_BIN" "$@"
  elif command -v halterio > /dev/null; then
    halterio "$@"
  elif [[ -x "$ROOT/target/debug/halterio" ]]; then
    "$ROOT/target/debug/halterio" "$@"
  else
    die "no local halterio CLI; set HALTERIO_BIN"
  fi
}

cmd_pair() {
  local id offer link
  id="$(machine_id)"
  wait_ready
  log "starting a pairing offer on the machine"
  # Every scope: this is the person's own machine, and signing in to Claude
  # (admin) and terminals are the point of it.
  # Anchored: this command's own shell has the same words further along.
  remote 'pkill -f "^halterio remote pair" 2>/dev/null; rm -f /tmp/halterio-pair.jsonl;
    setsid nohup halterio remote pair --json --approve --name "$(hostname)-controller" \
      --scopes observe,drive,review,workspace,terminal,admin > /tmp/halterio-pair.jsonl 2>&1 < /dev/null &
    for _ in $(seq 1 20); do grep -q "\"offer\"" /tmp/halterio-pair.jsonl 2>/dev/null && break; sleep 0.5; done
    cat /tmp/halterio-pair.jsonl' 30 > "$DIR/offer.jsonl"
  offer="$(grep '"offer"' "$DIR/offer.jsonl" | head -n 1)"
  [[ -n "$offer" ]] || die "no pairing offer: $(cat "$DIR/offer.jsonl")"
  link="$(jq -r '.uri // .offer.uri // empty' <<<"$offer")"
  [[ -n "$link" ]] || die "the offer has no link: $offer"
  rm -f "$DIR/offer.jsonl"
  log "pairing this computer's Halterio with $(link_address)"
  halterio_cli remote connect "$link" --address "$(link_address)"
  sleep 1
  remote 'cat /tmp/halterio-pair.jsonl | tail -n 3' 30 | jq -c '{event, name: .name?, scopes: .scopes?}' 2>/dev/null >&2 || true
}

cmd_status() {
  local id
  id="$(machine_id)"
  boat GET "/sandboxes/$id" | jq '{id: .sandbox.id, state: .sandbox.state, type: .sandbox.type}'
  echo "Direct Link: $(link_address)"
  remote 'systemctl is-active halterio; halterio remote status 2>&1 | head -n 6; claude --version 2>/dev/null' 30 || true
}

case "${1:-}" in
  up) cmd_create; cmd_install; cmd_pair ;;
  create) cmd_create ;;
  install) cmd_install ;;
  pair) cmd_pair ;;
  status) cmd_status ;;
  bundle) bundle_source "${2:?usage: $0 bundle OUT.tar.gz}" ;;
  exec) shift; remote "$*" 600 ;;
  stop) boat POST "/sandboxes/$(machine_id)/stop" '{}' | jq -c . ;;
  resume)
    boat POST "/sandboxes/$(machine_id)/resume" "{\"ttlSeconds\":${BOAT_TTL_SECONDS:-null}}" | jq -c '.sandbox.state // .' \
      || boat POST "/sandboxes/$(machine_id)/resume" '{"ttlSeconds":7200}' | jq -c '.sandbox.state // .'
    wait_ready
    ;;
  delete)
    id="$(machine_id)"
    curl -sS -X DELETE "$API/sandboxes/$id" -H "authorization: Bearer $BOAT_API_KEY" \
      -H "x-ascii-confirm-delete: $id" | jq -c . || true
    rm -f "$STATE"
    log "deleted $id (unpair it in Settings → Devices)"
    ;;
  *) sed -n '2,27p' "$0" | sed 's/^# \{0,1\}//'; exit 1 ;;
esac
