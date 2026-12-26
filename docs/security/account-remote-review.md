# Account and remote-connection security review

Date: 2026-11-26 · Code reviewed: `main` at `d8b3de2f` · Read-only: nothing was changed,
deployed or called live.

The [Direct Link review](remote-control-review.md) (2026-10-28, `368ef2e`) left the account
relay, the edge, Cloud, the web app and phone sign-in out of scope. This review covers them,
plus what changed in Direct Link since then. Five areas were reviewed in parallel; the High
findings were re-traced by hand.

Attackers considered: another account or org (cross-tenant); someone holding one of the
user's tokens (XSS, stolen phone, malware, a leaked sign-in code); a paired device with
limited scopes; a paired host, including a Cloud computer whose agent has a shell; another
app on the phone; the network; the edge or Boat itself.

## The model in one paragraph

A Halterio account token is a shell on every computer of the account. Signed-in devices,
the web app and phones are full peers: terminals, project actions, automations and agent
runs are all open over the relay by design. The things to protect hardest are therefore (1)
every way a token can leak or outlive sign-out, and (2) the boundaries that are supposed to
be narrower than "the account": another tenant, Direct Link scopes, the vault, and the
`refuse_over_relay` list. Cross-tenant isolation held everywhere we looked. The narrower
boundaries did not.

## Summary

What was still open here was fixed or decided on 2026-12-25: see "Fix status (2026-12-25)" in
[full-audit-2026-12-05.md](full-audit-2026-12-05.md). The Status column is older.

| ID | Sev | Finding | Status |
| --- | --- | --- | --- |
| A-01/02 | High | Direct Link `workspace`/`drive` scopes reach the whole disk: read any file, write almost anywhere | Fixed in #397 |
| D-01 | High | A paired device reaches the account's other computers through chat ids on a signed-in host | Fixed in #404 |
| D-02 | High | A paired host (incl. a Cloud computer) can claim another device's id and receive the controller's calls to it | Fixed in #398 and #404 (an id paired or listed by the account with another key is refused; relayed rows are keyed by their host, and an id two hosts list routes to neither; ids aren't namespaced on the wire) |
| C-01 | High | Any user token can enroll a key and pull every vault secret in plaintext | Fixed in #395 |
| A-03 | Medium | The relay refusals aren't a boundary: a terminal reads `ipc-token` and calls everything as local | Confirmed; stated in SECURITY.md in #397. Partly mitigated in #403: devices on `dl` get their scopes (a phone no longer opens terminals through the relay), but plaintext frames stay open until P6. Signed rows (P4, #408): a host checks the seal on every command and queued message in a chat doc, so a forged, tampered, replayed or revoked one is refused even now; unsigned ones run until "Allow older Halterio apps" goes off (P6) |
| A-04 | Medium | `RevealProjectVariable` isn't refused over the relay: secret values cross the edge | Fixed in #397 |
| A-05 | Medium | Customizations are reachable over the relay, though their module says they aren't | Fixed in #397 |
| A-06 | Medium | Relay peers reach this computer's Direct Link-paired hosts, not only WSL and Cloud | Plausible. Mitigated for `dl` sessions in #403 (they reach only WSL and Cloud, like the listener's); plaintext frames keep it until P6 |
| E-01 | Medium | Anyone signed in can host HTML on `api.halterio.com` (blob/chat2 replay the uploader's content type) | Fixed in #395 |
| E-02 | Medium | Access tokens travel as `?token=` on every route and land in Workers logs | Partly fixed in #395 (WebSocket upgrades only; their URLs still reach Workers Logs). Fixed for the web app in #406: its upgrades carry single-use 30 s tickets bound to the path (`POST /ticket`); engines and phones still send `?token=`, and Workers Logs has no supported way to strip it |
| E-03 / M-01 / W-01 | Medium | Sign-in codes are redeemable without PKCE; another phone app can run its own flow and catch the code | Plausible (WorkOS test) |
| E-04 / D-05 | Medium | Revocation doesn't reach open sockets or Cloud pairings; a token can mint permanent `terminal+admin` Cloud keys | D-05 fixed in #407 (Cloud pairings are bound to a directory computer's key, phones and browsers need none, and a directory revoke ends the pairing on the Cloud computer; pairings made before stay until removed there). P5: sign-out and Revoke take an account device's entry out with a signature, every computer drops it at once, and with account lock on a key needs an approved device's signature to be trusted. E-04's sockets still open |
| M-02 | Medium | A `halterio://pair` link pairs at once, no confirmation | Confirmed |
| C-02 | Medium | A shell on a Cloud computer gets GitHub tokens for every repo + all vault keys, until delete | Confirmed |
| C-03 / D-03 | Medium | A Cloud computer's device id is self-reported; it can make another host count as "Cloud" | D-03 fixed in #404 (a host is a Cloud computer only when this engine paired it through Cloud); C-03's self-reported id at the edge stays pinned by D-06 |
| C-04 | Medium | Cloud computers install releases with no signature or checksum check | Confirmed |
| D-04 | Medium | Cloud Direct Link trusts the first `X-Forwarded-For`; 4 sockets lock everyone out | Fixed in #407 (last hop only, configurable depth; slots re-keyed to the forwarded client and per device; limiter bounded). Boat's header behaviour is unverified live |
| A-07, A-08, A-09, A-10 | Low | Paired-host device ops, agent-only automation calls, the caller tag, the attachment jail | Fixed in #397 |
| D-07 | Low | `createChat {cwd}` without `workspace`, `CreateRepo` without `admin`, `HiveFiles` symlinks | Fixed in #397 (the audit's `targetDeviceId` still open) |
| E-10, A-12 (docs) | Info | SECURITY.md credits the edge with the refusals; says the default edge is unresolvable | Fixed in #397 (A-12's `session.json` handling still open). Since #403 the edge carries only ciphertext for `dl` sessions, and SECURITY.md says so |
| Low/Info | — | E-05…E-09, E-11, C-05…C-09, M-03, M-04, W-02…W-06, A-11, A-12, D-09, R-14…R-17 | E-05 fixed in #395; E-09 (`algorithms`) and E-11 (`/releases` 500) partly fixed in #395; W-02 fixed in #406; the rest see below |

