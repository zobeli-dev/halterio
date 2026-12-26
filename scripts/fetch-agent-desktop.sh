#!/usr/bin/env bash
# Put the pinned agent-desktop CLI and its platform helper in <dest>, for
# packaging. The archive is checked against dist/agent-desktop/pin.txt, so a
# changed download fails the build rather than ending up in a release.
#
# Usage: scripts/fetch-agent-desktop.sh <target-triple> <dest>
set -euo pipefail

TARGET="${1:?usage: fetch-agent-desktop.sh <target-triple> <dest>}"
DEST="${2:?usage: fetch-agent-desktop.sh <target-triple> <dest>}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PIN="$ROOT/dist/agent-desktop/pin.txt"

VERSION="$(sed -n 's/^version //p' "$PIN")"
EXPECTED="$(sed -n "s/^$TARGET //p" "$PIN")"
if [[ -z "$VERSION" || -z "$EXPECTED" ]]; then
  echo "error: $PIN has no version or no checksum for $TARGET" >&2
  exit 1
fi

sha256() {
  if command -v sha256sum >/dev/null; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

NAME="agent-desktop-v$VERSION-$TARGET.tar.gz"
CACHE="$ROOT/target/agent-desktop/$VERSION"
ARCHIVE="$CACHE/$NAME"
mkdir -p "$CACHE" "$DEST"
if [[ ! -f "$ARCHIVE" || "$(sha256 "$ARCHIVE")" != "$EXPECTED" ]]; then
  curl -fsSL --retry 3 -o "$ARCHIVE.part" \
    "https://github.com/vercel-labs/agent-desktop/releases/download/v$VERSION/$NAME"
  ACTUAL="$(sha256 "$ARCHIVE.part")"
  if [[ "$ACTUAL" != "$EXPECTED" ]]; then
    rm -f "$ARCHIVE.part"
    echo "error: $NAME is $ACTUAL, but pin.txt says $EXPECTED" >&2
    exit 1
  fi
  mv "$ARCHIVE.part" "$ARCHIVE"
fi

UNPACKED="$(mktemp -d)"
trap 'rm -rf "$UNPACKED"' EXIT
tar -xzf "$ARCHIVE" -C "$UNPACKED"
install -m 755 "$UNPACKED/agent-desktop" "$DEST/agent-desktop"
case "$TARGET" in
  *-apple-darwin) install -m 755 "$UNPACKED/agent-desktop-macos-helper" "$DEST/agent-desktop-macos-helper" ;;
  *-linux-gnu) install -m 755 "$UNPACKED/agent-desktop-linux-clipboard-owner" "$DEST/agent-desktop-linux-clipboard-owner" ;;
  *)
    echo "error: this script doesn't package $TARGET" >&2
    exit 1
    ;;
esac
echo "agent-desktop $VERSION ($TARGET) in $DEST" >&2
