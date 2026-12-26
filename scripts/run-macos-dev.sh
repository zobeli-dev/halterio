#!/usr/bin/env bash
# Build and run an isolated macOS development bundle. Halterio.app may remain
# open: this bundle has a separate LaunchServices/TCC identity, data directory,
# and engine IPC port.
# Set HALTERIO_DEV_BUILD_ONLY=1 to prepare the signed bundle without launching it.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
VERSION="$(grep -m1 '^version' "$ROOT/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')"
DEV_ROOT="$ROOT/target/macos-dev"
APP="$DEV_ROOT/Halterio Dev.app"
CONTENTS="$APP/Contents"
DATA_DIR="${HALTERIO_DEV_DATA_DIR:-$DEV_ROOT/data}"
IPC_PORT="${HALTERIO_DEV_IPC_PORT:-49777}"
BUNDLE_ID="${HALTERIO_DEV_BUNDLE_ID:-dev.halterio.app.dev}"

if pgrep -f -x "$CONTENTS/MacOS/halterio" >/dev/null 2>&1; then
  echo "Halterio Dev is already running. Quit it before rebuilding the signed bundle." >&2
  exit 1
fi
# The app's background engine keeps running after the app quits. Rebuilding
# replaces its executable, so stop this bundle's engine (only this bundle's:
# matched by its exact path) — its sessions stop with it.
# The engine lives in Contents/Helpers; bundles built before that kept it in
# Contents/MacOS, so stop (and below, remove) that one too.
ENGINE="$CONTENTS/Helpers/Halterio Engine"
OLD_ENGINE="$CONTENTS/MacOS/Halterio Engine"
for engine in "$ENGINE" "$OLD_ENGINE"; do
  if pgrep -f -x "$engine" >/dev/null 2>&1; then
    echo "Stopping Halterio Dev's background engine before rebuilding." >&2
    pkill -TERM -f -x "$engine" || true
    for _ in $(seq 1 100); do
      pgrep -f -x "$engine" >/dev/null 2>&1 || break
      sleep 0.1
    done
    if pgrep -f -x "$engine" >/dev/null 2>&1; then
      echo "Halterio Dev's background engine didn't stop; quit it and retry." >&2
      exit 1
    fi
  fi
done

cd "$ROOT"
cargo build -p halterio

mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Resources" "$DATA_DIR"
TARGET_DIR="$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
install -m 755 "$TARGET_DIR/debug/halterio" "$CONTENTS/MacOS/halterio"
mkdir -p "$CONTENTS/Helpers"
install -m 755 "$TARGET_DIR/debug/halterio-engine" "$ENGINE"
rm -f "$OLD_ENGINE"
install -m 755 "$TARGET_DIR/debug/halterio-menubar" "$CONTENTS/Helpers/halterio-menubar"
"$ROOT/scripts/fetch-agent-desktop.sh" "$(uname -m | sed s/arm64/aarch64/)-apple-darwin" "$CONTENTS/MacOS"
sed "s/__VERSION__/$VERSION/g" "$ROOT/dist/macos/Info-dev.plist" >"$CONTENTS/Info.plist"
plutil -replace CFBundleIdentifier -string "$BUNDLE_ID" "$CONTENTS/Info.plist"
plutil -replace LSEnvironment.HALTERIO_DATA_DIR -string "$DATA_DIR" "$CONTENTS/Info.plist"
plutil -replace LSEnvironment.HALTERIO_IPC_PORT -string "$IPC_PORT" "$CONTENTS/Info.plist"
# Each checkout's data dir is its own device. Name it after the checkout so
# Settings → Devices tells them apart (applies when the device first registers;
# a rename in Settings wins after that).
DEVICE_NAME="${HALTERIO_DEVICE_NAME:-$(/usr/sbin/scutil --get ComputerName 2>/dev/null || hostname -s) (dev: $(basename "$ROOT"))}"
plutil -replace LSEnvironment.HALTERIO_DEVICE_NAME -string "$DEVICE_NAME" "$CONTENTS/Info.plist"
if [[ -n "${CODEX_EXECUTABLE:-}" ]]; then
  plutil -insert LSEnvironment.CODEX_EXECUTABLE -string "$CODEX_EXECUTABLE" "$CONTENTS/Info.plist"
