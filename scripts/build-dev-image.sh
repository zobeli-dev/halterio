#!/usr/bin/env bash
# Build the dev Cloud image `halterio-dev`: the base image (HC12,
# scripts/build-base-image.sh) with Halterio built from a git ref in place of
# a release. For trying unreleased code on real Cloud computers: set an
# edge's BOAT_BASE_SHARE to its share code (`boat snapshot share halterio-dev`).
#
#   1. pack the ref (scripts/base-image/bundle-source.sh, from a temporary
#      worktree, so this checkout isn't touched),
#   2. build and package it on a Boat machine (scripts/base-image/compile.sh),
#      bring the tarball back to target/package-dev/, delete that machine,
#   3. build the image from the tarball (build-base-image.sh --tarball).
#
#   scripts/build-dev-image.sh                       # origin/main → halterio-dev
#   scripts/build-dev-image.sh --ref my-branch       # another ref
#   scripts/build-dev-image.sh --name halterio-dev-2 # another snapshot name
#
# A machine made from this image keeps its build at every start: the edge's
# installer finds a `halterio` outside ~/.halterio/app and uses it as it is.
# Update in Settings → Cloud moves it to the newest signed release for good (the
# release takes the /usr/local/bin/halterio link); rebuild the image to try
# newer code instead.
#
# Needs what build-base-image.sh needs (the `boat` CLI signed in to the Boat
# account that owns the snapshot, BOAT_ORG for an org's scope). Takes about 20 minutes.
#
# Env: BOAT_BUILD_TYPE (the compile machine's size, default `large`),
# BOAT_TYPE (the image builder's, default `default`).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BUILD_TYPE="${BOAT_BUILD_TYPE:-large}"
NAME=halterio-dev
REF=origin/main
export BOAT_NO_UPDATE=1

die() { echo "build-dev-image: $*" >&2; exit 1; }
log() { echo "· $*" >&2; }

while (($#)); do
  case "$1" in
    --name) NAME="${2:?--name needs a value}"; shift 2 ;;
    --ref) REF="${2:?--ref needs a value}"; shift 2 ;;
    -h | --help) sed -n '2,28p' "$0"; exit 0 ;;
    *) die "unknown argument $1" ;;
  esac
done
[[ "$NAME" != halterio-base ]] || die "halterio-base is the release image; pick another name"
for tool in boat jq git; do
  command -v "$tool" >/dev/null || die "needs $tool"
done

if [[ "$REF" == origin/* ]]; then
  git -C "$ROOT" fetch -q origin "${REF#origin/}" || die "couldn't fetch $REF"
fi
SHA="$(git -C "$ROOT" rev-parse --verify -q "$REF^{commit}")" || die "no commit $REF"
SHORT="${SHA:0:7}"

WORK="$(mktemp -d)"
COMPILER=""
cleanup() {
  local rc=$?
  if [[ -n "$COMPILER" ]]; then
    boat delete "$COMPILER" --yes >/dev/null 2>&1 && log "deleted the compile machine $COMPILER" \
      || echo "build-dev-image: couldn't delete the compile machine $COMPILER; delete it by hand" >&2
  fi
  git -C "$ROOT" worktree remove --force "$WORK/src" >/dev/null 2>&1 || true
  rm -rf "$WORK"
  exit "$rc"
}
trap cleanup EXIT

log "packing $REF ($SHORT)"
git -C "$ROOT" worktree add -q --detach "$WORK/src" "$SHA"
VERSION="$(grep -m1 '^version' "$WORK/src/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')"
"$ROOT/scripts/base-image/bundle-source.sh" "$WORK/src" "$WORK/src.tar.gz"

started=$(date +%s)
log "creating a $BUILD_TYPE compile machine"
COMPILER="$(boat new --type "$BUILD_TYPE" --no-env --ttl 7200 --name "$NAME compile ($SHORT)" | tail -n 1 | jq -r .id)"
[[ "$COMPILER" == bx_* ]] || { COMPILER=""; die "couldn't create a compile machine"; }
log "compile machine $COMPILER"
boat scp "$WORK/src.tar.gz" "$COMPILER:/tmp/halterio-src.tar.gz" >/dev/null
boat scp "$ROOT/scripts/base-image/compile.sh" "$COMPILER:/tmp/halterio-compile.sh" >/dev/null
# --timeout 0: no limit, the output streams (as JSON frames; jq prints their
# text) and the command survives a network cut. pipefail keeps its exit code.
boat exec --timeout 0 "$COMPILER" \
  "bash /tmp/halterio-compile.sh /tmp/halterio-src.tar.gz /tmp/halterio-linux.tar.gz" </dev/null \
  | jq -Rrj 'fromjson? | .data // empty' >&2 \
  || die "the build failed on $COMPILER"

OUT="$ROOT/target/package-dev"
mkdir -p "$OUT"
TARBALL="$OUT/halterio-$VERSION-dev.$SHORT-linux-x86_64.tar.gz"
boat scp "$COMPILER:/tmp/halterio-linux.tar.gz" "$TARBALL" >/dev/null
[[ -s "$TARBALL" ]] || die "the build's tarball didn't come back"
boat delete "$COMPILER" --yes >/dev/null 2>&1 && log "deleted the compile machine $COMPILER" || true
COMPILER=""
log "built $(basename "$TARBALL") ($(du -h "$TARBALL" | cut -f1)) in $(( $(date +%s) - started )) s"

"$ROOT/scripts/build-base-image.sh" "$VERSION" --name "$NAME" --tarball "$TARBALL" --build "$REF@$SHORT"
