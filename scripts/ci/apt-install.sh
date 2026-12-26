#!/usr/bin/env bash
# Install apt packages from a user-owned, cacheable .deb directory with
# stall-resistant retries and per-phase timestamps.
#   usage: APT_DEB_DIR=~/apt-debs [APT_RECOMMENDS=1] apt-install.sh pkg...
# Hosted-runner apt mirrors occasionally stall for minutes (observed 7-14 min
# for a ~400 MB install); a bounded download retry + actions/cache of the .debs
# makes the common case ~20 s and the bad case bounded.
set -uo pipefail
dir=${APT_DEB_DIR:-$HOME/apt-debs}
mkdir -p "$dir/partial"
export DEBIAN_FRONTEND=noninteractive
ts() { while IFS= read -r l; do printf '[%(%T)T] %s\n' -1 "$l"; done; }
log() { printf '[%(%T)T] apt-install: %s\n' -1 "$*"; }

# No docs/man/locales, no fsync: faster unpack.
printf '%s\n' force-unsafe-io 'path-exclude=/usr/share/doc/*' 'path-exclude=/usr/share/man/*' \
  'path-exclude=/usr/share/locale/*' 'path-exclude=/usr/share/info/*' | sudo tee /etc/dpkg/dpkg.cfg.d/90ci >/dev/null
sudo rm -f /var/lib/man-db/auto-update

APT=(-y -o Acquire::Retries=3 -o Acquire::http::Timeout=15 -o Acquire::Languages=none
     -o "Dir::Cache::archives=$dir" -o APT::Sandbox::User=root -o DPkg::Lock::Timeout=120)
[ "${APT_RECOMMENDS:-0}" = 1 ] || APT+=(--no-install-recommends)

log "cached debs: $(ls "$dir"/*.deb 2>/dev/null | wc -l)"

# Only Ubuntu packages are needed; unrelated runner repositories can be out of
# sync. The runner's own Ubuntu mirror first. When its index download stalls
# (2026-11-26: every `apt-get update` on the Linux runners hung past its
# timeout for hours, where it normally takes ~13 s, and the install then found
# no packages at all), Ubuntu's own archive. The install reads the same
# sources: it can't find the lists of sources it isn't given.
runner_src=/etc/apt/sources.list.d/ubuntu.sources

# Ubuntu's own archive for this release and architecture, as a deb822 file.
archive_src() {
  local file codename main security
  file=$(mktemp -d)/ubuntu-archive.sources
  # shellcheck disable=SC1091
  codename=$(. /etc/os-release && echo "$VERSION_CODENAME")
  if grep -q 'ubuntu-ports' "$runner_src" 2>/dev/null; then
    main=http://ports.ubuntu.com/ubuntu-ports
    security=$main
  else
    main=http://archive.ubuntu.com/ubuntu
    security=http://security.ubuntu.com/ubuntu
  fi
  cat >"$file" <<SOURCES
Types: deb
URIs: $main
Suites: $codename $codename-updates $codename-backports
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg

Types: deb
URIs: $security
Suites: $codename-security
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
SOURCES
  echo "$file"
}

mirrors() { grep -h '^URIs:' "$1" 2>/dev/null | awk '{print $2}' | sort -u | tr '\n' ' '; }

update() {
  log "update from $(mirrors "$1")"
  # -q, not -qq: the Hit/Get lines show which index a stall is on. Without
  # --error-on=any, an index that fails to download is only a warning and
  # the update exits 0 with no lists.
  sudo timeout 60 apt-get update -q --error-on=any -o Acquire::Retries=2 -o Acquire::http::Timeout=15 \
    -o Dir::Etc::sourcelist="$1" -o Dir::Etc::sourceparts="-" 2>&1 | ts
  return "${PIPESTATUS[0]}"
}

src=""
for candidate in "$runner_src" "$runner_src" archive; do
  [ "$candidate" = archive ] && candidate=$(archive_src)
  if update "$candidate"; then
    src=$candidate
    break
  fi
  log "update failed"
done
[ -n "$src" ] || { log "no Ubuntu mirror answered: giving up"; exit 1; }
APT+=(-o "Dir::Etc::sourcelist=$src" -o "Dir::Etc::sourceparts=-")

ok=0
for attempt in 1 2 3 4; do
  log "download attempt $attempt"
  sudo timeout 150 apt-get install "${APT[@]}" --download-only "$@" 2>&1 | ts
  if [ "${PIPESTATUS[0]}" = 0 ]; then ok=1; break; fi
done
[ "$ok" = 1 ] || { log "download failed"; exit 1; }
log "install"
sudo apt-get install "${APT[@]}" -qq "$@" 2>&1 | ts
rc=${PIPESTATUS[0]}
log "done rc=$rc"
exit "$rc"
