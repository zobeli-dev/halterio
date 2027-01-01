# Remote control

Status: **reviewed** (RC0, 2026-10-26; changes listed in §11) · RC1–RC3 shipped (RC3a desktop controller and RC3b mDNS, 2026-10-29). RC4 is no longer next: phones now reach computers off-network through the Halterio account relay (PR #276, [mobile-app.md](mobile-app.md) §4.10) · Phases RC0–RC5 of [IMPLEMENTATION_PLAN.md](../IMPLEMENTATION_PLAN.md)

Remote control means one device drives agents that run on another: a phone approving
a permission prompt, a laptop steering a run on a desktop or VPS, a second computer
following a transcript live. The future mobile app ([mobile-app.md](mobile-app.md))
is a client of this design, so this document also serves as its protocol contract.

## 1. What was there before

Halterio already had remote control, but only for **signed-in accounts**:

```
UI ─ IPC ─ engine A ══ wss ══ DeviceRoom DO (Cloudflare edge) ══ wss ══ engine B ─ IPC ─ UI
                       ↑ WorkOS JWT                                ↑ WorkOS JWT
```

- `crates/rpc/src/device_room.rs`: `HostRelay` (a device serves its whole RPC surface
  through the relay), `DeviceLink` / `LinkCache` (dial another device), byte frames
  `{s,k,to,from}`, keepalive with an end-to-end echo.
- `crates/engine/src/rpc.rs::forwardable`: the methods that honor `targetDeviceId`.
- `edge/src/device-room.ts`: the relay Durable Object.
- Trust model: every device signed in to the same account is a trusted peer with full
  workspace access (see ARCHITECTURE.md, "Remote workspace file trust boundary").

That path keeps working in Halterio once an edge is deployed
([guides/self-hosting-edge.md](../guides/self-hosting-edge.md)). Its costs: a
Cloudflare account, a WorkOS project, an always-online third party, all-or-nothing
trust, and relay frames the edge can read (TLS terminates at Cloudflare).

## 2. Goals

1. **Account-free pairing**: scan a QR code and you're in. No sign-up, no cloud
   dependency on a LAN or tailnet.
2. **End-to-end encryption**: Noise between the two engines or apps. Any relay in
   between (including our own edge) only sees ciphertext.
3. **Per-device permissions**: a phone can approve prompts and send messages without
   also being able to read `.env` or open a shell.
4. **One RPC surface**: the remote client speaks the same ndjson RPC as the local UI.
   Handlers stay as they are; a policy layer filters what each paired device may call.
5. **Revocable and auditable**: Settings lists every paired device, its last-seen time,
   scopes and recent actions. Revoking one kills its sessions immediately.
6. **Off by default**: no listener and no open port until the user enables remote
   access.

Non-goals: replacing the account relay; NAT traversal or hole punching (use the edge
relay or a tailnet); multi-user sharing (a paired device acts as the owner, with
scopes).

## 3. Architecture

```
            ┌──────────────── host engine (desktop / headless) ─────────────────┐
            │                                                                   │
 local UI ──┤ IPC ws://127.0.0.1:28654 (bearer ipc-token) ──┐                    │
            │                                               ▼                    │
            │                                     RpcService (engine)            │
            │                                               ▲                    │
 paired  ───┤ Direct Link listener :28655 ── Noise ── ScopedService(policy, dev) ─┘
 clients    │   (LAN / tailnet, opt-in)                     ▲
            │                                               │
            │ Edge relay (optional) ── Noise-in-relay ──────┘   (RC4)
            └───────────────────────────────────────────────────────────────────┘
```

New crate **`crates/remote` (`halterio-remote`)**:

| Module | Responsibility |
| --- | --- |
| `noise.rs` | Noise `XXpsk3` (pairing) and `IK` (reconnect) over `snow`, 25519 / ChaChaPoly / BLAKE2s. |
| `frame.rs` | Prelude and transport codec. Each WebSocket binary message is one Noise transport message (at most 65,535 bytes, so at most 65,518 bytes of payload after the 16-byte tag and a 1-byte header). The header marks a fragment as `more` or `last`, and the receiver reassembles one RPC envelope up to 16 MiB. The RPC layer doesn't bound its frames (a `WatchChats` snapshot can be megabytes), so the transport has to. |
| `identity.rs` | The device's long-term static keypair in `{data_dir}/remote/identity.key`, owner-only and written atomically like `ipc_auth::write_token`. v1 has no OS keychain: the engine keeps no other secret there either (`session.json` and `ipc-token` are files), and headless Linux hosts often have no Secret Service. The keychain is a later `KeyStore` backend. |
| `pairing.rs` | Pairing state machine: offer → handshake → host approval → credential. |
| `store.rs` | `{data_dir}/remote/paired-devices.json`: id, name, platform, static public key, scopes, created / last-seen, revoked flag, and `origin` (`paired`, or `account` for a device the Halterio account introduced, with its `kind`; rows from before have none and load as `paired`). Atomic writes like `ipc_auth::write_token`. `sync_account` mirrors the account device directory ([one-connection-model.md](one-connection-model.md) §3): an entry becomes a device with its directory id and its kind's default scopes, scope edits made here survive refreshes, and an entry that is revoked or leaves the directory loses its sessions at once. |
| `account.rs` | Account device kinds, their default scopes ([one-connection-model.md](one-connection-model.md) §4) and the directory entries a host mirrors. |
| `signing.rs` | The device's Ed25519 signing key (second line of `identity.key`; a one-line file gains one on load, its X25519 line untouched) and the directory proof message. |
| `policy.rs` | `Scope` set and the method → scope table (§5.3). Pure, exhaustively tested. |
| `listener.rs` | TCP listener: bind policy, per-IP rate limits, connection cap, the addresses an offer advertises. |
| `link.rs` | The WebSocket side shared by both ends: handshake loop, sealed envelopes, the pump between a `Session` and the RPC string channels, control envelopes. |
| `host.rs` | `RemoteHost`: owns the identity, store, offer, audit and live connections; serves each accepted socket (handshake timeout, pair or resume, `ScopedService`, revocation). |
| `discovery.rs` | mDNS `_halterio._tcp.local.` advertisement and browse (`mdns-sd`). The TXT record carries `v=1`, the device id, its name and its key fingerprint, never secrets. A host advertises only its local-network addresses (not loopback, link-local or tailnet: tailnets carry no multicast), and only while listening. Adverts are unauthenticated hints: the handshake still checks the key. |
| `client.rs` | Dialer for controllers: address candidates (last good, mDNS, QR list, manual host) → Noise IK → `RpcClient` over the encrypted channel. `pair` / `pair_watching` (reports the host key once the handshake is done), `resume` for one address, `resume_any` for a candidate list. |
| `hosts.rs` | The controller's side of `store.rs`: `{data_dir}/remote/paired-hosts.json` lists the hosts this device paired with (id, name, host key, addresses with the last good one first, granted scopes, revoked flag, and `cloud` when it paired through its account's Cloud pairing, §5.3a). Same file rules as the store. A host whose id is already paired with another key is refused until the old entry is revoked or removed (D-02). |
| `audit.rs` | Ring buffer (last 500) of remote calls: time, device, method, chat id, outcome. Persisted. |

