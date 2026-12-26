#!/usr/bin/env bash
# Runs ON a fresh Boat builder (scripts/build-base-image.sh copies it there with
# ipc-call.mjs and image-install.cmd) and turns it into the Cloud base image,
# HC12 (docs/design/halterio-cloud.md section 5, "Base image"):
#
#   - every supported harness (HarnessId::ALL minus the mock) at the pinned
#     versions below, linked into ~/.local/bin and /usr/local/bin in place of
#     Boat's lazy installers;
#   - the Halterio release, installed by the edge's own Cloud computer
#     installer in image mode (edge/src/cloud/computer-script.ts,
#     computerImageCommand): ~/.halterio/app/<ver>, /usr/local/bin/halterio and
#     halterio.service, enabled but never started;
#   - git, gh and build tools (Boat's image has them; checked here);
#   - no sign-ins, no identity, no history: checked, then scrubbed.
#
#   HALTERIO_VERSION=0.5.0 bash provision.sh
#
# With HALTERIO_TARBALL=<file> (a scripts/package-linux.sh package; HALTERIO_BUILD
# says what it was built from) that build is installed in place of the release
# download, in /opt/halterio: outside ~/.halterio/app, so the installer, here and
# on every machine made from the image, uses it as it is and never moves it to
# the newest release. HALTERIO_VERSION is then the version the binary reports.
# This is the dev image (scripts/build-dev-image.sh).
#
# Bump a pin by editing it here; the next release's image picks it up.
set -euo pipefail

: "${HALTERIO_VERSION:?HALTERIO_VERSION is required}"
HERE="$(cd "$(dirname "$0")" && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
# Installers talk on stdout; only the summary at the end goes there.
exec 3>&1 1>&2

# --- pins ---------------------------------------------------------------------
CLAUDE_CODE_VERSION=2.1.319                         # claude.ai/install.sh <version>
CODEX_VERSION=0.167.0                               # chatgpt.com/codex/install.sh --release
CURSOR_AGENT_VERSION=2026.11.05-86047df             # downloads.cursor.com/lab/<version>
DEVIN_VERSION=3000.14.30821                           # static.devin.ai/cli/<version>/setup.sh
GROK_VERSION=1.0.77                                 # x.ai/cli/install.sh <version>
HERMES_VERSION=0.23.0                               # tag v0.23.0 of NousResearch/hermes-agent
HERMES_COMMIT=2bd378ed1b8d6bf2192cb26e0a55ff3091e6bd19
PI_VERSION=1.5.0                                    # npm @earendil-works/pi-coding-agent
OPENCODE_VERSION=1.19.5                             # opencode.ai/install --version (OpenCode 1)
COPILOT_VERSION=1.0.125                             # npm @github/copilot (binary from its optional deps)
OMP_VERSION=19.8.6                                  # omp.sh/install --binary --ref v<version>
# Antigravity is an archive the engine itself pins and verifies (sha512); the
# release being installed downloads it into ~/.halterio/adapters below.

# The CLIs the harnesses run, as Boat's image names them in /usr/local/bin.
CLIS=(claude codex cursor-agent agent devin grok hermes hermes-acp hermes-agent pi opencode copilot omp)

log() { printf '\n· %s\n' "$*" >&2; }
die() { printf 'provision: %s\n' "$*" >&2; exit 1; }
export PATH="$HOME/.local/bin:$HOME/.opencode/bin:$HOME/.grok/bin:/usr/local/bin:/usr/bin:/bin"
export DEBIAN_FRONTEND=noninteractive
mkdir -p "$HOME/.local/bin"

[[ "$(id -un)" == user ]] || die "run as Boat's user, not $(id -un)"
[[ ! -e "$HOME/.halterio" ]] || die "~/.halterio exists: this isn't a fresh builder"

# --- tools ----------------------------------------------------------------------
log "tools"
missing=()
for pkg in build-essential pkg-config libssl-dev git curl unzip; do
  dpkg -s "$pkg" >/dev/null 2>&1 || missing+=("$pkg")
