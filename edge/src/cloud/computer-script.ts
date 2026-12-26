/**
 * What the edge runs on a Cloud computer through `SandboxProvider.exec`
 * (docs/design/cloud-computer.md): install the engine as a system service
 * with Direct Link on loopback (the provider relays its public URL there),
 * and open a one-time pairing offer for the person's own app.
 *
 * Unlike the session installer (install-script.ts) there is no enrollment
 * and no edge identity on the machine: a Cloud computer is an ordinary
 * Direct Link host, and pairing with its owner's app is its only door.
 *
 * It runs at create, at every start and on an explicit update (HC13), so a
 * machine moves to the newest release (`releases/manifest.json`) whenever it
 * starts. It installs a release only when the manifest's signature verifies
 * against a pinned release key and the tarball matches the manifest's sha256
 * (release-keys.ts; C-04). A `halterio`
 * put on the machine by hand is used as it is, except that an explicit update
 * replaces one linked where ours goes (a `halterio-dev` image's build). POSIX sh,
 * idempotent (providers don't retry commands, and a lost reply may mean a run
 * is still going): a flock, "already installed" skips, and restart only on
 * change, after `halterio quiesce` (a busy engine defers the switch to the
 * next run). A machine started from the base image (HC12) already has the
 * image's release in place; it is ours like any other and moves on too. It
 * prints `halterio-version <v>` (and `halterio-deferred <why>` when it
 * deferred), which the edge records.
 *
 * The base image is built with the same script (`computerImageCommand`, run
 * by scripts/build-base-image.sh): the same binary layout and a byte-identical
 * unit, enabled but never started. A machine made from it starts the engine
 * at first boot, and the edge's install then finds the unit unchanged and only
 * turns on Direct Link.
 *
 * On a provider without systemd (`supervisor: "none"`) the engine runs under
 * a restart loop of the script's own ([`SUPERVISE_SH`]), detached from the
 * command that started it. Nothing starts it at boot there, so every resume
 * runs the installer, or [`startComputerEngine`]. Everything else is the same
 * script: the release, the quiesce before a restart, Direct Link.
 */

import { RELEASE_KEYS_SH, RELEASE_PUBLIC_KEYS, RELEASE_VERIFY_SH, releaseKeysAssignment } from "../release-keys";

/** Where the engine's Direct Link listens on the machine (loopback only). */
export const COMPUTER_LINK_PORT = 28655;

export const COMPUTER_UNIT_NAME = "halterio.service";

/** Every scope: it's the person's own machine, and agent sign-ins (admin)
 * and terminals are what it's for. */
export const COMPUTER_SCOPES = "observe,drive,review,workspace,terminal,admin";
/** What a Cloud sandbox's host is granted: the sandbox engine's own RPCs
 * (`CloudSandboxEngine*`) need `terminal`, and `observe` reads it. Nothing
 * else: the host never drives, reviews or administers a sandbox, and a
 * sandbox has no workspace of the person's (docs/design/cloud-sandboxes.md
 * §8). The host asks for the same (`cloud_sandbox/link.rs`). */
export const SANDBOX_SCOPES = "observe,terminal";
/** How a provider's machine runs the engine, and what its public address
 * reaches: `SandboxCapabilities.supervisor` and `.linkBind`. */
export interface MachineHost {
  readonly supervisor: "systemd" | "none";
  readonly linkBind: "loopback" | "all";
}
const SYSTEMD_LOOPBACK: MachineHost = { supervisor: "systemd", linkBind: "loopback" };

const SCOPES_RE = /^[a-z]+(,[a-z]+)*$/;

const NAME_RE = /^[A-Za-z0-9][A-Za-z0-9 ._-]{0,62}$/;
/** https, or the local edge under `wrangler dev` (AUTH_MODE=dev's fake machines). */
const URL_RE = /^(?:https:\/\/[A-Za-z0-9.-]+|http:\/\/(?:127\.0\.0\.1|localhost))(?::\d+)?$/;

/** Commands some providers run with no HOME, or as root without sudo. */
const MACHINE_SH = `[ -n "\${HOME:-}" ] || { HOME="$(getent passwd "$(id -u)" | cut -d: -f6)"; export HOME; }
command -v sudo >/dev/null 2>&1 || sudo() { "$@"; }
`;

