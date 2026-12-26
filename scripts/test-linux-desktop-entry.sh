#!/usr/bin/env bash
# Offline check that both Linux installers (the curl one in edge/src/install.sh
# and the install.sh scripts/package-linux.sh puts in the tarball) write a
# launcher entry with absolute paths plus the icon, idempotently, under a
# throwaway HOME. Nothing touches the network, systemd, or the real home.
#
# Usage: scripts/test-linux-desktop-entry.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
VERSION=9.9.9
fail() { echo "FAIL: $*" >&2; exit 1; }

# A fake release: the tarball layout package-linux.sh produces, minus the real
# binary. `uname` is shimmed so the curl installer also runs on a macOS dev box.
PKG="halterio-$VERSION-linux-x86_64"
mkdir -p "$WORK/site/releases" "$WORK/pkg/$PKG" "$WORK/shim"
printf '#!/bin/sh\nexit 0\n' >"$WORK/pkg/$PKG/halterio"
chmod 755 "$WORK/pkg/$PKG/halterio"
cp "$ROOT/dist/halterio.desktop" "$WORK/pkg/$PKG/halterio.desktop"
printf 'not-really-a-png' >"$WORK/pkg/$PKG/halterio.png"
echo "$VERSION" >"$WORK/site/releases/latest.txt"
tar -czf "$WORK/site/releases/$PKG.tar.gz" -C "$WORK/pkg" "$PKG"
printf '#!/bin/sh\ncase "$1" in -s) echo Linux ;; -m) echo x86_64 ;; *) exec /usr/bin/uname "$@" ;; esac\n' >"$WORK/shim/uname"
chmod 755 "$WORK/shim/uname"

# The curl installer installs only a signed release: sign the fake one with a
# throwaway key it's told to trust. Needs OpenSSL 3 (Homebrew's on macOS).
OPENSSL=""
for candidate in /opt/homebrew/bin/openssl /usr/local/opt/openssl@3/bin/openssl /usr/bin/openssl; do
  if [ -x "$candidate" ] && "$candidate" pkeyutl -help 2>&1 | grep -q rawin; then OPENSSL="$candidate"; break; fi
done
[ -n "$OPENSSL" ] || fail "OpenSSL 3 or newer is needed"
ln -s "$OPENSSL" "$WORK/shim/openssl"
"$OPENSSL" genpkey -algorithm ed25519 -out "$WORK/release-key.pem"
RELEASE_KEY="$("$OPENSSL" pkey -in "$WORK/release-key.pem" -pubout -outform DER | tail -c 32 | "$OPENSSL" base64 -A)"
sha="$(cd "$WORK/site/releases" && "$OPENSSL" dgst -sha256 -r "$PKG.tar.gz" | cut -d' ' -f1)"
printf '{\n  "version": "%s",\n  "files": {\n    "%s.tar.gz": {\n      "sha256": "%s"\n    }\n  }\n}' \
  "$VERSION" "$PKG" "$sha" >"$WORK/site/releases/manifest.json"
OPENSSL="$OPENSSL" RELEASE_SIGNING_KEY_FILE="$WORK/release-key.pem" ALLOW_UNPINNED_KEY=1 \
  "$ROOT/scripts/sign-release-manifest.sh" "$WORK/site/releases/manifest.json" 2>/dev/null

# The tarball's install.sh lives in a heredoc inside package-linux.sh.
sed -n "/<<'INSTALL'/,/^INSTALL\$/p" "$ROOT/scripts/package-linux.sh" | sed '1d;$d' \
  | sed "s/__VERSION__/$VERSION/" >"$WORK/pkg/$PKG/install.sh"
chmod 755 "$WORK/pkg/$PKG/install.sh"

# The two copies of install_desktop_entry must stay identical.
fn_body() { sed -n '/^install_desktop_entry() {$/,/^}$/p' "$1"; }
[ -n "$(fn_body "$ROOT/edge/src/install.sh")" ] || fail "install_desktop_entry not found"
[ "$(fn_body "$ROOT/edge/src/install.sh")" = "$(fn_body "$ROOT/scripts/package-linux.sh")" ] \
  || fail "install_desktop_entry differs between edge/src/install.sh and scripts/package-linux.sh"