done
if ((${#missing[@]})); then
  sudo apt-get update -q
  sudo apt-get install -y -q "${missing[@]}"
fi
for tool in git gh curl node npm jq make cc openssl; do
  command -v "$tool" >/dev/null || die "the image has no $tool"
done

# Boat's lazy installers (/usr/local/bin shims that install on first use) and
# its own npm copies of some harnesses go first, so nothing below runs them and
# every PATH finds the pinned install.
for cli in "${CLIS[@]}"; do
  f="/usr/local/bin/$cli"
  if [[ -L "$f" ]] || { [[ -f "$f" ]] && grep -q ascii-harness-shim "$f"; }; then
    sudo rm -f "$f"
  fi
done

# --- harnesses --------------------------------------------------------------------
fetch() { curl -fsSL --retry 3 "$1" -o "$2"; }

log "Claude Code $CLAUDE_CODE_VERSION"
fetch https://claude.ai/install.sh "$WORK/claude.sh"
bash "$WORK/claude.sh" "$CLAUDE_CODE_VERSION" </dev/null

log "Codex $CODEX_VERSION"
fetch https://chatgpt.com/codex/install.sh "$WORK/codex.sh"
sh "$WORK/codex.sh" --release "$CODEX_VERSION" </dev/null

# Grok before Cursor: Grok's installer also links ~/.local/bin/agent, which is
# Cursor's command name.
log "Grok $GROK_VERSION"
fetch https://x.ai/cli/install.sh "$WORK/grok.sh"
bash "$WORK/grok.sh" "$GROK_VERSION" </dev/null
ln -sfn "$HOME/.grok/bin/grok" "$HOME/.local/bin/grok"

log "Cursor Agent $CURSOR_AGENT_VERSION"
# What cursor.com/install does, at a pinned version (the script hard-codes the
# current one).
case "$(uname -m)" in x86_64 | amd64) carch=x64 ;; aarch64 | arm64) carch=arm64 ;; *) die "unsupported $(uname -m)" ;; esac
cdir="$HOME/.local/share/cursor-agent/versions/$CURSOR_AGENT_VERSION"
mkdir -p "$cdir.tmp"
curl -fsSL --retry 3 "https://downloads.cursor.com/lab/$CURSOR_AGENT_VERSION/linux/$carch/agent-cli-package.tar.gz" \
  | tar --strip-components=1 -xzf - -C "$cdir.tmp"
rm -rf "$cdir"
mv "$cdir.tmp" "$cdir"
ln -sfn "$cdir/cursor-agent" "$HOME/.local/bin/cursor-agent"
ln -sfn "$cdir/cursor-agent" "$HOME/.local/bin/agent"

log "Devin $DEVIN_VERSION"
fetch "https://static.devin.ai/cli/$DEVIN_VERSION/setup.sh" "$WORK/devin.sh"
# The script ends with `devin setup`, an interactive sign-in, which fails here
# by design; the install itself is checked by version below.
bash "$WORK/devin.sh" </dev/null || true

log "Hermes $HERMES_VERSION"
fetch https://hermes-agent.nousresearch.com/install.sh "$WORK/hermes.sh"
bash "$WORK/hermes.sh" --commit "$HERMES_COMMIT" --non-interactive --skip-browser </dev/null

log "Pi $PI_VERSION"
npm install -g --prefix "$HOME/.local" --ignore-scripts --no-fund --no-audit \
  "@earendil-works/pi-coding-agent@$PI_VERSION"

log "OpenCode $OPENCODE_VERSION"
fetch https://opencode.ai/install "$WORK/opencode.sh"
bash "$WORK/opencode.sh" --version "$OPENCODE_VERSION" --no-modify-path </dev/null
ln -sfn "$HOME/.opencode/bin/opencode" "$HOME/.local/bin/opencode"

log "GitHub Copilot $COPILOT_VERSION"
npm install -g --prefix "$HOME/.local" --ignore-scripts --no-fund --no-audit \
  "@github/copilot@$COPILOT_VERSION"

log "oh-my-pi $OMP_VERSION"
fetch https://omp.sh/install "$WORK/omp.sh"
sh "$WORK/omp.sh" --binary --ref "v$OMP_VERSION" </dev/null

