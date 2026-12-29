#!/bin/sh
# Halterio (native) headless installer.
#
#   curl -fsSL https://api.halterio.com/install.sh | sh
#
# Installs the native binary (requires the system ALSA runtime) to
# ~/.halterio/app, puts `halterio` on PATH, adds a launcher entry and icon under
# $XDG_DATA_HOME (default ~/.local/share), and runs it as a local-only
# systemd user service that survives reboots. Signing in is optional and
# enables sync after a restart. Re-running
# upgrades in place; ~/.halterio state is preserved.
#
# The binary ships with production endpoints baked in: no HALTERIO_EDGE_URL or
# client-id configuration needed. Overrides (if any) go in ~/.halterio/env.
#
# It installs a release only when the release manifest's signature verifies
# against Halterio's release key and the tarball matches the manifest's
# sha256. That needs OpenSSL 3 or newer (`openssl`), which current
# distributions have. It refuses a release older than the one this script was
# published with, and one older than the Halterio already installed (unless
# HALTERIO_ALLOW_OLDER=1).
set -eu

BASE="${HALTERIO_BASE_URL:-https://api.halterio.com}"

release_keys="${HALTERIO_RELEASE_KEYS:-Rf1yCuY7pbjpwdhfz5xSWAvlCAh6Rn1u0G9wk+MB0bw= YC/k+nmGrenOJz1bhClfUspr48hU7FuFN2EIXaqtCGI=}"
release_min="${HALTERIO_RELEASE_MIN:-0.14.0}"
# --- release checks (edge/src/release-keys.ts; keep install.sh's copy equal) ---
release_verify() {
  command -v openssl >/dev/null 2>&1 || { echo "openssl is needed to check the release signature" >&2; return 1; }
  openssl pkeyutl -help 2>&1 | grep -q rawin || { echo "OpenSSL 3 or newer is needed to check the release signature" >&2; return 1; }
  rv_dir="$(mktemp -d)" || return 1
  rv_ok=1
  while IFS= read -r rv_sig || [ -n "$rv_sig" ]; do
    [ -n "$rv_sig" ] || continue
    printf '%s' "$rv_sig" | openssl base64 -d -A >"$rv_dir/sig" 2>/dev/null || continue
    for rv_key in $release_keys; do
      printf -- '-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEA%s\n-----END PUBLIC KEY-----\n' "$rv_key" >"$rv_dir/key.pem"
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
  tr -d ' \t\r\n' <"$1" | sed -n 's/.*"version":"\([^"]*\)".*/\1/p'
}
release_check() {
  rc_want="$(tr -d ' \t\r\n' <"$1" | awk -v key='"'"$2"'":{"sha256":"' '{ i = index($0, key); if (i) print substr($0, i + length(key), 64) }')"
  case "$rc_want" in
    "" | *[!0-9a-f]*) echo "the release manifest has no checksum for $2" >&2; return 1 ;;
  esac
  [ "${#rc_want}" = 64 ] || { echo "the release manifest has no checksum for $2" >&2; return 1; }
  if command -v sha256sum >/dev/null 2>&1; then
    rc_got="$(sha256sum "$3" | cut -d' ' -f1)"
  else
    rc_got="$(openssl dgst -sha256 -r "$3" | cut -d' ' -f1)"
  fi
  [ "$rc_got" = "$rc_want" ] || { echo "$2 doesn't match the release manifest's checksum" >&2; return 1; }
}
# --- end of release checks ---


# --- platform ---------------------------------------------------------------
os="$(uname -s)"
arch="$(uname -m)"
case "$os" in
  Linux) plat=linux ;;
  Darwin)
    echo "halterio install: on macOS, download the desktop app instead:" >&2
    echo "  $BASE/releases/latest.txt → $BASE/releases/halterio-<version>-macos-arm64.dmg" >&2
    exit 1
    ;;
  *)
    echo "halterio install: unsupported OS '$os' — only Linux for now." >&2
    exit 1
    ;;
esac
case "$arch" in
  x86_64 | amd64) arch=x86_64 ;;
  aarch64 | arm64) arch=aarch64 ;;
  *)
    echo "halterio install: unsupported architecture '$arch'." >&2
    exit 1
    ;;
esac

