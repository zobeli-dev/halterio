# Direct Link security review (RC1 gate)

Date: 2026-10-28 · Code reviewed: `main` at `368ef2e` · Design:
[remote-control.md](../design/remote-control.md) §3–5, §8, §11

This is the written threat-model review that design §8 makes a condition for RC1. It
checks the code, not the design. Each threat in §8 and each trust boundary was traced
through the implementation. Bugs that were clear and contained are fixed in the same
change, each with a regression test. The rest are written up below with a severity and
a proposed fix.

## Scope

- `crates/remote/src/*`: `noise`, `frame`, `offer`, `pairing`, `identity`, `store`,
  `policy`, `scoped`, `listener`, `host`, `link`, `client`, `audit`.
- `crates/remote/fuzz/` and `crates/remote/tests/decoder_smoke.rs`.
- `crates/engine/src/remote_host.rs`, `start_remote_access` and `rpc_service` in
  `crates/engine/src/lib.rs`, `forwardable` and `targetDeviceId` routing in
  `crates/engine/src/rpc.rs`, and the `refuse_over_relay` wrappers.
- `crates/rpc/src/server.rs` (`serve_connection`), which every Direct Link session runs
  on.

Out of scope: the `halterio remote` CLI (RC1e), the Settings UI (RC2), the account relay
and edge (§1), and RC3–RC5.

## Method

1. Followed one connection from the socket to a handler and listed what an attacker
   controls at each step: network → listener (bind, cap, rate limit) → WebSocket
   upgrade → text prelude → Noise handshake → pairing request and approval, or resume →
   transport frames and reassembly → `ScopedService` → engine dispatch and
   `targetDeviceId` forwarding.
2. Checked each §8 threat and each item on the RC1 gate list against that path (table
   below).
3. Read the stores and files on disk: key, paired devices, settings, audit.
4. Fuzzed the decoders and the handshake with `cargo fuzz` (results below). Added
   targets for handshake messages and pairing JSON, and stable-Rust versions of both
   in `decoder_smoke.rs` so CI runs them too.
5. Wrote a failing test for each bug before fixing it.

Attacker models: (A) anyone who can reach the port (LAN, tailnet, or the internet with
`--bind all`); (B) a passive observer on the network path; (C) someone holding a leaked
QR or code; (D) a paired device, possibly stolen, with whatever scopes it was given;
(E) a fake host that a client dials.

## Findings

Severity is for a desktop host on a home LAN with default settings. "Fixed" means fixed
in this change, with the named test.

| ID | Severity | Finding | Status |
| --- | --- | --- | --- |
| R-01 | Medium | A device revoked (or rescoped) while its resume handshake was in flight got a live session with its old scopes | Fixed |
| R-04 | Medium | A paired device with no scopes could grow the audit log without bound (16 MiB method names and chat ids, in memory and in `audit.jsonl`) | Fixed |
| R-09 | Medium | A replayed IK message 1 became a "connected" session: fake presence, last-seen updated, a slot held for 25 s, never counted as a failure | Fixed |
| R-11 | Medium | One address can take all 16 connection slots; sessions hold slots forever | Fixed (follow-up) |
| R-02 | Low | A handshake in flight when remote access was turned off still became a session | Fixed |
| R-03 | Low | A handshake keyed by a cancelled offer could claim the offer that replaced it | Fixed |
| R-05 | Low | When saving the store failed, memory and disk disagreed, and a failed revoke left live connections open | Fixed |
| R-06 | Low | A request id reused by the peer orphaned the earlier call: it outlived the connection and a revoke | Fixed |
| R-07 | Low | The client could pre-check `terminal` and `admin` on the approval sheet | Fixed |
| R-08 | Low | `bind: "0.0.0.0"` or `"::"` skipped the `confirmAll` check that `all` needs | Fixed |
| R-12 | Low | The typed-code fingerprint check is only a UI convention; `ApprovePairing` doesn't require it | Fixed (follow-up) |
| R-13 | Low | The audit records calls only, not pairings, connections, revokes or failed handshakes | Fixed (follow-up) |
| R-10 | Info | The offer parser accepted `%+1` as a percent escape | Fixed |
| R-14 | Info | The rate limiter can grow past `MAX_TRACKED` when every tracked address is active | Open |
| R-15 | Info | Atomic writes don't fsync the directory, so a power cut right after a revoke can roll it back | Open |
| R-16 | Info | Key material isn't zeroized in memory | Open |
| R-17 | Info | On Windows, the key and store files rely on the data directory's inherited ACL | Fixed 2026-12-26 |
| R-18 | Info | Offer expiry uses the wall clock | Accepted |