Engine integration (`crates/engine`):

- `remote_host.rs` starts or stops the listener from the `remote-access` settings and
  wraps the engine's `RpcService` in `ScopedService { device, policy, audit }` per
  connection. Remote connections go through the same `serve_connection` seam IPC uses
  (`crates/rpc/src/server.rs`), so every handler works without changes.
- `remote_peers.rs` (controller side, RC3a): a task per paired host resumes the link
  (backing off 1 s → 60 s, five minutes after a refused handshake) and follows the
  host's `WatchDevices`, `WatchSpaces`, `WatchChats` and `WatchSessions`. The rows the
  host owns form an overlay that the IPC service merges into those four watches, so
  the sidebar's device groups, the project picker and MCP's `mesh` see the host like
  an account device. Its device row carries the `direct-link-host` capability and is
  marked seen every 20 s while the link is up; after a drop its sessions and spaces
  stay listed (offline, like an account device's) and its live statuses are cleared.
  Only the IPC service gets the overlay: the relay and Direct Link services serve this
  engine's own rows only. Signed in, the registry also holds the account's other
  devices' rows; the Direct Link services leave those out of their four watches and
  `SearchMessages`, and refuse a call that names one of their chats, projects or
  devices (D-01, `direct_link_rows.rs`). The relay service keeps the account-wide view.
  The exceptions are a Windows host's WSL distros, which
  its Direct Link service relays to its paired devices
  ([wsl.md §2.9](wsl.md#29-distros-through-direct-link-w7)), and the host's Cloud
  computers, relayed to paired devices that hold `cloud` (§5.3a).
- Account devices (P1 of [one-connection-model.md](one-connection-model.md)):
  `account_devices.rs`, while signed in, publishes this engine's entry (keys, name,
  platform, and the addresses Direct Link listens on while it does), reads the
  directory on every registry `devices` frame and (re)join, and mirrors it into the
  store above, so a signed-in phone or computer resumes here with its own key and no
  QR code. Revoking an account device in Settings → Remote access revokes it in the
  directory too. The relay is unchanged. A paired host or a relayed row may not take
  an account device's id with another key: pairing it is refused, and an existing one
  gets no calls and shows no rows (D-02). Relayed rows are kept per host: a relayed
  id may never be this engine's, a paired host's or an account device's, and an id
  (or a chat or project id) that two hosts both list routes to neither. Both are
  checked on every call, not only when the host sends its devices. The ids on the wire
  stay the relayed device's own (phones and older engines name a WSL distro by its
  engine id), so they aren't namespaced under their host.
- Discovery (RC3b): the controller browses mDNS while it has a paired host that isn't
  revoked, or while a `WatchNearbyHosts` stream is open (the Connect form, `halterio
  remote nearby`); otherwise it stays off the network. An advert whose id and key
  fingerprint match a paired host adds its addresses as candidates after the known
  ones, and wakes the host's task when it is offline (at most every 5 s). Anyone on
  the network can advertise any id, so an advertised address never counts as the
  host's answer (a refusal there doesn't mark the host refused) and isn't saved until a
  link through it works. The host advertises from `remote_host.rs` while its listener
  runs; `RemoteStatus.advertised` says whether it does.
