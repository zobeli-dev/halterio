#!/usr/bin/env bash
# Install a pinned Bun release (x86_64 Linux) after verifying its SHA-256,
# instead of trusting a third-party install action. To bump: change VERSION and
# SHA256 (bun-linux-x64.zip in the release's SHASUMS256.txt), and keep
# apps/web/Dockerfile and site/Dockerfile on the same version.
set -euo pipefail
VERSION=1.5.0
SHA256=a88270d43012c3dd0bf41f1977af753851c383b179c889ae1dba822c43533b8e

[ "$(uname -m)" = x86_64 ] || { echo "install-bun.sh: x86_64 only" >&2; exit 1; }
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl --proto '=https' --tlsv1.2 -fsSL --retry 5 -o "$tmp/bun.zip" \
  "https://github.com/oven-sh/bun/releases/download/bun-v$VERSION/bun-linux-x64.zip"
echo "$SHA256  $tmp/bun.zip" | sha256sum -c -
unzip -q "$tmp/bun.zip" -d "$tmp"
mkdir -p "$HOME/.bun/bin"
install -m 755 "$tmp/bun-linux-x64/bun" "$HOME/.bun/bin/bun"
[ -z "${GITHUB_PATH:-}" ] || echo "$HOME/.bun/bin" >> "$GITHUB_PATH"
"$HOME/.bun/bin/bun" --version