No finding allows a party that holds neither a pairing secret nor a paired key to call
an RPC, or lets a paired device call outside its scopes.

"Fixed (follow-up)" means fixed after this review, in a second change the same day
(branch `security/remote-hardening`); each section below says how and names the tests.

### R-01 Revoked during the handshake (Medium, fixed)

`open_connection` authorized the client key under the state lock while reading IK
message 1, released the lock, wrote message 2, and only then did `run_session` register
the connection in `live`. A `RevokePairedDevice` in that gap found no live connection to
kick, and the session then started with a `Grant` built from the stale `PairedDevice`
(revoked, or with scopes since narrowed). It stayed up until the device disconnected.

Fix: `RemoteHost::admit` registers the session under the lock and re-checks
`store.authorize` there, taking the current scopes. Tests:
`host::tests::a_device_revoked_during_its_handshake_gets_no_session`,
`a_session_starts_from_the_current_scopes`.

### R-02 Handshake outliving the listener (Low, fixed)

`Listener::shutdown` stops accepting and `disconnect_all` kicks live sessions, but a
`serve` task already in its handshake isn't part of either. It went on to become a
session after the user turned remote access off. Only a paired, unrevoked device could
do this, hence Low.

Fix: `disconnect_all` bumps an epoch; `serve` records the epoch it started in and
`admit` refuses a session from an older one. Test:
`a_handshake_that_outlives_the_listener_gets_no_session`.

### R-03 Old offer claiming a new one (Low, fixed)

`PairingHost::psk` handed out the PSK of the current offer, and `submit` claimed
whatever offer was current when the request arrived. If the person at the host closed
the dialog and opened a new one during the (≤10 s) handshake, a client that proved the
old secret claimed the new offer and showed up on the new sheet. Approval was still
needed.

Fix: offers have a serial. `psk` returns it (`PairingKey`) and `submit` takes it back;
a different serial is `NoOffer`. Test:
`pairing::tests::a_request_keyed_by_an_old_offer_cant_claim_a_new_one`.

### R-04 Audit amplification (Medium, fixed)

`ScopedService` recorded the method name and `params.chatId` as sent, including on
denied calls. One envelope can be 16 MiB, so a paired device holding no useful scope
(a stolen phone left with `observe`) could fill up to 500 × 16 MiB of memory and append
about twice that to `audit.jsonl` before each rewrite. The same strings went to the log
at `info`.

Fix: both are cut to 128 bytes on a character boundary for the audit and the log.
Test: `scoped::tests::the_audit_keeps_short_method_names_and_chat_ids`.

### R-05 Store write failures (Low, fixed)

`PairedDevices` changed the in-memory list and then saved. When the save failed
(disk full, permissions) the change stayed in memory only: an approval that reported an
error had still authorized the key until restart, and a scope change applied to the next
resume but not to the live connections. `RemoteHost::revoke_device` returned the error
before kicking live connections, so a failed revoke left the device connected with full
scopes.

Fix: `add`, `rename`, `set_scopes` and `touch` save a copy and keep it only if the save
worked. `revoke` fails closed: it stays revoked in memory, and `revoke_device` closes
the connections before it returns the error. Tests:
`store::tests::a_change_that_cant_be_saved_is_not_applied`,
`host::tests::a_revoke_that_cant_be_saved_still_closes_the_device`.

### R-06 Reused request ids (Low, fixed)

`serve_connection` tracked running calls in a map by request id. A second call with the
same id replaced the first one's abort handle, so the first was no longer aborted when
the connection ended. A stream that doesn't yield (a quiet terminal subscription, say)
then held its resources after the device disconnected or was revoked. No data reached
the device after the connection closed: the next send fails.

Fix: replaced handles are kept and aborted with the rest. Test:
`server::tests::calls_with_a_reused_id_end_with_the_connection` in `halterio-rpc`. The
change is in an inherited file. It is small and helps IPC too.