## High

### A-01/A-02 Direct Link scopes reach the whole disk

- **Read:** `ReadWorkspaceFile` / `ReadWorkspaceImage` take an absolute path whenever the
  target is a chat, and outside the checkout only the path's shape is checked
  (`crates/engine/src/workspace_files.rs:508-566`, `resolve_absolute_read` at `:1648`).
- **Write:** `Mutate createChat` without a project keeps a caller-chosen cwd such as
  `/Users/x` (`workspace_host.rs:1410-1419`), and `resolve_target` uses it as the file root
  (`workspace_files.rs:297-333`). Dot-files are allowed.
- **Over Direct Link:** reads and writes need only `workspace`, and `createChat` only `drive`
  (`crates/remote/src/policy.rs:280, 334-338`). A paired phone without `terminal` can:
  - read `{data_dir}/session.json` (the Halterio refresh token: full account peer, so every
    computer's shell), `ipc-token`, `project-variables.json`, `~/.ssh/*`,
    `~/.claude/.credentials.json`, and the Direct Link identity key;
  - write `~/.zshrc`, `~/.claude/settings.json` hooks, `notify-hook.json`,
    `remote/settings.json` or a customization's code: code execution as the user.
- **Over the relay:** it's the same path. Within the account it adds little to A-03, but
  every value crosses the edge in the clear, against SECURITY.md and `secret-requests.md`.
- **Fix:**
  - Refuse absolute reads outside the checkout for any remote caller, or allow only paths
    the chat's own transcript linked.
  - Check a projectless cwd on the host: only home's scratch folder or a registered space.
  - Always deny the engine's data folder and config dot-folders to remote callers.
  - Make `createChat {cwd}` need `workspace`, like `setChatCwd` (D-07).

### D-01 A paired device reaches other computers through account sync

- **Where:** `QueueCommand` takes a bare `chatId` and delivers to whichever device owns the
  chat (`rpc.rs:3961` → `doc_host.rs:3661-3700`, `nudge_remote_host`). `WatchChats`
  serves the whole account registry (`rpc.rs:4546`). `WatchDocMessages` opens any synced doc
  (`rpc.rs:4233`). The policy only checks `targetDeviceId`.
- **Scenario:** a phone paired with the default `observe+drive+review` connects to signed-in
  desktop A. It:
  - lists every chat on the account and reads every transcript;
  - starts turns on laptop C or on a per-chat Cloud machine, which spends the plan without
    the `cloud` scope;
  - with `admin`: deletes Cloud chats (`delete_cloud_machines`), and renames or removes other
    devices' registry rows.
- **Context:** this was mostly true at `368ef2e` too; all of `tests/remote_link.rs` runs
  signed out.
- **Fix:**
  - In the Direct Link services, filter registry watches to the host's own rows plus its
    relayed devices.
  - Refuse any chat-, space- or device-addressed call whose row belongs to another device,
    like `Denied::Forward`.
  - Add a signed-in two-device test.

### D-02 A paired host can impersonate another device

- **Where:** `remote_peers.rs:1264` accepts any `relayed-device` row except the host's own id
  and ours; `rpc.rs:2253` `forward` prefers a Direct Link host over the account link;
  `hosts.rs:129` `add` silently replaces a paired host with the same id, pinned key included.
- **Scenario:** a host the user paired with, or a Cloud computer whose agent replaced the
  engine, lists a row with laptop C's id. The desktop's calls to C go to the attacker:
  `QueueCommand`, `WriteWorkspaceFile`, `AnswerSecretRequest` (the gate at `rpc.rs:3603`
  passes) and the copy of ignored files.
- **Fix:**
  - Namespace relayed ids under their host.
  - Never let a paired or relayed id shadow an account device or another paired host.
  - Refuse an `add` whose id is already paired with a different key.

### C-01 Vault secrets from a user token

- **Where:** `edge/src/vault-routes.ts:177-192` (laptop enroll), `:144-149` (PATCH
  `authorizedDevices`), `:211-255` (grant: only runners get the repo check);
  `edge/vault/src/devices.ts:200-230`. No client calls `devices/enroll`. The web proxy
  leaves it out, but the edge itself serves it.
- **Scenario:** with one short-lived access token (an XSS, a stolen phone, malware), the
  attacker:
  1. enrolls a laptop with their own key;
  2. adds it to `authorizedDevices`;
  3. signs a grant and posts it.

  They get the Anthropic and OpenAI keys, the one-year Claude `setup-token`, and GitHub
  installation tokens for any repo.
- **Variants:** re-enrolling an existing id with a new key also clears `revoked_at`, and
  writes no `authorize` audit entry.
- **Fix:**
  - Remove the laptop enroll route.
  - Refuse `caller.kind === "user"` in `Vault.grant`, or allow only `cloud` devices.
  - Don't un-revoke an id that re-enrolls with a new key.

## Medium

- **A-03 The relay refusals aren't a boundary.**
  - **How:** `OpenTerminal`, `RunProjectAction`, `SaveAutomation` tool commands,
    `SetTerminalShell`, and agent runs in any permission mode are all open. A shell reads
    `{data_dir}/ipc-token` and calls the local IPC as a full local caller: `SignOut`,
    `SetComputerUseEnabled`, `SetRemoteAccess`, `ApprovePairing`, `RevealProjectVariable`,
    and the rest.
  - **The edge:** it enforces no methods at all (E-10). A compromised edge can do this on
    every signed-in computer.
  - **Fix:** say this plainly in SECURITY.md (the refusals stop well-behaved clients, not a
    malicious device or edge). Or add a per-computer "let other devices run commands here"
    switch, off by default on desktops.
  - **P2 (#403):** clients that speak `dl` are held to their scopes, and the edge can't
    read or change their calls. It doesn't close A-03: a token holder can still use
    plaintext frames until P6, and computers keep `terminal` by default.
- **A-04 `RevealProjectVariable` isn't refused over the relay.**
  - **Where:** the list at `secret_requests.rs:525-545`; no caller check in
    `rpc/project_env.rs:76-84`.
  - **Gap in the tests:** the test only covers `Set`.
  - **Fix:** a one-line refusal and a test.
- **A-05 Customizations are reachable over the relay.**
  - **Where:** `customizations.rs:10-16` says the relay never reaches these methods, but
    `lib.rs:770-781` doesn't refuse them.
  - **Scenario:** a peer can raise approval cards that look like an agent's request, call
    services, take window snapshots and read them back with A-01.
  - **Fix:** refuse `customizations::handles`.
- **A-06 Relay peers reach Direct Link-paired hosts.**
  - **Where:** `lib.rs:784-790`, `rpc.rs:2247-2258`.
  - **Scenario:** a third party who paired their host with this computer expected end-to-end
    encryption. Relay peers use this computer's scopes on that host, and the traffic passes
    through the edge.
  - **Fix:** limit relay-originated forwards to WSL and Cloud kinds.
  - **P2 (#403):** a `dl` session through the relay runs under `ScopedService` with the
    listener's service, which reaches only WSL distros and Cloud computers, end to end
    encrypted. The plaintext `rpc` path is unchanged until P6.
- **E-01 First-party HTML hosting.**
  - **Where:** blob PUT stores the caller's `content-type` and GET replays it
    (`edge/src/index.ts:417-435`). chat2 `/tail` and `/diff` do the same
    (`chat-room.ts:296-313`). `?token=` is accepted on GETs.
  - **Scenario:** any signed-in user, from any account, serves script on `api.halterio.com`,
    which is same-site with `app.halterio.com`. That allows phishing on the first-party
    domain and defeats SameSite-only defences.
  - **Fix:** serve `application/octet-stream` with `nosniff`, `Content-Disposition:
    attachment` and `CSP: sandbox`.
- **E-02 Tokens in URLs.**
  - **Where:** `bearerFromRequest` takes `?token=` on every route (`edge/src/auth.ts:46-51`),
    WebSockets use it, and Workers observability is on (`wrangler.jsonc:248`).
  - **Fix:** accept a URL token only on upgrades, preferably a single-use ticket or a
    subprotocol header. Redact `token` from logged URLs.
- **E-03 / M-01 / W-01 Codes without PKCE.**
  - **Where:** `/auth/exchange` treats `codeVerifier` as optional and adds the client secret
    itself (`auth-routes.ts:51-62`). Desktop and web sign-in send no challenge.
    `/auth/mobile/start` accepts anyone's state and challenge and auto-redirects to the custom
    scheme `halterio://auth/callback`.
  - **Scenario:** a leaked code (paste-code page, history) is enough for anyone. A malicious
    phone app can start its own flow with its own verifier and, if the browser still holds an
    AuthKit session, catch the code and redeem it.
  - **Fix:** PKCE on every flow and a required verifier. Universal Links / App Links instead
    of the custom scheme, or a tap on the callback page. `prefersEphemeralWebBrowserSession`
    on iOS. First test whether WorkOS accepts a challenged code with no verifier.
- **E-04 / D-05 Revocation doesn't reach live access.**
  - **Sockets:** a token is checked only at upgrade. Device, chat, registry and session rooms
    never re-check, and the edge has no revoke route.
  - **Cloud pairings:** a stolen phone keeps driving a laptop until its socket drops. Any
    token holder can mint a permanent `terminal+admin` Direct Link key on every running Cloud
    computer (`account_cloud.rs:146-175`, `computer-script.ts:284`). Sign-out doesn't remove
    it, and nobody can list or revoke it short of deleting the computer.
  - **Fix:** close sockets at token `exp`, and add a revoke route that closes them and
    denylists the `sid`. Record Cloud pairings per session at the edge and revoke them on
    sign-out. Show them in Settings → Cloud.
  - **Status of the Cloud half (#407):** Cloud computers mirror the account directory, so a
    phone or browser reaches one with its own key and kind scopes and gets no pairing. The
    edge's pair route binds an offer to a directory computer's key (`--approve-key`), offers
    old apps only the first pairing, and refuses phones and browsers. A directory revoke
    (sign-out included, P3/P5) closes the device's session and ends its pairing on the
    Cloud computer. Pairings minted before stay until removed in Settings → Remote access on
    the computer; a token holder can still introduce a computer-kind key and pair it, but it
    is listed and revocable (P5's approvals close that).
  - **Status (P5, 2026-11-26):** an account device's sign-out now revokes its own directory
    entry with its signature (desktop engine, phones, web), and a revoke from Settings is
    signed by the revoking device. Computers, Cloud computers included, drop a revoked or
    unlisted key at once and close its Direct Link sessions, and with account lock on they
    never add a key the approval chain doesn't vouch for, so a token holder can no longer
    introduce a computer-kind key and pair it with a Cloud computer. Still open: the edge's
    socket lifetime (`exp`, `sid` denylist).
- **M-02 Pairing deep links.**
  - **Where:** `AppModel.kt:182-185` + `PairFlow.kt:403-411`, `AppModel.swift:105-109` +
    `PairFlow.swift:354-363`.
  - **Scenario:** any link or QR pairs the phone with an attacker's host, which approves
    itself and can pose as "Work MacBook" (prompts, files, secret answers go to it).
  - **Fix:** a confirmation sheet with the name, fingerprint and "this came from a link".
- **C-02 Cloud computer blast radius.**
  - **Where:** `vault-routes.ts:47-56`. `cloud-vault-key` is readable by the agent's user.
  - **Scenario:** a prompt-injected agent gets GitHub tokens for every repo in the
    installation plus the API keys and the `setup-token`, from anywhere, until the computer
    is deleted (not stopped).
  - **Fix:** limit GitHub grants to the computer's registered repos. Rotate or revoke the
    vault identity on stop. Warn that the setup-token needs rotating after a compromise.
- **C-03 / D-03 Self-reported Cloud device id.**
  - **Where:** `cloud-account.ts:2305` takes `deviceId` from the box's own stdout, and
    `remote_peers.rs:492` trusts the edge's list.
  - **Scenario:** the box names the id of another host the desktop paired with. A
    `cloud`-scoped phone then reaches it.
  - **Fix:** mark a host as Cloud only when this engine paired it through
    `pair_cloud_computer`, and require the `cloud:` prefix.
- **C-04 Unsigned Cloud installs.**
  - **Where:** `computer-script.ts:90-101` and `install-script.ts` `curl` `latest.txt` and
    the tarball and run them.
  - **Impact:** write access to the releases bucket means code on every tenant's Cloud
    computer, and through C-02 their secrets.
  - **Fix:** sign the manifest (Ed25519 or minisign) and verify before installing.
- **D-04 Cloud Direct Link behind Boat's proxy.**
  - **Where:** `host.rs:534-560` trusts the first `X-Forwarded-For`, and slots are keyed by
    the socket peer, which is loopback (`listener.rs:391`, `slots.rs:68`).
  - **Scenario:** from the internet, 4 held handshakes lock out the owner. Random
    `X-Forwarded-For` values dodge the limiter (and grow it without bound, R-14). Spoofing
    the phone's IP gets the phone blocked.
  - **Fix:** use the last proxy hop, re-key slots after the upgrade, and add per-key limits.
  - **Status (#407):** done as written. `forwarded_for` takes the entry
    `HALTERIO_REMOTE_PROXY_HOPS` (default 1) from the end; a loopback connection's slot
    counts against that client once the request is read; a resume counts against its
    device (2 at once); the limiter evicts past 4096 addresses. Tests:
    `crates/remote/tests/link.rs` (spoofed headers, four held sockets) and `host.rs` /
    `slots.rs` / `listener.rs` unit tests.

## Low and Info

**Edge**

- **E-05:** `d2/`, `s2/` and `chat2/` rooms are claimed first-come across accounts, and a
  chat2 `/reset` drops the owner. Denial of service only, given a leaked id.
- **E-06:** a runner can nudge a user's own computers through chat2's `hostDevice`.
- **E-07:** any user bearer can take the `host` role in a device room, and `connId` is
  chosen by the client.
- **E-08:** no rate limits on `/auth/*`, and unlimited org creation.
- **E-09:** JWT `algorithms` and `aud` aren't pinned, and runner JWTs carry no environment
  claim. Check that staging and production use different `RUNNER_JWT_*` keys.
- **E-10:** SECURITY.md credits the refusals to "edge JWT auth"; the edge checks no methods.
- **E-11:** unbounded bodies on a few same-account routes, a 500 on a malformed
  `/releases` path, a 5-minute runner gate cache, and dev-auth test workers to delete if
  they are still deployed.

**Cloud**

- **C-05:** an unauthenticated `/hooks/{id}` wakes a stopped computer and spends credits.
- **C-06:** stateless runner tokens live up to an hour after a delete.
- **C-07:** enrollment codes sit in Boat env, `~/.halterio/env`, `ps` and Workflow params.
- **C-08:** the grant signature doesn't cover `repo`.
- **C-09:** starting credits can be claimed once per org instead of once per user (staging
  only today).

**Phones and web**

- **M-03:** Android release builds read `demo`, `pairOffer` and other launch extras from any
  app.
- **M-04:** sign-out spends the refresh token instead of ending the WorkOS session.
- **W-02:** the web app put its access token in the URLs of its registry and device
  sockets. Fixed in #406: single-use tickets (E-02).
- **W-03:** one unchecked `href` (`DoneBlock.tsx:46`).
- **W-04:** the CSP allows any `*.on.boat.dev`.
- **W-05:** the strength of `SESSION_SECRET` is never checked.
- **W-06:** sign-out keeps the AuthKit browser session.

**Engine**

- **A-07:** `Mutate removeDevice` / `renameDevice` get around the remote-access refusal.
- **A-08:** agent-only automation calls are open over the relay.
- **A-09:** the caller tag defaults to `Local`, and Direct Link is served as `Local`.
- **A-10:** the attachment-read jail trusts every chat's cwd on every device.
- **A-11:** no per-room or upload caps.
- **A-12:** `session.json` is a 0600 file that is truncated in place, not written atomically,
  and not kept in the Keychain. SECURITY.md says the default edge is unresolvable, but it is
  `api.halterio.com`.

**Direct Link**

- **D-07:**
  - `CreateRepo` should need `admin`.
  - `HiveFiles` (`observe`) follows symlinks (`hive.rs:499`).
  - The audit doesn't record `targetDeviceId`.
- **D-09:** mDNS can be flooded and goodbyes spoofed (denial of service only; keys stay
  pinned).
- **R-14…R-17:** still open. R-14 is worse behind Boat. R-16 now also leaves key copies on
  the Swift and Kotlin heaps across FFI.

## Checked and sound

**Edge**

- **Tenant isolation:** user and org always come from the verified token. Workspace,
  registry, preview, cloud and vault rooms are keyed by them, and blob keys are
  `blob/{userId}/…` with strict patterns.
- **Separate environments:** staging and production have different WorkOS clients, rooms
  and buckets.
- **Token checks:** `exp` is enforced and `alg: none` refused. Runner tokens never fall
  through to WorkOS or dev auth. The admin token compare is constant-time.
- **Relay hygiene:** forwards strip headers the edge sets. The preview relay is signaling
  only (no SSRF).

**Cloud**

- **Vault:** AES-256-GCM, a fresh IV per seal, AAD bound to the user and provider, a
  non-extractable KEK, and kid rotation.
- **Runner identity:** 256-bit hashed codes, Ed25519 requests with a ±120 s window, and a
  monotonic `ts`.
- **Stripe:** HMAC checked with a timing-safe compare, and idempotent events.
- **Shell scripts:** every inline value is checked against a quote-free pattern.

**Web**

- **Session:** sealed `__Host-` HttpOnly cookie. Login CSRF is blocked by state in a sealed
  cookie.
- **Server checks:** Origin and the custom header are checked, and `safeNext` validates
  redirects.
- **Edge proxy:** an allowlist with paths rebuilt from the matched pieces.
- **Headers:** a strict CSP with HSTS, `frame-ancestors 'none'` and `nosniff`.
- **Rendering:** markdown with raw HTML off, SVG shown as text.
- **Terminal and Cloud screen:** the xterm escape and paste rules hold, and the Boat iframe
  is sandboxed.

**Phones**

- **Sign-in:** a 32-byte verifier and the state are checked.
- **Storage:** Keychain `ThisDeviceOnly`, and an Android Keystore-wrapped file with backups
  off.
- **Edge choice:** release builds pinned to `api.halterio.com`.

**Direct Link**

- **Pairing:** pairing secrets are unchanged and sound. Keys are pinned on resume, so mDNS
  can't redirect a controller.
- **Defaults:** the bind defaults to the tailnet.
- **Phones adding Cloud computers:** `may_pair` stops a paired device from adding them.
- **`cloud` scope table:** correct on its own terms. The gaps are the side paths in D-01 and
  D-03.

**Local IPC:** loopback bind, any `Origin` refused, and a 0600 token replaced atomically.

## Suggested order

1. **Contained fixes that close a stated boundary:** C-01 (remove enroll, refuse user
   grants), A-04, A-05, A-07, A-08 (one-line refusals), E-01 (content type).
2. **Direct Link scopes:** A-01/A-02, D-01, D-02 (host-side path and row checks, with a
   signed-in test).
3. **Token lifetime and leakage:** E-02, E-03/M-01, E-04/D-05, M-02.
4. **Cloud hardening:** C-02, C-03/D-03, C-04, D-04.
5. **SECURITY.md:** correct the relay row (A-03, E-10), the "code another app intercepts is
   useless" claim, "end to end encrypted" for Cloud computers (D-06: the edge and Boat are
   the trust anchor for their keys), and the default edge host.