- Routing: forwardable calls whose `targetDeviceId` is a paired host use its Direct
  Link `RpcClient` in place of the `DeviceLink` (a host that is also an account device
  falls back to its relay while the link is down). A `Mutate` op on a paired host's
  rows (`createChat` with its `deviceId`, space or parent chat; chat ops by `chatId`;
  `renameSpace` / `deleteSpace`) is sent to that host as is, where its own policy
  applies. `renameDevice` and `removeDevice` on a paired host rename or forget it on
  this computer. A forwardable call that names a paired host's chat (`chatId`) but no
  device gets that host as its `targetDeviceId`: the desktop watches a transcript by
  chat id alone, since for account devices the engine opens the chat doc itself. When
  the account registry has the row too, the account path wins.
- Testing on one machine: anything probing new localhost ports with plain HTTP (a
  running Halterio's preview discovery does) counts as failed handshakes from
  `127.0.0.1`, and five a minute block loopback for 15 minutes. LAN and tailnet peers
  have their own addresses, so only loopback setups notice.

## 4. Wire protocol (v1)

### 4.1 Pairing offer (QR / link)

```
halterio://pair?v=1
  &d=<host device id>
  &n=<url-encoded host name>
  &k=<host static public key, base64url, 32 bytes>
  &s=<pairing secret, base64url, 32 bytes>
  &a=<addr1,addr2,…  host:port candidates: LAN IPs, tailnet name>
  &e=<expiry, unix seconds>
```

- Made by `BeginPairing`. Shown as a QR code and as a 12-character code
  (`XXXX-XXXX-XXXX`, Crockford base32 of a separate 60-bit secret) for typing on
  devices without a camera. A host has at most one active offer, so the code needs
  no lookup id.
- Single use, expires in **5 minutes**, cancelled when the dialog closes. The first
  client to finish the handshake and send its `PairRequest` claims the offer; nobody
  else can use it after that, whatever the answer. Ten failed handshakes cancel it.
- Clients ignore unknown offer parameters so newer hosts can add some; known ones are
  checked strictly (link ≤ 2 KiB, ≤ 8 addresses, name ≤ 128 bytes).

### 4.2 Handshake

1. The client opens `wss://<addr>/link` or `ws://<addr>/link`. TLS is optional
   because Noise provides confidentiality and authentication. The first binary
   message starts the Noise handshake. A text prelude
   `{"v":1,"mode":"pair"|"resume","via":"qr"|"code"}` picks the pattern (`via` only
   with `pair`).
2. **Pair**: `Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s` with
   PSK = `BLAKE2s("halterio-pair-v1" ‖ via ‖ secret)`, where `via` is `qr` (the 32-byte
   secret) or `code` (the 60-bit one), named in the prelude. With a QR offer the client
   checks that the host static key equals `k`. A typed code carries no `k`, and an
   attacker posing as the host can try every 60-bit secret offline against message 3.
   So on that path both screens show the host key's fingerprint and the user confirms
   they match before approving; `ApprovePairing` refuses the request until they do.
   The host now knows the client's static key and that the client holds the secret.
3. The client sends `PairRequest {name, platform, appVersion, requestedScopes}`. The
   host UI shows **"Allow 'Daniel's iPhone' to control this computer?"** with
   scope checkboxes. Approval is required, so a leaked QR code alone is not enough.
4. The host replies `PairResult`: `{"status":"approved", deviceId, hostName,
   grantedScopes}` (the host's id and name; a client that typed a code learns them
   here), `{"status":"rejected"}`, or `{"status":"expired"}` when nobody answered
   within 2 minutes. It stores the client key on approval and burns the offer either
   way.
5. **Resume** (every later connection): `Noise_IK_25519_ChaChaPoly_BLAKE2s`. The client
   knows the host static key. The host accepts only keys present, and not revoked, in
   `paired-devices.json`. Unknown keys get a generic error and count against the rate
   limit. IK's first message can be replayed, so the session starts only when the
   client's first transport message (any envelope; the dialer sends a keepalive at
   once) decrypts within the handshake timeout. A replay fails there and counts as a
   failed handshake.

### 4.3 Session

