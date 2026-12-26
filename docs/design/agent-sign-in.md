# Agent sign-in

Status: in progress. SI1 (2026-11-08), SI2, SI3, SI4, SI5 and SI8 (2026-11-09) are done; the rest is not scheduled. Tasks **SI1–SI8** below and in
[Phase 13 of the plan](../IMPLEMENTATION_PLAN.md#phase-13-agent-sign-in). It affects the
local app today, and [Halterio Cloud](halterio-cloud.md) depends on it.

Halterio should sign agents in the way [T3 Code](https://github.com/pingdotgg/t3code) does:
each harness signs itself in, on the machine where it runs, and Halterio only opens the
browser and carries what the user types. Today Halterio runs some providers' OAuth flows
itself, which Anthropic's terms forbid.

## 1. Why

### 1.1 What the providers allow

Anthropic's [Claude Code legal page](https://code.claude.com/docs/en/legal-and-compliance),
read on 2026-11-07:

- Allowed: hosting the unmodified Claude Code, and "an end user signing in to the unmodified
  Claude Code binary with their own Claude subscription, including where a platform hosts
  Claude Code."
- Not allowed: "Anthropic does not permit third-party developers to offer Claude.ai login
  into their own applications … developers may not collect, store, or intermediate
  Claude.ai credentials or session tokens — sign-in to a Claude account must complete
  through Anthropic's own flow."
- Users' own API keys may be stored and configured for them, billed to the key's owner.

OpenAI runs [Sign in with ChatGPT](https://help.openai.com/en/articles/20001542) (since
2026-09-29): participating apps may use a subscriber's plan once the subscriber shares it.
That is the only sanctioned way for an app to hold a ChatGPT login. Using the Codex CLI's
own client id in another app isn't part of it.

### 1.2 What Halterio does today

| Where | What it does | Problem |
| --- | --- | --- |
| `crates/engine/src/agent_accounts.rs` (`start_claude_loopback_login`, `start_claude_paste_login`, from about line 1575), driven by Settings → Accounts (`crates/ui/src/settings/accounts.rs`) | Runs Claude's PKCE flow itself with Claude Code's public client id and redeems the code | Halterio offers a Claude.ai login of its own. **Fixed by SI1:** the CLI signs itself in |
| `agent_accounts.rs` slot swapping | Copies `claudeAiOauth` in and out of `.credentials.json` and the Keychain to switch accounts | Halterio stores and moves Claude tokens. **Fixed by SI2:** one config home per account |
| `agent_accounts.rs` `refresh_claude_slot` | Refreshes saved slots' tokens with their refresh tokens | Halterio acts as the OAuth client. **Fixed by SI2:** removed |
| `VaultConnectClaude` (`crates/engine/src/cloud_client.rs`), `edge/vault/src/providers/claude.ts`, `crates/engine/src/credentials.rs` | Captures a Claude login or setup token into the vault, refreshes it there, writes grants into the CLI's file | Stores and intermediates Claude tokens. The vault's comment cites an arrangement with Anthropic that doesn't cover us. **Removed by SI3**, stored logins deleted |
| `provider_login.rs` (in the thin client crate, since removed) | Phone sign-in for Claude and ChatGPT straight into the vault | Same as above. Nothing called it. **Removed by SI3** |
| `VaultConnectCodex` | Runs `codex login` into a throwaway home and uploads the result to the vault | Halterio keeps a ChatGPT login outside OpenAI's program. **Removed by SI3**, stored logins deleted |
| `agent_accounts/oauth.rs` | ChatGPT for OpenCode and Pi with the Codex CLI's client id; Copilot with OpenCode's GitHub app | Another app's client id, run by Halterio. **Fixed by SI4:** the agents' own logins run instead, and the file is gone |

Already fine: Codex locally (`codex login` runs itself) and, since SI5, on other machines
(`codex login --device-auth`), Grok (`grok login --device-auth`),
Hermes (`hermes auth add`), Devin and Antigravity (ACP `authenticate`).

### 1.3 What T3 Code does

Read at `pingdotgg/t3code` `25bf84ab07` (2026-11-07):

- **Claude.** Onboarding and Settings open a terminal on the selected machine running
  `claude auth login` (`apps/web/src/onboarding/providerReadiness.logic.ts`,
  `WelcomeWizard.tsx`). Opening it takes its own scope, `AuthTerminalOperateScope`
  (`apps/server/src/auth/RpcAuthorization.ts`). A second account is a second
  `CLAUDE_CONFIG_DIR`, signed in the same way. There is no Claude OAuth client, token
  exchange or stored Claude login anywhere in the repository. The signed-out message says to
  run `claude auth login` "on this environment's machine".
- **Reading a token.** `claudeResetCredits.ts` reads the access token from the CLI's own
  `.credentials.json` (not on macOS) only to call Anthropic's usage endpoint. It never
  refreshes, copies or uploads it.
- **Codex.** Sign in with ChatGPT with the `chatgpt.tokens.use.direct` scope and a client
  registered at runtime (`apps/server/src/provider/CodexChatGptAuth.ts`), or the user's own
  `codex login`.
- **Accounts.** A warning when adding a second Claude or Codex account
  (`MultipleAccountsNote.tsx`) and no automatic switcher: "If we add an auto-switcher, we
  are risking TOS bans for our users" (`docs/user/faq.md`).
- **Hosting.** None. Agents run on the user's own computer or server.

## 2. Rules

1. **A harness signs itself in.** Halterio starts the harness's own login command on the
   machine where the agent runs, opens the URL it prints and passes on what the user types.
2. **Halterio never acts as a provider's OAuth client.** It doesn't use another app's client
   id, exchange or refresh a subscription token, or copy a sign-in between machines, account
   slots or the vault. **One exception, decided on 2026-11-09:** a Claude plan token for
   Cloud (§3.6), which the CLI makes and the vault keeps.
3. **Reading on the same machine is the one exception.** Halterio may read a CLI's stored
   access token only to call that provider's own usage endpoint, as T3 Code does. The token
   never leaves the machine. A rejected token shows "Sign in again".
4. **Official programs are the other way in.** Where a provider has a program for
   third-party apps (Sign in with ChatGPT), Halterio joins it and follows its terms.
5. **API keys are the user's own.** The vault may keep them and deliver them to the user's
   devices.
6. **No account pools.** No automatic switching between subscription accounts. One extra
   account, such as work and personal, is fine.

## 3. Design

### 3.1 Claude Code

- **Sign-in** (SI1, done). Settings → Accounts → Sign in runs `claude auth login` on the
  target machine, with `CLAUDE_CONFIG_DIR` set to a throwaway home and inherited
  credentials (`ANTHROPIC_API_KEY`, `CLAUDE_CODE_OAUTH_TOKEN`, …) removed. No pseudo-terminal
  is needed: plain pipes work. The CLI (2.1.319) does two things:
  - It asks `$BROWSER` to open its automatic page, whose `redirect_uri` is its own
    `http://localhost:<port>/callback`. Halterio sets `$BROWSER` to a script that records
    the page, and the app opens that one tab.
  - It prints its manual page (redirect `platform.claude.com/oauth/code/callback`) above a
    `Paste code here if prompted >` prompt. That page is the start reply's `pasteUrl`.

  Both pages carry the same `state`. Code: `crates/engine/src/agent_accounts/claude_cli.rs`.
  The ignored test `live_the_installed_cli_shows_both_pages` checks an installed CLI still
  does this; run it after a Claude Code update. `--console` is not offered yet.
- **Getting the code back.**
  - Same machine: the CLI's own loopback callback finishes it.
  - Another machine (Mesh, Direct Link, Cloud): the requesting device forwards the CLI's
    callback port, the same tunnel every loopback sign-in uses (`halterio_preview::login`).
  - When the browser can't reach the port: "Paste a code instead" opens the manual page,
    and the code goes to the CLI's stdin. A remote start whose tunnel fails turns into
    this step by itself. A code with another sign-in's `state` never reaches the CLI. A
    code the CLI refuses ends the sign-in with the CLI's own message.
- **Several accounts** (SI2, done; code: `crates/engine/src/agent_accounts/claude_homes.rs`).
  One config home per account, each signed in by the CLI, which keeps the login there.
  - The device's own login is the default home (`~/.claude`, or the engine's own
    `$CLAUDE_CONFIG_DIR`). It is listed as it is and renewed by running the sign-in there
    (no `CLAUDE_CONFIG_DIR`), but never signed out from Halterio: that's
    `claude auth logout` in a terminal.
  - Add account runs the sign-in into a new home,
    `agent-accounts/claude-code/homes/<id>/`. A sign-in that doesn't finish removes the
    home and its Keychain item; so does a startup sweep for homes no record names. A new
    home of an account that already has one replaces it; one of the device's own
    account isn't kept.
  - The user's settings, `CLAUDE.md`, agents, commands, skills, plugins, output styles
    and `projects/` (transcripts) are symlinked in from the default home (Unix), so a
    chat behaves the same, and `--resume` works, whichever account runs it. Logins and
    `.claude.json` stay per home. On Windows the homes don't share them yet.
  - Switching only records which home is in use (`accounts.json`). Every Claude run
    (chats, titles) gets that home as `CLAUDE_CONFIG_DIR`
    (`HarnessRegistry::prepare_run`), unless the run names its own. Nothing is written
    to any login.
  - Upgrade: the first list after it turns every saved slot except the device's own
    login into a "Sign in again" row (its id, email and plan kept) and shreds every slot
    file. Sign in again runs the flow above into that row's own home.
  - Q11 (done) makes several homes usable at once: a run gets the home of the
    session's account, else its project's, else the one in use
    ([quality-of-life.md](quality-of-life.md) Q11). No failover between
    subscription accounts (rule 6).
- **Status.** `claude auth status --json` gives the signed-in state, email and plan. The
  rows read `.claude.json`'s `oauthAccount` instead, which needs no process per list.
- **Usage.** Read the home's own access token (the file on Linux and Windows, that home's
  Keychain item on macOS) for Anthropic's usage endpoint only, on a forced list. A token
  past its `expiresAt` isn't sent: only the CLI renews it, the next time it runs in that
  home ("Usage updates the next time Claude Code runs"). A token refused before its
  expiry marks the row Sign in again. `refresh_claude_slot` is gone.