### R-07 Pre-checked opt-in scopes (Low, fixed)

`suggested_scopes` came straight from the client's `requestedScopes`. Design §5.3 says
`terminal` and `admin` are always opt-in, so a client shouldn't be able to pre-check
them on the sheet the person approves. Fix: they are dropped from the suggestion; the
person can still tick them. Test: `a_client_cant_preselect_terminal_or_admin`.

### R-08 Wildcard IP without confirmation (Low, fixed)

`BindMode::Ip(0.0.0.0)` binds every IPv4 interface, like `all`, but `SetRemoteAccess`
only asked for `confirmAll` on `BindMode::All`. Fix: `BindMode::is_wildcard` covers
both. Test: `remote_host::tests::binding_everywhere_needs_confirmation`.

### R-09 IK message 1 replay (Medium, fixed)

IK's first message has no freshness from the responder: replaying a captured message 1
makes the host finish its side of the handshake. The replayer can't decrypt or send
anything, but the host registered the session at once: the device showed as connected,
its last-seen time moved, a connection slot was held until the 25 s lease ran out, and
none of it counted against the rate limit. One passively captured message was enough to
keep the listener's 16 slots full from a single address and to fake presence.

Fix: a resume finishes only when the client's first transport message decrypts, within
the same 10 s handshake timeout. A replay fails there and counts as a failed handshake.
The dialer already sends its first keepalive straight after the handshake (tokio's
`interval` ticks at once), so clients need no change. The mobile client must do the
same; §4.3 now says so. Tests: `tests/security.rs`.

### R-10 Signed percent escapes (Info, fixed)

`percent_decode` passed two characters to `u8::from_str_radix`, which also accepts a
leading `+`. Harmless, but the offer parser is meant to be strict. Fixed; covered in
`unknown_parameters_are_ignored_and_known_ones_checked`.

### R-11 Connection slots (Medium, fixed in the follow-up)

`MAX_CONNECTIONS` (16) counts handshakes and established sessions together, with no
per-address limit. One address can open 16 sockets and hold them for the 10 s
handshake timeout. Its 5th failure blocks it for 15 minutes, but the slots are already
taken, so an attacker with a few dozen LAN addresses (cheap on IPv4 by claiming unused
addresses) can keep the listener full. A paired device can also open 16 sessions and
keep them.

Fix (design §5.1): `crates/remote/src/slots.rs`. At most 4 connections per address
(per /64 for IPv6), handshakes and sessions together; a pool of 8 handshake slots
and a separate pool of 16 sessions, so established sessions don't starve pairing; at
most 4 sessions per paired device, where a new one closes the device's oldest (a phone
that changed networks reconnects before its old sessions time out). A connection
takes a handshake slot at accept and moves to a session slot when its resume
finishes, or closes if there is none. Tests: `slots::tests::*`,
`host::tests::a_device_keeps_at_most_four_sessions`, and
`tests/security.rs::one_address_holds_at_most_four_connections` over real sockets.
Before RC4 this still needs a relay-aware version, because relayed connections all
come from one address.

### R-12 Fingerprint confirmation not enforced (Low, fixed in the follow-up)

A typed code doesn't pin the host key, so the host marks the request
`confirmFingerprint` and the person is meant to compare the host fingerprint on both
screens. Nothing in `ApprovePairing` checks that the caller did. On a LAN the remaining
risk is small: a fake host must brute-force the 60-bit code offline from message 3 and
use it before the 5-minute offer expires. Over the RC4 relay the relay itself can act
as the fake host, so a missing check matters more.

Fix: `PairingHost::approve` refuses a `confirmFingerprint` request unless
`fingerprintConfirmed: true`, and leaves it open to try again. Settings shows a "The
other device shows the same key for this computer" checkbox and keeps Approve disabled
until it is ticked. `halterio remote pair` asks whether the device shows the host
fingerprint, and `pair --approve` rejects such a request, since a script can't compare
screens. Tests: `pairing::tests::pairing_by_code_asks_for_a_fingerprint_check`,
`tests/link.rs::a_typed_code_asks_for_the_fingerprint_and_can_be_rejected`, and the
UI's `a_typed_code_waits_for_the_key_check`. Longer term, a PAKE (CPace) instead of
the PSK removes the offline attack and the manual check (RC0 change 3).