/**
 * No systemd: start, stop and ask about the engine's own restart loop
 * (`~/.halterio/supervise.sh`, written by the installer). The loop holds a
 * lock while it lives, so a second start is a no-op and a pid file left by a
 * machine that stopped is never believed. `setsid nohup` takes it out of the
 * command that started it: it outlives the provider's exec.
 */
const SUPERVISE_SH = `super="$HOME/.halterio/supervise.sh"
super_running() { ! (flock -n 8) 8>>"$HOME/.halterio/supervise.lock"; }
super_start() {
  if super_running; then return 0; fi
  [ -x "$super" ] || { echo "Halterio isn't installed here" >&2; return 1; }
  setsid nohup "$super" </dev/null >/dev/null 2>&1 9>&- &
  si=0
  until super_running; do
    si=$((si + 1))
    [ "$si" -lt 50 ] || { echo "the engine's restart loop didn't start" >&2; return 1; }
    sleep 0.2
  done
}
super_stop() {
  super_running || return 0
  kill "$(cat "$HOME/.halterio/supervise.pid")" 2>/dev/null || true
  si=0
  while super_running; do
    si=$((si + 1))
    # The engine drains first; one that never ends is killed with its loop.
    if [ "$si" -ge 300 ]; then
      kill -9 "$(cat "$HOME/.halterio/supervise.pid")" "$(cat "$HOME/.halterio/engine.pid")" 2>/dev/null || true
      sleep 1
      return 0
    fi
    sleep 0.2
  done
}
`;

