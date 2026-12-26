# WSL on Windows

Status: **shipped** — W1–W6, W7a and W7b in v0.5.0, W7c in PR #343 · Phase 12 (W1–W6) of [IMPLEMENTATION_PLAN.md](../IMPLEMENTATION_PLAN.md)

Many Windows developers keep their code, toolchains and agent CLIs inside WSL
(`\\wsl.localhost\Ubuntu\home\me\repo`). Halterio on Windows today sees only the Windows
side: it finds `claude.exe` but not the `claude` installed in Ubuntu, runs Windows Git on
a WSL checkout through a 9P share (slow, and wrong about file modes and ownership), and its
terminal opens `cmd.exe`. This document makes each WSL distro a first-class place to run
agents.

## 1. Approach: a Linux engine per distro, paired over loopback

Halterio already knows how to drive a machine it doesn't run on. A paired Direct Link
host ([remote-control.md](remote-control.md)) shows up as a device group in the sidebar
and the project picker, and every device-scoped call is forwarded to it
(`crates/engine/src/rpc.rs::forwardable`): providers (`ListHarnesses`, `InstallHarness`,
agent logins), folders and projects (`ListFolders`, `AddRepo`, `ListDrives`), Git and
diffs, worktrees, files, and terminals (`OpenTerminal` …).

So a WSL distro becomes a **local paired host**: the Windows engine runs the Linux
`halterio-engine` inside the distro and pairs with it over `127.0.0.1`. Everything below
then works without per-feature WSL code:

| Need | How it works |
| --- | --- |
| Providers | The Linux engine resolves `claude`, `codex`, … with its Unix rules (login-shell PATH snapshot, `~/.local/bin`, nvm, …). Settings → Providers and Accounts switch to the WSL device like any other. Install runs the Unix installer inside the distro. |
| Projects | The new-project folder browser lists the distro's own filesystem (`/home/me`). Git runs as Linux Git on ext4. |
| Terminal | A WSL project's terminal is a PTY on the Linux engine: the user's login shell in the distro, in the project's directory. |
| Agents | Run as Linux processes with Linux paths; transcripts, resume and MCP stay inside the distro. Halterio's MCP server is the Linux engine's own (`halterio-engine mcp`). |
| Mesh, phones | The WSL device is a paired host of the Windows engine. Orchestration can address it like any other device. |

The rejected alternative was to wrap each child process in `wsl.exe` (agents, Git,
terminals, installers) and translate paths at every boundary. That touches every
harness's launch code, temp-file arguments (`--mcp-config`, `--settings`), transcript
lookups and the MCP proxy. VS Code's Remote-WSL extension makes the same choice for the
same reasons: it runs a server inside the distro.

## 2. Components

All new code goes in new modules: `crates/engine/src/wsl.rs` and `crates/engine/src/wsl/`.

### 2.1 Detection (`wsl/distros.rs`, W1)

- WSL is available when `%SystemRoot%\System32\wsl.exe` exists.
- `wsl.exe --list --verbose` prints UTF-16LE (with or without a BOM). The parser is
  platform-neutral and tested on every OS. Each row gives the name, the default marker
  (`*`), state (`Running`, `Stopped`, `Installing`, `Converting`, `Uninstalling`) and
  version (1 or 2).
- `docker-desktop` and `docker-desktop-data` are Docker's own distros. They are listed as
  hidden and never offered.
- Listing never starts a distro. Probing one (home directory, architecture) does, so it
  happens only after the user turns the distro on.

### 2.2 Paths (`wsl/paths.rs`, W1)

`\\wsl.localhost\<distro>\<path>`, `\\wsl$\<distro>\<path>`, their forward-slash
spellings and the `\\?\UNC\…` verbatim forms map to `(distro, /<path>)` and back. W5
uses this to move a WSL folder that was added on the Windows device over to the distro's
device.

### 2.3 Host install (`wsl/install.rs`, W2)

- The engine binary inside the distro must match the Windows app's version, because the
  two speak the same RPC. It lives at `~/.halterio/wsl-host/app/<version>/halterio-engine`.
