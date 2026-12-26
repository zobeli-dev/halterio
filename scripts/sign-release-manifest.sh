#!/usr/bin/env bash
# Sign release manifests with the offline release key (SC-1):
#
#   scripts/sign-release-manifest.sh manifest.json manifest-0.9.3.json
#
# writes manifest.json.sig (and so on) next to each file: one base64 Ed25519
# signature over the file's exact bytes, on one line. crates/update, install.sh
# and the Cloud install scripts accept a manifest only with a signature from a
# pinned key (crates/update/src/signing.rs, edge/src/release-keys.ts).
#
# The private key is a PKCS#8 PEM in the release Mac's login Keychain: generic
# password, service `halterio-release-signing`, account `release`. `security -w`
# prints a multi-line value hex-encoded, so it's decoded here. The key is never
# written to disk.
#
# Env: RELEASE_SIGNING_KEY_FILE=<pem> signs with that key instead (tests and
#      dev rigs, with a throwaway key). ALLOW_UNPINNED_KEY=1 lets a key that
#      isn't pinned sign (only for those; releases must use the pinned key).
#      OPENSSL=<path> picks the OpenSSL 3+ binary (default: Homebrew's).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
die() { echo "sign-release-manifest: $*" >&2; exit 1; }
(( $# > 0 )) || die "usage: $0 <manifest>…"

OPENSSL="${OPENSSL:-}"
if [[ -z "$OPENSSL" ]]; then
  for candidate in /opt/homebrew/bin/openssl /usr/local/opt/openssl@3/bin/openssl openssl; do
    if command -v "$candidate" >/dev/null 2>&1; then OPENSSL="$candidate"; break; fi
  done
fi
[[ -n "$OPENSSL" ]] || die "OpenSSL 3 or newer is required (brew install openssl)"
"$OPENSSL" version | grep -Eq '^OpenSSL ([3-9]|[1-9][0-9])\.' \
  || die "$OPENSSL is $("$OPENSSL" version); Ed25519 signing needs OpenSSL 3 or newer"

if [[ -n "${RELEASE_SIGNING_KEY_FILE:-}" ]]; then
  key_pem="$(cat "$RELEASE_SIGNING_KEY_FILE")"
else
  raw="$(security find-generic-password -s halterio-release-signing -a release -w)" \
    || die "the release key isn't in the login Keychain (service halterio-release-signing)"
  case "$raw" in
    -----BEGIN*) key_pem="$raw" ;;
    *) key_pem="$(printf '%s' "$raw" | xxd -r -p)" ;;
  esac
  unset raw
fi
[[ "$key_pem" == "-----BEGIN PRIVATE KEY-----"* ]] || die "the release key isn't a PKCS#8 PEM"

# The key's public half, raw and base64, as the clients pin it.
public="$("$OPENSSL" pkey -in <(printf '%s\n' "$key_pem") -pubout -outform DER | tail -c 32 | "$OPENSSL" base64 -A)"
pinned="$(sed -n '/PINNED_RELEASE_KEYS/,/];/p' "$ROOT/crates/update/src/signing.rs" | grep -oE '"[A-Za-z0-9+/]{43}="' | tr -d '"')"
if ! grep -qxF "$public" <<<"$pinned"; then
  [[ "${ALLOW_UNPINNED_KEY:-}" == 1 ]] \
    || die "the signing key ($public) isn't one of the keys Halterio pins (crates/update/src/signing.rs)"
  echo "sign-release-manifest: signing with an unpinned key ($public); releases won't accept it" >&2
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
# SPKI DER for Ed25519 is a fixed 12-byte prefix (base64 MCowBQYDK2VwAyEA) and the key.
printf -- '-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEA%s\n-----END PUBLIC KEY-----\n' "$public" >"$work/public.pem"

for manifest in "$@"; do
  [[ -f "$manifest" ]] || die "no such file: $manifest"
  "$OPENSSL" pkeyutl -sign -inkey <(printf '%s\n' "$key_pem") -rawin -in "$manifest" -out "$work/sig.bin"
  [[ "$(wc -c <"$work/sig.bin" | tr -d ' ')" == 64 ]] || die "unexpected signature size for $manifest"
  # Check it the way the installers do before anything is uploaded.
  "$OPENSSL" pkeyutl -verify -pubin -inkey "$work/public.pem" -rawin -in "$manifest" \
    -sigfile "$work/sig.bin" >/dev/null || die "the signature of $manifest doesn't verify"
  { "$OPENSSL" base64 -A -in "$work/sig.bin"; echo; } >"$manifest.sig"
  echo "sign-release-manifest: signed $(basename "$manifest")" >&2
done
unset key_pem