### R-13 Audit coverage (Low, fixed in the follow-up)

The audit records every call a paired device makes, denied ones included. It doesn't
record pairing approvals and rejections, connects and disconnects (with address),
revokes and scope changes, or failed handshakes and blocks; those only go to the log.
Fix: `AuditEntry` gained an `event` (`paired`, `pairingRejected`, `pairingAbandoned`,
`connected`, `disconnected`, `revoked`, `accessChanged`, `renamed`, `blocked`) with an
`address` and a `detail`; Activity and `halterio remote audit` show them as phrases
("Connected from 192.168.1.31"). Failed handshakes are recorded only when they block
an address, so one address adds at most one entry per 15-minute block. Entries without
a paired device (blocks, unapproved pairing requests) come from parties that haven't
authenticated, so at most 50 are kept and they replace each other rather than the
paired devices' history. Old `audit.jsonl` lines still load. Tests:
`audit::tests::events_round_trip_next_to_old_entries`,
`anonymous_events_cant_flush_the_ring`,
`host::tests::device_lifecycle_events_are_audited`,
`a_blocked_address_is_audited_once`, and `the_audit_log_records_every_call` in
`crates/engine/tests/remote_link.rs`.

### R-14 Rate limiter growth (Info, open)

`RateLimiter::forget_quiet` drops addresses with no recent failure once 4,096 are
tracked. If every one has a failure in the last minute or a live block, nothing is
dropped and the map grows by one entry per new address. Each entry is about 100 bytes,
and growth needs a failed handshake from a distinct address (or /64), so this is
bounded by the attacker's address space. Proposed fix: past `MAX_TRACKED`, drop
unblocked entries oldest first.

### R-15 Directory fsync (Info, open)

`ipc_auth::write_token` fsyncs the new file and renames it but doesn't fsync the
directory. After a power cut the file is either the old or the new version, never
torn, but a revoke made just before can be lost. Proposed fix: fsync the parent
directory after the rename on Unix.

### R-16 Zeroization (Info, open)

`Identity` (which is `Clone`), offer secrets and PSKs stay in memory until it is reused.
A process that can read the engine's memory already runs as the user, so this only
matters for core dumps and swap. Proposed fix: `zeroize` on drop for `Identity`,
`ActiveOffer` and `PairingKey`.

### R-17 Windows file ACLs (Info, fixed)

Fixed on 2026-12-26: at the start the data folder's access list is checked, and when it lets
anyone in besides the user, SYSTEM and Administrators it is replaced with those three, for
everything in it (`crates/rpc/src/private_fs/windows.rs`). As found:

On Unix the key, the store, the settings and the audit are created `0600`. On Windows
they inherit the ACL of the data directory (normally the user's profile, readable only
by the user and administrators). That matches how `ipc-token` and `session.json` are
stored. Proposed fix: set an owner-only DACL, or move the key to the OS keychain (the
planned `KeyStore` backend).

### R-18 Wall-clock expiry (Info, accepted)

Offers and approval timeouts use `SystemTime`. Moving the clock back extends an offer.
Changing the clock needs local admin rights, and the offer is still single use.

## The §8 threats and the RC1 gate items