- After the handshake every message is a Noise transport frame whose plaintext is one
  ndjson RPC envelope (`crates/rpc/src/lib.rs` framing: `{id, method, params}` …).
- Keepalive: the client sends the control envelope `{"remote":"echo"}` every 10 s and
  the host echoes it back. Either end drops a connection silent for 25 s. Control
  envelopes are `{"remote":"<kind>"}` with no other field, so they never collide with
  RPC frames, which always carry `id`.
- Rekey each direction after 1 GiB of ciphertext (`snow` rekey). Both ends count
  the same bytes, so no rekey message is needed. A time-based rekey would need one,
  so v1 has none.
- The host can push `{"remote":"revoked"}` and close. Clients forget the host. When
  the listener only stops (remote access turned off, engine quitting), it closes
  without that message, and clients may come back.

### 4.4 Versioning

`v` in the offer and the prelude. Hosts accept the current and the previous major
version. Capability strings ride `EngineInfo` (`remote-link-v1`), as for other
features.

## 5. Host behavior

### 5.1 Listener

- Off by default. Enabled from Settings → Remote access or
  `halterio remote enable [--bind lan|tailnet|all|<ip>] [--port 28655]`.
- `lan` binds to private RFC 1918 / ULA interface addresses only. `tailnet` binds to
  the `100.64.0.0/10` / `fd7a:115c:a1e0::/48` interfaces. Until the person picks one,
  the default is `tailnet` when the machine has a tailnet address and `lan`
  otherwise: on a tailnet, reaching the port already takes the tailnet's login and
  ACLs, so pairing is a second lock rather than the only one. `all` requires an
  explicit confirmation, and Settings and `halterio remote status` keep warning while
  it is on.
- Binding happens when the listener starts; interfaces that appear later (a VPN coming
  up) need a restart, which re-applying the setting does. A wildcard bind advertises
  this machine's non-link-local addresses in the offer (at most 8, IPv4 first).
- Limits (`crates/remote/src/slots.rs`): at most 4 connections per address,
  handshakes and sessions together; at most 8 connections in their handshake and 16
  established sessions, in separate pools so sessions can't starve pairing; at most 4
  sessions per paired device, where a new one closes the device's oldest. A 10 s
  handshake timeout, 5 failed handshakes per IP per minute (then a 15-minute block),
  and pairing attempts only while an offer is active. IPv6 peers count per /64. A
  failure is anything before a session: a bad prelude, a failed handshake, an unknown
  key, or the timeout. A connection from loopback that carries `X-Forwarded-For` (an
  HTTPS relay on the same machine, such as a [Cloud computer](cloud-computer.md)'s public
  URL) counts as the first address in it, so each relayed client is limited on its own.
- An address to dial is `host:port` (plain `ws://`) or a whole `ws://` / `wss://` URL,
  `/link` added when it has no path. The URL form reaches a host behind such a relay.
- Settings live in `{data_dir}/remote/settings.json` (`{enabled, bind, port}`); an
  enabled engine starts listening when its runtime assembles, desktop and headless
  alike.

### 5.2 RPC additions

| Method | Scope | Description |
| --- | --- | --- |
| `RemoteStatus` | local only | `{enabled, bind, port, listening, addresses[], fingerprint, error?}`; `fingerprint` is null until the host has a key |
| `SetRemoteAccess` | local only | `{enabled, bind?, port?, confirmAll?}` → status. Switching to `all` needs `confirmAll: true` |
| `BeginPairing` / `CancelPairing` | local only | → `{uri, code, expiresAt}`; fails while the listener is off |
| `WatchPairingRequests` | local only | stream of `{pending, hostFingerprint}` |
| `ApprovePairing` / `RejectPairing` | local only | `{requestId, scopes, fingerprintConfirmed?}` → `{device}` / `{requestId}`. A request with `confirmFingerprint` (a typed code) is refused unless `fingerprintConfirmed: true`, and stays open |
| `ListPairedDevices` | local only | `{devices}`: store rows plus `fingerprint` and live `connections` |
| `UpdatePairedDevice` / `RevokePairedDevice` | local only | `{deviceId, name?, scopes?}` / `{deviceId}` |
| `WatchRemotePresence` | local only | stream of `{devices}`, connected first, then most recently seen |
| `ListRemoteAudit` | local only | `{deviceId?}` → `{entries}`, newest first: calls (`method`, `chatId`, `outcome`) and events (`event`: `paired`, `pairingRejected`, `pairingAbandoned`, `connected`, `disconnected`, `revoked`, `accessChanged`, `renamed`, `blocked`; with `address` and `detail`). Events from parties that aren't paired have an empty `deviceId`; at most 50 of them are kept |
| `AddRemoteHost` | local only (controller) | `{link, address?}` or `{code, address}` → stream: `{event: "waiting", fingerprint, address}` once the host has the request, then `{event: "paired", host}` or `{event: "failed", message}`. Dropping the stream cancels the attempt (the host burns its offer) |
| `ListRemoteHosts` / `WatchRemoteHosts` | local only (controller) | `{hosts}`: id, name, fingerprint, addresses, scopes, `state` (`connecting`, `connected`, `offline`, `refused`, `revoked`), live `address`, `error` |
| `RemoveRemoteHost` | local only (controller) | `{hostId}`: disconnect, drop its rows, forget it |
| `ListNearbyHosts` / `WatchNearbyHosts` | local only (controller) | `{hosts}`: computers advertised on this network: id, name, fingerprint, addresses, `paired`. Browsing runs while a watch is open |