export const COMPUTER_INSTALL_SCRIPT = `#!/bin/sh
# Halterio Cloud computer installer (edge/src/cloud/computer-script.ts).
set -eu
${MACHINE_SH}${RELEASE_KEYS_SH}
${RELEASE_VERIFY_SH}${SUPERVISE_SH}: "\${HALTERIO_RELEASES_URL:?HALTERIO_RELEASES_URL is required}"
name="\${HALTERIO_DEVICE_NAME:-Cloud computer}"
run_user="$(id -un)"
data="$HOME/.halterio"
app="$data/app"
bind="\${HALTERIO_LINK_BIND:-127.0.0.1}"
case "\${HALTERIO_SUPERVISOR:-systemd}" in
  systemd) systemd=1 ;;
  none) systemd=0 ;;
  *) echo "bad supervisor" >&2; exit 1 ;;
esac
mkdir -p "$app"
exec 9>"$data/.computer-install.lock"
flock 9

# A bare image may lack what the installer uses.
if ! command -v curl >/dev/null 2>&1 || ! command -v openssl >/dev/null 2>&1; then
  if command -v apt-get >/dev/null 2>&1; then
    sudo apt-get update -qq >/dev/null 2>&1 || true
    sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq curl openssl ca-certificates >/dev/null 2>&1 || true
  fi
fi

# Paths outside $HOME; HALTERIO_ROOT moves them, for tests only.
root="\${HALTERIO_ROOT:-}"
link="$root/usr/local/bin/halterio"
unit="$root/etc/systemd/system/${COMPUTER_UNIT_NAME}"

# A halterio on PATH that resolves into $app is ours (this script's, or the
# base image's, which this script installed): it is kept up to date. Any
# other one was put there by hand and is used as it is, except on an explicit
# Update (HALTERIO_ADOPT=1) when it sits where ours goes ($link: a dev image's
# build, a build linked in by hand): then the release takes its place. Its
# files stay where they are.
found="$(command -v halterio 2>/dev/null || true)"
case "$(readlink -f "$found" 2>/dev/null || true)" in
  "$(readlink -f "$app")"/*) found="" ;;
esac
adopt=""
adopt_ver=""
if [ -n "$found" ] && [ "\${HALTERIO_ADOPT:-}" = 1 ] && [ "$found" = "$link" ]; then
  adopt="$(readlink -f "$found")"
  adopt_ver="$("$adopt" --version 2>/dev/null | awk 'NR == 1 { print $NF }' || true)"
  echo "moving from $adopt to the release"
  found=""
fi
switch=""
prev="$(readlink "$app/current" 2>/dev/null || true)"
if [ -n "$found" ]; then
  bin="$found"
  echo "using $bin"
  ver="$("$bin" --version 2>/dev/null | awk 'NR == 1 { print $NF }' || true)"
else
  case "$(uname -m)" in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;;
  esac
  # The release comes from its signed manifest: the newest one's, or the
  # asked-for version's own (manifest-<ver>.json).
  ver="\${HALTERIO_VERSION:-}"
  case "$ver" in
    *[!A-Za-z0-9._+-]*) echo "bad release version '$ver'" >&2; exit 1 ;;
  esac
  tmp="$(mktemp -d "$data/.download.XXXXXX")"
  trap 'rm -rf "$tmp"' EXIT
  if [ -n "$ver" ]; then manifest_name="manifest-$ver.json"; else manifest_name=manifest.json; fi
  release_manifest "$HALTERIO_RELEASES_URL" "$manifest_name" "$tmp"
  signed="$(release_version "$tmp/manifest")"
  [ -n "$ver" ] || ver="$signed"
  case "$ver" in
    "" | *[!A-Za-z0-9._+-]*) echo "bad release version '$ver'" >&2; exit 1 ;;
  esac
  [ "$signed" = "$ver" ] || { echo "the signed manifest is for '$signed', not $ver" >&2; exit 1; }
  # Only ever forward, unless a version was asked for.
  if [ -z "\${HALTERIO_VERSION:-}" ] && [ -x "$prev/halterio" ] && ! release_at_least "$ver" "\${prev##*/}"; then
    echo "keeping \${prev##*/}: the release server offers the older $ver"
    ver="\${prev##*/}"
  fi
  dest="$app/$ver"
  if [ ! -x "$dest/halterio" ]; then
    curl -fsSL --retry 3 -o "$tmp/h.tar.gz" "$HALTERIO_RELEASES_URL/releases/halterio-$ver-linux-$arch.tar.gz"
    release_check "$tmp/manifest" "halterio-$ver-linux-$arch.tar.gz" "$tmp/h.tar.gz"
    mkdir "$tmp/u"
    tar -xzf "$tmp/h.tar.gz" -C "$tmp/u" --strip-components=1
    "$tmp/u/halterio" --version >/dev/null
    rm -rf "$dest"
    mv "$tmp/u" "$dest"
  fi
  [ "$prev" = "$dest" ] || switch="$dest"
  # On PATH for provider commands (pairing) and the person's terminal. It
  # names $app/current, so it follows every switch. A build being adopted
  # keeps the link until the switch below happens.
  [ -n "$adopt" ] || sudo ln -sfn "$app/current/halterio" "$link"
  bin="$link"
fi

case "\${HALTERIO_CLOUD_SANDBOX:-}" in
  *[!A-Za-z0-9-]*) echo "bad sandbox id" >&2; exit 1 ;;
esac
unit_new="$(mktemp)"
if [ "$systemd" = 1 ]; then
cat >"$unit_new" <<UNIT
[Unit]
Description=Halterio engine (Cloud computer)
After=network-online.target
Wants=network-online.target

[Service]
User=$run_user
WorkingDirectory=$HOME
Environment=HOME=$HOME
Environment=PATH=$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin
Environment="HALTERIO_DEVICE_NAME=$name"
ExecStart=$bin headless
Restart=always
RestartSec=3

[Install]
WantedBy=multi-user.target
UNIT
# A Cloud sandbox's engine answers the sandbox RPCs only with its id in its
# environment (cloud-sandboxes.md §8); a Cloud computer's unit stays as it was.
if [ -n "\${HALTERIO_CLOUD_SANDBOX:-}" ]; then
  awk -v line="Environment=HALTERIO_CLOUD_SANDBOX=$HALTERIO_CLOUD_SANDBOX" \
    '{ print } /^Environment="HALTERIO_DEVICE_NAME=/ { print line }' "$unit_new" >"$unit_new.sb"
  mv "$unit_new.sb" "$unit_new"
fi
else
# The restart loop: what the unit is on a machine with systemd.
unit="$super"
cat >"$unit_new" <<LOOP
#!/bin/sh
export HOME="$HOME"
export PATH="$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin"
export HALTERIO_DEVICE_NAME="$name"
\${HALTERIO_CLOUD_SANDBOX:+export HALTERIO_CLOUD_SANDBOX=$HALTERIO_CLOUD_SANDBOX}
data="$data"
bin="$bin"
LOOP
cat >>"$unit_new" <<'LOOP'
cd "$HOME" || exit 1
exec 8>>"$data/supervise.lock"
flock -n 8 || exit 0
echo $$ >"$data/supervise.pid"
[ ! -f "$data/engine.log" ] || mv -f "$data/engine.log" "$data/engine.log.1"
child=""
stop=""
trap 'stop=1; [ -z "$child" ] || kill "$child" 2>/dev/null' TERM INT HUP
while [ -z "$stop" ]; do
  # The engine (and whatever it starts) must not hold the loop's lock.
  "$bin" headless >>"$data/engine.log" 2>&1 8>&- &
  child=$!
  echo "$child" >"$data/engine.pid"
  # A signal ends the wait early: wait again until it is really gone.
  while kill -0 "$child" 2>/dev/null; do wait "$child"; done
  child=""
  [ -n "$stop" ] || sleep 3
done
LOOP
fi
unit_changed=0
sudo cmp -s "$unit_new" "$unit" || unit_changed=1

# A restart kills a turn in flight. Ask the running engine (the old binary:
# nothing has switched yet) to start no new work first; a busy one keeps
# this version, and the next start or update switches. An engine too old
# for quiesce, or one that doesn't answer, is restarted anyway.
engine_active() {
  if [ "$systemd" = 1 ]; then sudo systemctl is-active --quiet ${COMPUTER_UNIT_NAME}; else super_running; fi
}
deferred=""
if { [ -n "$switch" ] || [ -n "$adopt" ] || [ "$unit_changed" = 1 ]; } && [ "\${HALTERIO_IMAGE:-}" != 1 ] &&
  engine_active; then
  rc=0
  why="$("\${adopt:-$bin}" quiesce 2>&1)" || rc=$?
  if [ "$rc" = 75 ]; then
    deferred="$(printf %s "$why" | tail -n 1)"
    [ -n "$deferred" ] || deferred="busy"
  fi
fi

restart=0
if [ -n "$deferred" ]; then
  rm -f "$unit_new"
else
  if [ -n "$switch" ]; then
    ln -sfn "$switch" "$app/current"
    restart=1
    # Keep the new release and the one before it; drop older ones.
    for d in "$app"/*; do
      if [ -d "$d" ] && [ ! -L "$d" ]; then
        case "$d" in "$switch" | "$prev") ;; *) rm -rf "$d" ;; esac
      fi
    done
  fi
  if [ -n "$adopt" ]; then
    sudo ln -sfn "$app/current/halterio" "$link"
    restart=1
  fi
  if [ "$unit_changed" = 1 ]; then
    if [ "$systemd" = 1 ]; then
      sudo install -m 0644 "$unit_new" "$unit"
    else
      # A new file: the running loop reads the old one to its end.
      chmod 0755 "$unit_new"
      mv -f "$unit_new" "$unit"
    fi
    restart=1
  fi
  rm -f "$unit_new"
fi
if [ "$systemd" = 1 ]; then
sudo systemctl daemon-reload
sudo systemctl enable ${COMPUTER_UNIT_NAME} >/dev/null 2>&1
if [ "\${HALTERIO_IMAGE:-}" = 1 ]; then
  # Building the base image: enabled, never started, so no identity is made
  # here; every machine started from the image makes its own at first boot.
  echo "installed, not started"
  exit 0
fi
if [ "$restart" = 1 ]; then sudo systemctl restart ${COMPUTER_UNIT_NAME}; else sudo systemctl start ${COMPUTER_UNIT_NAME}; fi
else
  if [ "$restart" = 1 ]; then super_stop; fi
  super_start
fi

i=0
until "$bin" remote status >/dev/null 2>&1; do
  i=$((i + 1))
  if [ "$i" -ge 90 ]; then
    echo "the engine didn't start" >&2
    if [ "$systemd" = 1 ]; then sudo journalctl -u ${COMPUTER_UNIT_NAME} -n 30 --no-pager >&2 || true; else tail -n 30 "$data/engine.log" >&2 || true; fi
    exit 1
  fi
  sleep 1
done
# Turning Direct Link on again restarts its listener and drops every
# connection: only when it isn't on as it should be.
st="$("$bin" remote status --json 2>/dev/null | tr -d '[:space:]' || true)"
has() { case "$st" in *"$1"*) return 0 ;; esac; return 1; }
if ! { has '"enabled":true' && has '"listening":true' && has "\\"bind\\":\\"$bind\\"" && has '"port":${COMPUTER_LINK_PORT},'; }; then
  "$bin" remote enable --bind "$bind" --port ${COMPUTER_LINK_PORT}
fi
if [ -n "$adopt" ] && [ -n "$deferred" ]; then
  ver="$adopt_ver"
elif [ -z "$found" ]; then
  ver="$(basename "$(readlink "$app/current")")"
fi
[ -z "$deferred" ] || echo "halterio-deferred $deferred"
echo "halterio-version $ver"
echo "installed"
`;