| Item | What the code does | Result |
| --- | --- | --- |
| LAN scan | No listener unless enabled (`Settings::default`, unreadable settings fall back to off). Only `/link` upgrades (404 otherwise). The prelude is the only plaintext; nothing is sent before it. | OK |
| Rate limiting | `RateLimiter`: 5 failures per 60 s, then a 15-minute block, checked at accept. IPv4-mapped addresses count as IPv4; IPv6 counts per /64. Failures: bad prelude, failed handshake, unknown key, timeout, and now a replayed resume (R-09). | OK; R-14 open |
| Handshake timeout and cap | One 10 s timeout covers upgrade, prelude, handshake and (pair) the request or (resume) the first message. Slots are taken after the block check (per address, handshakes, sessions; R-11). The upgrade request is capped at 64 KiB by tungstenite, and every WebSocket message at 65,535 bytes. | OK after R-11 |
| Offer secret | 32 bytes from the OS CSPRNG; the code is a separate 60 bits. Expires after 5 minutes. Claimed by the first `PairRequest`; burned by approval, rejection, the 2-minute timeout, the client leaving, a new offer, cancel, or 10 failed handshakes. | OK after R-03 |
| PSK | `BLAKE2s("halterio-pair-v1\0" ‖ via ‖ "\0" ‖ secret)`. QR and code can't stand in for each other. A QR client aborts on a host key mismatch while reading message 2, before message 3 (the first PSK-keyed message) is sent. A code request is marked `confirmFingerprint`, and `ApprovePairing` requires the confirmation. | OK after R-12 |
| Identity file | 64 hex characters, `0600`, temp file + fsync + rename. A damaged file is an error, never a new key. `Debug` shows the fingerprint only. | OK; R-15–R-17 |
| Store on crash | Same atomic writer; an unreadable or unknown-version file is an error and left untouched; revoked rows are kept. | OK after R-05 |
| Noise | `XXpsk3` to pair and `IK` to resume, 25519/ChaChaPoly/BLAKE2s via `snow`. The prelude's exact bytes are the prologue on both ends. Nonces are snow's; a tampered, reordered or replayed transport message fails. Each direction rekeys after 1 GiB of ciphertext, counted only for messages that decrypted, so both ends stay in step (tested with a small threshold). | OK after R-09 |
| Reassembly | 1-byte fragment header; at most 65,518 bytes per fragment; the envelope cap (16 MiB) is checked before appending. Only an authenticated peer gets this far. | OK |
| Policy | `RULES` covers every method in `methods::ALL` exactly once (test), unknown methods are `LocalOnly`, and sensitive methods can't be reached with every scope (test). | OK |
| `targetDeviceId` | `policy::check` allows only absent, `null`, or the host's own id. The engine forwards only on a top-level string `targetDeviceId` of a `forwardable` method, read from the same `Value`. The id `ScopedService` compares with is the engine's device id, the same one `doc_host` uses. | OK |
| Local-only methods | Denied three times, as §5.2 says: the policy table, `remote_host::refuse_over_relay` (plus the Computer Use, design and simulator wrappers) around the service paired devices get, and that service is built without the `RemoteAccess` handle. A test checks that every `remote_host::handles` method is `LocalOnly`. | OK |
| Revocation | Sets the grant to none, pushes `{"remote":"revoked"}`, closes, and the server aborts every call of the connection. | OK after R-01, R-05, R-06 |
| Audit | Every call through `ScopedService`, denied or not, with device, method, chat id and outcome, plus lifecycle events; 500 entries, at most 50 without a device; `0600`. | OK after R-04, R-13 |
| Secrets in logs | No `tracing` call logs a code, URI, secret, PSK or key. `Offer`, `PairingCode`, `OfferTicket`, `PairingKey` and `Identity` have `Debug` impls that leave secrets out. Errors name fields, not values. | OK |
| Replay | Transport: Noise nonces. Handshake: IK message 1 replay (R-09). | OK after R-09 |
| Stolen phone | Revoke closes its sessions at once; scopes limit what it could do; R-04 removed its one way to hurt the host without a scope. | OK |
| Over-privileged remote | As "Policy". `admin` covers settings, harness installs, agent logins and Automations edits; `terminal` and `workspace` are opt-in or computer-only by default. | OK after R-07 |
| Malicious relay | Not reachable until RC4. | See below |

## Fuzzing

Toolchain: `nightly` (installed for this review with
`rustup toolchain install nightly --profile minimal`), `cargo-fuzz 0.13.2`, libFuzzer
with AddressSanitizer, on an 8-core Apple Silicon Mac shared with other builds (load
average 6–50, so the rates are low). Each target ran once, two at a time, for the time
shown; all but the seeded runs started from an empty corpus. No crash, leak, timeout or
out-of-memory in any run. The first four runs used `main` as reviewed (the fixes don't
touch the prelude, fragment or transport decoders); `handshake`, `pairing` and the
seeded `offer` run used the fixed code.