"Local only" means IPC or in-process. These methods are never callable over a Direct
Link or relay, whatever the scope. The engine enforces this three times: the policy
table, the relay's `remote_host::refuse_over_relay`, and the service paired devices
get, which is built without the remote-access handle.

A pairing connection waits for the answer and then closes; the device reconnects with
`resume`. A client that disconnects while waiting burns the offer, so a device is never
paired without learning it.

### 5.3 Scopes

A client can ask for its current permissions by setting `includeGrantedScopes`
to `true` in `EngineInfo`. After the usual access check, a scoped connection
adds its own `grantedScopes` array to a successful reply. An empty array means
no permissions. Older computers omit the field. Other calls keep their existing
reply shape.

| Scope | Grants | Example methods |
| --- | --- | --- |
| `observe` | read sessions, transcripts, status, diff stats | `WatchChats`, `WatchSessions`, `WatchSpaces`, `WatchDevices`, `WatchDocMessages`, `WatchQueue`, `WatchCheckoutDiffStats`, `ListHarnesses`, `ListModels`, `ListAgentAccounts`, `EngineInfo` |
| `drive` | start and steer agents | `QueueCommand` (send / steer / interrupt / respondInput), `QueueMessage` and queue edits, `ApplyUpdate` (only to the newest official release; its harm is the restart, which stops sessions as `drive` can), `LimitResume` (Cancel / Resume now on a turn waiting on a plan limit), `Mutate` (createChat, rename, archive, markChatSeen, model and branch picks, pins), `ForkSideChat`, `UploadChunk`/`UploadCommit` |
| `review` | read code changes, comment on PRs | `WatchCheckoutDiffs`, `GetCheckoutDiff`, `GetCheckoutFileDiffText`, `ListChangeRequestPage`, `GetChangeRequest*`, `PostChangeRequestComment`, `ListGitHistory` |
| `workspace` | files and git mutations | `ReadWorkspaceFile`, `WriteWorkspaceFile`, `ListWorkspaceDirectory`, `Search*`, `SwitchRef`, `CreateWorktree`, `DiscardWorkingTree`, `RunProjectAction` |
| `terminal` | shells | `OpenTerminal`, `SubscribeTerminal`, `WriteTerminal`, … |
| `admin` | device configuration | `InstallHarness`, `SetHarnessEnabled`, `ActivateAgentAccount`, `StartAgentLogin`, `Set*Settings`, `UpsertProjectAction` |
| `cloud` | start Cloud sessions and start and stop Cloud computers, in the person's own cloud provider account | `CloudComputers`, `CloudComputerStart`, `CloudComputerStop`, `ResolveCloudComputer`, `Mutate createChat {cloud: true}` (with `drive`); calls that name one of the host's own Cloud computers (§5.3a) |