# --- download ----------------------------------------------------------------
# The newest release, from its signed manifest.
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
release_manifest "$BASE" manifest.json "$tmp" \
  || { echo "halterio install: couldn't verify the release; nothing was installed." >&2; exit 1; }
ver="$(release_version "$tmp/manifest")"
case "$ver" in
  "" | *[!A-Za-z0-9._+-]*) echo "halterio install: bad release version '$ver'" >&2; exit 1 ;;
esac
file="halterio-$ver-$plat-$arch.tar.gz"
data_root="$HOME/.halterio"
app_root="$data_root/app"
dest="$app_root/$ver"

installed="$(readlink "$app_root/current" 2>/dev/null || true)"
installed="${installed##*/}"
if [ "${HALTERIO_ALLOW_OLDER:-}" != 1 ] && ! release_at_least "$ver" "$installed"; then
  echo "halterio install: Halterio $installed is installed, and the release server offers the older $ver. Nothing was changed." >&2
  echo "To install $ver anyway, set HALTERIO_ALLOW_OLDER=1 and run this again." >&2
  exit 1
fi

if [ -x "$dest/halterio" ]; then
  echo "halterio $ver already downloaded — relinking."
else
  echo "downloading halterio $ver ($plat-$arch)…"
  curl -fSL --progress-bar "$BASE/releases/$file" -o "$tmp/$file"
  release_check "$tmp/manifest" "$file" "$tmp/$file" \
    || { echo "halterio install: the download doesn't match the signed release; nothing was installed." >&2; exit 1; }
  # Unpacked beside its final name, so an interrupted unpack never looks installed.
  mkdir -p "$app_root" "$tmp/unpacked"
  tar -xzf "$tmp/$file" -C "$tmp/unpacked" --strip-components=1
  rm -rf "$dest"
  mv "$tmp/unpacked" "$dest"
fi

# Probe before changing a working installation or starting its service. The
# desktop and headless modes share one binary, including CPAL's ALSA linkage.
if ! "$dest/halterio" --version >/dev/null; then
  echo "halterio install: the downloaded executable could not start; see the loader error above." >&2
  echo "Install the missing runtime libraries (including ALSA, libasound.so.2), then rerun this installer." >&2
  exit 1
fi

ln -sfn "$dest" "$app_root/current"
mkdir -p "$HOME/.local/bin"
ln -sf "$app_root/current/halterio" "$HOME/.local/bin/halterio"