| Target | What it feeds | Time | Executions | Edges covered | Corpus | Peak RSS | Result |
| --- | --- | --- | ---: | ---: | ---: | ---: | --- |
| `prelude` | bytes as the opening text message | 12 min | 2,513,290 | 1,328 | 893 | 198 MB | no crash |
| `fragments` | fragment sequences into `Reassembler` (4 KiB cap) | 12 min | 2,387,773 | 133 | 129 | 469 MB | no crash; the cap held |
| `session` | bytes as a transport message on an established session | 12 min | 169,358 | 945 | 13 | 378 MB | no crash; nothing forged decrypted |
| `offer` | bytes as a pairing link or typed code | 12 min | 2,143,617 | 143 | 243 | 68 MB | no crash, but it never got past the `halterio://pair?` prefix (see below) |
| `offer`, seeded | the same, from `seeds/offer` | 10 min | 2,186,278 | 1,018 | 698 | 415 MB | no crash; every parsed offer round-tripped |
| `handshake` (new) | attacker messages in all four handshake roles | 15 min | 394,242 | 1,134 | 102 | 381 MB | no crash; no forged handshake finished |
| `pairing` (new) | bytes as `PairRequest` and `PairResult`, from `seeds/pairing` | 12 min | 2,409,583 | 3,233 | 2,065 | 308 MB | no crash; invariants held |

From an empty corpus, `offer` stayed at 143 edges: libFuzzer didn't find the 16-byte
link prefix, so it only tested rejection and the typed code. This change adds
`crates/remote/fuzz/seeds/` (a valid link, a code, a prelude of each mode, a pairing
request and results). Pass it as a second, read-only corpus directory; the seeded run
reached 1,018 edges.

`handshake` and `session` are slow because every input runs X25519 handshakes. To
repeat a run:

```bash
cd crates/remote/fuzz
cargo +nightly fuzz run handshake -- -max_total_time=900 -max_len=1024
cargo +nightly fuzz run offer corpus/offer seeds/offer -- -max_total_time=600
```

New targets in this change:

- `handshake`: attacker messages against each of the four roles (pair host, pair
  client with a pinned key, resume host, resume client). The real peer runs the other
  end; the fuzzer replaces or XORs into its messages. Nothing may panic, and a
  handshake with any changed byte must not finish on both ends.
- `pairing`: bytes as `PairRequest` (through `PairingHost::submit`: labels clean and
  bounded, no opt-in scope suggested) and as `PairResult` (through
  `PairingClient::finish`: never a credential for a host key other than the pinned
  one).

The stable-Rust stand-ins in `tests/decoder_smoke.rs` gained the same two checks
(`a_flipped_handshake_byte_never_completes`, `random_pairing_json_never_panics`), so
CI runs them on every PR.

## Residual risks

- Availability on the LAN: after R-11 one address can't fill the listener, but an
  attacker with many addresses (cheap on IPv4) can still take the 8 handshake slots.
  Established sessions keep their own pool. Confidentiality and authorization don't
  depend on it.
- Typed-code pairing relies on the person comparing fingerprints; since R-12 the host
  won't approve without them saying they did, but it can't check that they looked.
- Scopes describe intent, not isolation (policy.rs): an agent a `drive` device starts
  can run commands on the host. A `drive` grant is close to code execution as the user,
  bounded by the harness's permission mode.
- `lan` binds RFC 1918 and ULA addresses. On a shared network (office, hotel, campus)
  that is not a trusted segment. Noise, pairing approval and scopes are the boundary,
  not the bind mode.
- The key is a file (R-16). Anyone who can read the data directory as the user
  can impersonate the host to its paired devices.
- No time-based rekey; a session that lives for weeks keeps its keys until 1 GiB per
  direction.

## Before RC4 opens the relay path

1. The relay `paired` mode must hand Direct Link frames to `RemoteHost`, the same
   `ScopedService` path as the listener, never to the account `HostRelay`, which serves
   the full surface to signed-in devices. Add a test that a relayed paired device gets
   a `LocalOnly` denial.
2. R-12 is closed, but over a relay the relay itself can play the fake host for a
   typed code, so consider replacing the code PSK with CPace there.
3. Rate limiting and connection caps keyed by something other than the peer IP
   (relayed connections share the relay's address): per paired key after the
   handshake (the per-device session cap from R-11 already is), and per room plus an
   edge-side limit before it.
4. The client token signed by the paired-device key needs an expiry, an audience (the
   room) and replay protection, and its verification in the edge needs its own review.
5. Fuzz any new relay framing, and add relayed variants of the handshake target.
6. A follow-up review of the edge `paired` mode and the host's relay attach code before
   it ships.
