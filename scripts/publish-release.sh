#!/usr/bin/env bash
# Publish a release from this Mac (docs/guides/releasing.md):
#   1. download the Linux and Windows artifacts the tag's `release` workflow built
#      (the Linux app, the Linux engine on its own for WSL, and Windows),
#   2. build the macOS dmg here (scripts/package-macos.sh) unless it already exists,
#   3. check every platform's artifact is present for the version,
#   4. write manifest.json (version + sha256 per artifact) and sign it with the
#      offline release key from the login Keychain (scripts/sign-release-manifest.sh):
#      the app, install.sh and Cloud computers install nothing without that
#      signature (docs/guides/releasing.md, "Release signing"),
#   5. create the GitHub Release with the CHANGELOG section as notes,
#   6. upload everything to the `halterio-releases` R2 bucket, then the signed
#      manifests (signature first), then latest.txt, so no client sees a
#      version before its checksums,
#   7. deploy the web app at app.halterio.com from the tag (scripts/web/deploy.sh;
#      about 2 minutes on Railway),
#   8. rebuild the Cloud base image `halterio-base` from the release just
#      uploaded (scripts/build-base-image.sh; about 6 minutes on Boat).
#
#   scripts/publish-release.sh             # publish the Cargo.toml version
#   scripts/publish-release.sh --dry-run   # stop before the GitHub Release / R2
#
# Needs: gh (logged in), jq, OpenSSL 3+ (Homebrew's), the release signing key in
# the login Keychain (service halterio-release-signing), wrangler logged in to the Cloudflare account
# (`cd edge && npx wrangler whoami`), the `railway` CLI signed in to the account
# that owns the web app's project (step 7; SKIP_WEB_APP=1 skips it), and the `boat`
# CLI signed in to the Boat account the edge uses (step 8; SKIP_BASE_IMAGE=1 skips
# it). HEAD must be the tagged commit, so the macOS build matches the CI builds.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DRY_RUN=0
[[ "${1:-}" == "--dry-run" ]] && DRY_RUN=1

VERSION="$(grep -m1 '^version' "$ROOT/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')"
TAG="v$VERSION"
BUCKET="halterio-releases"
EDGE="https://api.halterio.com"
DIST="$ROOT/target/release-dist/$VERSION"

die() { echo "publish: $*" >&2; exit 1; }

# --- preconditions ------------------------------------------------------------
git -C "$ROOT" fetch -q origin "refs/tags/$TAG:refs/tags/$TAG" 2>/dev/null \
  || die "tag $TAG is not on origin; push it first (git push origin $TAG)"
[[ "$(git -C "$ROOT" rev-parse HEAD)" == "$(git -C "$ROOT" rev-list -n1 "$TAG")" ]] \
  || die "HEAD is not $TAG; check out the tag so the macOS build matches CI"
