# One connection model

Status: **P1 done** in #398 (2026-11-26; the device directory, see §8) · **P2 done** in
#403 (2026-11-26; Direct Link inside the relay, see §8) · **P3 done** in #406 (2026-11-26;
the web app as a device, see §8) · **Cloud computers** on the directory and `dl` in #407
(2026-11-26, see §8) · **P4 done** in #408 (2026-11-26; signed command and queue rows,
see §8) · **P5 built** in #410 (2026-11-26; account lock, signed revocations,
sign-out revokes the device, see §8) · Follows the
[account and remote-connection review](../security/account-remote-review.md) · Replaces
RC4 in [remote-control.md](remote-control.md) §7

Halterio has two ways to reach a computer today, and they trust different things:

- **Signed in (the account relay).** A WorkOS access token is the whole credential. The
  edge passes plaintext RPC between devices, and every device on the account is a full
  peer. The engine's `refuse_over_relay` lists are its only limit.
- **Paired (Direct Link).** A pinned X25519 key and a Noise session end to end, with
  scopes per device that the host enforces.

The review found that the worst bugs come from where the two meet (D-01, D-02, D-03,
A-06). It also found that an account token is a shell on every computer of the account,
and that the edge itself can be one (A-03).

This design keeps both pieces but gives each one job, the way Tailscale splits its
coordination server from WireGuard:

- **The account introduces devices.** Sign in, and your computers, phones and browsers
  learn each other's public keys from the edge.
- **Direct Link is the only way to control a computer.** Every RPC runs inside a Noise
  session with scopes checked on the host, directly or through the relay. The relay
  carries ciphertext.

The person sees one list of devices and one way to connect, which is signing in. A QR
code stays available for setups with no account.

## 1. Goals

1. **One trust model.** Whether a device came from the account or a QR code, it is a
   pinned key with scopes. The same `ScopedService` and the same row checks apply to
   every remote call.
2. **A token alone can't control a computer.** Stealing an access token (XSS, logs, a
   leaked sign-in code) must not be enough to run anything. Control needs a device key
   the host trusts.
3. **The edge can't control computers.** A compromised edge or Cloudflare account can
   read what is synced and deny service. It can't open a terminal, write a file, or start
   a turn.
4. **Revocation that bites.** Removing a device closes its sessions on every host at
   once, and its key stops working everywhere, direct or relayed.
5. **No new steps for the person.** Signing in on a new device is all it takes, apart
   from the optional approval in §6.
6. **Works without the account.** QR pairing on a LAN or tailnet keeps working, with no
   edge and no sign-up.

Non-goals for now:

- **End-to-end encrypted sync.** Session docs, transcripts and the registry stay readable
  by the edge (§9).
- **Several people on one account.**
- **NAT hole punching.**

## 2. What exists

- **Device keys.** Every engine has `{data_dir}/remote/identity.key` (X25519,
  `crates/remote/src/identity.rs`). Phones have one each in the Keychain or Keystore.
  The web app has none.
- **Noise.** `XXpsk3` for pairing and `IK` for resume (`crates/remote/src/noise.rs`),
  with link pumps over a WebSocket (`link.rs`).
- **Scopes.** `observe`, `drive`, `review`, `workspace`, `terminal`, `admin` and
  `cloud`, with a deny-by-default method table (`policy.rs`).
- **The relay.** `edge/src/device-room.ts` and `crates/rpc/src/device_room.rs` give
  every client socket a `connId` virtual connection, which today feeds the full
  `RpcService` with `Caller::Peer`.
- **Commands through sync.** A command for a chat on another computer is written as a
  row in the chat's synced doc (chat2). The host runs rows it finds there
  (`doc_host.rs`, `spawn_command_delivery`; [remote-send-delivery.md](../remote-send-delivery.md)).
  Whoever can write the doc can start turns: today that is any token holder, and the
  edge.

## 3. Device directory (the account introduces)

The edge keeps, per user, a list of the account's device keys:

```
GET  /account/devices          → [{deviceId, kind, name, platform, publicKey,
                                    signingKey, addedAt, approvedBy?, revokedAt?}]
POST /account/devices          {deviceId, kind, name, platform, publicKey,
                                 signingKey, proof}   (proof = signature by signingKey)
POST /account/devices/{id}/revoke   {by, sig}          (signed by a device, §6)
```

- **`kind`** is `computer`, `phone`, `browser` or `cloud`.
- **`publicKey`** is the device's X25519 Noise static key.
- **`signingKey`** is a new Ed25519 key kept next to it, used to sign directory changes
  and commands (§5). `identity.key` gains a second line. Phones and browsers make one
  the same way.
- **Publishing.** A device publishes on every sign-in, and an unchanged entry is a
  no-op.
- **Cloud computers.** They are published by the CloudAccount DO when they are created,
  from the key the box reports once (this fixes D-06: the key is pinned at create, never
  replaced from later output).
- **Hosts.** Every engine watches the directory (a registry-room stream; no polling) and
  keeps a local copy, `remote/account-devices.json`. A key in the directory becomes a
  `PairedDevice` with `origin: account` and the default scopes for its kind (§4). It is
  the same store and the same `ScopedService` as a QR pairing.
- **Leaving the directory.** A key that leaves (revoked, signed out) is revoked locally:
  its sessions close at once (`RemoteHost::revoke_device`).
- **Pinning.** Device ids are the directory's. A paired or relayed id may never shadow
  one (fixes D-02). Relayed devices are named under their host (`wsl:<host>:<distro>`).
  For now a controller keys relayed rows by their host instead, and an id that is taken,
  or that two hosts list, routes nowhere ([remote-control.md](remote-control.md) §3).

The edge is still the introducer, so a compromised edge could add a key of its own. §6
closes that.

## 4. Scopes for account devices

The default scopes come from the device's kind. The person can change them per host in
Settings → Devices, as for a paired device.