# run_curl HOME [ENV=VALUE ...] / run_tarball HOME [ENV=VALUE ...]
# Each run gets its own TMPDIR, which must be empty again afterwards (the curl
# installer's EXIT trap removes its download dir).
mkdir -p "$WORK/tmp"
run_curl() {
  local home="$1"; shift
  env -i HOME="$home" USER=tester PATH="$WORK/shim:/usr/bin:/bin" TMPDIR="$WORK/tmp" "$@" \
    HALTERIO_BASE_URL="file://$WORK/site" HALTERIO_RELEASE_KEYS="$RELEASE_KEY" \
    sh "$ROOT/edge/src/install.sh" >"$WORK/out.log" 2>&1 \
    || { cat "$WORK/out.log" >&2; fail "curl installer exited non-zero"; }
  [ -z "$(ls -A "$WORK/tmp")" ] || fail "curl installer left files in TMPDIR: $(ls -A "$WORK/tmp")"
}
run_tarball() {
  local home="$1"; shift
  env -i HOME="$home" USER=tester PATH="/usr/bin:/bin" TMPDIR="$WORK/tmp" "$@" \
    bash "$WORK/pkg/$PKG/install.sh" >"$WORK/out.log" 2>&1 \
    || { cat "$WORK/out.log" >&2; fail "tarball installer exited non-zero"; }
  [ -z "$(ls -A "$WORK/tmp")" ] || fail "tarball installer left files in TMPDIR: $(ls -A "$WORK/tmp")"
}

# check HOME DATA_HOME
check() {
  local home="$1" data="$2" entry="$2/applications/halterio.desktop"
  [ -f "$entry" ] || fail "missing $entry"
  [ -f "$data/icons/hicolor/1024x1024/apps/halterio.png" ] || fail "missing hicolor icon"
  # `$(...)` strips nothing needed here: paths in these tests have no newlines.
  grep -qxF "TryExec=$home/.halterio/app/current/halterio" "$entry" || fail "TryExec: $(grep '^TryExec' "$entry")"
  grep -qxF "Icon=$home/.halterio/app/current/halterio.png" "$entry" || fail "Icon: $(grep '^Icon' "$entry")"
  grep -qxF "StartupWMClass=halterio" "$entry" || fail "StartupWMClass changed"
  [ "$(grep -c '^\[Desktop Entry\]' "$entry")" = 1 ] || fail "duplicated entry"
  [ "$(grep -c '^Exec=' "$entry")" = 1 ] || fail "Exec lines"
  [ -z "$(find "$data" -name '.halterio*')" ] || fail "temp files left behind"
  # A user-level icon cache is only ever refreshed, never created.
  [ ! -e "$data/icons/hicolor/icon-theme.cache" ] || fail "created a hicolor icon cache"
  if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate "$entry" || fail "desktop-file-validate"
  fi
}

for installer in curl tarball; do
  run() { "run_$installer" "$@"; }

  # Default XDG location, then a re-run (how updates are installed) is stable.
  home="$WORK/$installer-a/home"; mkdir -p "$home"
  run "$home"
  check "$home" "$home/.local/share"
  grep -qxF "Exec=$home/.halterio/app/current/halterio %u" "$home/.local/share/applications/halterio.desktop" \
    || fail "$installer: Exec line"
  before="$(cat "$home/.local/share/applications/halterio.desktop")"
  run "$home"
  check "$home" "$home/.local/share"
  [ "$before" = "$(cat "$home/.local/share/applications/halterio.desktop")" ] || fail "$installer: re-run changed the entry"

  # XDG_DATA_HOME wins when absolute; a relative value is ignored per the spec.
  home="$WORK/$installer-b/home"; mkdir -p "$home"
  run "$home" XDG_DATA_HOME="$WORK/$installer-b/xdg"
  check "$home" "$WORK/$installer-b/xdg"
  [ ! -e "$home/.local/share/applications" ] || fail "$installer: wrote outside XDG_DATA_HOME"
  home="$WORK/$installer-c/home"; mkdir -p "$home"
  run "$home" XDG_DATA_HOME=relative/dir
  check "$home" "$home/.local/share"

  # A home with a space and characters the Exec key must quote and escape.
  home="$WORK/$installer-d/h o\$me\"x%y"; mkdir -p "$home"
  run "$home"
  check "$home" "$home/.local/share"
  # Spec: quote the argument, `\` before " and $ (doubled again for the file's
  # string escaping), and `%%` for a literal `%`.
  want="Exec=\"$WORK/$installer-d/"'h o\\$me\\"x%%y'"/.halterio/app/current/halterio\" %u"
  grep -qxF "$want" "$home/.local/share/applications/halterio.desktop" \
    || fail "$installer: Exec quoting: $(grep '^Exec=' "$home/.local/share/applications/halterio.desktop")"
  echo "ok: $installer installer"
