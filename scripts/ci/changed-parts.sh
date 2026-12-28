#!/usr/bin/env bash
# Which parts of the repository can a pull request's changes reach?
#
# usage: git diff --no-renames --name-only <base> <head> | scripts/ci/changed-parts.sh
#        scripts/ci/changed-parts.sh --all
#
# `--no-renames` lists a moved file at its old place too: moved out of a part, it
# still changes that part.
#
# Prints `<part>=true|false` for rust, edge, vault, web, site and android (and
# appends it to $GITHUB_OUTPUT when set). Each part counts its own folder and the files
# its tests read elsewhere. For Android's Rust library scripts/ci/affected.py
# reads the crate graph, and answers "yes" whenever it is unsure.
set -euo pipefail
cd "$(dirname "$0")/../.."

emit() {
  echo "$1=$2"
  [ -z "${GITHUB_OUTPUT:-}" ] || echo "$1=$2" >> "$GITHUB_OUTPUT"
}

if [ "${1:-}" = --all ]; then
  for part in rust edge vault web site android; do emit "$part" true; done
  exit 0
fi

# Documentation changes no result, except the changelog: an edge test compares
# its latest version with the one the edge serves, and the app shows it.
changed="$(cat)"
code="$(grep -vE '\.md$' <<< "$changed" || true)"$'\n'"$(grep -xF 'CHANGELOG.md' <<< "$changed" || true)"
ci='^\.github/workflows/service-tests\.yml$|^scripts/ci/changed-parts\.sh$'
bun='^scripts/ci/install-bun\.sh$'
reaches() { grep -qE "$1" <<< "$code"; }
decide() { if reaches "$2|$ci"; then emit "$1" true; else emit "$1" false; fi; }

# With the documentation inside the crates: some tests compare with a `.md`.
rust='^(crates|vendor|dist)/|^Cargo\.(toml|lock)$|^rust-toolchain\.toml$|^\.cargo/|^CHANGELOG\.md$'
rust="$rust|^scripts/ci/|^scripts/[^/]*cursor-sdk|^scripts/test-(linux-browser\\.sh|browser-storage\\.py)\$"
rust="$rust|^\\.github/actions/linux-ci/|^\\.github/workflows/(ui-tests|cursor-[^/]*)\\.yml\$|$ci"
if grep -qE "$rust" <<< "$changed"; then emit rust true; else emit rust false; fi
decide edge '^edge/|^crates/remote/tests/vectors/|^crates/update/src/signing\.rs$|^CHANGELOG\.md$'
decide vault '^edge/vault/'
decide web "^apps/web/|^crates/remote/tests/vectors/|^crates/proto/src/hive/templates\\.golden\\.json$|$bun"
decide site "^site/|$bun"

android='^apps/android/|^scripts/android/|^apps/ios/HalterioTests/Fixtures/|^apps/ios/Halterio/Resources/Demo/'
android="$android|^crates/ui/assets/fonts/|^Cargo\\.(toml|lock)\$|^rust-toolchain\\.toml\$|^\\.cargo/|^\\.github/actions/linux-ci/"
crates="$(grep -E '^(crates|vendor)/' <<< "$code" || true)"
if reaches "$android|$ci"; then
  emit android true
elif [ -z "$crates" ]; then
  emit android false
# Only a clear "no" skips the job: a crash in the script must not.
elif GITHUB_OUTPUT='' python3 scripts/ci/affected.py halterio-mobile-link <<< "$crates" | grep -qx 'run=false'; then
  emit android false
else
  emit android true
fi
