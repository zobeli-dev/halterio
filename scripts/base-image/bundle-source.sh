#!/usr/bin/env bash
# Pack a checkout into one archive a machine without a clone can build: its
# tracked and untracked files (not ignored ones).
#
#   scripts/base-image/bundle-source.sh <checkout> <out.tar.gz>
#
# Used by scripts/cloud-computer.sh (the POC machine builds this checkout) and
# scripts/build-dev-image.sh (the `halterio-dev` image).
set -euo pipefail

SRC="$(cd "${1:?usage: bundle-source.sh <checkout> <out.tar.gz>}" && pwd)"
OUT="${2:?usage: bundle-source.sh <checkout> <out.tar.gz>}"
log() { echo "· $*" >&2; }
# No AppleDouble (._name) entries from macOS tar.
export COPYFILE_DISABLE=1

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
log "packing the checkout"
# Left out: what a Linux build of `halterio` never reads. The one image it
# does need (the packaged icon) is added back below.
(cd "$SRC" && git ls-files -z --cached --others --exclude-standard \
  -- . ':!apps/ios' ':!apps/android' ':!site' ':!edge' ':!*.png' ':!*.mp4' \
  | tar --null -T - -cf "$work/src.tar")
tar -rf "$work/src.tar" -C "$SRC" dist/halterio.png
gzip -c "$work/src.tar" >"$OUT"
log "source bundle $(du -h "$OUT" | cut -f1)"