- The source is the release's Linux engine tarball,
  `{edge}/releases/halterio-<version>-linux-<arch>-engine.tar.gz`
  (`scripts/package-linux-engine.sh`: `halterio-engine` on its own, from 0.5.1 on),
  checked against its sha256 in `manifest-<version>.json` (published with every release
  from 0.5.0 on, so an app one release behind can still verify its own tarball), or in
  `manifest.json` while that version is the latest. Either manifest is trusted only with
  its `.sig` from the pinned release key (`crates/update/src/signing.rs`). Without a
  checksum nothing is installed, and a release without the engine tarball (0.5.0 and older, which installed
  the full Linux app tarball) is an error that says to update Halterio. `<arch>` is the
  distro's `uname -m` (`x86_64` or `aarch64`).
- Extraction runs inside the distro: the tarball is piped to
  `wsl.exe -d <distro> --exec sh -c 'tar -xzf - …'` on stdin, into a staging directory
  that is renamed into place. Nothing is written over the 9P share, and `/mnt/c`
  automount isn't needed.
- The released engine needs the glibc it was built against. The full Linux app is built
  on Ubuntu 24.04 (glibc 2.39): 22.04 can't link it, because voice dictation uses ONNX
  Runtime's prebuilt library (glibc 2.38, GCC 13). `halterio-engine` doesn't link ONNX
  Runtime, so release.yml's `linux-engine` job builds it on its own on Ubuntu 22.04
  (x86_64 and aarch64), and that's the tarball WSL installs: glibc 2.35 (`MIN_GLIBC`),
  so Ubuntu 22.04 and Debian 12 work. 0.5.0 installed the full app tarball and needed
  2.39. The probe reads the distro's glibc (`getconf GNU_LIBC_VERSION`), and an older
  one, or musl (Alpine), is an error before anything is downloaded.
- An engine that's installed but won't start (`--version` fails, say with a missing
  `GLIBC_2.39`) is an error naming the reason. It isn't downloaded again: the same
  binary would fail the same way on every retry.
- Development builds have no published tarball. `HALTERIO_WSL_ENGINE=<linux path>` on the
  Windows engine points at a `halterio-engine` built inside the distro
  (`cargo build -p halterio --bin halterio-engine`).

### 2.4 Host process (`wsl/host.rs`, W2)

```
Windows engine ── wsl.exe -d Ubuntu --exec sh -c 'cd "$1" …' sh ~ env HALTERIO_DATA_DIR=… HALTERIO_IPC_PORT=… halterio-engine
       │                                                        │
       ├── IPC  ws://127.0.0.1:<ipc port>  (setup only) ────────┤ Linux engine
       └── Direct Link 127.0.0.1:<link port> (Noise, paired) ───┘   data: ~/.halterio/wsl-host/data
```

