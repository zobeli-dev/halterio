# Secret requests

An agent sometimes needs something only the person can give: an API token, a password, a
PIN, a pairing code. Asking in chat puts the value in the transcript, the session doc
(synced to every device and, with an account, the edge), the run journal and the model's
context. `request_secret` asks through a masked card instead. The agent gets the secret
without the value ever entering the conversation.

The design follows t3code's `request_secret` (`apps/server/src/secrets/SecretRequests.ts`),
adapted to Halterio's engine, MCP server and remote model.

## Flow

```
agent ── request_secret {label, reason, delivery} ──▶ halterio mcp
halterio mcp ── RequestSecret {chatId, …} (IPC, waits) ──▶ host engine
host engine: open card in memory, chat → awaitingInput ("Needs you", notification)
desktop card ── WatchSecretRequests {chatId} ◀── host engine (label, reason only)
person types into the masked field
desktop card ── AnswerSecretRequest {chatId, requestId, value} ──▶ host engine
host engine: value → one-use secretRef (memory) or owner-only file
host engine ── {status: saved, secretRef | file} ──▶ halterio mcp ──▶ agent
```

The answer reaches the engine through a direct RPC. It never becomes a session command
(`RespondInput` answers live in the doc), a doc part, a journal entry or a log line. The
tool's own call carries only the label and reason, so its chip in the transcript holds
nothing secret.

## Delivery

| `delivery` | The agent gets | Use |
| --- | --- | --- |
| `secretRef` (default) | `secret-ref:<32 hex>`: one use, 24 hours, only for the chat that asked. Kept in the host engine's memory (zeroized on drop), never on disk. | A Halterio tool that takes one. Today: an automation tool's `env` in `create_automation` / `update_automation`. |
| `file` | The path of an owner-only file under `{data_dir}/secret-requests/` (0600 in a 0700 directory on Unix; the per-user ACL of `%LOCALAPPDATA%\Halterio` on Windows), deleted after 24 hours. | The agent's own commands: `gh auth login --with-token < "<file>"`. The card says the agent's commands can read it. |

The agent never sees a `secretRef`'s value. With `file` it could read the file, so the tool
tells it to read the file only inside commands and never print it, and the card tells the
person.

### Automations take a secretRef

`create_automation` / `update_automation` may set a tool's `env` value to a `secretRef`.
`ProposeAutomationChange` checks that each ref is live and was saved for the proposing chat,
and keeps the ref (other env values are cleared, as before). Approving the change
(`ResolveAutomationChange`) uses up each ref and saves its value into the private
`automation-secrets.json` like a typed one. A ref that expired in the meantime leaves that
value unset, and the reply's `missingSecrets` names it for the person to enter on the page.
Rejecting the change uses up its refs too.

## Outcomes

`RequestSecret` returns `{status, secretRef? | file?, note?}`:

- `saved`: as above.
- `declined`: the person chose not to. The note tells the agent not to ask again, in
  chat or otherwise.
- `cancelled`: the card closed because the agent's turn ended (the chat's session stopped
  being `working` / `awaitingInput`), its call went away (connection dropped, MCP server
  stopped) or the engine restarted. Open cards are kept in memory only.
- `timedOut`: no answer within `timeoutMs` (default 10 minutes, at most an hour).

An answer that arrives after the agent stopped waiting is thrown away (the file deleted, the
ref forgotten) and the card shows an error.

## Where the card shows

The desktop app follows the selected chat with `WatchSecretRequests {chatId,
targetDeviceId?}` and shows the oldest open card above the composer: label, reason, a
masked single-line field (bullets; copy and cut do nothing; a password field to assistive
tech), what happens to the value, **Decline** and **Save**. While a card is open its chat is
`awaitingInput`, so it moves into Needs you and notifies like a question.

iOS and Android don't show the card yet: they see the chat as needing you, and the person
answers on the desktop.

## Remote

The value must be written by the engine whose agent asked, the chat's host.

- `WatchSecretRequests` and `AnswerSecretRequest` are forwardable: a chat on a paired host
  routes there over Direct Link, which is end-to-end encrypted (Noise). Policy: watching
  needs Observe, answering Drive. `RequestSecret` is local only.
- The account relay's frames are readable by the edge (TLS ends at Cloudflare), so a secret
  never crosses it: this engine refuses to forward an answer anywhere but a Direct Link
  peer, and the service the account relay serves refuses `RequestSecret` and
  `AnswerSecretRequest` (`secret_requests::refuse_over_relay`). For a chat reachable only
  over the account relay, the card explains that the person should answer on the agent's
  device or pair with it.

## Harness timeouts

The tool blocks until the person answers. Codex gives an MCP call 60 seconds by default, so
the engine sets `mcp_servers.halterio.tool_timeout_sec` to an hour and a minute when it
injects its server; Halterio's own tools bound their waits at an hour.

## Code

| Piece | Where |
| --- | --- |
| Types, `secret-ref:` shape | `crates/proto/src/secret_requests.rs` |
| Method names | `crates/rpc/src/lib.rs` (`REQUEST_SECRET`, `WATCH_SECRET_REQUESTS`, `ANSWER_SECRET_REQUEST`) |
| Remote policy | `crates/remote/src/policy.rs` |
| Open cards, refs, files, relay refusal | `crates/engine/src/secret_requests.rs` |
| RPCs | `crates/engine/src/rpc/secret_requests.rs`; refs in automations: `crates/engine/src/rpc/automations.rs` |
| awaitingInput while open | `SessionsEngine::set_awaiting_user` |
| MCP tool | `crates/mcp/src/secrets.rs` |
| Card | `crates/ui/src/secret_request.rs`; fixture `crates/ui/examples/secret-request-fixture.rs` |

## Not yet

- The card on iOS and Android.
- A secret the person already pasted in chat, moved to a file so children and scripts can
  use it without repeating it (t3code's `value`).
- More `secretRef` consumers (side chat environments, project settings).
