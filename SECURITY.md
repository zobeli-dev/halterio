# Security policy

## Reporting a vulnerability

Please **don’t** open a public issue. Use GitHub’s private
[security advisory](https://github.com/zobeli-dev/halterio/security/advisories/new)
form for this repository. Include the affected version or commit, reproduction steps
and impact. We aim to acknowledge reports within 72 hours.

## Trust model (summary)

| Boundary | Who is trusted | Enforcement |
| --- | --- | --- |
| Local IPC (`ws://127.0.0.1:28654`) | processes of the same OS user that can read `{data_dir}/ipc/ipc-token`, an owner-only file in an owner-only folder. An agent’s Halterio MCP server gets `ipc-token-agent` instead, which reaches only the MCP server’s methods and never your approvals and switches: automations, secret requests, the notify hook, customizations, updates, remote access and pairing, Computer Use, keep awake and the account lock | a fresh token at every engine start, an Origin check, and proof in both directions: the client sends an HMAC over a fresh nonce instead of the token, and checks the engine’s own HMAC before it sends a frame, so a program squatting the port gets neither the token nor a request; an engine from 0.9.2 or older gets the plain token, with a warning in the log (`crates/rpc/src/ipc_auth.rs`, `crates/rpc/src/agent_scope.rs`). A full-access agent runs as you and can read the full token |
| Agents | a full-access agent ("Accept edits", "Full access") runs as you: it can read and run anything you can, including your Halterio session (`session.json`), the computer’s identity key and the full IPC token, and send them anywhere. "Read only" (any session) and "Can edit" (automations, and the chats they hold) are held only by Claude Code and Codex on macOS, Linux and WSL; other agents, and both on Windows, can’t hold them, so such a run is refused instead of quietly getting full access, and the pickers offer the level only where it holds. Four choices run it with Full access instead, each with an "Access changed" notice in the session and the instruction to keep to the level: "Run with Full access" on the refused run’s card, Settings → General → "When an agent can’t hold Read only" set to Full access, "Run with Full access" on an automation (the next row), and, for a side chat an agent starts, a parent session that itself runs with Full access here and isn’t held, since the child gets nothing its parent doesn’t have. Neither the setting nor the parent widens a held run. "Ask before edits" is gone: no agent ever asked over Halterio’s connection | the agent CLI’s own sandbox, set up by Halterio. Bash never leaves it; "Read only" writes nothing and "Can edit" writes only the session’s folder, the temp folder and the git paths a commit needs; edits always ask Halterio, which refuses symlinks and paths outside the folder. On Claude Code a held run can’t read the engine’s data folder or your credential stores (SSH, GnuPG, cloud and forge CLI logins, browser profiles, …) and keeps the network; Codex can’t exclude paths, so a held Codex run is offline instead, with web search, apps, browser and JS off. Held runs get no push credential (tokens, the SSH agent and credential helpers are withheld) and commit unsigned. They are held through Halterio’s own tools too: they start chats only on their own agent, at most at their level (Can edit only inside their folder), message only chats they started, change no crew, and reach no other computer, Cloud computer, automation, Computer Use, connector or MCP server but Halterio’s; a held chat that arranges its own next turn stays held. A held run has no GitHub login: it reads its own pull request (the one that started its automation run, or one you attached to the session) through Halterio’s pull request tools, which the engine answers with your `gh` login, and only an automation run set to review pull requests posts, once, a comment or changes-requested review on that pull request; it never approves. Any agent reaches another computer at all, reads included, only with Mesh on, and writes only its own automation’s memory |
| Automations | the triggers you set up; text a trigger brings in (pull requests, pushes, Linear, folders, webhooks, chained automations) is untrusted | chats an automation started stay at its level for every later turn, whoever sends it. A `message_chat` automation triggered by outside text reaches only sessions a sandbox holds, runs held itself, and waits for an idle session instead of steering into a live turn. Watchers and timers run at the session’s own level. A run’s level is checked again when it runs, since the session’s agent or level may have changed. Where the agent can’t hold the level on this computer (any but Claude Code and Codex, and both on Windows), the automation doesn’t run: it waits until the person picks "Run with Full access" on that automation. Agents can’t make that choice, approving an agent’s automation doesn’t make it, and one made for a schedule doesn’t cover a trigger with outside text added later. The general "When an agent can’t hold Read only" setting counts as the choice only for automations the person wrote, without outside text or a script check. A session that is itself held is never widened ([docs/design/automations.md](docs/design/automations.md)) |
| Signed-in devices (edge relay) | **every device on the same account is a full peer**, including workspace file access. Signed-in devices also publish their keys to the account device directory; a computer with remote access on lets them in over Direct Link as pinned keys with their kind’s default scopes, like a paired device (the row below). Computers that advertise `relay-noise-v1` also take them through the relay over Direct Link (`dl` frames, P2 of [docs/design/one-connection-model.md](docs/design/one-connection-model.md)): Noise end to end, so the edge carries ciphertext, and the host checks the device’s scopes as for a paired device, with remote access on or off. A computer, phone or browser that has reached a computer that way pins it from the first dial and never dials it in plaintext again; a failed `dl` handshake is an error, not a fallback. The plaintext path of older apps is off: a computer refuses a plaintext call, and no app dials one in plaintext, a computer too old for Direct Link included, unless the person turns on "Allow older Halterio apps" on that computer (Settings → Remote access, off by default). Only the session machines of an earlier Cloud, which the edge made and named, are still reached in plaintext. Cloud computers mirror the directory too (with a token that can only read it and host their own relay room) and take only Direct Link through the relay, never plaintext. Commands and queued messages in a synced chat doc carry the issuing device’s signature, and the chat’s host runs one only when the signer is this computer or a device of the account directory with `drive` there (P4). Seal v2 also signs a command’s expiry and agent; phones and forwarded commands still seal v1, which leaves those two unsigned. The host runs exactly the row it verified, refuses a command id that sits on two rows, and sends a queued message once. An unsigned row, from an older app or a relay caller that didn’t sign it, is refused; while "Allow older Halterio apps" is on it runs, so the edge or a token holder could then start turns by writing unsigned rows, outside the folder rule below. With it off, goals, auto-fix CI and chat-row turns act only on state this host wrote. The relay refuses what only the computer itself manages: its Halterio account (sign-in, sign-out, organizations), secret requests and project variable values, merging, remote-access, paired-host and WSL management, Computer Use, simulators, customizations, an automation run’s own calls, starting watchers and the design broker. These refusals stop well-behaved clients and accidental use, not a malicious device: a signed-in device that can open a terminal or run an agent there can do anything the user can on that computer. Workspace files: the session’s folder, an absolute path outside it only when the session’s transcript names it, and never the engine’s data folder or credential and shell-config files (`~/.ssh`, `~/.claude`, `~/.config`, browser profiles, …) | the edge checks the account token, not methods: every refusal is enforced by each computer’s engine. See ARCHITECTURE.md "Remote workspace file trust boundary" |
| Web app (app.halterio.com, `apps/web`) | a signed-in browser is a device of the account with WebCrypto keys in IndexedDB (X25519 and Ed25519) that page script can use while the page is open but not read out, except on Safari: Safari doesn’t keep an X25519 key in IndexedDB, so there the Noise key is stored wrapped, and page script (an XSS, say) can unwrap and copy it. The keys belong to the signed-in user (another user in the same browser profile gets new ones), are claimed only once the directory lists them, and end with the session: sign-out, a refused refresh or an expired cookie. It publishes the key to the account device directory, and computers that advertise `relay-noise-v1` let it in only over Direct Link through the relay (`dl` frames, Noise end to end), with a browser’s scopes: observe, drive, review and workspace; terminals, admin and Cloud are allowed per computer in Settings → Remote access. The browser pins Direct Link per computer and never downgrades one it has reached that way; a computer too old for Direct Link says it needs an update instead of getting plaintext frames. Cloud computers know the browser’s key from the directory with a browser’s scopes, and take no plaintext; the web app reaches them through the computer that paired them for now. It hosts nothing. The Terminal surface runs a login shell on a session’s computer, in its checkout, where it is allowed. Sign-out revokes the browser’s directory entry with its own signature and deletes its keys. With account lock on, the browser dials only computers whose entries the approval chain vouches for, waits for its own approval (a banner with its code, or the recovery code), and, approved, approves, turns on and declines from the web; Approve refuses when the device’s keys no longer give the join code it showed. It keeps a lock pin per user in local storage, like a computer’s (the Account lock row) | the refresh token stays in a sealed `HttpOnly` `__Host-` cookie on the app server, and a production server refuses to start with a `SESSION_SECRET` under 32 bytes; the page holds only a short-lived access token in memory and never puts it in a URL: each WebSocket upgrade uses a single-use ticket (30 s, bound to the socket’s path); a browser that can’t hold a WebCrypto key says "This browser can’t connect securely" instead of going plaintext to a computer that speaks Direct Link; a strict CSP with no inline or third-party script; transcript markdown is rendered with raw HTML off; secret requests are not answered from the web; a Cloud computer’s screen is Boat’s page in a sandboxed, referrer-less frame (`frame-src https://*.on.boat.dev` only), and its URL’s secret stays in page memory. While the stream has focus, Boat’s page reads your clipboard on paste and anything on the Cloud computer, an agent included, can write your clipboard; terminal output is drawn by xterm.js as text, its clipboard (OSC 52) and window escapes are off, a paste loses its control characters before it is bracketed (no paste-jacking), and its links open only on ⌘/Ctrl-click, http(s) only, with `noopener`; commits, pushes and comments from the web go through the session’s computer, whose engine checks the reviewed checksum, a working agent and the default branch, and pull request text in a hand-off prompt is reduced to plain lines and shown in full before it is sent ([docs/design/web-app.md](docs/design/web-app.md) §6) |
| Phone apps signed in to Halterio (`apps/ios`, `apps/android`) | a signed-in phone is a full account peer, like a signed-in device and the web app: through the edge relay it can call everything the relay serves on every computer of the account, though the apps only use what their screens need. It hosts nothing. Signed in, it publishes its keys to the account device directory, so computers list it under Devices and let it in over Direct Link with a phone’s default scopes: on their network when remote access is on, and through the relay (`dl` frames, end to end encrypted) when they advertise `relay-noise-v1`. Through Direct Link a phone gets only its scopes (no terminals or files unless granted on that computer). A computer it has reached over Direct Link is pinned and never dialed in plaintext; a computer too old for it says it needs an update. It also adds, starts and stops the account’s Cloud computers and reaches each running one over Direct Link with its own key and a phone’s scopes (the Cloud computer mirrors the account directory; no pairing is made, and terminals, files and agent sign-ins there need those scopes granted on it). Phones paired with a Cloud computer before keep that pairing. Pairing links and QR codes ask first and show the computer’s key; a pairing can’t take over an id already paired or listed with another key, a paired record the account lists with another key isn’t dialed, and a signed-in phone doesn’t pair while it can’t read the account directory. With account lock on, a phone waits for an approval ("Approve this sign-in on another device", or the recovery code), dials only computers the approval chain vouches for, and, approved, approves or denies other devices from a Settings card and a local notification; Approve refuses when the device’s keys no longer give the join code it showed. It keeps a lock pin like a computer’s (the Account lock row); signing out forgets it. Sign-out revokes the phone’s own directory entry with its signature first. Signing in is optional: a phone that only paired stays in the row below | sign-in is WorkOS AuthKit in the system browser sheet with PKCE (the edge passes the verifier to WorkOS, so a code another app intercepts on the way back is useless); the token pair lives in the Keychain (this device only, not synced) or a Keystore-wrapped file outside backups; a refused refresh signs the phone out; an optional app lock (Face ID or fingerprint, the device passcode as fallback) covers the screens, not the stored tokens. Allow or Deny on a notification answers only its own request, and on Android the lock screen shows only what happened (“A session needs you”), never the command or question. Transcript links open only http(s), and pull request and sign-in links only https. Android release builds ignore launch extras from other apps. Debug builds alone accept another edge. Removing the phone from the account ends its access to Cloud computers, and its old pairing there too ([docs/design/mobile-app.md](docs/design/mobile-app.md) §4.10, [docs/design/cloud-computer.md](docs/design/cloud-computer.md) §1) |
| Paired devices (Direct Link) | only the scopes granted at pairing or changed since in Settings → Remote access, with the same workspace file limits as signed-in devices, and only on the host’s own sessions, projects and device row (and those of the devices it relays), even when the host is signed in and its registry lists the whole account’s. `drive` lets a device start and steer agents at any level, Full access included, and those agents run commands on this computer: grant it as you would a shell. A Run from another device works only in a project’s folder, a folder inside a project’s session, or the session’s own new folder; a worktree is made only from a project this computer owns; and a sender can never name an MCP server. Devices the Halterio account introduces are pinned keys here too, with default scopes by kind (computers: observe, drive, review, workspace, terminal; phones: observe, drive, review, cloud; browsers: observe, drive, review, workspace; Cloud computers: none, since they never dial another computer); a device states its own kind when it signs in and nothing proves it, so treat the kinds as defaults for your own devices, not as a wall against someone who holds your sign-in: they could join as a computer (the web app’s server adds only browsers, which doesn’t stop a stolen token used elsewhere). Account lock is what keeps such a device out; a token holder can add a key, which every host lists in Settings → Remote access, but can’t replace one. With the opt-in `cloud` scope a device may also list, start and stop the account’s Cloud computers and start Cloud sessions, all in your own cloud provider account, and reach the host’s own Cloud computers through it (the ones the host paired with through Cloud, never other devices, never their terminal, files or settings without those scopes, and never the account’s vault, cloud providers or other account-wide settings, whatever the scopes) | Noise + deny-by-default `ScopedService` on the host, which checks every call before forwarding it; audit entries name the device a forwarded call targets ([docs/design/remote-control.md](docs/design/remote-control.md) §5.3a, §8; review: [docs/security/remote-control-review.md](docs/security/remote-control-review.md)) |
| Account lock (Settings → Remote access) | off until you turn it on: any device you sign in on joins, so whoever gets into your sign-in can reach your computers. On: the devices the lock approves; a new device waits until one of them approves it, or the recovery code does | each computer, phone and browser pins the lock record: with the lock on, a newer record needs a trusted signer with the keys it was trusted with. The edge lets a device turn the lock on only when no live device is older than it (nor one another device removed in the last 3 days), and a computer, phone or browser holds back a lock turned on by a device it didn’t know until you accept it there, acting as with the lock off meanwhile. Lock records move one step at a time, and an "off" record counts only over an "on" one. A computer that can’t verify the device that turned the lock off (it may have left the account) keeps it on, says so in Settings, and offers its reset only to someone who turned it off themselves. "Reset account lock on this computer" forgets this computer’s pin without an approved device or the edge. Removing a device is final, lock on or off. With the lock on, Cloud pairing follows it at the edge and on the Cloud computer, which revokes every pairing the lock doesn’t approve. Your computers show a banner when a device joins, asks to join or is removed, at most a few an hour |
| Updates (the app, the background service, WSL engines, `install.sh`, Cloud computers) | Halterio’s offline release key | each release manifest is signed with an Ed25519 key that never touches Cloudflare or CI. The app, `install.sh`, the Cloud installers and the download page pin that key with a backup key beside it, and refuse an unsigned manifest and a file with no hash; the app also refuses a downgrade and runs nothing it downloaded before the checks pass. macOS release builds also require Halterio’s Developer ID signature on an update. The download page shows each file’s signed sha256 ([docs/guides/releasing.md](docs/guides/releasing.md)). Windows builds are unsigned |
| Customizations (agent-written UI) | what you approved: a customization’s capabilities and its service code | an approval covers the service’s code, so a changed service asks again; one that replaces or hides parts of Halterio’s own window asks too, once; approvals live in the data folder, outside the customizations folder agents write; an agent’s token can’t approve a customization or call its service; a snapshot shows only the customization’s own views, each masked on its own |
| Your cloud provider account (Settings → Cloud) | Halterio’s edge, acting for you, and nobody else: no machine, agent, paired device or other person’s account can get the credential, though any device signed in to your account can use Cloud through the edge | the credential (a sign-in at the provider or an API key) is kept in the edge’s vault, AES-256-GCM encrypted like the other secrets there, in a class of its own that is never granted to a device. The edge leases it for one call at a time; no route returns it, and it is never in a log, a workflow’s parameters or results, or a machine’s environment. A sign-in is refreshed inside the vault only. Connecting by sign-in ends on a page that names the Halterio account and waits for your click, so nobody can link your provider account to theirs with a link. A runner’s token is refused. Details under "The cloud provider credential" below ([docs/design/cloud-providers.md](docs/design/cloud-providers.md) §3) |
| Edge (self-hosted) | you, as the operator | Cloudflare account + WorkOS |
| Computer Use tools (screen, app mode, `desktop`) | agents, only while you have the switch on, and never for Halterio, terminals, password managers, system prompts or password fields. The clipboard and notifications need a second switch, off by default, and a copied password a third. Held runs can’t call them | enforced in the engine for these tools. An agent with a shell isn’t bound by them: its limits are the harness’s ([docs/design/agent-desktop.md](docs/design/agent-desktop.md)) |
| Design view (agent-written HTML) | nothing: page scripts are untrusted | own web view (`WKWebView` / WebView2 / WebKitGTK; non-persistent store, private-world helper), served only `designs/` (no dot-files), CSP `connect-src 'self'`, external links only after a user gesture ([docs/design/design-canvas.md](docs/design/design-canvas.md) §3) |
| Inline pages (agent-written HTML in chat) | nothing: page scripts are untrusted | own web view per render, a sandbox CSP header with an opaque origin, an empty host allow-list, and a dead proxy on a port the app holds; the LAN is guarded by the CSP and the allow-list, and the proxy may not cover it. No storage, no app bridges, process killed after each render; links open only after a click and a confirmation showing the URL ([docs/design/inline-html.md](docs/design/inline-html.md) §5) |

Defaults that matter:

- No network listener besides loopback IPC is open unless you enable remote access.
  While it is on and bound to a local network, the computer advertises itself there
  over mDNS (device id, name and key fingerprint; no secrets). A computer that paired
  with others browses mDNS to find them; it treats what it finds as unauthenticated
  address hints.
- The default edge host is Halterio’s own,
  `api.halterio.com`; `HALTERIO_EDGE_URL` points a build at another
  ([docs/guides/self-hosting-edge.md](docs/guides/self-hosting-edge.md)). Release builds
  take updates only over HTTPS.
- Halterio’s data folder is owner-only (0700) on macOS and Linux, and is tightened again
  at every start. Transcripts, the search index, journals and logs are 0600, and worktree
  folders the engine creates are 0700. On Windows its access list is checked at every start
  and closed to you, SYSTEM and Administrators if it lets anyone else in. Your Halterio session (`session.json`) and the computer’s identity key
  are files there, not in the Keychain: held runs can’t read them, a full-access agent can.
- `halterio://open/folder` asks before adding a project and refuses network folders.
  Engine git runs with fsmonitor, optional locks, external diff and textconv off, but the
  confirmation, not git, is the fence for a repository you don’t trust: its git hooks can run
  once an agent works in it (its agent settings ask first, see Known limits). "Open with default app" on a transcript link asks
  before it runs a program or script, and a terminal’s OSC 8 link shows its target while
  the link key is held.
- An address another computer names (a project copied here, a session continued here, a
  clone another device asks for) is cloned over git’s network protocols only (`https`,
  `http`, `ssh`, `git`), whatever else your git config allows. One your git config or
  `GIT_ALLOW_PROTOCOL` turns off stays off. It can’t be a folder, a network share or a
  command. Addresses you give on the computer itself aren’t limited.
- Continuing a session on another computer copies its conversation there, so only the
  person’s own app on that computer starts it: no agent, paired device, phone or browser can.
  The other computer runs the session with its own sign-ins, and the dialog says so for one
  that isn’t on your Halterio account. Each half needs two scopes, not one: reading the
  session to take along needs `workspace` and `observe`, and starting the new one needs
  `workspace` and `drive` (`ALSO_NEEDS` in `crates/remote/src/policy.rs`). A session held to
  a level stays held there, or is refused, and one with another agent or more access than
  the dialog showed is refused too. What came along gives no permission:
  another device may read a file outside a session’s folder only when the session’s
  transcript names it, and names from before the move don’t count, in forks of it too
  ([docs/design/continue-on-another-computer.md](docs/design/continue-on-another-computer.md)).
- Inline pages run an agent’s scripts when a transcript row is first painted, on the
  device showing the chat. They can’t reach your files or the app, and the network is
  fenced off as the table says. A page stays in the host’s uploads folder after its chat
  is deleted, like other attachments, and it can hold whatever the agent put in it. Pages
  run on macOS 26 with a WebKit that passed the leak test. Everything else, including a Mac
  after a Safari update until the test has passed on that WebKit, shows a tile and runs no
  script.
- The Design view runs designs’ scripts, which may be agent-written from untrusted
  input. It can read only files under the checkout’s `designs/` (never `.env`, `.git`
  or other dot-files), can’t `fetch` other origins, and opens a link in your browser
  only right after you click or press a key in it. A page can still leak what it reads
  under `designs/` through `https` image or script URLs, so don’t keep secrets there.
- Provider credentials stay in each CLI’s own location (or the OS keychain). Halterio’s
  optional Cloud vault holds your own API keys and your GitHub connection, never a Claude
  or ChatGPT sign-in session. If you choose **Use my Claude plan** for Cloud, it also holds
  the one-year, inference-only token `claude setup-token` makes on your computer, encrypted
  like a key, until you remove it (`docs/design/agent-sign-in.md` §3.6).
- Cloud is off until you connect a cloud provider. Its machines are made in your own account
  there, so you see every one of them on the provider’s own page, and Halterio lists and
  touches only the machines it made.
- Project variables (Settings → Projects, IM17) are values you type or import from a
  `.env` file. The engine keeps them in its profile’s `project-variables.json`, readable
  by you only (0600 on Unix; the per-user ACL of the data folder on Windows), outside
  the synced registry. A value never goes into a session doc, a journal, a log line or
  the account relay. It is set in the environment of the project’s agent turns,
  terminals and Actions on that computer, so anything they run can read it, the agent
  included (held runs can’t read the file itself). A paired device with the Admin scope
  may set one and gets names only; only this computer’s app can show a value.
  `.worktreeinclude` copies the files it names (such as `.env`) from your checkout into
  each new worktree, where the agent can read them like any file in its checkout
  ([docs/design/worktree-environment.md](docs/design/worktree-environment.md)).

## The cloud provider credential

Connecting a cloud provider gives Halterio’s edge a way to make machines in your account
there, and you pay for them. What to know about it:

- **Where it is.** In the vault Worker (`edge/vault`), encrypted. It isn’t on your computers
  or phones: an API key you paste goes to the edge once and isn’t kept in the app. As with
  everything in the vault, whoever controls the edge’s Cloudflare account could reach both the
  records and their key; host the edge yourself if you don’t want to trust ours.
- **What it can do.** A sign-in at Boat asks only for what Cloud needs: make machines, read,
  start, stop and delete them, run commands on them, open their ports and screen, and read the
  account’s name. Boat gives that for all your sandboxes there; Halterio touches only the ones it
  made. An API key can do whatever you allowed when you made it,
  and at some providers every key can do everything in the account. Give Halterio a key of its
  own, and use a separate project, workspace or account at the provider where it offers one.
- **Who can use it.** You, signed in to Halterio, on any of your devices, and your Cloud
  computers’ engines for the sandboxes of their own sessions. Agents can ask for a sandbox; they
  never see the credential, and can’t add a Cloud computer. Halterio sets no limit on how many
  machines run: an agent may start as many sandboxes as its work asks for, unless you set a
  maximum under How agents use Cloud. Only you can change that setting, signed in; an agent, a
  Cloud computer and a paired device can’t. Halterio warns you from 8 running machines on, and
  idle ones stop by themselves, unless you turn that off. None of it is a spending limit; set
  one at the provider if it has them.
- **How to take it back.** Disconnect in Settings → Cloud deletes it from the vault. You can
  also revoke it at the provider at any time (its API keys or connected apps page); Halterio then
  says "Reconnect" and can start nothing. Revoking doesn’t stop machines that run: stop or
  delete them in Halterio first, or on the provider’s page.
- **For the operator.** `VAULT_DISABLED=1` stops every use of these credentials but still lets
  machines be stopped and deleted.

## Known limits

- **A full-access agent is you.** "Accept edits" and "Full access" agents can read
  everything you can, Halterio’s session, identity key and full IPC token included, and
  send it anywhere. Give untrusted input (other people’s pull requests, issues, web pages)
  to "Read only" or "Can edit" runs on Claude Code or Codex, on macOS, Linux or WSL. "Run with
  Full access" on an automation that outside text starts lets that text steer an agent that is you.
- **A project’s own agent settings ask first.** Hooks, MCP servers and plugins that a
  repository brings for an agent start only after you allow them, for that project and as they
  are then; a change asks again. What Halterio compares are those settings and the files in the
  project they name. A command that runs something the project defines elsewhere (`npm test`
  and its `package.json`) isn’t covered, and neither is what the agent runs itself. Projects you
  already had when this came count as allowed.
- **"Allow older Halterio apps" opens the old path.** It is off by default. While it is on, the
  computer accepts plaintext frames from older apps, and from anyone holding your sign-in
  token, as a full account peer, and runs unsigned rows and commands whose expiry and agent
  aren’t signed. Update the app instead where you can.
- **A stolen sign-in ends where you end it.** Signing out, or removing a device, ends its
  sign-in at WorkOS and closes its connections, and the edge refuses it: at once on the device
  directory, and within a minute or so everywhere else.
- **Room names are first come.** The edge gives a device’s or a chat’s room to the first account
  that opens it. The names are random ids, so nobody can claim one they don’t know; someone who
  learned an unused id could keep its owner out of that room, never read what is in it.
- **A Cloud computer reaches the GitHub repositories you use on it**: those you cloned or
  started a session in from one of your apps, each with a token for that repository alone. Until
  2027-02-28, for apps up to 0.13.0, an agent on that computer can also name up to 20 new ones a
  day, among those the Halterio GitHub App may see. Install the App on the repositories you use,
  not on all.
- **Previews on macOS.** While Halterio runs, another user signed in to the same Mac can open
  the previews of dev servers on your other computers, through this one. On Linux and Windows
  only your own programs can.
- **On Windows** releases are unsigned.
- **Account lock** is off until you turn it on, so signing in is enough to reach your
  computers: protect the account or mailbox you sign in with, or turn the lock on in
  Settings → Remote access. Your computers show a banner when a device joins and list it for
  a week with Remove. While the lock is off, someone holding your token can remove your
  oldest device and so delay turning the lock on by 3 days; the refusal names the removed
  device. Someone who removes all your devices and waits 3 days can turn the lock on at the
  edge: your computers, phones and browsers hold that record back, but the edge keeps it
  until an approved device or the operator changes it, and a local reset frees only that
  computer. Phones and the web have no local reset (signing out and in again forgets a
  phone’s pin), and no app sends a co-signature yet, so the oldest device turns the lock on.
- **`install.sh`** is served by the same Worker as the releases, so its pinned key only
  protects against someone who can write the release bucket but not deploy the edge. CI
  holds no Cloudflare token (its deploy environments take only `main`, and a token added
  there must leave out R2 write), but the release Mac’s wrangler sign-in can do both (SC-2).

## Reviews

- Direct Link (RC1), 2026-10-28:
  [docs/security/remote-control-review.md](docs/security/remote-control-review.md).
  Threat-model review of the implementation, fuzzing results, open findings, and what
  must happen before the relay path (RC4) opens.
- Account relay, edge, Cloud, web and phones, 2026-11-26:
  [docs/security/account-remote-review.md](docs/security/account-remote-review.md).
- Full audit (remote control, agents, desktop, edge and Cloud, web, phones, supply chain),
  2026-12-05: [docs/security/full-audit-2026-12-05.md](docs/security/full-audit-2026-12-05.md).
  Its "Fix status" section says what is fixed on `main` (most of it), what is deferred and
  which live tests are still owed.

## Supported versions

The latest release, and `main`. Fixes come out in a new release; older ones get none.