- The engine starts in the user's home through `--exec sh -c 'cd "$1" …'`, not
  `wsl.exe --cd ~`: the inbox wsl.exe of Windows Server 2022 (build 20348) fails `--cd ~`
  and `--cd /root` with "The system cannot find the file specified" (`--cd C:\` works,
  which is what the WSL terminal shell of W4 passes). `--exec` also leaves no login
  session, so the script sets `$SHELL` from the passwd entry; without it a WSL project's
  terminal ran dash. wsl.exe's own messages are UTF-16LE: errors and the log tail drop
  the NULs.
- `wsl.exe` keeps running for as long as the engine does. A WSL 2 distro shuts down a few
  seconds after its last `wsl.exe` client exits, so this one process also keeps the
  distro alive. When the IPC connection to the engine drops, the supervisor starts it
  again with backoff (1 s → 60 s) and Settings shows the error meanwhile.
- Provider sign-ins started from Windows for the distro (Claude Code's OAuth redirect to
  `localhost:<port>/callback`) aren't tunnelled. For other devices the requester forwards
  that port to the device over the preview transport, which is WebRTC and needs Halterio's
  signaling, so it can't reach a distro paired over loopback (the browser got a reset).
  WSL already forwards the distro's `127.0.0.1` listeners to Windows' localhost, so the
  browser reaches the CLI in the distro directly (`WslHosts::shares_loopback`).
- Ports: two free loopback ports per distro, chosen on first start and saved. WSL 2
  forwards `127.0.0.1` listeners in the distro to Windows `localhost` (the default
  `localhostForwarding=true`; mirrored networking shares loopback outright; WSL 1 shares
  the Windows network stack).
- Data directory: `~/.halterio/wsl-host/data`, separate from a native Linux Halterio
  installed in the same distro (`~/.halterio`).
- `HALTERIO_DEVICE_NAME` is `<distro> (WSL)`.
- `PATH` is the distro's own, without the Windows folders WSL appends (`/mnt/c/…` and the
  other drive letters, under `wsl.conf`'s automount root). Otherwise npm's Windows `codex`
  shim in `/mnt/c/Users/…/npm` passes for a Linux Codex, and agents in the distro would
  start Windows programs against Linux paths. The engine's terminals inherit it, so
  `explorer.exe` and other Windows programs need their full `/mnt/c/…` path there.
- `wsl.exe` is started detached (like the managed engine), so the distro's engine and its
  agents outlive a Windows engine restart. When the Windows engine starts and finds the
  distro's engine already answering on its IPC port, it reuses it, unless another app
  version started it (`launchedVersion` in `distros.json`): that one gets `StopEngine`
  and the new version starts.
- `wsl.exe`'s output goes to `{data_dir}/wsl/<distro>.log`; when the engine doesn't
  answer within a minute, its last lines are the error Settings shows.
- Turning a distro off forgets its paired host and, when the distro is running, sends
  `StopEngine` over IPC; `wsl.exe` exits with the engine. A stopped distro isn't booted
  just to be told to stop.

### 2.5 Pairing (`wsl/host.rs`, W2)

The first start pairs automatically, using only existing RPCs:

1. Read the Linux engine's IPC token (`wsl.exe --exec sh -c 'cat …/data/ipc/ipc-token || cat …/data/ipc-token'`) and dial its
   IPC port.
2. `SetRemoteAccess { enabled, bind: "127.0.0.1", port: <link port> }`. A loopback-only
   listener has no LAN address, so the host advertises nothing over mDNS.
3. `BeginPairing` returns the `halterio://pair?…` link, which pins the host key.
4. The Windows engine adds the host with that link (the `AddRemoteHost` path in
   `remote_peers.rs`). At the same time it follows `WatchPairingRequests` on the Linux
   engine and approves the request with every scope (`observe drive review workspace
   terminal admin`). Both engines belong to the same user on the same machine.
5. `{data_dir}/wsl/distros.json` on Windows records `{ name, enabled, ipcPort, linkPort,
   hostId }`.

Later starts skip pairing: `remote_peers` resumes the saved host as usual, and the
supervisor only re-sends `SetRemoteAccess`. If the Linux data directory was deleted, the
distro engine no longer knows this computer and refuses the resume; after three refusals
in a row (checked every 5 s) the supervisor forgets the old host id and pairs again.

### 2.6 RPC and Settings (W3)

- `ListWslDistros` → `{ available, distros: [WslDistroView] }`, and the stream
  `WatchWslDistros`. A `WslDistroView` is `{ name, isDefault, version, state, hidden,
  enabled, status, hostId?, error? }`, where `status` is one of `off`, `installing`,
  `starting`, `pairing`, `connected` or `error`.
- `SetWslDistroEnabled { name, enabled }`.
- All three are local only, like the §5.2 Direct Link methods: never forwarded and never
  callable over a link.
- Settings → Devices gets a **WSL** section on Windows: one row per visible distro, with
  version, state, a switch, live status and the error text. A connected distro's device
  appears in the sidebar and pickers through the existing paired-host overlay.

### 2.7 Folder handoff (W5)

- A `createSpace` for the Windows device whose folder is under `\\wsl.localhost\<distro>\…`
  (any spelling, see §2.2) is rewritten before routing: when that distro is turned on
  and paired, the project is created on the distro's device with its Linux path, so
  its agents, Git and terminal run inside the distro. The space id is kept, so the
  UI's optimistic row is replaced by the real one. A distro that's off leaves the
  folder on the Windows device, as before.
- The Windows device's folder browser (`ListDrives`) gains one root per connected
  distro, `\\wsl.localhost\<distro>` named "`<distro>` (WSL)", so the folder can be
  picked from the usual browser as well as from the distro's own device.
- The distro's own folder browser lists its Windows drives as `C:`, `D:` (at `/mnt/c`, …)
  and leaves out WSL's plumbing (`/mnt/wsl`, `/mnt/wslg` and what's under them).

### 2.8 Distros in first-run setup and New project

- First-run setup's agents step shows the same WSL section under this computer's agents
  (Windows with WSL only), so a distro's Linux agents can be set up before the first
  project. Turning one on there starts its install and pairing in the background.


- New project's first step lists devices. Every distro WSL reports is there as
  "`<distro>` (WSL)": a connected one as its own device, the others as rows that say
  "Set up" (`crates/ui/src/shell/wsl_machines.rs`).