[[ -z "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ]] \
  || die "working tree has changes; the macOS build must come from the clean tag"
if gh release view "$TAG" >/dev/null 2>&1; then
  die "GitHub Release $TAG already exists"
fi
# Checked now, so a missing sign-in stops before anything is published.
if [[ "${SKIP_WEB_APP:-}" != 1 ]] && (( ! DRY_RUN )); then
  railway whoami >/dev/null 2>&1 \
    || die "the railway CLI is not signed in (railway login), or set SKIP_WEB_APP=1"
fi

# --- 1. CI artifacts (Linux + Windows) ------------------------------------------
run="$(gh run list --workflow release.yml --branch "$TAG" --event push --limit 1 \
  --json databaseId,status,conclusion \
  --jq '.[0] | "\(.databaseId) \(.status) \(.conclusion)"')"
[[ -n "$run" ]] || die "no release workflow run for $TAG"
read -r run_id run_status run_conclusion <<<"$run"
[[ "$run_status" == "completed" && "$run_conclusion" == "success" ]] \
  || die "release run $run_id is $run_status/$run_conclusion; wait for it or fix it"

rm -rf "$DIST"
mkdir -p "$DIST"
gh run download "$run_id" --dir "$DIST/ci"
find "$DIST/ci" -type f -exec mv {} "$DIST/" \;
rm -rf "$DIST/ci"

# --- 2. macOS (built here) --------------------------------------------------------
mac_dmg="$ROOT/target/package/halterio-$VERSION-macos-arm64.dmg"
mac_app="$ROOT/target/package/halterio-$VERSION-macos-arm64-app.tar.gz"
if [[ ! -f "$mac_dmg" || ! -f "$mac_app" ]]; then
  "$ROOT/scripts/package-macos.sh"
fi
cp "$mac_dmg" "$mac_app" "$DIST/"

# --- 3. version guard -------------------------------------------------------------
# The `-engine` tarballs are what WSL distros install (0.5.1 on; wsl/install.rs).
for platform in linux-x86_64.tar.gz linux-aarch64.tar.gz \
    linux-x86_64-engine.tar.gz linux-aarch64-engine.tar.gz \
    macos-arm64.dmg macos-arm64-app.tar.gz \
    windows-x86_64.zip windows-x86_64.exe windows-x86_64-setup.exe; do
  [[ -f "$DIST/halterio-$VERSION-$platform" ]] || die "missing halterio-$VERSION-$platform"
done

# --- 4. updater manifest ----------------------------------------------------------
manifest="$(jq -n --arg version "$VERSION" '{version: $version, files: {}}')"
for f in "$DIST"/halterio-*; do
  sha="$(shasum -a 256 "$f" | cut -d' ' -f1)"
  manifest="$(jq --arg name "$(basename "$f")" --arg sha "$sha" \
    '.files[$name] = {sha256: $sha}' <<<"$manifest")"
done
printf '%s' "$manifest" >"$DIST/manifest.json"
# The same, kept per version: a Windows app installs the Linux engine of its
# own version into WSL, and checks it against this after newer releases ship
# (docs/design/wsl.md §2.3).
cp "$DIST/manifest.json" "$DIST/manifest-$VERSION.json"
printf '%s' "$VERSION" >"$DIST/latest.txt"
# Detached signatures (manifest.json.sig, manifest-<v>.json.sig). The script
# checks each one before it returns, and refuses a key the clients don't pin.
"$ROOT/scripts/sign-release-manifest.sh" "$DIST/manifest.json" "$DIST/manifest-$VERSION.json" \
  || die "couldn't sign the release manifest"

# Release notes: this version's CHANGELOG section.
awk -v v="$VERSION" '
  $0 ~ "^## " v "( |$)" { on = 1; next }
  on && /^## / { exit }
  on { print }
' "$ROOT/CHANGELOG.md" >"$DIST/notes.md"
[[ -s "$DIST/notes.md" ]] || die "CHANGELOG.md has no '## $VERSION' section"

ls -l "$DIST"
if (( DRY_RUN )); then
  echo "publish: dry run; artifacts, manifest and notes are in $DIST" >&2
  exit 0
fi

# --- 5. GitHub Release ------------------------------------------------------------
gh release create "$TAG" --verify-tag --title "Halterio $VERSION" \
  --notes-file "$DIST/notes.md" "$DIST"/halterio-* "$DIST/manifest.json" "$DIST/manifest.json.sig"

# --- 6. R2 (served at $EDGE/releases/*) ---------------------------------------------
put() { (cd "$ROOT/edge" && npx wrangler r2 object put "$BUCKET/$(basename "$1")" --file "$1" --remote); }
for f in "$DIST"/halterio-*; do put "$f"; done
# Each signature just before its manifest: a client between the two uploads
# sees a mismatch and retries at its next check; it never trusts either alone.
put "$DIST/manifest-$VERSION.json.sig"
put "$DIST/manifest-$VERSION.json"
put "$DIST/manifest.json.sig"
put "$DIST/manifest.json"
put "$DIST/latest.txt"

served="$(curl -fsS "$EDGE/releases/latest.txt" || true)"
echo "publish: $TAG released; $EDGE/releases/latest.txt says '$served'" >&2

# --- 7. Web app (app.halterio.com) ---------------------------------------------------
# Built from the tag, so the web app matches the desktop app and edge of this release.
if [[ "${SKIP_WEB_APP:-}" == 1 ]]; then
  echo "publish: SKIP_WEB_APP=1; deploy it later: scripts/web/deploy.sh $TAG" >&2
elif ! "$ROOT/scripts/web/deploy.sh" "$TAG"; then
  die "$TAG is published, but the web app did not deploy; rerun: scripts/web/deploy.sh $TAG"
fi

# --- 8. Cloud base image (HC12) ---------------------------------------------------
# Every Cloud computer at Boat starts from `halterio-base`, through its share
# code (the edge's BOAT_BASE_SHARE); saving under the same name replaces the old
# one and keeps the code.
if [[ "${SKIP_BASE_IMAGE:-}" == 1 ]]; then
  echo "publish: SKIP_BASE_IMAGE=1; build it later: scripts/build-base-image.sh $VERSION" >&2
elif ! HALTERIO_RELEASES_URL="$EDGE" "$ROOT/scripts/build-base-image.sh" "$VERSION"; then
  die "$TAG is published, but the base image failed; rerun: scripts/build-base-image.sh $VERSION"
fi