- **Renewal.** Claude Code warns three days before a login expires, and `claude auth status`
  shows an expired one. Halterio shows Renew for that account on every device, since
  unattended automations stop once a login expires. Since SI2 a row offers Sign in again
  when its home has no login or its token was refused; the expiry warning ahead of time
  isn't read yet.

### 3.2 Codex

- **Accounts as homes** (Q11, code: `crates/engine/src/agent_accounts/codex_homes.rs`).
  Like Claude's: the device's own login is the default `CODEX_HOME` (`~/.codex`),
  listed as it is; Remove signs it out (deletes its `auth.json`, as `codex logout`
  does). `codex login` signs in into a throwaway home; once it finishes, that home
  is moved (renamed, never copied) to `agent-accounts/codex/homes/<id>/`, with the
  user's `config.toml`, `AGENTS.md`, `sessions/`, `archived_sessions/`, prompts,
  skills and rules linked in from the default home (Unix), so a chat resumes
  whichever account runs it. A sign-in of the device's own account, or the first
  one on a device without a login, moves the fresh `auth.json` into the default
  home instead. Switching only records the home in use (`accounts.json`); runs get
  their account's home as `CODEX_HOME`. Usage reads a home's `auth.json` for
  ChatGPT's usage endpoint only (rule 3). Upgrade: the old slot files (token
  copies, swapped into `~/.codex`) turn into "Sign in again" rows except the
  device's own login, and are shredded. Codex's state database stays per home; a
  resume across homes relies on the shared `sessions/` (not checked against a
  real ChatGPT login).