| Kind | Default scopes | Opt-in |
| --- | --- | --- |
| `computer` (desktop engine) | observe, drive, review, workspace, terminal | admin, cloud |
| `phone` | observe, drive, review, cloud | workspace, terminal, admin |
| `browser` (web app) | observe, drive, review, workspace | terminal, admin, cloud |
| `cloud` (a Cloud computer as a controller) | none | everything |

- **Why computers get `terminal`.** Mesh (agents working on other machines) and opening
  a terminal on another computer are core desktop features, so a computer keeps today's
  reach, minus `admin`.
- **Why phones and browsers start narrower.** They are the easiest devices to lose or to
  run someone else's script in.
- **Phones on a Cloud computer also get `workspace`** (2026-12-14). Starting a Cloud
  session in a GitHub repo clones it there (`CloneRepo`), and a Cloud computer has no
  Settings where the person could tick `workspace` for a phone. The box holds only the
  account's repos, and `drive` already runs agents with full reach on it. A scope edit
  made there still wins (`AccountKind::cloud_computer_scopes`).
- **Why Cloud computers get nothing** (2026-12-05 audit, RC-4, F3-10). A Cloud
  computer's entry comes from the edge (the key its box reported), and the engine that
  pairs it approves it under the lock. Default scopes would let a compromised edge get a
  key of its own into every locked host. A Cloud computer never dials another computer: it
  isn't signed in, so it has no relay link and no paired hosts; Mesh, Cloud sessions and
  phones all reach it from the desktop, never the other way. So a `cloud` entry has no
  scopes on any computer, the one that paired it included. The person can grant some per
  host.
- **The web terminal.** It needs `terminal` on that host, and the web app asks for it the
  first time ("Allow terminals from this browser on Studio Mac?" on the host, see §6).
- **What stays `LocalOnly` for every remote caller,** whatever the scopes: the
  computer's Halterio account, remote-access settings, Computer Use, the design broker,
  simulators, secret answers, and the vault. `refuse_over_relay` becomes the same list,
  checked in one place.

## 5. Control runs inside Noise

### 5.1 RPC over the relay

- **A new frame kind.** The relay gets frame kind `dl` beside `rpc`. Its payload is one
  Direct Link WebSocket message: a Noise handshake message or a sealed transport
  message, exactly what `link.rs` sends today.
- **Host side.** `HostRelay` routes a `connId` that speaks `dl` into a new
  `RemoteHost::serve_frames(...)`, the same handshake and session code as `serve`, over a
  frame channel instead of a TCP WebSocket. The session runs under `ScopedService` with
  the device's scopes and `Caller::DirectLink { device }`.
- **Client side.** `DeviceLink` dials `IK` with the host's key from the directory. Phones
  do the same in `mobile-link`. The web app gets a Noise client (§7).
- **Feature detection.** A host advertises `relay-noise-v1` in its device row's
  capabilities, and clients prefer `dl` when the host has it.
- **Limits.** Per-device session limits (`slots.rs`) apply to relayed sessions, keyed by
  device rather than address (which also fixes D-04 for Cloud computers).
- **What the edge still sees.** It keeps the socket's JWT for routing and abuse limits,
  plus `connId`s, timing and sizes. Not the payload.

### 5.2 Commands in synced docs are signed

A command row in a chat doc carries `{deviceId, sig}`. `sig` is the issuing device's
Ed25519 signature over the chat id, command id and a hash of the canonical command
body.

- **What the host checks** before running a row:
  1. The signer is a non-revoked device in its directory, or a QR-paired device.
  2. The signer holds `drive` on this host, plus any scope the command needs, such as
     `workspace` for attachments.
  3. The command id is new. The command ledger already dedupes ids.
- **Unsigned rows.** Rows from older clients run only while the transition switch (§8)
  is on.
- **Other writes stay unsigned:** titles, read marks, pins, drafts. A forged one can
  mislead but can't run anything. The host checks every row that leads to an action,
  which means commands, permission answers, and question answers.

This is what makes goal 3 hold. Without it, the edge (or anyone with a token) could
still start turns by writing rows.

### 5.3 What the edge and a token can still do

| Capability | Edge or token holder today | After |
| --- | --- | --- |
| Run commands, terminals, file writes | yes | no (Noise and signed rows) |
| Read transcripts and synced state | yes | yes, until §9 |
| Read workspace files on demand | yes (RPC) | no |
| See which devices exist and when they talk | yes | yes |
| Deny service | yes | yes |
| Introduce a device | yes | only with approval when account lock is on (§6) |

## 6. Approving new devices (account lock)

**Signing in is enough.** A device joins the account when the person signs in on it, with no
approval on another one. Account lock is for who wants more: it's off until the person turns
it on (Settings → Remote access on a computer, Settings → Account on phones and the web), and
no app or server turns it on, or asks for it, by itself. Until 0.13.0 a new account's first
device turned it on, and people were stopped at their second device by an approval they had
never asked for.

With the directory alone, the edge is trusted to say which keys are the user's. Account
lock removes that trust, as Signal's device linking and Tailscale's tailnet lock do. With it
on:

- **The first device signs itself in.** The first device that signs in to an account
  becomes the root of trust; its entry is signed by its own `signingKey`.
- **New devices need an approval.** A new device's entry counts only once an approved
  device has signed it (`approvedBy`, a signature over the new keys and kind).
  - **On the new device:** signing in shows "Approve this sign-in on another device",
    with a short code.
  - **On every approved device:** each one shows a card, "Pixel 9 wants to join your
    account. Code 4821-…", with Approve and Deny.
  - **Hosts:** they ignore directory entries without a valid approval chain.
- **Revocation is signed by a device too.** Signing out publishes the device's own
  signed revocation; revoking another device needs a signature from an approved device.
  A revocation the edge simply drops is the one gap. Hosts therefore also drop sessions
  from a device the directory no longer lists, but they never add keys on the edge's
  word.
