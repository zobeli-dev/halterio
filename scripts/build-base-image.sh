#!/usr/bin/env bash
# Build the Cloud base image (HC12, docs/design/halterio-cloud.md section 5,
# "Base image"): one saved Boat snapshot that every Cloud computer at Boat
# starts from, through its share code (`boat snapshot share halterio-base`,
# the edge's BOAT_BASE_SHARE). Saving it again keeps the code.
#
#   1. create a builder (a plain machine with none of the account's secrets),
#   2. provision it (scripts/base-image/provision.sh): every harness at a pinned
#      version, the release `<version>` and halterio.service, enabled but never
#      started, no sign-ins; checked and scrubbed,
#   3. take Boat's own token for the builder off its disk
#      (scripts/base-image/scrub.sh), stop it, look at the stopped disk once
#      more: nothing is saved while the token or a credential file is on it,
#   4. save it as the snapshot (saving under a used name replaces the
#      old one, so one is kept), delete the builder.
#
#   scripts/build-base-image.sh 0.5.0                             # → halterio-base
#   scripts/build-base-image.sh 0.4.0 --name halterio-base-test   # a test image
#   scripts/build-base-image.sh 0.4.0 --name x --keep-builder     # leave the builder stopped
#
# --tarball FILE installs that Linux package (scripts/package-linux.sh's
# layout) in place of the release download, outside ~/.halterio/app, so machines
# made from the image keep it: the edge's installer never moves a `halterio` it
# didn't install to releases/latest.txt. <version> is then the version the
# binary reports and --build LABEL says what it was built from. This is how
# scripts/build-dev-image.sh makes `halterio-dev` from main.
#
# scripts/publish-release.sh runs it after uploading a release. Needs the
# `boat` CLI signed in to the account that owns the shared snapshot
# (BOAT_ORG picks an org's scope), jq, curl, node and npm: it installs the edge's
# dependencies when they're missing and bundles the installer from edge/src/cloud/computer-script.ts
# with their esbuild. Takes about 6 minutes.
#
# Env: HALTERIO_RELEASES_URL (default the production edge), BOAT_TYPE (builder
# size, default `default`).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
RELEASES="${HALTERIO_RELEASES_URL:-https://api.halterio.com}"
TYPE="${BOAT_TYPE:-default}"
NAME=halterio-base
KEEP=0
VERSION=""
TARBALL=""
BUILD=""
export BOAT_NO_UPDATE=1

die() { echo "build-base-image: $*" >&2; exit 1; }
log() { echo "· $*" >&2; }

while (($#)); do
  case "$1" in
    --name) NAME="${2:?--name needs a value}"; shift 2 ;;
    --keep-builder) KEEP=1; shift ;;
    --tarball) TARBALL="${2:?--tarball needs a file}"; shift 2 ;;
    --build) BUILD="${2:?--build needs a label}"; shift 2 ;;
    -h | --help) sed -n '2,33p' "$0"; exit 0 ;;
    -*) die "unknown option $1" ;;
    *) [[ -z "$VERSION" ]] || die "one version only"; VERSION="$1"; shift ;;
  esac
done
[[ -n "$VERSION" ]] || die "usage: $0 <version> [--name NAME] [--keep-builder] [--tarball FILE --build LABEL]"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][A-Za-z0-9.]+)?$ ]] || die "bad version $VERSION"
[[ "$NAME" =~ ^[a-z0-9][a-z0-9-]{0,62}$ ]] || die "bad snapshot name $NAME"
for tool in boat jq curl node; do
  command -v "$tool" >/dev/null || die "needs $tool"
done
if [[ -n "$TARBALL" ]]; then
  [[ -f "$TARBALL" ]] || die "no file $TARBALL"
  [[ "$NAME" != halterio-base ]] || die "halterio-base is the release image; give a --tarball image another --name"
  [[ -n "$BUILD" ]] || BUILD="$(basename "$TARBALL")"
  [[ "$BUILD" =~ ^[A-Za-z0-9][A-Za-z0-9._@/+-]{0,120}$ ]] || die "bad build label $BUILD"
else
  [[ -z "$BUILD" ]] || die "--build goes with --tarball"
  curl -fsSI "$RELEASES/releases/halterio-$VERSION-linux-x86_64.tar.gz" >/dev/null \
    || die "$RELEASES has no Linux release $VERSION"
fi
WHAT="Halterio $VERSION${BUILD:+, $BUILD}"

WORK="$(mktemp -d)"
BUILDER=""
cleanup() {
  local rc=$?
  if [[ -n "$BUILDER" ]]; then
    if ((KEEP)); then
      log "builder $BUILDER kept (stopped or running); delete it with: boat delete $BUILDER --yes"
    else
      boat delete "$BUILDER" --yes >/dev/null 2>&1 && log "deleted the builder $BUILDER" \
        || echo "build-base-image: couldn't delete the builder $BUILDER; delete it by hand" >&2
    fi
  fi
  rm -rf "$WORK"
  exit "$rc"
}
trap cleanup EXIT

# The edge's own installer, in image mode: the image gets the same layout and
# a byte-identical unit to what the edge writes at create.
mkdir "$WORK/upload"
# Edge sources import each other without extensions (wrangler bundles them), so
# plain node can't load them: bundle the installer module with the edge's esbuild.
ESBUILD="$ROOT/edge/node_modules/.bin/esbuild"
if [[ ! -x "$ESBUILD" ]]; then
  log "installing the edge's dependencies (npm ci) for esbuild"
  npm -C "$ROOT/edge" ci --silent >&2 || die "couldn't install the edge's dependencies (npm -C edge ci)"
fi
"$ESBUILD" "$ROOT/edge/src/cloud/computer-script.ts" --bundle --format=esm --platform=node \
  --log-level=warning --outfile="$WORK/computer-script.mjs" \
  || die "couldn't bundle edge/src/cloud/computer-script.ts"