`Mutate` needs `drive`, and each op also needs its own rule in
`policy::MUTATE_OPS`: `createSpace`, `setChatCwd` and a `createChat` that names a
folder (`cwd`, other than a project-less chat's own scratch folder) need `workspace`;
`CreateRepo` needs `admin`; `deleteChat`,
`deleteSpace`, `renameDevice` and `removeDevice` need `admin` (a phone settles
sessions instead of deleting them); `setChatActivity` and `setChatHost` are local only.
An unknown op is denied. A paired device's `createChat` can't name another device as
the host (except one the host relays for it), and starts a Cloud session
(`cloud: true`) only with `cloud` as well as `drive`.

For a manual pairing, a phone starts with `observe + drive + review`. A computer
starts with `observe + drive + review + workspace`. The person at the host can
opt in to `terminal`, `admin` and `cloud`. A client can't ask for them to be
pre-checked. [Account devices have their own defaults](one-connection-model.md#4-scopes-for-account-devices).

Never callable over a Direct Link, whatever the scopes: the §5.2 methods, the Halterio
account (sign-in, orgs, cloud providers, the credential vault, GitHub, and Cloud beyond the
`cloud` scope's four methods: adding, deleting, updating and connecting Cloud
computers, their screens and the per-chat Cloud machines), Computer Use,
simulators, the design broker, voice, engine lifecycle (`StopEngine`), and the plumbing
of the host's own edge connection and local UI (`RelayCommand`, `SyncStatus`,
`FocusChat`, …).

The policy is enforced in the **host engine** (`ScopedService`) before dispatch. The
table is `crates/remote/src/policy.rs::RULES`. A method that isn't listed is denied, so
new RPCs stay remote-inaccessible until someone classifies them. A unit test fails when
a method in `halterio_rpc::methods::ALL` has no policy entry, and another keeps `ALL`
in step with the constants. A paired device controls the host it paired with: a call
whose `targetDeviceId` names any other device is denied, so the host never forwards it
over the account relay. A call that names another device's chat, project or device
row by its id (`chatId`, `spaceId`, `deviceId`, …) is denied the same way, and the
host's watches list only its own rows, even when the host is signed in and its registry
is the account's (D-01). The exceptions are the devices the host relays for its paired
devices (`policy::Relay`): a Windows host's WSL distros ([wsl.md §2.9](wsl.md)), and,
for a device with `cloud`, the host's own Cloud computers (§5.3a). Hiding things in the
client UI doesn't count as security; the file trust boundary works the same way.

### 5.3a The `cloud` scope (phones and Cloud computers)

A phone reaches Cloud through a paired computer that is online and signed in, the way
the web app does through a home engine ([web-app.md §3.4](web-app.md)). The computer
does the Cloud work as it does for its own composer; the phone asks.

- **What it grants.** To start Cloud sessions and to start and stop Cloud computers, which run in the
  person's own cloud provider account. `CloudComputers`, `CloudComputerStart`, `CloudComputerStop`,
  `ResolveCloudComputer` and `Mutate createChat {cloud: true}` (which also needs
  `drive`). Adding, deleting, updating and connecting Cloud computers, their screens,
  the cloud providers, the vault and every other account-wide method stay local only.
- **Reaching the Cloud computers.** The host's Relay hook names, besides its WSL
  distros, the Cloud computers it is paired with: the hosts it paired with through its
  Cloud pairing (`CloudComputerConnect`, or a Cloud chat bringing a computer up), which
  `paired-hosts.json` marks `cloud`. The edge's `CloudComputers` list doesn't make a
  host one, since each id in it is what that box reported itself (D-03). A host paired
  before the mark existed is marked once the edge lists it and the account directory
  has it as kind `cloud` with the key this computer pinned; otherwise it stays unmarked
  until the person connects it again in Settings → Cloud. A call that names
  one with `targetDeviceId`, or a `createChat` that names one with `deviceId`, passes
  only for a device with `cloud`. Any other paired host of the host stays out of reach.
  The method's own scope is still checked: `cloud` doesn't give `terminal`,
  `workspace` or `admin` on the Cloud computer, and a `drive` call there is still a
  `drive` call. The host checks every call before forwarding it, and the Cloud computer
  trusts the host (it paired with it with every scope).
- **The vault stays out of reach.** Settings → Providers on the desktop sends account
  calls to a Cloud computer's card with `cloudKeys: true`, and the host then lists,
  switches or forgets the account vault's Cloud API keys and Claude plan token itself.
  The policy refuses any call that carries `cloudKeys` from a paired device as local
  only (`policy::LOCAL_ONLY_PARAMS`), whatever its scopes and whichever device it names,
  so neither `observe` nor `admin` reaches the vault through a Cloud computer or a WSL
  distro.
- **Two views.** The service paired devices get comes in two builds, picked on every
  call from the device's live grant (`ScopedService::with_cloud`): without `cloud` it
  shows the host's own rows and its WSL distros', as before; with `cloud` it also shows
  the Cloud computers' devices, projects, chats and sessions (one hop, their own rows
  only, each device row marked `relayed-device` and `cloud-computer`), routes a chat-
  addressed call there by `chatId`, and may wake an asleep Cloud computer for a write,
  like the person's own composer. So a device without `cloud` can't reach a Cloud
  computer's chat by its id either: the host doesn't know it in that view.
- **No silent widening.** No existing pairing gains `cloud`, and the approval sheet never
  pre-checks it. The person ticks it on the approval sheet or later on the paired
  device's row in Settings → Remote access. Granting or removing it closes the device's
  open connections: a stream keeps the view it was opened on, so the device reconnects
  into the view it now has (with or without the Cloud rows).
- **Older engines.** A host from before this scope denies the methods as local only; the
  phone says to update Halterio on the computer. A phone never puts `cloud` in its
  pairing request, so it still pairs with an older host.
- **The phone apps use this scope only when signed in to Halterio**
  ([mobile-app.md](mobile-app.md) §4.5a, §4.10): signed out they show no Cloud and
  never call these methods, whatever the pairing was granted. Signed in, the scope lets
  a paired computer place a Cloud session for the phone; the phone also asks Halterio for
  the account's Cloud computers itself and pairs with each running one directly.

## 6. User experience

### Desktop host