for cli in "${CLIS[@]}"; do
  if [[ -e "$HOME/.local/bin/$cli" ]]; then sudo ln -sfn "$HOME/.local/bin/$cli" "/usr/local/bin/$cli"; fi
done

log "versions"
check() { # check CLI PIN
  local out
  out="$("$1" --version 2>&1 | head -n 3)" || die "$1 --version failed: $out"
  [[ "$out" == *"$2"* ]] || die "$1 is '$out', not $2"
  printf '  %-13s %s\n' "$1" "$(head -n 1 <<<"$out")" >&2
}
check_harnesses() {
  check claude "$CLAUDE_CODE_VERSION"
  check codex "$CODEX_VERSION"
  check cursor-agent "$CURSOR_AGENT_VERSION"
  check devin "$DEVIN_VERSION"
  check grok "$GROK_VERSION"
  check hermes "v$HERMES_VERSION"
  check pi "$PI_VERSION"
  check opencode "$OPENCODE_VERSION"
  check copilot "$COPILOT_VERSION"
  check omp "$OMP_VERSION"
}
check_harnesses

# --- Halterio -----------------------------------------------------------------------
log "Halterio $HALTERIO_VERSION${HALTERIO_BUILD:+ ($HALTERIO_BUILD)}"
if [[ -n "${HALTERIO_TARBALL:-}" ]]; then
  sudo rm -rf /opt/halterio
  sudo mkdir -p /opt/halterio
  sudo tar -xzf "$HALTERIO_TARBALL" -C /opt/halterio --strip-components=1
  sudo chown -R "$(id -un)": /opt/halterio
  sudo ln -sfn /opt/halterio/halterio /usr/local/bin/halterio
fi
sh -c "$(cat "$HERE/image-install.cmd")"
if [[ -n "${HALTERIO_TARBALL:-}" ]]; then
  [[ "$(readlink -f "$(command -v halterio)")" == /opt/halterio/halterio ]] || die "halterio isn't the build in /opt/halterio"
  [[ -z "$(ls -A "$HOME/.halterio/app")" ]] || die "the installer downloaded a release beside the build"
fi
check halterio "$HALTERIO_VERSION"
[[ "$(systemctl is-enabled halterio.service)" == enabled ]] || die "halterio.service isn't enabled"
! systemctl is-active -q halterio.service || die "halterio.service is running; the image must not start it"

# Engine-managed pieces (the Antigravity archive) come from the release
# itself: a throwaway engine with its own data dir (its identity is deleted
# with it) installs them into the real adapters dir, then lists every harness
# with the unit's PATH.
log "engine-managed harnesses"
edata="$WORK/engine"
HALTERIO_DATA_DIR="$edata" HALTERIO_IPC_PORT=28699 HALTERIO_ADAPTERS_DIR="$HOME/.halterio/adapters" \
  HALTERIO_DEVICE_NAME="base image builder" PATH="$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin" \
  halterio headless >"$WORK/engine.log" 2>&1 </dev/null &
engine=$!
# The token is in ipc/ after 0.9.2; a release up to 0.9.2 wrote it beside.
token() { if [[ -s "$edata/ipc/ipc-token" ]]; then echo "$edata/ipc/ipc-token"; else echo "$edata/ipc-token"; fi; }
for _ in $(seq 1 120); do [[ -s "$(token)" ]] && break; sleep 0.5; done
[[ -s "$(token)" ]] || { cat "$WORK/engine.log" >&2; die "the throwaway engine didn't start"; }
ipc() { node "$HERE/ipc-call.mjs" 28699 "$(token)" "$@"; }
ipc ListHarnesses '{}' 60 >/dev/null # the first list probes every CLI
ipc InstallHarness '{"harness":"antigravity"}' 900 >/dev/null
harnesses="$(ipc ListHarnesses '{}' 60)"
kill "$engine"
wait "$engine" 2>/dev/null || true
rm -rf "$edata"
jq -r '.[] | select(.id != "mock") | "  \(.id): \(if .installed then "installed" else "MISSING" end)"' <<<"$harnesses" >&2
not_installed="$(jq -r '[.[] | select(.id != "mock" and (.installed | not)) | .id] | join(" ")' <<<"$harnesses")"
[[ -z "$not_installed" ]] || die "not installed: $not_installed"