node --input-type=module -e "
  const m = await import(process.argv[1]);
  process.stdout.write(m.computerImageCommand(process.argv[2], process.argv[3]));
" "$WORK/computer-script.mjs" "$RELEASES" "$VERSION" >"$WORK/upload/image-install.cmd" \
  || die "couldn't read the installer from edge/src/cloud/computer-script.ts"
cp "$ROOT/scripts/base-image/provision.sh" "$ROOT/scripts/base-image/ipc-call.mjs" \
  "$ROOT/scripts/base-image/scrub.sh" "$ROOT/scripts/base-image/boats-own.txt" "$WORK/upload/"
# The credential files no image may have: the list the sandbox goes by.
sed -n '/^pub const HOME_CREDENTIALS/,/^];/s/^ *"\([^"]*\)",$/\1/p' "$ROOT/crates/harness/src/sandbox.rs" \
  >"$WORK/upload/credentials.txt"
grep -qx '.ascii/host-token' "$WORK/upload/credentials.txt" \
  || die "couldn't read HOME_CREDENTIALS from crates/harness/src/sandbox.rs"
PROVISION_ENV="HALTERIO_VERSION='$VERSION'"
if [[ -n "$TARBALL" ]]; then
  cp "$TARBALL" "$WORK/upload/halterio.tar.gz"
  PROVISION_ENV+=" HALTERIO_TARBALL=/tmp/halterio-base/halterio.tar.gz HALTERIO_BUILD='$BUILD'"
fi

started=$(date +%s)
log "creating a $TYPE builder"
# --no-env: nothing of the Boat account (its environments, AI credentials)
# reaches the builder, so nothing of it can reach the image.
BUILDER="$(boat new --type "$TYPE" --no-env --ttl 7200 --name "$NAME builder ($VERSION${BUILD:+ $BUILD})" | tail -n 1 | jq -r .id)"
[[ "$BUILDER" == bx_* ]] || { BUILDER=""; die "couldn't create a builder"; }
log "builder $BUILDER"

boat ssh "$BUILDER" 'mkdir -p /tmp/halterio-base' </dev/null
for f in "$WORK"/upload/*; do
  boat scp "$f" "$BUILDER:/tmp/halterio-base/$(basename "$f")" >/dev/null
done
log "provisioning (about 4 minutes)"
boat ssh "$BUILDER" "$PROVISION_ENV bash /tmp/halterio-base/provision.sh" </dev/null | tee "$WORK/summary.json"
jq -e --arg v "$VERSION" '.halterio == $v' "$WORK/summary.json" >/dev/null || die "provisioning didn't finish"
# The last command on the builder: a later one could bring Boat's token back.
log "taking Boat's token off the builder"
boat ssh "$BUILDER" 'bash /tmp/halterio-base/scrub.sh /tmp/halterio-base/credentials.txt /tmp/halterio-base/boats-own.txt && rm -rf /tmp/halterio-base && sync' </dev/null \
  || die "the builder still has a credential; nothing was saved"

log "stopping the builder"
boat stop "$BUILDER" >/dev/null
for _ in $(seq 1 120); do
  state="$(boat info "$BUILDER" | jq -r '.sandbox.state // .state')"
  [[ "$state" == stopped ]] && break
  sleep 5
done
[[ "$state" == stopped ]] || die "the builder didn't stop (state $state)"

# What was saved when it stopped is what the image will hold, so that is
# looked at too: Boat may write its token again on the way down.
log "looking at the stopped disk"
boat snapshot tree "$BUILDER" >"$WORK/tree.json" || die "couldn't list the stopped disk; nothing was saved"
jq -e '.treeAvailable and (.truncated | not) and (.entries | length > 0)' "$WORK/tree.json" >/dev/null \
  || die "no whole list of the stopped disk; nothing was saved"
# /opt/ascii-agent: Boat's service has the token there too, and no snapshot has had it.
left="$(jq -r --rawfile list "$WORK/upload/credentials.txt" --rawfile own "$WORK/upload/boats-own.txt" '
  def names: split("\n") | map(select(. != ""));
  ($list | names) as $names | ($own | names) as $own
  | .entries[] | select(.kind != "dir") | .path as $p
  | select(($own | index($p) | not) and
      (any($names[]; . as $n | $p == $n or ($p | startswith($n + "/"))) or ($p | startswith(".bashrc.bak") or contains("opt/ascii-agent/"))))
  | $p' "$WORK/tree.json")" || die "couldn't go through the list of the stopped disk; nothing was saved"
[[ -z "$left" ]] || die "the stopped disk has credential files, so nothing was saved: $left"
boat snapshot pull "$BUILDER" --path /home/user/.bashrc --out "$WORK/disk" >/dev/null \
  || die "couldn't read ~/.bashrc on the stopped disk; nothing was saved"
bashrc="$(find "$WORK/disk" -name .bashrc -type f)"
[[ -s "$bashrc" ]] || die "no ~/.bashrc on the stopped disk; nothing was saved"
! grep -qE 'ASCII_TOKEN=|eyJ0eXBlIjoiYm94LXNjb3Bl' "$bashrc" || die "Boat wrote its token into ~/.bashrc again; nothing was saved"

log "saving it as $NAME"
boat snapshot "$BUILDER" "$NAME" | tail -n 1 >"$WORK/saved.json"
jq -e . "$WORK/saved.json" >/dev/null || die "saving the snapshot failed: $(cat "$WORK/saved.json")"

log "done in $(( $(date +%s) - started )) s: saved snapshot $NAME ($WHAT); Cloud computers start from it when the edge's BOAT_BASE_SHARE is its share code (boat snapshot share $NAME)"