- Picking a distro that isn't connected turns it on (`SetWslDistroEnabled`, as the switch
  in Settings does) and the row follows its progress ("Installing Halterio…",
  "Connecting…"). Once it's connected the picker moves on to the distro's locations: its
  home, where repositories can be picked or cloned, and its drives. An error shows under
  the list; the engine keeps retrying, so the picker continues if it clears.

### 2.9 Distros through Direct Link (W7)

A distro is paired over loopback, so only its own Windows computer can reach it. A
laptop or phone paired with that computer reaches the distro through it: the Windows
engine relays its distros, and nothing else, to its own paired devices.

```
controller ══ Direct Link ══ Windows engine ══ loopback link ══ Ubuntu (WSL) engine
             scopes checked here               every scope, same owner
```

- **Which hosts are relayed.** When a distro's supervisor has its paired host, it calls
  `RemotePeers::set_relayed(hostId, true)`. Forgetting the host (turning the distro off,
  or pairing again) stops relaying it. Only hosts this engine paired with itself are
  relayed, never devices another host relays for it, so relaying is one hop and can't
  loop.
- **Host side.** The service paired devices get over Direct Link is built
  `with_relayed_peers` (a `PeerView::relayed`): the relayed hosts' own rows join its
  `WatchDevices`, `WatchSpaces`, `WatchChats` and `WatchSessions`, with
  `relayed-device` on the distro's device row. Forwardable calls and `Mutate` ops for
  those devices go over the loopback link as they do for the local UI. Rows of other
  paired hosts stay hidden, and the view can't rename, remove or manage any host.
- **Policy.** `policy::check_relayed` lets a call's `targetDeviceId` (and a project-less
  `createChat`'s `deviceId`) name a relayed device as well as the host. The scope check
  happens once, on the Windows engine, with the controller's own grant: a phone with
  `observe drive review` can't open a terminal in the distro, although the Windows engine
  holds every scope there.
- **Controller side.** `remote_peers` keeps the devices a host lists with
  `relayed-device` next to the host's own rows, named "`Ubuntu (WSL)` on `<host>`", with
  `direct-link-host`. Their spaces, chats and sessions are kept too. A call for one goes
  over that host's link with the distro's own `targetDeviceId`, so the host passes it on:
  `RemotePeers::client` resolves a relayed device to its host's link, and a chat-addressed
  call without a device gets the chat's own device id. Renaming or removing a relayed
  device is refused; it belongs to the Windows computer. A relayed id is the distro's
  own engine id, kept per host: one that is this computer's, a paired host's or an
  account device's, or that two hosts both list, gets no calls and shows no rows
  (security review 2026-11-26, D-02).
- **Sign-ins.** The Windows engine forwards a paired device's agent login to the distro
  unchanged: no tunnel of its own, and the requester's `requesterDeviceId` kept, so the
  distro registers the callback for the device whose browser opens. A phone replays the
  callback with `RelayAgentLoginCallback` as it does for any host. A desktop controller's
  callback tunnel is P2P and needs signaling, as for any Direct Link host, and a distro
  has none: sign in from the Windows computer or in the distro's terminal instead.
- **Phones (W7c).** The iOS and Android apps keep the devices a host marks
  `relayed-device` (since MC1), so a distro's sessions show and are driven like any
  other, named "`Ubuntu (WSL)` on `<host>`". New session on the Windows computer lists the
  distro's projects after the computer's own, each named with the distro, and a session
  in one runs on the distro (`createChat` with the distro's `spaceId`; the Windows engine
  forwards it). The distro's agents and models join the model menu (`ListHarnesses` and
  `ListModels` with its `targetDeviceId`, as for a Cloud computer). Computers lists the
  distro as a read-only row under its Windows computer: no rename, no remove, since the
  controller refuses both. No new scope: the Windows engine checks the phone's own grant
  (`policy::check_relayed`). It works for a phone that only paired. The rules are
  `crates/mobile-link/src/relayed.rs`.
- **Not yet.** A project-less session on a distro from the phone. `ListWslDistros` and
  `SetWslDistroEnabled` stay local only (§2.6), so a distro is turned on at the Windows
  computer (W7d would allow them over Direct Link with `admin`).

## 3. Security

- The Linux engine's Direct Link listener binds `127.0.0.1` only. Any local process could
  already reach that address. The usual Noise handshake, pinned host key, approval and
  rate limits all still apply.
- The IPC token is read from inside the distro by the user who owns it. It's used only for
  setup and never saved on the Windows side.
