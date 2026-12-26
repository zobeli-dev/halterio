# Connectors

IM9 in [IMPROVEMENTS.md](../IMPROVEMENTS.md). Set up an MCP server once on a computer, and
every new session there gets its tools, whichever agent it runs. Synara calls these
connectors (Settings → Connectors, 1.0.9).

## What a connector is

The automation tools ([automations.md](automations.md) §11, Tools) kept per computer
instead of per automation: the same presets, the same `<name>__<tool>` names, the same
proxy. A connector (`halterio_proto::connectors::Connector`) is an `AutomationTool`
(kind, name, command, arguments, write-only `env`) plus:

- `enabled`: off keeps it and its token, and no session starts it.
- `offProjects`: the projects (space ids) whose sessions don't get it.

v1 covers stdio servers that work with a token, or with none:

- the presets Slack, Sentry and Notion. Linear's preset signs in through the browser
  (OAuth through `mcp-remote`), so it isn't offered;
- a custom server: a command line and, optionally, one token and the environment
  variable it goes in.

At most 16 connectors, 8 values each. A name is a tool name without `__` and not
`halterio`. A variable can't be `PATH`, `HOME`, `SHELL`, `NODE_OPTIONS`, the `LD_*` and
`DYLD_*` loader variables or a `HALTERIO_*` one.

## Decisions

- **Per computer, for every project, with an off list per project.** No switch per
  session: a new session gets the set as it is when its agent's MCP server starts;
  a running one keeps what it started with.
- **An automation's own tool wins** over a connector of the same name. Automation runs
  get the connectors too.
- **No OAuth to remote MCP servers yet.** That needs a design for where the sign-in lives
  when the session runs on another computer.
- **Only this computer's page.** Settings → Connectors addresses the local engine. The
  RPCs are device-addressable for a paired device holding Admin (Direct Link), but no
  page offers other computers yet, and Cloud computers reached only through the account
  relay can't take a token at all.

## Tokens

A token is write-only, from the masked field to one file:

- The engine keeps the list in `{profile}/connectors.json` with every value empty, and
  the values in `{profile}/connector-secrets.json`. Both are owner-only (0600 on Unix;
  the per-user ACL of the data folder on Windows), written whole through a temp file.
  A value a hand edit put into the list is blanked on load and never started.
- Views (`ListConnectors` and every answer of `SaveConnector` / `RemoveConnector`) carry
  values empty with `ready` set when every value is stored. An empty value on save keeps
  the stored one, so turning a connector off or changing its projects never resends it.
- A value leaves the secrets file only for `GetSessionConnectors`, which the session's own
  Halterio MCP server asks over local IPC to start the server with it in its environment.
  It never enters a session doc, a journal, a log line, the harness's own MCP
  configuration or a run request.
- `SaveConnector` never crosses the account relay, whose frames the edge can read
  (`secret_requests::refused_over_relay`, both where this engine would forward it and in
  the service the relay serves). Over Direct Link (Noise, end to end) it needs Admin.
- `GetSessionConnectors` is local only: not forwardable, `LocalOnly` in the remote
  policy, refused by the relay service and refused for a `Caller::Peer`. It answers only
  for a session hosted on this computer. `GetAutomationRunTools`, which carries an
  automation's tokens the same way, joined the relay refusal list with it.
- The engine never quotes a bad `SaveConnector`'s params back (serde errors quote their
  input), and nothing logs the servers it hands out.

An agent's own commands run as the same user as the servers it is given, so a determined
agent can read a server's environment from the process table. That was so for automation
tools already: connectors keep tokens out of everything that is stored, synced or sent,
not away from processes the person chose to run with them.

## Starting the servers

`halterio mcp` builds its proxy (`crates/mcp/src/proxy.rs`) for every session, not only
automation runs. At start it asks `GetAutomationRunTools` (runs only) and
`GetSessionConnectors`, merges them and starts each server on its own:

- `tools/list` waits at most 5 s for the connectors, in a session and in an automation
  run alike, so a harness's own MCP start-up timeout never drops Halterio's tools because
  of a slow connector.
- An automation run's `tools/list` waits up to 90 s for the run's own tools first, as
  before (npx may install), and then at most those 5 s for the connectors.
- Codex is the exception. It sends a turn's first model request about a second after its
  servers start, without the tools of any server still listing, so a slow connector would
  hold Halterio's own tools (Computer Use among them) out of that request. The Codex
  harness turns on `features.mcp_tool_list_changed`, which makes Codex list again before
  its next request once told the list changed, and sets `HALTERIO_MCP_RELISTS=1` in the
  server's environment. Then `tools/list` waits at most 0.5 s in all, run tools included,
  and announces the rest.
- A server that comes up after a `tools/list` was answered is announced with
  `notifications/tools/list_changed` (the server declares `tools.listChanged` when it
  has upstream servers), so a harness that follows the notification lists again and
  gets it. A harness that ignores it sees the late server only if it lists again on its
  own. A call to a late server's tool waits for it.
- A server that fails or takes more than 90 s is left out, and the others still come.

On the page, a new connector can't take the name of one that is set up (it would replace
it and drop its token), a token needs a variable to go in, and a custom server's command
is left exactly as stored unless its field was changed.

A session with no connectors costs one local RPC when its MCP server starts. Nothing runs
at engine start or while idle.

## Code

| Piece | Where |
| --- | --- |
| Types, presets, name and variable checks | `crates/proto/src/connectors.rs` |
| Store, views, save/remove, servers for a project | `crates/engine/src/connectors.rs` |
| RPCs, `GetSessionConnectors` | `crates/engine/src/rpc/connectors.rs`; names in `halterio_rpc::methods`; scopes in `crates/remote/src/policy.rs` |
| Relay refusal | `crates/engine/src/secret_requests.rs` (`refused_over_relay`) |
| Proxy | `crates/mcp/src/proxy.rs`, attached in `Tools::with_session_tools` |
| Page | `crates/ui/src/settings/connectors.rs`; fixture `crates/ui/examples/connectors-fixture.rs` |
| Tests | unit tests in each module; `crates/engine/tests/connectors.rs` (a real engine, a scripted harness and a stub stdio server) |

## Not yet

- OAuth sign-in to remote MCP servers (Linear's preset, `mcp-remote`).
- Setting up a paired computer's connectors from this one's page.
- Connectors on Cloud computers reached through the account relay.
- A per-session switch.
- An agent's `request_secret` `secretRef` as a connector token.