fi
# Another edge (staging, self-hosting) with its own sign-in client and
# loopback callback: scripts/staging-app.sh.
for var in HALTERIO_EDGE_URL HALTERIO_WORKOS_CLIENT_ID HALTERIO_CALLBACK_PORT; do
  if [[ -n "${!var:-}" ]]; then
    plutil -insert "LSEnvironment.$var" -string "${!var}" "$CONTENTS/Info.plist"
  fi
done

mkdir -p "$CONTENTS/Resources/licenses"
cp "$ROOT/crates/voice/NOTICE.md" "$CONTENTS/Resources/licenses"/parakeet-v3.txt

if [[ ! -f "$CONTENTS/Resources/halterio.icns" ]]; then
  ICONSET="$DEV_ROOT/halterio-dev.iconset"
  mkdir -p "$ICONSET"
  for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$ROOT/dist/macos/icon-1024.png" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
    retina=$((size * 2))
    sips -z "$retina" "$retina" "$ROOT/dist/macos/icon-1024.png" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$CONTENTS/Resources/halterio.icns"
fi

# A real Apple Development identity gives TCC a stable signing requirement
# across rebuilds. Set HALTERIO_DEV_CODESIGN_IDENTITY explicitly when more than
# one identity is installed; otherwise fall back to an ad-hoc signature.
IDENTITY="${HALTERIO_DEV_CODESIGN_IDENTITY:-}"
if [[ -z "$IDENTITY" ]]; then
  IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null | sed -n 's/.*"\(Apple Development:[^"]*\)".*/\1/p' | head -1)"
fi
# Inside out: agent-desktop, the menu bar helper, the engine, then the bundle
# that seals it.
for helper in agent-desktop agent-desktop-macos-helper; do
  codesign --force --sign "${IDENTITY:--}" --identifier "$BUNDLE_ID.$helper" "$CONTENTS/MacOS/$helper"
done
codesign --force --sign "${IDENTITY:--}" --identifier "$BUNDLE_ID.menubar" "$CONTENTS/Helpers/halterio-menubar"
if [[ -n "$IDENTITY" ]]; then
  codesign --entitlements "$ROOT/dist/macos/Halterio.entitlements" --force --sign "$IDENTITY" --identifier "$BUNDLE_ID.engine" "$ENGINE"
  codesign --entitlements "$ROOT/dist/macos/Halterio.entitlements" --force --sign "$IDENTITY" --identifier "$BUNDLE_ID" "$APP"
else
  codesign --entitlements "$ROOT/dist/macos/Halterio.entitlements" --force --sign - --identifier "$BUNDLE_ID.engine" "$ENGINE"
  codesign --entitlements "$ROOT/dist/macos/Halterio.entitlements" --force --sign - --identifier "$BUNDLE_ID" "$APP"
  echo "warning: no Apple Development signing identity found; macOS may ask for permissions again after a rebuild" >&2
fi

if [[ "${HALTERIO_DEV_BUILD_ONLY:-0}" == "1" ]]; then
  echo "built: $APP" >&2
  exit 0
fi

echo "running Halterio Dev (bundle $BUNDLE_ID, data $DATA_DIR, IPC $IPC_PORT)" >&2
# LaunchServices must own the process. Launching Contents/MacOS/halterio directly
# makes TCC attribute Screen Recording to the terminal (Warp, Terminal, etc.).
# -W keeps the script attached until the app exits. Runtime logs remain in the
# isolated data directory (`target/macos-dev/data/logs/halterio-headed.log`).
OPEN_ENV=(
  --env "HALTERIO_AUTO_UPDATE=0"
  --env "HALTERIO_DATA_DIR=$DATA_DIR"
  --env "HALTERIO_IPC_PORT=$IPC_PORT"
)
if [[ -n "${CODEX_EXECUTABLE:-}" ]]; then
  OPEN_ENV+=(--env "CODEX_EXECUTABLE=$CODEX_EXECUTABLE")
fi
for var in HALTERIO_EDGE_URL HALTERIO_WORKOS_CLIENT_ID HALTERIO_CALLBACK_PORT; do
  if [[ -n "${!var:-}" ]]; then
    OPEN_ENV+=(--env "$var=${!var}")
  fi
done
if [[ -n "${HALTERIO_OPEN_ROUTE:-}" ]]; then
  OPEN_ENV+=(--env "HALTERIO_OPEN_ROUTE=$HALTERIO_OPEN_ROUTE")
fi
exec open -W "${OPEN_ENV[@]}" "$APP" --args "$@"