- **Locally** `codex login` stays. Remote machines and the phone use
  `codex login --device-auth`, which needs no forwarded port (SI5, done). A start that
  names a requester (`requesterDeviceId`: the computer driving this one, a Cloud
  computer's or WSL distro's controller) runs it. A paired device that calls the host
  directly, such as the phone, is named by the host's Direct Link layer
  (`crates/remote/src/scoped.rs`), so the phone gets a device code too. The CLI (0.167.0)
  prints `https://auth.openai.com/codex/device` and a code such as `8GT2-45XAV` (ANSI
  coloured, on stdout) and waits; the code expires after 15 minutes, the same as a flow's
  lifetime. The start and poll replies carry the code as `userCode`, and polls keep the
  older "Enter the code … when asked." message for apps that predate it. Settings →
  Accounts shows the code large with Copy, and the page with Copy, since the browser may
  be on another device. The CLI writes the login into the throwaway `CODEX_HOME` like
  `codex login`; Halterio never sees a token in transit. The phone apps have no
  sign-in screen yet; they need only the `userCode` field when they get one. A Codex
  without `--device-auth` gets "too old to sign in with a code" instead of clap's usage
  line.
- **The vault path goes** (SI3).
- **Sign in with ChatGPT** (SI6): check eligibility and its terms, register, and implement
  it if it fits. It is the only way Halterio could keep a ChatGPT login, for example at the
  edge for Cloud. Reference: T3 Code's `CodexChatGptAuth.ts`.