/** Run a script with shell-safe inline assignments (values validated). */
const wrap = (script: string, assignments: string[]): string =>
  `f="$(mktemp)" && printf %s '${btoa(script)}' | base64 -d >"$f" && ` +
  `{ ${assignments.join(" ")} sh "$f"; rc=$?; rm -f "$f"; exit $rc; }`;

/** A sandbox record's id (`sb-<uuid>`), as the engine's unit carries it. */
const SANDBOX_ID_RE = /^sb-[A-Za-z0-9-]{1,80}$/;

/** `adopt`: an explicit Update, which also moves a computer off a build
 * linked in by hand at `/usr/local/bin/halterio` (a `halterio-dev` image's)
 * to the release. A start never does: a dev build stays until it is asked.
 * `host`: how the provider's machine runs it (absent: systemd, loopback). */
export const computerInstallCommand = (
  releasesUrl: string,
  name: string,
  opts: { adopt?: boolean; releaseKeys?: readonly string[]; sandboxId?: string; host?: MachineHost } = {}
): string => {
  if (!URL_RE.test(releasesUrl)) throw new Error("bad releases URL");
  if (!NAME_RE.test(name)) throw new Error("bad device name");
  if (opts.sandboxId !== undefined && !SANDBOX_ID_RE.test(opts.sandboxId)) throw new Error("bad sandbox id");
  const host = opts.host ?? SYSTEMD_LOOPBACK;
  return wrap(COMPUTER_INSTALL_SCRIPT, [
    `HALTERIO_RELEASES_URL='${releasesUrl}'`,
    `HALTERIO_DEVICE_NAME='${name}'`,
    ...(host.supervisor === "none" ? ["HALTERIO_SUPERVISOR=none"] : []),
    ...(host.linkBind === "all" ? ["HALTERIO_LINK_BIND=0.0.0.0"] : []),
    ...(opts.adopt ? ["HALTERIO_ADOPT=1"] : []),
    // The engine is a sandbox: its unit carries the id (cloud-sandboxes.md §8).
    ...(opts.sandboxId ? [`HALTERIO_CLOUD_SANDBOX='${opts.sandboxId}'`] : []),
    ...releaseKeysAssignment(opts.releaseKeys ?? RELEASE_PUBLIC_KEYS)
  ]);
};