- **No titlebar pill.** RC2 shipped one (`📱 iPhone ●`, the most recent paired
  device); it was removed 2026-11-09. Paired devices and their presence show on
  Settings → Remote access only.
- **Settings → Remote access**:
  - "Allow remote control" toggle, bind mode, port, addresses, key fingerprint
    (4 words from a wordlist, for out-of-band checks).
  - **Pair a device**: QR code + code + countdown. The approval sheet appears inline
    when a device connects.
  - Paired devices: name, platform icon, scopes (editable), last seen, active
    connections, **Revoke**.
  - Activity: the audit log, filterable by device: calls, and when devices paired,
    connected (and from where), changed access or were revoked, plus blocked
    addresses.
- Toast when a paired device connects for the first time from a new address.

### Desktop controller (one Halterio driving another)

- Settings → Remote access → **Computers you control** → **Connect**: paste the link or
  type the code and the other computer's address (`host`, port 28655 by default). While
  the form is open it lists the unpaired computers advertised on this network; clicking
  one fills in its address, and a code alone goes to the only one found. While the host's person decides, this computer shows the key
  it reached, to compare with the host's approval sheet.
- The host asks for `observe + drive + review + workspace`, the computer defaults.
- The host shows up as a device group in the sidebar, and its projects appear in the
  new-thread project picker, the same way synced devices do today. Each paired
  computer's row in Settings shows its connection and a **Forget** action. A host that
  revoked this computer shows as such and is not dialed again.
- Headless: `halterio remote connect <link | code [--address host[:port]]>` (a code
  without an address uses the one unpaired computer found nearby),
  `halterio remote nearby`, `halterio remote hosts`, `halterio remote disconnect <host>`.

### Headless host

```bash
halterio remote status                       # on/off, bind, port, addresses, host fingerprint
halterio remote enable --bind tailnet        # [--bind lan|tailnet|all|<ip>] [--port 28655] [--yes]
halterio remote pair                         # terminal QR + code + countdown, then y/N on the request
halterio remote pair --approve --name "CI"   # for scripts: approve the first request
halterio remote list                         # name, platform, scopes, last seen, live connections
halterio remote revoke <device>              # id, unique id prefix, or exact name
halterio remote audit [<device>]             # recent remote calls, newest first
halterio remote disable
```

The commands talk to the running engine over IPC, like `halterio automations`. Each one
takes `--json`; `pair --json` prints one event per line (`offer`, `request`, then
`paired`, `rejected`, `expired`, `gone` or `cancelled`) and asks on stderr.

- `--bind all` asks y/N first, or needs `--yes` when stdin isn't a terminal.
- `pair` grants what the device asked for, minus `terminal` and `admin`, unless
  `--scopes observe,drive,…` names them. A device that typed the code doesn't pin the
  host key, so `pair` shows the host fingerprint and asks whether the device shows
  the same one. `pair --approve` rejects such a request: the check needs a person.
- Ctrl-C during `pair` cancels the offer (`CancelPairing`) and exits with 130.
- `pair` fails with a clear message when remote access is off or the listener didn't
  start; every command fails clearly when no engine is running.

## 7. Off-network access (RC4)

