#!/bin/sh
# Rebuild public/vendor/three-<version>.min.js: the parts of three.js that public/flock.js uses, as one
# minified ES module. three.js ships unminified and whole (about 2 MB); this keeps what the wings need.
#
#   scripts/vendor-three.sh                 the pinned version
#   scripts/vendor-three.sh 0.188.0 <sha1>  another one (sha1 from `npm view three@<version> dist.shasum`)
#
# After a version change, update THREE_URL in public/flock.js and delete the old file. Needs bun.
set -eu
VERSION="${1:-0.187.0}"
SHA1="${2:-face29ee2de9bcc31a1b573a76f224e35e0b2894}"
SITE="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$SITE/public/vendor/three-$VERSION.min.js"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

curl -fsSL -o "$TMP/three.tgz" "https://registry.npmjs.org/three/-/three-$VERSION.tgz"
echo "$SHA1  $TMP/three.tgz" | shasum -a 1 -c - >/dev/null
tar -xzf "$TMP/three.tgz" -C "$TMP"

# Everything flock.js imports, and nothing else: the bundler drops the rest.
cat > "$TMP/entry.js" <<'JS'
export { WebGLRenderer, PerspectiveCamera, Scene, BufferGeometry, BufferAttribute, Points, ShaderMaterial, NormalBlending, DynamicDrawUsage } from "./package/build/three.module.js";
JS
bun build "$TMP/entry.js" --minify --format=esm --target=browser --outfile="$TMP/three.min.js" >/dev/null 2>&1

{
  printf '/*! three.js %s, the parts public/flock.js uses (scripts/vendor-three.sh). MIT License, Copyright 2010-2026 three.js authors: /vendor/three-LICENSE.txt */\n' "$VERSION"
  cat "$TMP/three.min.js"
} > "$OUT"
cp "$TMP/package/LICENSE" "$SITE/public/vendor/three-LICENSE.txt"
echo "$OUT: $(wc -c < "$OUT" | tr -d ' ') bytes, $(gzip -9 -c "$OUT" | wc -c | tr -d ' ') gzipped"