- **Recovery.** When no approved device is left, a recovery code shown once when the
  lock is turned on lets a new device approve itself. Without the code, recovery means
  resetting the lock from a signed-in device, which revokes every key and starts over
  (sessions and data on the computers stay).
- **Cloud computers.** They are approved by the device that created them. The phone or
  desktop that presses Create signs the new box's keys.
- **Default: off.** Turning it on approves every device signed in then. Any approved device
  turns it off again: a request to join says so next to Approve, and the device that waits
  says where. Turning it off lets the waiting devices in. The lock record is signed, so the
  edge can't turn a lock off that an older app turned on by itself; the person does.

Without the lock, the directory still gives goals 1, 2, 4 and 5. A stolen token can
introduce a key, but every desktop host rings "New device on your account" and lists it
under Settings → Remote access for a week, with its default scopes only (since the
2026-12-05 audit, RC-7; see §8 P5 notes). Turning the lock on is up to the devices the
account already had (EC-2, §8).

## 7. The web app

- **Its key.** A browser is a device with a non-extractable WebCrypto key (X25519 for
  Noise, Ed25519 for signing) in IndexedDB, created at the first sign-in in that browser.
- **What an XSS can and can't do.** It can use the key while the page is open, but can't
  take it away. Revoking the browser in Settings ends it.
- **Noise.** Noise `IK` runs in TypeScript over WebCrypto or a WASM build of
  `crates/remote`'s noise code. Pick whichever passes the existing handshake vectors
  first.
- **Fallback.** Browsers without WebCrypto X25519 get a clear "This browser can't
  connect securely" message, not the plaintext relay.
- **The token stays for the edge.** The access token is still needed for edge routes:
  sync and Cloud. Moving it out of WebSocket URLs (a single-use ticket from a
  POST, E-02) is part of this phase.

## 8. Migration

Each phase ships on its own and leaves everything working.