# --- nothing of the builder -----------------------------------------------------------
log "checks"
# The engine's identity (device id, Direct Link keys, pairings, edge key) and
# everything else it keeps live in ~/.halterio, which may only hold the release
# and the adapters.
extra="$(cd "$HOME/.halterio" && ls -A | grep -vx -e app -e adapters -e .computer-install.lock || true)"
[[ -z "$extra" ]] || die "~/.halterio has more than the install: $extra"
# Sign-ins: none of the harnesses' credential files, no GitHub login, no git identity.
creds="$(find "$HOME" -maxdepth 5 \( -path "$HOME/.halterio/app" -o -name node_modules -o -path "$HOME/.hermes/hermes-agent" \) -prune -o \
  -type f \( -name '.credentials.json' -o -name 'auth.json' -o -name 'credentials.json' -o -name 'hosts.yml' \
  -o -name '.git-credentials' -o -name 'oauth*.json' -o -name '.netrc' \) -print)"
[[ -z "$creds" ]] || die "credential files on the builder: $creds"
if gh auth status >/dev/null 2>&1; then die "gh is signed in"; fi
[[ -z "$(git config --global --get user.email || true)" ]] || die "git has a global identity"

# Summary, kept in the image for diagnosis.
jq -n --arg version "$HALTERIO_VERSION" --arg built "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --arg build "${HALTERIO_BUILD:-}" \
  --argjson harnesses "$(jq -c '[.[] | select(.id != "mock") | {id, installed}]' <<<"$harnesses")" \
  --arg claude "$CLAUDE_CODE_VERSION" --arg codex "$CODEX_VERSION" --arg cursor "$CURSOR_AGENT_VERSION" \
  --arg devin "$DEVIN_VERSION" --arg grok "$GROK_VERSION" --arg hermes "$HERMES_VERSION" \
  --arg pi "$PI_VERSION" --arg opencode "$OPENCODE_VERSION" --arg copilot "$COPILOT_VERSION" --arg omp "$OMP_VERSION" \
  '{halterio: $version, built: $built, pins: {"claude-code": $claude, codex: $codex, cursor: $cursor,
    devin: $devin, grok: $grok, hermes: $hermes, pi: $pi, opencode: $opencode, copilot: $copilot,
    "oh-my-pi": $omp}, harnesses: $harnesses}
    + (if $build == "" then {} else {build: $build} end)' \
  | sudo tee /etc/halterio-base.json >/dev/null

log "scrub"
rm -rf "$HOME/.halterio/.computer-install.lock" "$HOME"/.halterio/.download.* \
  "$HOME/.npm/_cacache" "$HOME/.npm/_logs" "$HOME/.claude/downloads" \
  "$HOME/.grok/logs" "$HOME/.hermes/cache/uv" "$HOME/.cache/uv" "$HOME/.cache/pip" "$HOME/.codex/tmp" \
  "$HOME/.local/share/cursor-agent/versions/$CURSOR_AGENT_VERSION/.running"
rm -f "$HOME/.bash_history" "$HOME/.zsh_history" "$HOME/.python_history" "$HOME/.node_repl_history" \
  "$HOME/.lesshst" "$HOME/.wget-hsts" "$HOME/.sudo_as_admin_successful"
sudo journalctl --rotate >/dev/null 2>&1 || true
sudo journalctl --vacuum-time=1s >/dev/null 2>&1 || true
sync

# Everything still runs after the scrub (Grok, for one, runs from ~/.grok/downloads).
log "versions after the scrub"
check_harnesses
check halterio "$HALTERIO_VERSION"
# omp makes its login store the first time it runs. It is empty here, but its key
# must not be the same on every machine made from the image.
rm -rf "$HOME/.omp"
rm -f "$HOME/.bash_history"
sync
cat /etc/halterio-base.json >&3