done

# A release older than the installed one, or than the script's own oldest, is
# refused with its real signature; the installed one can be replaced on purpose.
older() {
  env -i HOME="$home" USER=tester PATH="$WORK/shim:/usr/bin:/bin" TMPDIR="$WORK/tmp" "$@" \
    HALTERIO_BASE_URL="file://$WORK/site" HALTERIO_RELEASE_KEYS="$RELEASE_KEY" \
    sh "$ROOT/edge/src/install.sh" >"$WORK/out.log" 2>&1
}
home="$WORK/older/home"; app="$home/.halterio/app"
mkdir -p "$app/99.10.0"; ln -s "$app/99.10.0" "$app/current"
if older; then fail "the curl installer went back to an older release"; fi
grep -q "Halterio 99.10.0 is installed" "$WORK/out.log" || { cat "$WORK/out.log" >&2; fail "older: wrong reason"; }
[ "$(readlink "$app/current")" = "$app/99.10.0" ] || fail "a refused older release was switched to"
if older HALTERIO_ALLOW_OLDER=1 HALTERIO_RELEASE_MIN=99.10.0; then fail "the curl installer took a release older than its oldest"; fi
grep -q "but 99.10.0 is out" "$WORK/out.log" || { cat "$WORK/out.log" >&2; fail "oldest: wrong reason"; }
older HALTERIO_ALLOW_OLDER=1 || { cat "$WORK/out.log" >&2; fail "HALTERIO_ALLOW_OLDER=1 was refused"; }
[ "$(readlink "$app/current")" = "$app/$VERSION" ] || fail "HALTERIO_ALLOW_OLDER=1 didn't switch"
echo "ok: the curl installer never goes back by itself"

# The curl installer installs nothing from a release that doesn't match its
# signed manifest, or whose manifest isn't signed by a trusted key.
refused() {
  local home="$WORK/refused-$1/home"; shift
  mkdir -p "$home"
  if env -i HOME="$home" USER=tester PATH="$WORK/shim:/usr/bin:/bin" TMPDIR="$WORK/tmp" "$@" \
    HALTERIO_BASE_URL="file://$WORK/site" sh "$ROOT/edge/src/install.sh" >"$WORK/out.log" 2>&1; then
    cat "$WORK/out.log" >&2
    fail "the curl installer accepted a release it should refuse"
  fi
  [ ! -e "$home/.halterio/app/$VERSION" ] || fail "a refused release was unpacked"
  [ -z "$(ls -A "$WORK/tmp")" ] || fail "curl installer left files in TMPDIR: $(ls -A "$WORK/tmp")"
}
# Only the pinned production key: the throwaway signature doesn't verify.
refused untrusted
grep -q "signature doesn't match" "$WORK/out.log" || { cat "$WORK/out.log" >&2; fail "untrusted: wrong reason"; }
# A changed tarball.
cp "$WORK/site/releases/$PKG.tar.gz" "$WORK/good.tar.gz"
printf 'x' >>"$WORK/site/releases/$PKG.tar.gz"
refused tampered HALTERIO_RELEASE_KEYS="$RELEASE_KEY"
grep -q "doesn't match the release manifest's checksum" "$WORK/out.log" || { cat "$WORK/out.log" >&2; fail "tampered: wrong reason"; }
cp "$WORK/good.tar.gz" "$WORK/site/releases/$PKG.tar.gz"
# No signature.
rm "$WORK/site/releases/manifest.json.sig"
refused unsigned HALTERIO_RELEASE_KEYS="$RELEASE_KEY"
echo "ok: the curl installer refuses unsigned or changed releases"