### 3.3 Other harnesses

- **OpenCode** (SI4, done): `opencode auth login --provider <p> [--method <m>]` with its
  XDG data, config and state homes in a throwaway dir (1.19.5 works over plain pipes once
  `--provider` and `--method` skip its menus).
  - ChatGPT on the same machine: the browser method. OpenCode prints `Go to: <page>` and
    waits on its own `localhost:1455` callback; it never opens a browser itself here.
  - ChatGPT for another machine: the headless method, a device code. OpenCode's browser
    method takes no pasted code, so a tunnelled callback that fails would have no way back.
  - GitHub Copilot: GitHub's device code. Halterio answers its deployment menu with Enter
    (github.com).
- **Pi** (SI4, done): Pi's `/login` lives in its TUI, and `pi` has no login subcommand
  (1.5.0). The same provider logins ship headless as `pi-ai login <provider>` inside Pi's
  package (`@earendil-works/pi-ai`, formerly `@mariozechner/pi-ai`). Halterio runs it from
  the user's Pi install (`halterio_harness::pi::login` finds it next to `pi`), working in a
  throwaway agent dir, where it writes `auth.json` in Pi's own entry format. A standalone
  Pi binary without the tool gets "run /login in Pi".
  - ChatGPT (`openai-codex`): the browser method. Pi waits on its own `localhost:1455`,
    which another machine tunnels like any loopback sign-in, and also takes the address
    the browser ended on (or the code) at its prompt: the dialog's "Paste its address
    instead". An address with another sign-in's `state` never reaches Pi.
  - GitHub Copilot: GitHub's device code; the enterprise prompt is left blank.
  - Not offered: Claude (Pi's `/login` only), and Pi's newer `openai` provider, which
    signs in through Sign in with ChatGPT (`chatgpt.tokens.use.direct`) and isn't one of
    the store keys Halterio lists yet.
- **Both:** when the entry appears in the throwaway `auth.json`, it is saved as the
  account's slot, which goes live as before, and the home is shredded on every exit path.
  Code: `crates/engine/src/agent_accounts/keyed_cli.rs`. The ignored test
  `live_the_installed_clis_show_their_pages` checks installed CLIs still behave this way;
  run it after an OpenCode or Pi update.
- **Cursor:** check that its browser login is the Cursor SDK's own flow, run by the SDK.
- **Grok, Hermes, Devin, Antigravity:** no change.

### 3.4 Vault and Cloud

- **Remove the subscription paths:** `VaultConnectClaude`, `VaultConnectCodex`, the
  vault's Claude OAuth and setup-token material and its ChatGPT material, the grant writer
  in `credentials.rs`, and the thin client's `provider_login.rs`. Delete any stored
  subscription material from the production vault with a migration.
- **Keep** API keys (`anthropic-key`, `openai-key`) and GitHub.
- **Cloud.** A Cloud machine is "the environment's machine": the user signs in on it with
  §3.1, through the terminal Halterio already relays. Machines without a person behind them
  (agent machines, forks of a template) have nobody to sign them in: they run Claude Code on
  the user's plan token (§3.6) or on an API key. See
  [halterio-cloud.md §7](halterio-cloud.md#7-credentials).
- **Docs.** Fix the comments that cite that arrangement (`claude.ts`, `cloud-device.md`).
- **Done (SI3).** The vault keeps `github`, `anthropic-key` and `openai-key` only; `codex`
  and `claude` are retired providers every call refuses, and their usage view is gone.
  Stored logins are deleted by `purgeRetired`: on each user's first `status` after the
  upgrade, and once for every Cloud user from the edge's hourly cron (marked done in
  CloudIndex only when all succeed). A Cloud engine deletes the files an older broker wrote
  (a managed `CODEX_HOME` with ChatGPT tokens, a vault `claudeAiOauth`, restoring a native
  login it had displaced) when it starts. `VaultConnectCodex` / `VaultConnectClaude`,
  the engine's Codex capture flow and `provider_login.rs` are deleted.
- **API keys on a Cloud computer.** Settings → Providers has no separate "Cloud API keys"
  entry once the user has a Cloud computer: its Claude Code and Codex cards offer **Add
  account** (the machine's own sign-in, §3.1 and §3.2) and **Add API key** side by side.
  A key is saved to the vault for Cloud, as before, and listed on every computer's card
  as "All Cloud machines". The Cloud computer now uses it too: the edge gives it a vault
  identity for grants only ([cloud-device.md, "Cloud computer API keys"](cloud-device.md#cloud-computer-api-keys)).
  **The machine's own sign-in wins**, in the account home a run uses; the key fills in
  only when there is none. A key row reads "In use" only while the machine has no active
  account of that agent, so the badge never claims a key that a sign-in overrides. With
  Cloud on and no computer yet, a fallback "Cloud" entry holds the keys and, for Claude
  Code, the plan token (§3.6); its Codex card says to add a computer for a ChatGPT plan. A
  Cloud chat's "Log in" opens the key field on the first computer's card.

### 3.5 Permissions

T3 Code opens a general terminal for the sign-in, so it requires
`AuthTerminalOperateScope`. Halterio runs one fixed command and only ever writes a pasted
code to it, so the sign-in methods keep the `admin` scope they already need
([remote-control.md](remote-control.md)); no terminal scope is involved. The CLI's output
is never logged, and failure messages are redacted before the app shows them.

### 3.6 A Claude plan for every Cloud machine

Decided on 2026-11-09 (SI8), as an exception to rule 2. **It is not confirmed by Anthropic.**
Their [legal page](https://code.claude.com/docs/en/legal-and-compliance) says developers "may
not collect, store, or intermediate Claude.ai credentials or session tokens", and this stores
one. The owner accepted that risk so that an agent can start Cloud machines and split work
across them: a machine nobody is sitting at has nobody to sign it in (§3.4), so without this
a plan only works on the one or few Cloud computers a person signed in to. Cloudroom's hosted
Cloud does the same ([halterio-cloud.md §7](halterio-cloud.md#7-credentials)). The question
is in §4; a "no" means removing this section's code and deleting the stored tokens.

- **What is stored.** The token `claude setup-token` prints (`sk-ant-oat…`): one year,
  inference only, no refresh token. Never a sign-in session (`.credentials.json`), which
  stays on its machine as before.
- **Making it** (`crates/engine/src/agent_accounts/claude_plan_token.rs`). Settings →
  Providers → a Cloud card's Claude Code → **Use my Claude plan** runs `claude setup-token`
  on the user's own computer, whichever Cloud card started it:
  - In a pseudo-terminal (the command needs one, unlike `claude auth login`) that no
    terminal session can attach to, 1,000 columns wide so the token never wraps, with a
    throwaway `CLAUDE_CONFIG_DIR` and inherited credentials removed. The logins on the
    computer are untouched.
  - The CLI (2.1.321) asks `$BROWSER` for its automatic page about half a second in, and
    prints its manual page above `Paste code here if prompted >` about three seconds in.
    The recording `$BROWSER` and the paste fallback work as in §3.1. A refused code prints
    `OAuth error` and waits for Enter; Halterio ends the sign-in there.
  - Claude Code repaints by moving the cursor and skips characters already on screen, so
    the token is read from the rebuilt screen (`screen_text`), never from the raw bytes.
    The output is never logged, shown or written to disk, and failure messages never quote
    it.
  - The plan (`max`, `pro`, …) comes from `claude auth status --json` on the same computer.
    The token can't read the account's profile, and without a plan Claude Code hides
    plan-only models. It is the computer's own login's plan, so it is wrong when the
    browser approved a different account.
  - Unix only. On Windows, and anywhere by hand: run `claude setup-token` in a terminal and
    paste the token into **Add API key**; the vault tells the two apart by the prefix.
- **Keeping it.** In the vault under `anthropic-key`, as kind `claude-plan`
  (`edge/vault/src/providers/keys.ts`), with the plan and an end 360 days after the upload,
  after which the row reads "connect your plan again". It is one of the provider's accounts:
  the Providers card lists it as "Claude plan …abcd · All Cloud machines" next to any API
  keys, and the one in use is the one the user switched to. Removing the row deletes it.
- **Using it** (`credentials.rs`, `claude_grant_env`). A Cloud machine's broker gets it as
  an `anthropic-key` grant and sets `CLAUDE_CODE_OAUTH_TOKEN` and, when the plan is known,
  `CLAUDE_CODE_SUBSCRIPTION_TYPE` for the run, never `ANTHROPIC_API_KEY`. Only the
  unmodified Claude Code reads it. **A sign-in on the machine still wins**: on a Cloud
  computer the token fills in only when the account home a run uses has no login.
- **Not for other agents.** The token is never given to another harness, and there is no
  ChatGPT equivalent: Codex on a machine nobody signed in to needs an API key (SI6).

## 4. Questions for the providers

- **Anthropic** (HC1, through [contact sales](https://www.anthropic.com/contact-sales)):
  confirm that a user signing in to the unmodified CLI on a machine we host, through our
  terminal relay or port forwarding, is allowed. Ask whether a `claude setup-token` token
  the user makes on their own computer may be kept by us for that user's Cloud machines
  (§3.6, which ships before the answer).
- **OpenAI:** Sign in with ChatGPT eligibility and terms for Halterio, including hosted
  machines.

## 5. Tasks

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| SI1 | Claude sign-in runs `claude auth login`: local, remote over the forwarded port, paste-code fallback; remove the engine's own Claude PKCE flow ✅ | M | — |
| SI2 | Claude accounts as config homes: drop slot swapping and slot refresh, migrate saved slots, usage read-only ✅ (PR #151) | M | SI1 |
| SI3 | Remove the vault's subscription paths and the unused `provider_login.rs`; delete stored material; fix the arrangement comments ✅ | M | — |
| SI4 | OpenCode and Pi sign in through their own logins ✅ | S | — |
| SI5 | Codex on remote machines and the phone through `codex login --device-auth` ✅ | S | — |
| SI6 | Sign in with ChatGPT: eligibility and terms, then the client | M | — |
| SI7 | Send the Anthropic and OpenAI questions (§4) and record the answers here | S | — |
| SI8 | A Claude plan for every Cloud machine (§3.6): `claude setup-token` on the user's computer, the token in the vault as `claude-plan`, Cloud machines run Claude Code on it ✅ | M | SI3 |

SI1 and SI3 first: they carry the risk. SI2 overlaps Q11 and replaces its account slots.