- The WSL device gets `terminal` and `admin` without asking, because the person who turned
  the distro on in Settings is the owner of both engines. A device paired over the
  network still asks for those scopes as before.
- The tarball's sha256 comes from the release manifest, signed with the offline release
  key, the same check the updater makes for Windows and macOS builds.
- A device paired with the Windows computer reaches its distros (§2.9) only within the
  scopes that computer granted it, checked before the call leaves Windows. Other paired
  hosts are never relayed: pairing with one computer doesn't open the computers *it*
  paired with.

## 4. Edge cases

- No WSL, or WSL without distros: the section says so and links to `wsl --install`.
- WSL 2 with `localhostForwarding=false` and NAT networking: the dial fails, and the row
  shows that error with the `.wslconfig` setting to change.
- A distro that's removed or renamed: its saved entry stays as `error` until the user turns it
  off. That removes the paired host too.
- Updating the app: on the next start, the new version's engine is installed beside the
  old one and replaces the running engine (`StopEngine`). Agents running in the distro
  are interrupted and recover like after any engine restart. Waiting for the distro's
  sessions to settle first is a follow-up. Old versions' directories under
  `~/.halterio/wsl-host/app` aren't cleaned up yet.
- Two Windows users on one machine: each has their own distros and ports.
- A distro whose glibc is older than the release's (Ubuntu 20.04, Debian 11) or that uses
  musl: the row says why and what to use instead. Nothing is downloaded.

## 5. Phases

| # | Task | Size |
| --- | --- | --- |
| W1 | Detection and paths: `wsl.exe` discovery, the `--list --verbose` parser, UNC ↔ Linux path mapping, `ListWslDistros` | S |
| W2 | Host install, process supervision and automatic pairing (`wsl/install.rs`, `wsl/host.rs`, `distros.json`), `SetWslDistroEnabled`, `WatchWslDistros` | L |
| W3 | Settings → Devices → WSL section: a switch and live status per distro | M |
| W4 | The terminal shell setting (cmd / PowerShell / WSL) for Windows-device terminals (separate thread, `feat/windows-terminal-shell`) | S |
| W5 | Folder handoff from `\\wsl.localhost\…` paths and distro roots in the folder browser | M |
| W6 | Live test on a `windows-2022` runner with a WSL 1 distro (GitHub runners have no nested virtualization for WSL 2), gated like O8 | M |
| W7 | Distros through Direct Link (§2.9): W7a host relaying and policy, W7b controller routing, W7c the iOS and Android apps (all shipped, W7a/W7b in v0.5.0, W7c in PR #343); W7d `ListWslDistros` / `SetWslDistroEnabled` over Direct Link with `admin` | M |

## 6. Testing

- Unit tests (every OS): list parsing (BOM, no BOM, CRLF, localized headers, Docker
  distros), path mapping, port selection, `distros.json` round trips, the pairing state
  machine against fake IPC clients.
- Windows CI (`windows.yml`, manual): the `wsl::` unit tests under `cfg(windows)`.
- W6 live test (`crates/engine/tests/wsl_live.rs`; `windows.yml` run by hand with
  `wsl_live: true`, which runs only these jobs). A Linux job builds `halterio-engine` on
  Ubuntu 22.04 with `scripts/package-linux-engine.sh`, like the release's engine tarball. The Windows job installs Ubuntu 22.04 as
  WSL 1 (`Vampire/setup-wsl`; GitHub's runners have no nested virtualization for WSL 2)
  and runs an in-process Windows engine that turns the distro on through the RPC. It
  checks detection, the path round trip and reading the share from Windows, the install
  from a local release feed (sha256 from `manifest-<version>.json`, unpacked in the
  distro), pairing and the device row, providers and drives on the distro through
  Windows, the folder-browser root and the `\\wsl.localhost` handoff, a terminal in the
  project (Linux, its folder, the distro's own `PATH`, the login shell), a mock run,
  reuse after a Windows engine restart (same engine process, same pairing, no new
  download), turning off, and the W4 WSL terminal shell in a Windows and a WSL folder.
  It passed on 2026-11-09. Not covered: WSL 2, the real edge's release files, the
  desktop UI, agent sign-ins inside the distro.
- Known on WSL 1: the distro shares Windows' loopback, so the two engines' preview
  proxies both want `127.0.0.1:7331` and the second one to start goes without previews.
  The distro engine also warns that `TCP_USER_TIMEOUT` isn't available (harmless).
