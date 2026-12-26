#!/usr/bin/env bash
# The Linux engine on its own, for WSL distros (docs/design/wsl.md §2.3):
#   target/package/halterio-<version>-linux-<arch>-engine.tar.gz
# with halterio-engine (and the license files) under a top directory of the
# same name. Release CI builds it on Ubuntu 22.04, so it runs on glibc 2.35;
# the full app tarball (scripts/package-linux.sh) needs 24.04. The engine
# doesn't link ONNX Runtime, which is what holds the app to 24.04.
#
# Usage: scripts/package-linux-engine.sh
# Env:   PROFILE=debug for a fast unoptimized package; default release.
#        PACKAGE_DIR to write somewhere other than target/package.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
PROFILE="${PROFILE:-release}"
ARCH="$(uname -m)"
VERSION="$(grep -m1 '^version' "$ROOT/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

cd "$ROOT"
PACKAGE_DIR="${PACKAGE_DIR:-$ROOT/target/package}"
mkdir -p "$PACKAGE_DIR"
PACKAGE_DIR="$(cd "$PACKAGE_DIR" && pwd)"
# crates/engine/src/wsl/launch.rs::tarball names it the same way.
STAGE="$PACKAGE_DIR/halterio-$VERSION-linux-$ARCH-engine"
TARBALL="$STAGE.tar.gz"
if [[ "$PROFILE" == "release" ]]; then
  cargo build --release --locked -p halterio --bin halterio-engine
  ENGINE_BIN="$TARGET_DIR/release/halterio-engine"
else
  cargo build --locked -p halterio --bin halterio-engine
  ENGINE_BIN="$TARGET_DIR/debug/halterio-engine"
fi

rm -rf "$STAGE" "$TARBALL"
mkdir -p "$STAGE"
install -m 755 "$ENGINE_BIN" "$STAGE/halterio-engine"
install -m 644 "$ROOT/LICENSE" "$ROOT/THIRD_PARTY_NOTICES.md" "$STAGE/"

tar -czf "$TARBALL" -C "$PACKAGE_DIR" "$(basename "$STAGE")"
rm -rf "$STAGE"
echo "packaged: $TARBALL"
tar -tzf "$TARBALL"
