#!/usr/bin/env bash
# Runs ON the builder as the last thing before it is stopped
# (scripts/build-base-image.sh): takes Boat's own token for the builder off the
# disk, and fails if that or any credential file is still there.
#
#   bash scrub.sh credentials.txt boats-own.txt
#
# Both are paths relative to the home, one a line: HOME_CREDENTIALS in
# crates/harness/src/sandbox.rs, and the files of those names that are fine.
#
# Boat gives every machine a token of its own, also with --no-env: in
# ~/.ascii/host-token and, in plain text, in ~/.bashrc. It is good for that one
# machine and for three months, and names the Boat account. Boat's docs don't
# say that sharing a snapshot removes it. A machine made from the image gets
# its own.
set -euo pipefail

LIST="${1:?usage: scrub.sh credentials.txt boats-own.txt}"
OWN="${2:?usage: scrub.sh credentials.txt boats-own.txt}"
die() { printf 'scrub: %s\n' "$*" >&2; exit 1; }
[[ -s "$LIST" && -s "$OWN" ]] || die "no list of credential files"

rm -f "$HOME/.ascii/host-token"
sed -i '/^# ASCII TOKEN START$/,/^# ASCII TOKEN END$/d' "$HOME/.bashrc"
# Grok's installer copies ~/.bashrc before it adds its lines, token and all.
rm -f "$HOME"/.bashrc.bak.*

# boats-own.txt: what Boat puts on every machine under names of that list, none
# of it a secret (looked at 2026-12-29): its model list, server address and
# desktop tool, an empty Chrome profile and keyring, the public key it comes in
# with. Two of them could come to hold one, so those are looked into.
found=""
while IFS= read -r rel; do
  [[ -n "$rel" && -e "$HOME/$rel" ]] || continue
  while IFS= read -r file; do
    grep -qxF -- "${file#"$HOME/"}" "$OWN" || found+=" $file"
  done < <(find "$HOME/$rel" ! -type d)
done <"$LIST"
if [[ -e "$HOME/.claude.json" ]]; then
  jq -e 'has("oauthAccount") or has("primaryApiKey") or has("customApiKeyResponses") | not' "$HOME/.claude.json" >/dev/null \
    || found+=" $HOME/.claude.json"
fi
# An entry of a keyring is a numbered section.
if grep -qs '^\[[0-9]' "$HOME/.local/share/keyrings/Default_keyring.keyring"; then found+=" the keyring"; fi
[[ -z "$found" ]] || die "credential files on the builder:$found"

# The token itself, wherever else it may be: the middle part of one begins with
# {"type":"box-scope, in base64. File names only, never the token. Boat's own
# service keeps a copy in /opt/ascii-agent, which no snapshot has
# (build-base-image.sh looks).
sudo -n true || die "can't look at the whole disk without sudo"
copies="$(sudo grep -rlE -D skip --exclude-dir=ascii-agent 'eyJ0eXBlIjoiYm94LXNjb3Bl[A-Za-z0-9_-]{20,}' \
  /home /root /etc /opt /srv /usr/local /var 2>/dev/null || true)"
[[ -z "$copies" ]] || die "Boat's token for the builder is still in: $copies"
sync
echo "scrubbed" >&2