> Superseded by [one-connection-model.md](one-connection-model.md): the account introduces
> devices and Direct Link frames ride the relay (`dl` frames), authenticated by the keys the
> account directory pins rather than a separate `paired` auth mode. Built in P2 (#403):
> `RemoteHost::serve_frames` runs this section's handshake and session over a relay conn,
> for devices already in the paired store, with the listener on or off. The edge still
> authenticates sockets with the account token; there is no `paired` room mode, and
> pairing itself still needs the listener.

When the two devices can't reach each other directly, the **edge relay** can carry
Direct Link frames:

- New `DeviceRoom` auth mode `paired`: the host registers its room with a room key
  derived from its static key. Clients authenticate with a short-lived token signed
  by the paired-device key. No WorkOS involved.
- Frames inside the relay are the same Noise transport frames, so the edge only sees
  ciphertext and routing headers.
- Until RC4 ships, the recommended setup is a tailnet (Tailscale, Headscale or
  WireGuard) with `--bind tailnet`.

## 8. Security considerations

| Threat | Mitigation |
| --- | --- |
| Someone on the LAN scans the port | listener off by default; Noise needs a paired key; rate limits; no banner beyond the prelude |
| Shoulder-surfed or leaked QR | 5-minute single-use secret plus explicit host approval |
| MITM during pairing | the client pins `k` from the QR; the XXpsk3 PSK binds the secret |
| Stolen phone | revoke from the host; scopes limit the blast radius; optional device-side biometric gate in the mobile app |
| Malicious relay | end-to-end Noise; the relay sees routing metadata only |
| Over-privileged remote | deny-by-default scope table, enforced on the host and tested |
| Replay | Noise nonces; the RPC command ledger already dedupes `QueueCommand` ids |
| Key theft from disk | OS keychain where available, file fallback with owner-only ACL |

Security review gate: RC1 doesn't merge without a written threat-model review and
fuzzing of the frame decoder (`cargo fuzz`, decoder and handshake).

## 9. Testing

- Unit: policy table completeness, pairing state machine, store migrations, offer URI
  parsing, rate limiter.
- Integration (`crates/engine/tests/remote_link.rs`, in CI's core job): an
  in-process host engine on loopback, and a controller using
  `halterio_remote::client`, the dialer a phone or another Halterio uses. One test
  per scenario, each with its own engine: pair (approve, reject, a burned,
  cancelled or expired offer); drive a mock-harness run and answer an input
  request; scope denial; revoke during a live stream (ends within 1 s); reconnect
  after the listener and the engine restart; the audit log; and a second engine as
  controller (pair by link and by typed code, the host as a device, a run and a
  `Mutate` over the link, revoke, forget).
- Fuzz: Noise frame and prelude decoder.
- E2E script `scripts/remote-smoke.sh`: a headless host (`HALTERIO_HARNESS=mock`)
  driven by the `halterio remote` CLI, and the `crates/remote/examples/remote_smoke.rs`
  device, like `scripts/e2e-smoke.sh`; then a second headless engine pairs
  with the host through `halterio remote connect` and sees it connected. Not run in CI.

## 10. Phases

| Phase | Deliverable |
| --- | --- |
| **RC0** | This design reviewed. The account relay verified against a self-hosted edge (guide). |
| **RC1** | `halterio-remote`: identity, Noise, store, policy, listener, pairing. Headless CLI pairing. Integration tests. |
| **RC2** | Settings → Remote access UI, approval sheet, audit view; the titlebar pill it shipped was removed in PR #156 (§6). |
| **RC3** | Desktop-as-controller: paired hosts as sidebar devices, routing through the Direct Link (RC3a ✅). mDNS discovery (RC3b ✅). |
| **RC4** | Off-network relay through the edge (`paired` auth mode). |
| **RC5** | Mobile client SDK surface: done as `crates/mobile-link` over `crates/remote`, which the phone apps use. The thin client crate this phase first planned on was never used and is gone. |

## 11. RC0 review (2026-10-26)

Checked against the code on `main`. The seams the design relies on exist:
`halterio_rpc::serve_connection` takes string channels, so a decrypting transport plugs
in without touching handlers, and `ipc_auth::write_token` is the atomic owner-only
writer to reuse.

The account relay (§1) works against Halterio's own edge. It was checked by hand on
staging (a second headless engine: device list, relay, remote project) and on
production (desktop sign-in and workspace sync). `scripts/e2e-smoke.sh` ran end to end
on Linux on 2026-11-20 (plan item E4): it passed once the edge's own wrangler was
installed, and now installs it itself.

Changes made to the design above:

| # | Was | Now | Why |
| --- | --- | --- | --- |
| 1 | 16-byte pairing secret used as the PSK | 32-byte secret; the PSK is derived with a domain label | Noise PSKs are exactly 32 bytes |
| 2 | 8-character code: 40 bits of the secret plus a lookup id | 12 characters, a separate 60-bit secret, no lookup id | 8 Crockford characters hold 40 bits in total, so there was no room for an id. One active offer per host makes the id unnecessary |
| 3 | Typed code trusted like the QR | Typed code needs a fingerprint match on both screens | Without `k`, a fake host can brute-force a short PSK offline from handshake message 3. A PAKE (CPace) would remove the manual check; deferred |
| 4 | "At most 64 KiB plaintext", chunking left to the RPC layer | Fragmentation in `frame.rs`, 16 MiB reassembly cap | Noise messages max out at 65,535 bytes including the tag, and RPC frames are unbounded |
| 5 | Rekey every 1 GiB or 1 hour | Every 1 GiB per direction | Byte counts stay in step on both ends; a timer would need a rekey message |
| 6 | OS keychain with a file fallback | File in v1, keychain later | Matches how the engine stores its other secrets; fewer platform dependencies for RC1 |
| 7 | Policy completeness test over `methods` | Needs a new `methods::ALL` | `methods` has no list to iterate |

RC1 security gate (§8): done on 2026-10-28, see
[security/remote-control-review.md](../security/remote-control-review.md). The written
threat-model review of the implementation is there, and the prelude, fragment, session,
offer, handshake and pairing decoders were fuzzed with no crash. Ten findings are fixed
(among them a revoke racing a resume, IK message 1 replay, and audit amplification by a
paired device). Still open: per-address connection caps (R-11), enforcing the
typed-code fingerprint check in `ApprovePairing` (R-12, must close before RC4), and
lifecycle events in the audit (R-13). The review also lists what RC4 needs before the
relay path opens. R-11, R-12 and R-13 were fixed on 2026-10-28 in a follow-up; see
the review.