const VERSION_RE = /^[0-9]+\.[0-9]+\.[0-9]+(?:[-+][A-Za-z0-9.]+)?$/;

/** The default device name: the image's unit must match what
 * `computerInstallCommand` writes for a first Cloud computer, so its install
 * doesn't restart the engine. */
export const DEFAULT_COMPUTER_NAME = "Cloud computer";

/**
 * Install one release into the base image (HC12): the binary, the
 * `/usr/local/bin/halterio` link and the unit, enabled but not started.
 */
export const computerImageCommand = (releasesUrl: string, version: string): string => {
  if (!URL_RE.test(releasesUrl)) throw new Error("bad releases URL");
  if (!VERSION_RE.test(version)) throw new Error("bad release version");
  return wrap(COMPUTER_INSTALL_SCRIPT, [
    `HALTERIO_RELEASES_URL='${releasesUrl}'`,
    `HALTERIO_DEVICE_NAME='${DEFAULT_COMPUTER_NAME}'`,
    `HALTERIO_VERSION='${version}'`,
    "HALTERIO_IMAGE=1"
  ]);
};

/** What an install run reports: the release it left running, and why it
 * didn't switch to a newer one (an engine busy with a turn). */
export interface InstallReport {
  readonly version?: string;
  readonly deferred?: string;
  /** Set by a start whose install failed (it started the installed engine). */
  readonly failed?: string;
}

