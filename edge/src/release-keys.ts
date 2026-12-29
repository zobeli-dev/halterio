/**
 * The release signing keys the shell installers trust (SC-1, SC-3/C-04):
 * `install.sh` (a copy of the shell below, kept equal by a test) and the
 * Cloud install scripts (install-script.ts, computer-script.ts) accept a
 * release only when `manifest.json` carries a signature (`manifest.json.sig`,
 * base64 Ed25519, one per line) from one of these keys, and a tarball only
 * when it matches that manifest's sha256. The same keys are pinned in the app
 * (crates/update/src/signing.rs); a test checks the lists agree.
 *
 * Raw 32-byte Ed25519 public keys, base64. To rotate: add the new key in both
 * places, publish releases signed by both keys, then drop the old one.
 */
export const RELEASE_PUBLIC_KEYS: readonly string[] = [
  "Rf1yCuY7pbjpwdhfz5xSWAvlCAh6Rn1u0G9wk+MB0bw=",
  // Backup, kept offline (review F1-7).
  "YC/k+nmGrenOJz1bhClfUspr48hU7FuFN2EIXaqtCGI=",
];

/**
 * The oldest release the installers take. A signature says a release is
 * Halterio's, not that it is the newest, so whoever holds the release bucket
 * could keep offering an old one with a hole since fixed. This comes from the
 * edge's own code, which they can't change. After each release: set it to
 * that release and deploy the edge (docs/guides/releasing.md). A test fails
 * when it is more than one release behind.
 */
export const RELEASE_MIN_VERSION = "0.14.0";

const KEY_RE = /^[A-Za-z0-9+/]{43}=$/;

/**
 * The keys an install script gets: the pinned ones, plus
 * `RELEASE_DEV_PUBLIC_KEYS` (comma- or space-separated) under dev auth only,
 * for `scripts/cloud-dev.sh`'s throwaway-signed builds. Production ignores it.
 */
export const releaseKeys = (env: { AUTH_MODE?: string; RELEASE_DEV_PUBLIC_KEYS?: string }): string[] => {
  const dev =
    env.AUTH_MODE === "dev"
      ? (env.RELEASE_DEV_PUBLIC_KEYS ?? "").split(/[\s,]+/).filter((key) => KEY_RE.test(key))
      : [];
  return [...RELEASE_PUBLIC_KEYS, ...dev];
};

/** `HALTERIO_RELEASE_KEYS='…'` for a command, when it differs from the default. */
export const releaseKeysAssignment = (keys: readonly string[]): string[] => {
  for (const key of keys) if (!KEY_RE.test(key)) throw new Error("bad release key");
  const same = keys.length === RELEASE_PUBLIC_KEYS.length && keys.every((key, i) => key === RELEASE_PUBLIC_KEYS[i]);
  return same ? [] : [`HALTERIO_RELEASE_KEYS='${keys.join(" ")}'`];
};

/**
 * POSIX sh helpers shared by the installers. `release_keys` must be set (the
 * base64 keys, space-separated), and `release_min`. Verification needs
 * OpenSSL 3 or newer (`pkeyutl -rawin`); the base image and every supported
 * distro have it.
 *
 *   release_at_least <version> <other>  whether it is <other> or newer, by
 *       the three numbers;
 *   release_manifest <releases base URL> <manifest name> <dir>
 *       downloads <name> and <name>.sig into <dir>/manifest(.sig), checks the
 *       signature, and that the release is `release_min` or newer;
 *   release_version <manifest>          the signed version;
 *   release_check <manifest> <file name> <path>
 *       checks <path> against the manifest's sha256 for <file name>.
 */
export const RELEASE_VERIFY_SH = `# --- release checks (edge/src/release-keys.ts; keep install.sh's copy equal) ---
release_verify() {
  command -v openssl >/dev/null 2>&1 || { echo "openssl is needed to check the release signature" >&2; return 1; }
  openssl pkeyutl -help 2>&1 | grep -q rawin || { echo "OpenSSL 3 or newer is needed to check the release signature" >&2; return 1; }
  rv_dir="$(mktemp -d)" || return 1
  rv_ok=1
  while IFS= read -r rv_sig || [ -n "$rv_sig" ]; do
    [ -n "$rv_sig" ] || continue
    printf '%s' "$rv_sig" | openssl base64 -d -A >"$rv_dir/sig" 2>/dev/null || continue
    for rv_key in $release_keys; do
      printf -- '-----BEGIN PUBLIC KEY-----\\nMCowBQYDK2VwAyEA%s\\n-----END PUBLIC KEY-----\\n' "$rv_key" >"$rv_dir/key.pem"
      if openssl pkeyutl -verify -pubin -inkey "$rv_dir/key.pem" -rawin -in "$1" -sigfile "$rv_dir/sig" >/dev/null 2>&1; then
        rv_ok=0
        break 2
      fi
    done
  done <"$2"
  rm -rf "$rv_dir"
  [ "$rv_ok" = 0 ] || echo "the release manifest's signature doesn't match Halterio's release key" >&2
  return "$rv_ok"
}
release_manifest() {
  if ! curl -fsSL --retry 3 -o "$3/manifest" "$1/releases/$2" || ! curl -fsSL --retry 3 -o "$3/manifest.sig" "$1/releases/$2.sig"; then
    echo "couldn't download the release manifest $2 and its signature" >&2
    return 1
  fi
  release_verify "$3/manifest" "$3/manifest.sig" || return 1
  rm_ver="$(release_version "$3/manifest")"
  release_at_least "$rm_ver" "$release_min" && return 0
  echo "the release server offers Halterio $rm_ver, but $release_min is out: it may be holding back newer releases" >&2
  return 1
}
release_at_least() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    split(a, x, /[.+-]/); split(b, y, /[.+-]/)
    for (i = 1; i <= 3; i++) if (x[i] + 0 != y[i] + 0) exit !(x[i] + 0 > y[i] + 0)
    exit 0
  }'
}
release_version() {
  tr -d ' \\t\\r\\n' <"$1" | sed -n 's/.*"version":"\\([^"]*\\)".*/\\1/p'
}
release_check() {
  rc_want="$(tr -d ' \\t\\r\\n' <"$1" | awk -v key='"'"$2"'":{"sha256":"' '{ i = index($0, key); if (i) print substr($0, i + length(key), 64) }')"
  case "$rc_want" in
    "" | *[!0-9a-f]*) echo "the release manifest has no checksum for $2" >&2; return 1 ;;
  esac
  [ "\${#rc_want}" = 64 ] || { echo "the release manifest has no checksum for $2" >&2; return 1; }
  if command -v sha256sum >/dev/null 2>&1; then
    rc_got="$(sha256sum "$3" | cut -d' ' -f1)"
  else
    rc_got="$(openssl dgst -sha256 -r "$3" | cut -d' ' -f1)"
  fi
  [ "$rc_got" = "$rc_want" ] || { echo "$2 doesn't match the release manifest's checksum" >&2; return 1; }
}
# --- end of release checks ---
`;

/** `release_keys=…` with the pinned keys and `release_min=…`, overridable by
 * HALTERIO_RELEASE_KEYS and HALTERIO_RELEASE_MIN. */
export const RELEASE_KEYS_SH = `release_keys="\${HALTERIO_RELEASE_KEYS:-${RELEASE_PUBLIC_KEYS.join(" ")}}"
release_min="\${HALTERIO_RELEASE_MIN:-${RELEASE_MIN_VERSION}}"`;