| Phase | What | Notes |
| --- | --- | --- |
| P0 | Review fixes (C-01, E-01, E-02, A-01/02, A-04/05/07/08, D-01/02/03) | in progress; needed whatever the model |
| P1 | Device directory: edge routes, `signingKey`, publishing from engines, phones and Cloud create; hosts mirror it into the paired-device store as `origin: account`; Settings → Devices lists every device, account or QR, with scopes and Revoke | **done** (#398). No transport change. Notes below |
| P2 | `dl` frames: Noise inside the relay for engine↔engine and phones (Rust `DeviceLink`, `mobile-link`); hosts advertise `relay-noise-v1`; clients prefer it | **done** (#403). Plaintext `rpc` frames still accepted. Notes below |
| P3 | Web app: device key, Noise client, connection ticket instead of `?token=` | **done** (#406). The web app sends no plaintext to a computer that speaks `dl`. Notes below |
| P4 | Signed command rows; hosts check them | **done** (#408). Unsigned rows still accepted while "Allow older Halterio apps" is on. Notes below |
| P5 | Account lock (§6), signed revocations, sign-out revokes the device everywhere (fixes E-04 and D-05) | **built** (#410). Off until the person turns it on, after 0.13.0. Notes below |
| P6 | Transition switch off by default: plaintext `rpc` relay frames and unsigned command rows are refused ("Allow older Halterio apps" in Settings → Remote access) | **built** (2026-12-25), for 0.14.0. Notes below |
| P7 | Remove the plaintext relay path and the switch; `refuse_over_relay` folds into the `LocalOnly` policy | |

- **What P1 built, and how it differs from §3.**
  - The directory lives in a `RegistryRoom` instance named `acct1/{userId}`; a change
    fans out to the user's `reg1/{org}/{user}` rooms as a `devices` frame for sockets
    whose hello said `watch: ["devices"]` (older clients never get it).
  - Revocation is by the user's bearer (`{by}` is recorded, not signed; §6 signs it). A
    revoked id and its keys stay revoked: re-admitting one waits for P5's approvals.
  - Keys are pinned per id and per key; at most 200 live entries per user.
  - Entries carry optional `addresses` (where Direct Link listens), which a phone dials
    before the relay.
  - A phone's id is `phone-` and its key fingerprint.
  - A Cloud computer's id and key are pinned at the first pairing offer that reports
    them (D-06); a later offer with another id or key is refused. Its entry has no
    `signingKey` yet.
  - The host's view of the directory is mirrored into `paired-devices.json` itself; the
    raw copy, `remote/account-devices.json`, only feeds the id guard at start.
  - Settings → Remote access (not a separate Devices page) lists every device.
  - Relayed ids aren't namespaced yet: a relayed row whose id is taken is refused.
- **What P2 built, and how it differs from §5.1.**
  - The edge is unchanged: it forwards any frame kind by `to`/`from`. A `dl` frame has
    `s` and `k` both `"dl"`; its payload is one Direct Link WebSocket message (the
    prelude first, then Noise handshake and transport messages with their fragment
    header), and an empty payload closes the conn.
  - On the host, a `connId`'s first frame decides: `dl` goes to
    `RemoteHost::serve_frames`, `rpc` to the plaintext service, and frames of the other
    kind on that conn are dropped. The handshake, the R-09 first-message proof, the R-01
    revoke check and the scopes are the listener's code (`link.rs` runs both over a
    `Wire`).
  - Only a resume (`IK`) from a key in the paired-device store gets in, account or QR.
    Pairing (`XXpsk3`) isn't offered through the relay.
  - The relay path doesn't depend on remote access: a host serves `dl` with its listener
    off. Turning the listener off closes the listener's sessions only; signing out closes
    the relay's (`disconnect_relayed`, its own epoch for R-02).
  - Relayed conns have their own slots (`RelaySlots`): 8 handshakes, at most 2 of them per
    device once the key is read, and 16 sessions. The per-device session cap (4, oldest
    closed) is shared with the listener. Failed relayed handshakes aren't counted against
    an address, since the relay has none to give.
  - Cloud computers didn't mirror the directory in P2; they do since #407 (below).
  - Clients fall back to plaintext when the host doesn't advertise `relay-noise-v1`, its
    key isn't in the directory, or it refuses the handshake (its directory copy doesn't
    list the client yet). That fallback went away with P6 (below). Phones (WB-1, 2026-12-05) pin
    every computer they have seen advertise it (`Account::dl_pins`, stored by the app)
    and never send a pinned computer plaintext: no directory, no listed key, or a failed
    `dl` handshake is an error ("Halterio couldn’t check this computer’s key"), not a
    fallback.
  - Over `dl`, a computer gets a computer's default scopes on another computer (no
    `admin` or `cloud` unless granted there), and a phone a phone's: settings that need
    `admin` on another computer, and a phone's terminals and files, are refused until
    the person grants them in Settings → Remote access.
- **What P3 built, and how it differs from §7.**
  - **The key.** At the first signed-in start in a browser profile, the web app makes a
    WebCrypto X25519 key (Noise) and an Ed25519 key (signing), both non-extractable, and
    keeps the `CryptoKey`s in IndexedDB (`halterio-device`). Its id is `browser-` and its
    Noise key's fingerprint, its name "Chrome on macOS" and so on, its platform `web`. It
    publishes kind `browser` with the same proof as Rust (vector:
    `crates/remote/tests/vectors/directory-proof.json`, checked by Rust, the edge and the
    web app). It reads the directory at start and when the registry room's `devices` frame
    says it changed (the registry socket now asks for them).
  - **Safari wraps the Noise key.** Safari (26.6 checked, 2026-11-26) accepts an X25519
    `CryptoKey` in IndexedDB and keeps nothing: the whole record is gone, while Ed25519
    and AES keys survive. When the plain record doesn't read back, the web app keeps a
    `v: 2` record instead: the Noise key's PKCS#8 AES-GCM-encrypted under a
    non-extractable AES key stored beside it, unwrapped into a non-extractable X25519 key
    at each load. There an XSS could unwrap the Noise key on purpose and copy it, unlike
    in Chrome, Edge and Firefox; the signing key stays a plain non-extractable key, and
    revoking the browser still ends both. `apps/web/scripts/device-key-check.ts` checks a
    real browser.
  - **Sign-out** revokes the browser's entry with the bearer (`by` is its own id) and
    deletes the keys; the next sign-in makes a new device. A browser whose entry was
    revoked elsewhere signs itself out ("This browser was removed from your account").
  - **The keys are the user's (WB-4, 2026-12-05).** The IndexedDB record carries the id
    of the user who made it; another user signing in to the same browser profile deletes
    it and gets new keys. A record from before (no user id) is kept only while the
    signed-in user's directory lists its device. A session the server ends (a 401, or the
    cookie expired while no page was open) keeps the keys and the entry (changed
    2026-12-15): the keys reach nothing without a signed-in session, and dropping them made
    every expired session a new device the account lock had to approve again. Only Sign out
    revokes and deletes them.
  - **No WebCrypto key, no connection.** A browser without WebCrypto X25519 or Ed25519,
    or one whose IndexedDB keeps no `CryptoKey` at all (Playwright's WebKit build accepts
    the write and keeps nothing), shows "This browser can’t connect securely" and reaches
    no computer that speaks `dl`. Current Chrome, Edge, Firefox and Safari have both
    (Chrome and Edge since 137, Firefox since 130, Safari since 17) and the web app names
    no older browser it supports, so there is no plaintext flag.
  - **Noise in TypeScript, not WASM.** `apps/web/src/lib/protocol/noise.ts` over WebCrypto
    for every DH (the static key can only be used through `deriveBits`) and
    `@noble/ciphers` / `@noble/hashes` 2.4.0 for ChaChaPoly and BLAKE2s (pure JS, audited,
    no WASM or `eval`, so the CSP is unchanged). WASM would have needed
    `'wasm-unsafe-eval'` and a call back into JS for every DH anyway. It replays a
    transcript the Rust side writes (`crates/remote/tests/vectors/noise-ik.json`,
    fragments and rekeys included) and is checked live against `RemoteHost::serve_frames`
    (`crates/remote/examples/web_link_host.rs`, `noise.host.test.ts`).
  - **No fallback for the browser.** Unlike P2's engines and phones, the web app sends
    `dl` to every computer that advertises `relay-noise-v1` and never plaintext: when the
    computer turns the handshake down (it doesn't list the browser yet) or its key isn't
    in the directory, the link reads the directory again and retries with backoff.
    Plaintext `rpc` frames go only to computers without the capability.
  - **Pinned per computer (WB-1, 2026-12-05).** The capability comes from the registry
    row the edge serves, so the browser remembers every computer it has seen advertise
    `relay-noise-v1` (`halterio.dlPinned.v1` in local storage, `dl-pins.ts`) and keeps
    dialling it over `dl` when a later row leaves the capability out. A computer that
    really went back to an older Halterio gets a failing link, never plaintext.
  - **Browser scopes in practice.** A terminal refused for `terminal` says where to allow
    it ("turn on Terminal in this browser’s row" in Settings → Remote access on that
    computer); there is no prompt on the host yet (§4's "asked once" is left for later).
    Cloud calls the home engine refuses for `cloud` go to the edge's own Cloud routes, as
    with no computer online. A session on a Cloud computer that only the home engine
    reaches needs `cloud` granted for the browser there.
  - **Tabs share a key, not a link.** Every tab dials its own `dl` session with the same
    browser key, and a host keeps at most four sessions per device (`slots.rs`, the
    oldest closed): with more than four tabs on one computer they take turns. One link
    per computer shared by the tabs (a SharedWorker or a leader tab) is left for later.
  - **Tickets (E-02).** `POST /ticket {path}` with the bearer returns `t1.{room}.{secret}`:
    single use, 30 s, bound to the user, org and session and to one upgrade path
    (`/device/{id}/ws` or `/registry/{the token's org}/ws`), kept as a hash in a
    `RegistryRoom` instance named `tkt1/{hash of the user id}`. An upgrade takes
    `?ticket=` before `?token=`, and a ticket tried on another path is burned. The web app
    dials both sockets with tickets through the app server's proxy and falls back to
    `?token=` only when the edge answers 404 (an edge without the route). Engines and
    phones dial with the token in the `Authorization` header: `halterio_sync::dial`, which
    every edge WebSocket goes through, moves it there from the URL, so it reaches no log.
    The edge still takes `?token=` for releases up to 0.13.0.
- **What #407 built for Cloud computers** (they aren't signed in to Halterio, and weren't in
  P1–P3).
  - **An edge identity for it.** The vault identity the edge enrolls on every Cloud computer
    asks `/runner/token` for a `link` token: minted for the computer's Direct Link id as the
    edge pinned it at the first pairing, it may only read the directory and host the
    computer's own device room ([cloud-device.md](cloud-device.md), "Cloud computer API
    keys"). Vault and session-runner tokens are unchanged.
  - **Mirror only.** The engine mirrors the directory (`AccountDevices::mirror_only`,
    `crates/engine/src/cloud_computer_link.rs`) and publishes nothing: its entry is the
    edge's, which now carries the computer's public URL as its address. §4's table applies
    as on any host. The desktop that made it keeps its full code pairing. A revoke in its
    Settings ends that device's access to it only.
  - **Directory changes** reach it as a device-room nudge (`account-devices`) from the
    directory's fan-out, plus a read every ten minutes; there is no registry socket.
  - **`dl` only.** Its relay room serves no plaintext at all: no client ever reached a Cloud
    computer through the relay before, so nothing needed the fallback, and a token holder or
    the edge reaches nothing there. Clients take a directory entry of kind `cloud` as
    speaking `dl`, since a Cloud computer has no registry row to advertise `relay-noise-v1`
    in (phones: `account_directory.rs`; the web app and engines still reach Cloud computers
    through the desktop that paired them).
  - **Pairings follow the directory** there (D-05): a code pairing whose key the directory
    revokes is revoked on the computer too. New pairings are offered only bound to a
    directory computer's key (`remote pair --approve-key`), apart from a computer's first
    pairing (its creator's, which pins its identity); phones otherwise don't pair at all.
  - **D-04** is fixed on the public listener too (slots and limits per forwarded client,
    the proxy's last `X-Forwarded-For` hop only), which still serves the desktop's pairing,
    first resumes from phones and older apps.
  - **Not done:** the web app doesn't dial Cloud computers itself yet, the desktop still
    reaches its Cloud computer at the Boat URL rather than through the relay, and the phone
    apps' own screens still call it "pairing".
- **What P4 built, and how it differs from §5.2.**
  - The seal is `{signer, sig}` on the row (`signer`, `sig` keys of the command's or
    queued message's map). `sig` is Ed25519, base64url, over
    `"halterio-signed-row-v1" 0x00`, then the kind (`command` or `queued`), the chat
    id and the row id, each with a u32 big-endian length, then SHA-256 of the body in
    canonical JSON (members sorted, no whitespace). One definition,
    `halterio_proto::signed_rows`, with test vectors; `halterio_remote::seal_row`
    and `verify_row` sign and check (the vector also verifies with Node's Ed25519,
    for a WebCrypto signer).
  - A command's body is its `payload` exactly as stored, so a signer on another
    version (a field the host doesn't know, a default it leaves out) still
    verifies. A queued message's body is `{attachments, text}`; an edit re-seals it
    in the same commit, and an edit by a caller that can't sign drops the seal.
  - Queued messages are signed too: the host sends them as turns, so they lead to
    an action like commands. Permission and question answers are `respondInput`
    commands. Titles, read marks, pins, drafts and the registry's chat rows stay
    unsigned (a forged chat row can still change the model or folder a queued
    message runs with: not covered here).
  - The host checks: the signer is itself, or a device the directory lists with a
    signing key, not revoked there or in the paired store, whose signature
    verifies; it holds `drive` here, and `workspace` when a command attaches this
    computer's files (anything but uploads and `pending://` refs); the id is new
    (the processed ledger, and the chat and id are in the signature). A refusal is
    rejected with the reason, shown in the chat as an error entry and audited
    (`rowRefused`).
  - Who signs: the engine that writes the row, for its own UI, agents and
    automations and for Direct Link devices (the web app included, since P3), whose
    session is authenticated and scope-checked there, so QR-paired devices need no
    signing key. A caller through the plaintext relay is any token holder: its row is
    written unsigned unless it sealed it itself. Phones seal every `QueueCommand`
    with their directory key (`halterio_mobile_link::seal_queue_command`); computers
    forwarding a command to a `targetDeviceId` sign theirs. Phones don't seal
    `QueueMessage` yet, and the web app doesn't sign rows itself: over plaintext
    frames (computers without `relay-noise-v1`) both run as older apps.
  - "Allow older Halterio apps" lives in Settings → Remote access (`remote/settings.json`,
    `allowOlderApps`, off by default since P6; `SetAllowOlderApps`), not Settings → Devices. While
    on, unsigned rows run, and so do rows sealed by a device this computer can't look
    up (its directory copy doesn't list it yet); a seal from a known device is always
    checked.
- **Security fixes after the 2026-12-05 audit (RC-1, RC-2, RC-3, RC-5, RC-6).**
  - **What `drive` starts.** A Run's MCP server is never taken from the wire
    (`RunRequest::mcp` isn't deserialized; the host always stamps its own). A Run from
    another device (a Direct Link or relay caller of `QueueCommand`, or on the host's
    drain a row another device sealed) works in a project's folder or the session's own
    new folder (`createChat`'s A-02 rule, `crate::run_trust`), makes worktrees only of
    a project this computer owns. It runs at the level the device picks, "Full access"
    included: `drive` lets a device run agents that execute commands on this computer.
    (A "needs `terminal`" rule for "Accept edits" and "Full access" was tried and
    dropped after review: harnesses that don't enforce a sandbox act without asking
    whatever the mode, so it held nothing and broke phones.) A Direct Link device's
    rows are sealed by this host, so the folder check runs when `QueueCommand`
    arrives; a sealed relay row naming an MCP
    server is refused, an unsealed one has it dropped. Unsigned rows on the drain are
    an older app's: they run unchecked while "Allow older Halterio apps" is on, as
    before, and are refused when it's off.
  - **Seal version 2.** `sig` prefixed `v2.` signs `"halterio-signed-row-v2" 0x00` and
    the same layout over SHA-256 of `{agent, expiresAt, payload}`, so a command's
    expiry and its Mesh agent can't be changed. Engines seal version 2 for hosts that
    advertise `signed-rows-v2` (themselves included) and version 1 for older ones;
    hosts verify both. Phones and forwarding computers still seal version 1.
  - **One row per id.** The host checks the seal of the row that runs: a command id
    found on more than one row is refused (a forged twin beside a signed original).
  - **Queued rows run once.** A queued message sent as a turn goes into the processed
    ledger (`queued:<chat>:<id>`); the same row put back is refused.
  - **Synced state that starts turns.** With "Allow older Halterio apps" off, the goal
    loop acts only on goal rows this host wrote (their exact state is noted in its
    ledger), auto-fix only on switches turned on on this computer, and turns built from
    the chat's registry row keep a checked folder and never widen the sandbox past the
    last run this host started. `StartWatcher` is refused from other devices, like the
    automation run's other calls (A-08).
  - **Direct Link pins.** A computer this engine has reached with Direct Link through
    the relay is pinned (`remote/relay-pins.json`): a later failure, or its key or
    `relay-noise-v1` going missing, is an error, never plaintext frames.
- **What P5 built, and how it differs from §6.**
  - **One definition.** `crates/remote/src/account_lock.rs` defines every signed message
    (a fixed domain, one field per line), the approval chain, the host's pin, join codes
    and recovery codes. The edge (`edge/src/account-lock.ts`) and the web app
    (`apps/web/src/lib/protocol/account-lock.ts`) port it and replay
    `crates/remote/tests/vectors/account-lock.json`.
  - **Approvals.** An entry's `approvedBy = {deviceId, generation, sig}` signs
    `halterio-account-approve-v1`, the user, the lock's generation, the approver, and the
    entry's id, kind, Noise key, signing key (empty for a Cloud computer) and admission.
    The root approves itself. `deviceId: "recovery"` is the recovery code's key. An
    approval by a device that is revoked now doesn't count (nothing dates a signature,
    and a revoked key may be someone else's); a computer that trusted the devices it
    approved signs them again itself (`LockPin::orphans`), so one phone signing out
    doesn't strand the laptop it approved, while anything its key signs afterwards stays
    out.
  - **The lock record** `{enabled, generation, seq, rootDeviceId, recoveryKey?, by, sig}`
    is signed by an approved device. Turning the lock on (or on again) and resetting it
    start a new generation; a new recovery code or turning it off keep it; every change
    raises `seq`. The edge stores it per account and takes a change only from a device
    the current record approves.
  - **Hosts pin it** (`remote/account-lock.json`, per account). The first record a
    computer reads is taken if it checks out (the account introduces, as before). After
    that, a record counts only with a higher `seq` and a signer the computer already
    trusted, with the keys it trusted it with. A record the edge drops, rewinds, forges
    or signs with a key of its own changes nothing: the computer keeps checking approvals
    against its pin and keeps the lock on. While it's on, only approved entries mirror
    into Direct Link, dial through the relay, or count for the id guard.
  - **Reset** is a new generation with the resetting device as its only approved one:
    every other device, Cloud computers included, shows up waiting again and is approved
    (or denied) one by one, rather than revoked for good.
  - **Recovery code.** 24 Crockford base32 characters (120 bits), shown once. Its Ed25519
    key is derived from it; the lock record holds only the public key, so the edge keeps
    a one-way function of the code, not the code. Hosts check a recovery approval against
    that key; the edge also takes at most five recovery approvals an hour per account.
    120 bits make guessing it from the public key out of reach.
  - **Join codes** are 16 digits (`4821-0937-5512-6630`) from a BLAKE2s over the entry's
    id, kind and both keys. Shorter codes could be ground by an edge that swaps the keys
    while the person waits; 53 bits can't.
  - **Admissions.** A device that revoked itself with its signature (sign-out) can sign in
    again with the same keys: the edge lists it with `admission + 1`, which approvals and
    revocations bind, and a host brings back a revoked row only for a higher admission.
    Desktop engines keep their keys across a sign-out, so this is how they come back; a
    device someone else revoked or denied stays out, as in P1.
  - **Revocations** are `{by, admission, sig}` over `halterio-account-revoke-v1`. With
    the lock on the edge needs one (by the device itself or an approved device); with it
    off, an unsigned revoke from a P1 client still works. Hosts drop a revoked or unlisted
    key at once whoever asked: removing is never the edge's word against the person.
  - **Sign-out** revokes the device's own entry, signed, before the sign-in ends: the
    desktop engine (`SignOut`), phones (`Account::sign_out_device`) and the web app.
  - **Default.** Off, after 0.13.0. Up to then the edge listed `lockOffer: "new"` for a new
    account, and its first device turned the lock on; an older account got `"existing"` and
    was asked once. The edge sends neither now, which also stops apps already installed
    from turning it on, so the field must not come back; newer apps ignore it. Turning the
    lock on approves every device listed at that moment, which the desktop names first
    (RC-7).
  - **Where people see it.** Desktop: Settings → Remote access → Account lock (requests
    with Approve and Deny, this computer's code while it waits, the recovery code, turn
    off, reset) and a toast with Review for each request. Phones: a Settings card and a
    local notification. Web: a banner over the conversation. The new device shows "Approve
    this sign-in on another device" with its code.
  - **Waiting, after 0.9.0.** The status lists `approvers` (approved devices other than
    this one that can sign, so no Cloud computer), and the waiting card names them ("Open
    Halterio on MacBook Pro or Pixel 9"); with none it says the recovery code is the way
    in and opens that field. Recovery codes ignore any whitespace and dash-like character
    (a Windows `\r\n` paste broke them). An approval that changes who may connect clears
    the dial backoff: engines forget every peer cooldown (`LinkCache::reset_all_cooldowns`)
    and the web app nudges its links, so nobody reloads to see the result. Settings shows
    the Account lock section first while it asks for something; the web app's Later folds
    the card into a pill for the tab instead of hiding it until a reload; both say once
    when the device is approved.
  - **Cloud computers** are approved by the computer that pairs them first (the engine's
    Cloud connect path, with the key the pairing proved), or by hand from any approved
    device's request list. Since 2026-12-08 that computer also approves them on every
    directory read while they wait (a Cloud computer listed after its pairing finished,
    or asked again after a lock reset), and the desktop holds a Cloud computer's "wants to
    join" toast for a minute, so the second between its entry and its pairing doesn't
    ask the person for an approval already on its way. Phones list them as requests but don't sign them by themselves.
    Since #407 a Cloud computer mirrors the directory through the same `AccountDevices`
    (mirror-only), so it pins the lock too and, while it's on, takes only approved devices;
    it never signs approvals itself (it has no signing key in the directory).
  - **Hardening after the 2026-12-05 audit** (EC-1, EC-2, RC-4, RC-7, MB-3, EC-3, EC-4):
    - **Turning the lock on is vouched for (EC-2).** Before, a token holder could publish
      a device and turn the lock on with itself as root on any account whose lock was
      off; every host pinned it and the person was locked out. Now two checks hold:
      - *The edge* takes a record that turns the lock on (from no record, or one that
        is off) only from a device that didn't join (`firstAddedAt`, kept when a device
        signs in again after its own sign-out, F3-8) after another device that can sign, unless one of
        those co-signs the record (`cosign: {deviceId, sig}`, over its own domain
        `halterio-account-lock-cosign-v1`; no app sends one yet). The refusal names every
        device in the way (`blockers`).
      - *Removed devices* (F3-1, F3-5). A device another one removed in the last
        three days still counts, so removing the person's devices first doesn't clear
        the way. Those rows are never pruned, and new devices and removals are
        rate-limited per account (60 an hour and 200 a day for devices, 120
        and 400 for removals), so flushing them through throwaway devices doesn't work
        either. Removing stays final, lock on or off: a device another one removed can't
        publish its keys again, and desktops and phones don't try. That's how the person
        answers a stolen phone or laptop, whose keys and sign-in the thief holds. A
        signed removal of the oldest device by the device that was then the oldest of the
        rest doesn't hold that one back: the next-oldest inherits.
      - *Accepted limit.* While the lock is off, a token holder can remove the person's
        oldest device and so hold the lock back for three days; the refusal names the
        removed device, and the computers ring "A device was removed from your
        account". It's a delay, not a takeover, while the person keeps another device
        older than the token holder's. A token holder who removes every one of the
        person's devices and waits out the three days can turn the lock on at the edge;
        the person's computers, phones and browsers don't vouch for that record and hold
        it back (their pins), and the removal banners have rung by then.
      - *Counters.* Lock records go one `seq` at a time and at most one generation up,
        and a record that is off only replaces one that is on (F3-3), so no single
        request uses them up.
      - *Hosts* (`LockPin::seeded`, `vouched`): a computer that read the account before
        takes a record that turns the lock on only when it signed the record itself, or
        the signer is a device it vouches for (listed when it first read the account, or
        trusted under an earlier lock that was turned off), with the same keys. Any other
        waits: Settings shows "Account lock was turned on from …" with Accept
        (`ConfirmLock`), and until then the computer acts as with the lock off, so a
        takeover locks nobody out. A pin from before this rule is seeded from the
        directory copy the computer kept, not from the read that brings the record. The
        first read of an account still takes the directory's record (nothing to compare
        with). A record that is off changes nothing while the pin isn't on (F3-3).
        Cloud computers have no screen to accept on: they also vouch for the computer
        paired with them by code with `admin` (their controller, F3-6); any other
        signer they didn't know keeps them acting as with the lock off.
      - *Phones and browsers* pin the lock the same way (F3-4): mobile-link keeps a
        `PhoneLockPin` the app stores, the web app keeps one in localStorage per user
        (`lock-pin.ts`). A lock turned on by a device they didn't see while it was off
        is held back: they keep working as before and show the same "Account lock was
        turned on from …" card with Accept.
      - *"Reset account lock on this computer"* (`ResetHere`) forgets the pin and every
        device it trusted or vouched for, without an approved device, and asks again
        before pinning the account's lock. It's how a computer undoes a lock pinned by
        mistake; the edge's record still needs an approved device (or the operator).
        It is also the way out when the account's lock is off and this computer can't
        check who turned it off (`offRefused`: the signer left the account before this
        computer read the record). Settings shows only this action then, because the
        others need the lock on for the account too.
    - **Cloud pairing follows the lock (EC-1).** `POST /cloud/{org}/computers/{id}/pair`
      refuses a `deviceId` the current lock doesn't approve while it's on. On the Cloud
      computer, `RemoteHost::set_lock_guard` (set from the engine's pin) refuses a code
      pairing of any key the lock doesn't approve, `--approve-key` included, and revokes
      every earlier code pairing of a key it doesn't approve (F3-2). The edge answers
      `update_required` to a pairing that names no device while the lock is on, so a
      Cloud computer that was never paired is no way around it, and refuses when it
      can't read the directory. The guard is built from the saved pin at engine start
      (F3-9). On desktops only held-back keys (listed, unapproved) are refused; a QR
      pairing of a key the account never listed still works without the account.
      The refused device is told why and no more: `{"status": "rejected", "reason":
      "accountLock"}` after its handshake. A client up to 0.14.0 skips the reason and says
      the computer rejected the pairing; a host up to 0.14.0 gives none. A reason a client
      doesn't know reads as a plain refusal.
    - **A computer that can't show a request isn't where to go.** Waiting for approval, a
      device leaves out a computer it knows isn't connected to the account, or, when no
      other device can approve, says to open or restart Halterio there. A computer signed
      in but still on its local workspace is one of them: Settings → Remote access says
      "Restart Halterio to finish sync" there, with the restart.
    - **Approve signs what was compared (MB-3).** Desktop (`ChangeAccountLock {action:
      "approve", joinCode}`) and phones (`approve_join(device_id, join_code, …)`) refuse
      when the keys listed at the tap don't give the join code the person saw.
    - **New devices are announced (RC-7, F3-12).** Desktop engines ring "New device on
      your account" (or "A device wants to join your account" while the lock holds it,
      with its code) when a device appears, "A device was removed from your account"
      when another device removes one, and "This computer was removed from your
      account". The text is fixed and the device's name quoted after it, a name another
      device has too is flagged, and at most three banners ring an hour, then one
      summary. They link to Settings → Remote access, which lists the devices of the
      last week with Remove. Turning the lock on names the devices it approves; a new
      account's first device turns it on by itself only while it is the only device.
    - **Edge side (EC-3, EC-4, F3-11).** A push target is registered (and deleted) only
      for a `phone` entry of the directory, live and, while the lock is on, approved by
      it, and is dropped when the directory no longer lists it so; the room checks the
      last fan-out again at insert time.
      A Cloud computer's first reported id and key must not be another device's (in the
      directory, another Cloud computer, or the registry's device rows).
  - **Not covered.** The plaintext relay path (`rpc` frames, unsigned command rows) takes a
    bearer while "Allow older Halterio apps" is on, so the lock governs Direct Link keys, not
    that path. A computer the person denied by mistake can't come back with the same keys.
- **What P6 built.**
  - **Hosts.** `crates/engine/src/older_apps.rs` holds the switch ("Allow older Halterio
    apps", off on every install until someone turns it on) in front of the relay's plaintext
    service: a call gets "update Halterio on this device" and streams end when it is turned
    off. Unsigned rows follow the same switch, as before. So do RC-3's checks: a turn the host
    starts from a session's synced row (a queued message, a goal, an auto-fix) keeps the folder
    and access level this host noted for it, across restarts (`WorkspaceHost::adopt_rows` takes
    the rows from before).
  - **Clients.** No engine, phone or browser dials plaintext, whatever the other computer says
    of itself: one that doesn't advertise `relay-noise-v1` "needs an update". The exception is
    a session machine of an earlier Cloud (`cloud-…`), which has no Direct Link; the edge made
    it and its id. P7 removes it with those machines.
  - **Ended sign-ins (E-04, M-04).** `edge/src/ended-sessions.ts`: the account's directory
    keeps which sign-in (WorkOS `sid`) each device uses. Removing a device, or
    `POST /auth/sign-out`, ends its sign-in at WorkOS, closes its sockets in every room
    (4401) and refuses it on the directory routes at once. The Worker asks about each caller's
    sign-in, and rooms about the ones behind their sockets, at most once a minute, so every
    other route and socket follows within a minute or so. `/auth/refresh` gives it no new token.
- **Compatibility.** A client from before Direct Link through the relay (0.9.0) gets a clear
  "update Halterio to connect".
- **Self-hosted edges** need the new routes from P1. Engines detect a missing directory
  and fall back to QR pairing for that edge.

## 9. Later: end-to-end encrypted sync

Synced docs (session docs, chat2 rows, the registry) stay plaintext to the edge after
this design.

Encrypting them needs the following, and is its own design:

- an account key shared among approved devices (§6 gives the approval chain to share it
  along);
- Cloud runners and the web app to hold it;
- server-side features that read rows (push notification text, chat wakes, metering) to
  work from metadata only.

## 10. Testing

- **Directory.** Edge route tests: proof checks, cross-user isolation, and revocation.
  Engine tests: a directory entry becomes a scoped device, and removing it closes live
  sessions.
- **Relay transport.** `crates/remote` tests run the same suite over `serve_frames` as
  over TCP: handshake, replay (R-09), revoke during handshake (R-01), and slots. A fuzz
  target covers `dl` frame routing.
- **Signed rows.** A forged row, a replayed row, a row from a revoked device, and a row
  from a device without `drive` are each refused. Every refusal is audited.
- **End to end.** A signed-in two-device test (the gap behind D-01): a phone with
  default scopes can't reach the other computer's files or terminal, and an edge test
  double that rewrites relay payloads breaks the session instead of reaching the
  handler.
- **Account lock.** Approval, denial, recovery code, a device revoked while offline, and
  an edge that drops a revocation.

## 11. Decisions taken here (change them if you disagree)

- **Default scopes per kind** (§4): computers keep `terminal`; phones and browsers don't.
- **Account lock off by default** (§6): signing in is enough to reach your computers, and
  every one of them says when a device joins. Who gets into someone's sign-in can reach
  their computers too, which the lock is there to stop. It was on for new accounts until
  0.13.0.
- **The web terminal** needs `terminal` granted per host (§4), asked once.
- **The transition window** is two releases after every client can speak `dl` and sign
  rows (§8).