# --- desktop entry -------------------------------------------------------------
# Launchers list Halterio through a per-user .desktop entry. The one in the tarball
# says `Exec=halterio` and `TryExec=halterio`, which only resolve when ~/.local/bin is
# on the PATH of the desktop session (often not, e.g. a bare Wayland + fuzzel
# setup) and TryExec then hides the entry outright. So write it with absolute
# paths through the `current` symlink, which keeps working across updates. The
# icon is referenced by path too: the only artwork is 1024x1024, a size the
# hicolor theme doesn't index, so a name lookup alone can come up empty.
# (Duplicated in scripts/package-linux.sh's install.sh; keep the two in sync.)
install_desktop_entry() {
  src="$1"
  app="$2"
  [ -f "$src/halterio.desktop" ] && [ -f "$src/halterio.png" ] || return 1
  case "${XDG_DATA_HOME:-}" in
    /*) data_home="$XDG_DATA_HOME" ;;
    *) data_home="$HOME/.local/share" ;;
  esac
  apps_dir="$data_home/applications"
  icon_dir="$data_home/icons/hicolor/1024x1024/apps"
  bin="$app/current/halterio"
  icon="$app/current/halterio.png"
  # Desktop Entry `Exec` quoting: double-quote an argument with reserved
  # characters, backslash-escape ", `, $ and \ inside, then double every
  # backslash again for the file's own string escaping. `%` must be `%%`.
  case "$bin" in
    *[!A-Za-z0-9_./-]*)
      exec_bin="\"$(printf '%s' "$bin" | sed -e 's/\\/\\\\\\\\/g' -e 's/["`$]/\\\\&/g' -e 's/%/%%/g')\""
      ;;
    *) exec_bin="$bin" ;;
  esac
  try_bin="$(printf '%s' "$bin" | sed 's/\\/\\\\/g')"
  icon_val="$(printf '%s' "$icon" | sed 's/\\/\\\\/g')"

  mkdir -p "$apps_dir" "$icon_dir" || return 1
  # Write beside the final name, then rename, so a launcher watching the
  # directory never reads a half-written entry (a leading dot is ignored).
  # Not `tmp`: sh has no `local`, and the curl installer's EXIT trap removes
  # its download dir through `$tmp`.
  entry_tmp="$apps_dir/.halterio.desktop.$$"
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      Exec=*) printf 'Exec=%s %%u\n' "$exec_bin" ;;
      TryExec=*) printf 'TryExec=%s\n' "$try_bin" ;;
      Icon=*) printf 'Icon=%s\n' "$icon_val" ;;
      *) printf '%s\n' "$line" ;;
    esac
  done <"$src/halterio.desktop" >"$entry_tmp" || { rm -f "$entry_tmp"; return 1; }
  mv -f "$entry_tmp" "$apps_dir/halterio.desktop" || { rm -f "$entry_tmp"; return 1; }
  cp "$src/halterio.png" "$icon_dir/.halterio.png.$$" \
    && mv -f "$icon_dir/.halterio.png.$$" "$icon_dir/halterio.png" || return 1

  # Best-effort cache refresh; both tools are optional. The icon cache is only
  # refreshed, never created: a user-level hicolor cache nobody else maintains
  # would hide icons other apps later install there, and the entry above
  # references the icon by path anyway.
  command -v update-desktop-database >/dev/null 2>&1 \
    && update-desktop-database "$apps_dir" >/dev/null 2>&1 || true
  [ -f "$data_home/icons/hicolor/icon-theme.cache" ] \
    && command -v gtk-update-icon-cache >/dev/null 2>&1 \
    && gtk-update-icon-cache -q -t -f "$data_home/icons/hicolor" >/dev/null 2>&1 || true
  return 0
}
# A missing desktop entry must never fail an otherwise good install.
install_desktop_entry "$dest" "$app_root" \
  || echo "warn: could not install the desktop entry — Halterio won't appear in application launchers"

# --- service -----------------------------------------------------------------
# The daemon is useful before auth: without a saved session it serves the local
# profile. Login only changes which profile the next daemon start selects.

service=manual
if command -v systemctl >/dev/null 2>&1 && [ -n "${XDG_RUNTIME_DIR:-}" ]; then
  mkdir -p "$HOME/.config/systemd/user"
  cat >"$HOME/.config/systemd/user/halterio.service" <<'UNIT'
[Unit]
Description=Halterio native headless engine
After=network-online.target
StartLimitIntervalSec=60
StartLimitBurst=5

[Service]
ExecStart=%h/.halterio/app/current/halterio headless
Restart=on-failure
RestartSec=5
EnvironmentFile=-%h/.halterio/env

[Install]
WantedBy=default.target
UNIT
  systemctl --user daemon-reload
  systemctl --user enable halterio
  systemctl --user restart halterio
  service=running
  # Keep the user manager (and the engine) running without an active login.
  loginctl enable-linger "$USER" 2>/dev/null \
    || sudo -n loginctl enable-linger "$USER" 2>/dev/null \
    || echo "warn: could not enable linger — the engine stops when you log out (run: sudo loginctl enable-linger $USER)"
else
  echo "warn: systemd user session not available — run the engine manually with: halterio headless"
fi

# --- agent CLIs ---------------------------------------------------------------
command -v claude >/dev/null 2>&1 || \
  echo "note: Claude Code CLI not found — install it with: curl -fsSL https://claude.ai/install.sh | bash"

case ":$PATH:" in
  *":$HOME/.local/bin:"*) path_hint="" ;;
  *) path_hint=' (add ~/.local/bin to your PATH)' ;;
esac

echo ""
echo "✓ halterio $ver installed$path_hint"
echo ""
case "$service" in
  running)
    echo "the engine is running with the new version (local-only unless sync is enabled)."
    echo "  systemctl --user status halterio    check the service"
    echo ""
    echo "optional sync (local sessions stay local):"
    echo "  systemctl --user stop halterio"
    echo "  halterio login"
    echo "  systemctl --user restart halterio"
    ;;
  manual)
    echo "next: run the local-only engine with \`halterio headless\`."
    echo "optional sync: run \`halterio login\` before starting the engine."
    ;;
esac
