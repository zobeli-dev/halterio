# Waiting on

An agent often waits: on CI or a review on a pull request, a build, a deploy, a long run,
or on the person (turn on Computer Use, connect GitHub, approve a plan). Said only in the
reply, it scrolls away, and nothing says the session is still waiting or where to go.
`waiting_on` makes it a line of its own under the conversation, like this:

```
            ⠿ Waiting on  CI on PR #314  ·  Dismiss
            ⠿ Waiting on you:  Turn on Computer Use  ·  Dismiss
```

With a link, what it waits on is the link: a web page opens in the browser, and a Halterio
place opens inside the app (Settings → Computer Use, for example).

## Flow

```
agent ── waiting_on {on, needsYou?, link?} ──▶ halterio mcp
halterio mcp ── SetChatWaiting {chatId, on, needsYou, link} (IPC) ──▶ chat's host engine
host engine: system entry with one `waiting` part, appended to the chat's doc
every device: halterio_doc::current_wait(transcript) → the line above the composer
Dismiss ── SetChatWaiting {chatId, ended: true, targetDeviceId} ──▶ chat's host
```

The tool returns at once. It doesn't wait on anything itself: the agent keeps working, or
ends its turn.

## The wait

A wait is a doc entry, like a side chat's result (`side_result.rs`): a `MessageRole::System`
entry holding one `MessagePart::Waiting {on, needsYou, link, ended}`. So it syncs to every
device and survives a restart with no new state. The doc fields are `waitingOn`,
`needsYou`, `link` and `ended`; old builds read the unknown kind as an empty text part.

The chat's wait is the newest `waiting` part, and it is over when:

- a later `waiting` part ends it (`ended`: the agent's `done: true`, or Dismiss), or
  replaces it (the agent called again);
- a user entry follows it: the person sent a message, or something started a turn
  (a queued message, a goal's continuation, a side chat's report);
- a fork seam follows it: a fork doesn't inherit its source's wait.

Ending the turn doesn't end it: an agent may end its turn to wait for CI and be woken by a
pull request event. The tool tells the agent to call `done: true` as soon as the wait is
over.

Limits: `on` is one line of at most 160 characters (whitespace folded). `link` is an
http(s) URL or a `halterio://` link with no spaces, at most 2,048 bytes; the MCP server
also checks that a `halterio://settings/<page>` names a page the tool lists.

## Halterio places

`halterio://settings/<page>` opens Settings on that page, using the slugs of
`SettingsSection::from_slug` (the ones `HALTERIO_OPEN_ROUTE` takes). The tool names the
pages an agent most often needs the person on: `computer-use`, `providers` (agent accounts
and sign-in), `cloud` (the Cloud computer and its GitHub access), `remote-access`,
`notifications` and `usage`. The same link opens Settings when it's clicked in a reply
(markdown links) or opened from outside the app (the URL scheme). Other `halterio://` links
(a session, a folder) go through the app's deep-link handling.

## Where it shows

Desktop: a centered line at the top of the composer dock, under the conversation:
the wings (the glyph palette; amber for `needsYou`), "Waiting on" (or "Waiting on you:",
which drops a leading "you to" from `on`), what, and Dismiss. Hidden while a message the
person just sent is on its way, since that message ends the wait.

The phones and the web app show nothing yet; their transcripts ignore the part. Neither
does the sidebar: a `needsYou` wait doesn't move the session into Needs you.

## Remote

`SetChatWaiting` is forwardable (only the host writes a chat's messages) with remote scope
Drive, like the goal's buttons. The agent's MCP server reaches its own engine over IPC.

## Code

| Piece | Where |
| --- | --- |
| The part, limits, `current_wait` | `crates/doc/src/waiting.rs`, `MessagePart::Waiting` in `crates/doc/src/parts.rs` |
| RPC | `SET_CHAT_WAITING` in `crates/rpc/src/lib.rs`; `crates/engine/src/chat_waiting.rs` |
| Remote policy | `crates/remote/src/policy.rs` |
| MCP tool | `crates/mcp/src/waiting.rs` |
| The line, link routing | `crates/ui/src/waiting_line.rs`; fixture `crates/ui/examples/waiting-line-fixture.rs` |

## Watchers

An agent that wants to be told when the wait is over (CI passes, the PR merges, a push
that deploys, a time to check back) calls `watch` (DAN-111). Before, the only way was
`create_automation`, which queues a change for approval on the Automations page; agents
told the person to "approve the pending watcher", and the chat showed nothing to approve.

```
agent ── watch {on, triggers | at, link?, note?, expiresInHours?} ──▶ halterio mcp
halterio mcp ── StartWatcher {chatId, …} (IPC, local only) ──▶ the chat's host engine
engine: saves an automation with `watcher` set (no pending change), shows the line
trigger fires ──▶ one message to the chat (a run, or a steer if it's working) ──▶ removed
```

A watcher is an automation (`crates/engine/src/automations/watchers.rs`) held to what the
agent could do in its turn anyway, which is why it needs no approval (automations.md §4.8
keeps approval for the rest):

- its one action is a message to the chat that set it, run with that chat's own settings
  and its last run's approval setting; no new session, sandbox, tools, preflight script,
  memory or stop condition;
- pull request, git and one-time (`at`) triggers only; anything recurring is refused with
  a pointer to `create_automation`;
- it fires once, then removes itself; unfired, it ends at `expiresInHours` (default 7
  days, at most 30), or when its session is archived;
- at most 5 per session.

The message starts `[Halterio watcher "<on>" fired: <trigger>.`, carries the agent's
`note`, and puts the event (a PR body, say) in the usual `<automation-event>` data block.
As any message does, it ends the line. Dismiss, or `waiting_on` with `done: true`, stops
the session's watchers (`SetChatWaiting` with `ended` calls `end_watchers` on the host).
A watcher that goes away unfired ends the line too, unless the agent set another wait
since. Watchers show on the Automations page as "Watcher: <on>", where the person can
also delete one.

## Not yet

- The line on iOS, Android and the web app.
- A `needsYou` wait in the sidebar's Needs you, and a notification for it.
- The agent's own `gh pr checks --watch` ending the wait by itself.
- A watcher's line coming back after the person sends a message: the message ends the
  line, as any wait's, but the watcher keeps running (it still shows on the Automations
  page, and it still wakes the session).
- Watching a deploy that isn't a git push, tag or pull request event (a Railway or Vercel
  status): for now the agent watches the push that starts it, or sets `at` to check back.