const REPORTED_VERSION_RE = /^[A-Za-z0-9._+-]{1,64}$/;

export const parseInstall = (stdout: string): InstallReport => {
  let version: string | undefined;
  let deferred: string | undefined;
  for (const line of stdout.split("\n")) {
    const v = /^halterio-version (\S+)\s*$/.exec(line);
    if (v && REPORTED_VERSION_RE.test(v[1]!)) version = v[1];
    const d = /^halterio-deferred (.+)$/.exec(line);
    if (d) deferred = d[1]!.trim().slice(0, 200);
  }
  return { ...(version ? { version } : {}), ...(deferred ? { deferred } : {}) };
};

/**
 * Open a pairing offer that approves the first controller presenting it
 * (`--approve`) with every scope (or `scopes`), and print its JSON line. With
 * `HALTERIO_APPROVE_KEY` it approves only the device with that Direct Link
 * key (`--approve-key`, D-05): the computer of the account that asked, as
 * the account directory lists it. One offer at a time: an older one still
 * waiting is replaced. The offer process outlives the command (setsid),
 * until it is used or expires.
 */
export const COMPUTER_PAIR_SCRIPT = `#!/bin/sh
set -eu
${MACHINE_SH}umask 077
: "\${HALTERIO_CONTROLLER_NAME:?}"
pkill -f "halterio remote pair" 2>/dev/null || true
out="$HOME/.halterio/pair.jsonl"
rm -f "$out"
setsid nohup halterio remote pair --json --approve \${HALTERIO_APPROVE_KEY:+--approve-key "$HALTERIO_APPROVE_KEY"} --name "$HALTERIO_CONTROLLER_NAME" --scopes "\${HALTERIO_SCOPES:-${COMPUTER_SCOPES}}" >"$out" 2>&1 </dev/null &
i=0
until grep -q '"offer"' "$out" 2>/dev/null; do
  i=$((i + 1))
  if [ "$i" -ge 60 ]; then cat "$out" >&2 2>/dev/null || true; echo "no pairing offer" >&2; exit 1; fi
  sleep 0.5
done
grep '"offer"' "$out" | head -n 1
`;

const KEY_RE = /^[A-Za-z0-9_-]{43}$/;

export const computerPairCommand = (controllerName: string, approveKey?: string, scopes?: string): string => {
  if (!NAME_RE.test(controllerName)) throw new Error("bad controller name");
  if (approveKey !== undefined && !KEY_RE.test(approveKey)) throw new Error("bad key");
  if (scopes !== undefined && !SCOPES_RE.test(scopes)) throw new Error("bad scopes");
  return wrap(COMPUTER_PAIR_SCRIPT, [
    `HALTERIO_CONTROLLER_NAME='${controllerName}'`,
    ...(approveKey ? [`HALTERIO_APPROVE_KEY='${approveKey}'`] : []),
    ...(scopes ? [`HALTERIO_SCOPES='${scopes}'`] : [])
  ]);
};

/** The offer link in the pair command's JSON line, if it has one. */
export const offerLink = (stdout: string): string | undefined => {
  for (const line of stdout.split("\n")) {
    if (!line.includes('"offer"')) continue;
    try {
      const parsed = JSON.parse(line) as { uri?: unknown; offer?: { uri?: unknown } };
      const uri = typeof parsed.uri === "string" ? parsed.uri : typeof parsed.offer?.uri === "string" ? parsed.offer.uri : undefined;
      if (uri && uri.length < 4096) return uri;
    } catch {
      // not JSON: keep looking
    }
  }
  return undefined;
};

