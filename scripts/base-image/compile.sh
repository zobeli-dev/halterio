#!/usr/bin/env bash
# Runs ON a Boat machine (scripts/build-dev-image.sh copies it there with a
# source bundle from bundle-source.sh): build the bundle's `halterio` for Linux
# and package it exactly as a release is (scripts/package-linux.sh), so the
# image gets the same files a release tarball has.
#
#   bash compile.sh <src.tar.gz> <out.tar.gz>
#
# A dev-speed release build: no LTO and 16 codegen units (the release
# profile's fat LTO takes far longer and changes nothing a test needs).
set -euo pipefail

SRC_TAR="${1:?usage: compile.sh <src.tar.gz> <out.tar.gz>}"
OUT="${2:?usage: compile.sh <src.tar.gz> <out.tar.gz>}"
log() { printf '\n· %s %s\n' "$(date -u +%T)" "$*" >&2; }
exec 1>&2

export DEBIAN_FRONTEND=noninteractive
log "build dependencies"
sudo apt-get update -qq
# The release workflow's gpui system deps (.github/workflows/release.yml).
sudo apt-get install -y -qq build-essential curl git ca-certificates pkg-config cmake clang \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev libxcb1-dev libx11-xcb-dev \
  libfontconfig1-dev libfreetype-dev libasound2-dev libvulkan-dev \
  libwebkit2gtk-4.1-dev libjson-glib-dev libssl-dev >/dev/null
if ! command -v cargo >/dev/null && [[ ! -x "$HOME/.cargo/bin/cargo" ]]; then
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
fi
export PATH="$HOME/.cargo/bin:$PATH"
# A preinstalled toolchain (Boat's image has one) can be older than the
# workspace needs.
rustup update stable --no-self-update >/dev/null

src="$HOME/halterio-src"
rm -rf "$src"
mkdir -p "$src"
tar -xzf "$SRC_TAR" -C "$src"
cd "$src"
log "cargo build (about 10 minutes)"
LUAU_CXXFLAGS="-include limits" CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  scripts/package-linux.sh >/dev/null
packaged=(target/package/halterio-*-linux-"$(uname -m)".tar.gz)
[[ -f "${packaged[0]}" ]] || { echo "compile: no package in target/package" >&2; exit 1; }
cp "${packaged[0]}" "$OUT"
log "packaged $(basename "${packaged[0]}") ($(du -h "$OUT" | cut -f1))"