const EDGE_RE = /^https?:\/\/[A-Za-z0-9.-]+(?::\d+)?$/;
/** `{orgId}.{userId}.{vaultDeviceId}.{code}`; the code is base64url. */
const VAULT_ENROLL_RE = /^[A-Za-z0-9_-]{1,128}\.[A-Za-z0-9_-]{1,128}\.cloud-[A-Za-z0-9-]{1,100}\.[A-Za-z0-9_-]{16,128}$/;

/**
 * Give the running engine its vault identity, for API keys only
 * (`halterio vault-enroll`): it enrolls a fresh key with the edge and uses
 * the keys saved for Cloud when the machine has no sign-in of its own. No
 * restart. Idempotent for the same enrollment, so a retry is safe.
 */
export const computerVaultEnrollCommand = (enroll: string, edgeUrl: string): string => {
  if (!VAULT_ENROLL_RE.test(enroll)) throw new Error("bad vault enrollment");
  if (!EDGE_RE.test(edgeUrl)) throw new Error("bad edge URL");
  return `HALTERIO_VAULT_ENROLL='${enroll}' HALTERIO_VAULT_EDGE='${edgeUrl}' halterio vault-enroll`;
};

const START_UNSUPERVISED_SCRIPT = `#!/bin/sh
set -eu
${MACHINE_SH}${SUPERVISE_SH}super_start
`;

/** After a resume. systemd starts the enabled unit by itself, and this covers
 * a unit that came back stopped; without systemd nothing else starts the
 * engine. A no-op when it runs. */
export const startComputerEngine = (supervisor: MachineHost["supervisor"]): string =>
  supervisor === "none" ? wrap(START_UNSUPERVISED_SCRIPT, []) : `$(command -v sudo) systemctl start ${COMPUTER_UNIT_NAME}`;

/** Read-only: is the engine busy, and since when has it been idle?
 * `halterio idle --json` prints `{"busy":bool,"idleSinceMs":unix-ms}`, and
 * `nextRunMs` (unix ms) when an automation is scheduled on it;
 * an engine too old to have it answers `unsupported` and is never put to
 * sleep for idleness (the provider's TTL still stops it). */
export const COMPUTER_IDLE_COMMAND = `halterio idle --json 2>/dev/null || echo '{"unsupported":true}'`;

/** Before an idle stop: start no new work; exits 75 (busy) when a turn runs
 * or a message waits, which declines the stop. */
export const COMPUTER_QUIESCE_COMMAND = "halterio quiesce";

export type IdleReport =
  | { readonly kind: "unsupported" }
  | { readonly kind: "busy" }
  | { readonly kind: "idle"; readonly since: number; readonly nextRunAt?: number };

export const parseIdle = (stdout: string): IdleReport => {
  const line = stdout.trim().split("\n").at(-1) ?? "";
  try {
    const parsed = JSON.parse(line) as { busy?: unknown; idleSinceMs?: unknown; nextRunMs?: unknown; unsupported?: unknown };
    if (parsed.busy === true) return { kind: "busy" };
    if (parsed.busy === false && typeof parsed.idleSinceMs === "number" && Number.isFinite(parsed.idleSinceMs)) {
      const next = parsed.nextRunMs;
      return {
        kind: "idle",
        since: parsed.idleSinceMs,
        ...(typeof next === "number" && Number.isFinite(next) && next > 0 ? { nextRunAt: next } : {})
      };
    }
  } catch {
    // fall through
  }
  return { kind: "unsupported" };
};

/** The host's device id in a pairing offer link (`…&d=<id>&…`). */
export const offerDeviceId = (link: string): string | undefined => {
  const query = link.split("?")[1];
  if (!query) return undefined;
  const id = new URLSearchParams(query).get("d");
  return id && /^[A-Za-z0-9_-]{1,128}$/.test(id) ? id : undefined;
};

/** The host's X25519 key in a pairing offer link (`…&k=<base64url>&…`). */
export const offerHostKey = (link: string): string | undefined => {
  const query = link.split("?")[1];
  if (!query) return undefined;
  const key = new URLSearchParams(query).get("k");
  return key && /^[A-Za-z0-9_-]{43}$/.test(key) ? key : undefined;
};

export const isControllerName = (value: unknown): value is string => typeof value === "string" && NAME_RE.test(value);
