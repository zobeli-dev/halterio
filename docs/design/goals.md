# Persistent goals (IM3)

A session can have a goal. While the goal is active, the session keeps going: after each
clean turn the engine starts the next one itself, until the agent says the goal is met, a
stop rule fires, or the person pauses it. Idea and open questions:
[IMPROVEMENTS.md](../IMPROVEMENTS.md#im3-persistent-goal).

One mechanism for every agent. A harness's own goal command (where one exists) isn't used,
and no second model judges whether the goal is met: the agent says so with a tool.

## 1. State

A goal lives in the synced registry, in a `preferences` row `goal:<chatId>`, like the
per-session usage-limit switch (`limitResume:<chatId>`). So it survives an engine restart
and reaches every device of the account. Fields:

| Field | Meaning |
| --- | --- |
| `text` | The goal, as the person wrote it |
| `status` | `active`, `paused` or `achieved` |
| `reason` | Why a paused goal paused (§3) |
| `summary` | What the agent said with `goal_update`, if anything |
| `startedAt` | When the goal was set or last resumed; the budget counts from here |
| `endedAt` | When it paused or was achieved, so the elapsed time stops |
| `turnsUsed` | Continuation turns sent since `startedAt` |
| `maxTurns`, `maxMinutes` | The budget: 20 turns and 120 minutes by default |

Clearing a goal deletes the row. Setting a goal on a session that has one replaces it.

The row is written only on the session's host, which also runs the loop: the `Goal` RPC
is forwarded there, like `LimitResume`, so the person's Pause and the loop's turn count
never race across devices. On the host, one lock covers every read-modify-write.

The host also keeps a small file of its own, `goal-turns.json` in the profile's store:
per session, the continuation it sent and is waiting on, the last turn end it looked at,
whether a turn was running at the last look, and how many goal turns in a row made no
progress. It's bookkeeping for the loop and never leaves the device.

Scope: sessions the person owns. A side chat (a chat with a parent) can't have a goal, and
automations don't set goals.

## 2. The loop

`crates/engine/src/goals.rs` watches the merged sessions and the registry (no hooks in
`sessions.rs`). For each active goal on a session this device hosts:

1. **Someone else spoke.** A Run or Steer in the session's command ledger since
   `startedAt` that the loop didn't send, or a message in the session's queue: the goal
   pauses (`userMessage`). The message runs as usual; the goal waits for Resume.
2. **A turn is running** (Working, or AwaitingInput for an approval or a question), or one
   is on its way (a Run or Steer in the ledger the host hasn't started, such as a new
   session's first message): note it and wait. Approvals and questions don't pause a goal;
   the turn just hasn't ended.
3. **A turn ended** (a newer `lastTurnOutcome.finishedAt` than the last one looked at):
   - with a usage-limit wait on it (`lastTurnOutcome.limit`): leave it alone. Q8's resume
     sends the turn again, and its end is the one that counts. If the person cancels the
     wait, the turn reads as failed and the goal pauses;
   - `errored`: pause (`failed`); `interrupted`: pause (`stopped` when a Stop came in
     since the turn started, else `timedOut`);
   - `completed`: if it was a goal turn with no tool call in it (and so no `goal_update`
     either), count it as quiet; two quiet goal turns in a row pause the goal
     (`noProgress`). A turn with a tool call resets the count.
4. **Idle, nothing waiting, no continuation out:** check the rules that stop a new turn
   (plan mode, the budget), then send the continuation and count the turn.
5. **A continuation that never started:** its command was rejected or expired, so the goal
   pauses (`failed`).

Setting or resuming a goal on an idle session starts the first turn at once (step 4). On a
busy session the goal starts when the running turn ends.

The continuation goes through the session's command ledger as a Run, built from the
chat's own config like hand-back reports (`parent_wake.rs`) and the automations'
`message_chat`: same agent, model, reasoning, options and sandbox, `autoApprove: false`.
A goal never widens a session's permissions. It reads:

```text
[Halterio goal · turn 3 of 20 · Nobody typed this.]

Goal: <text>

Keep working toward this goal. Budget left: 18 turns and 1 h 42 min.
When the goal is met, call the Halterio `goal_update` tool with status "achieved" and a
one-line summary. If you can't go on without the person, call it with status "blocked"
and say why. Otherwise carry on with the next step: nobody is watching.
```

The first line marks it as the loop's, so step 1 can tell it from a person's message.

## 3. Stop rules

A goal pauses, with its reason shown, when:

| Reason | When |
| --- | --- |
| `turnBudget` | `turnsUsed` reached `maxTurns` at a clean turn end |
| `timeBudget` | `maxMinutes` since `startedAt` passed by a clean turn end |
| `userMessage` | The person sent or queued a message (any message the loop didn't send) |
| `stopped` | Someone stopped a turn |
| `failed` | A turn failed, or a continuation couldn't start |
| `timedOut` | A turn was interrupted without a Stop |
| `planMode` | The session is in plan mode (`modelOptions.mode` is `plan`) |
| `blocked` | The agent called `goal_update` with `blocked` |
| `noProgress` | Two goal turns in a row ended with no tool call |
| `restarted` | The engine started again while a turn was running |
| `paused` | The person paused it |

The budget never cuts a turn short: a turn that runs past the time budget finishes, and
the goal pauses at its end. A usage limit doesn't pause a goal (§2, step 3).

**Restart.** At boot, an active goal whose host file says a turn was running (or a
continuation was out) pauses with `restarted`, whatever the engine does with the cut-off
turn. An active goal that was idle carries on: step 4 sends the next turn.

**Resume** sets `startedAt` to now and `turnsUsed` to 0: the budget counts from the
resume. **Mark achieved** and **Pause** let a running turn finish; no turn follows.

## 4. The tool

The `halterio` MCP server offers `goal_update {status: "achieved" | "blocked", summary}` to
agents in a top-level chat (not side chats, which can't have goals). It calls the `Goal`
RPC with `{action: {kind: "report", …}}` for the caller's own chat. With no active goal
it's an error the agent reads. `achieved` ends the goal; `blocked` pauses it with the
summary as the reason's detail.

The MCP server's instructions are already 6,255 characters, past Claude Code's 4,096 cut,
so the tool isn't mentioned there. Claude Code defers MCP tools, and O5 found agents only
call such a tool reliably when the message asks for it by name, which the continuation
does on every turn.

## 5. RPC

`Goal {chatId, action}` → `{goal}`, forwarded to the chat's host (`forwardable`), remote
scope Drive. Actions:

- `{kind: "set", text, maxTurns?, maxMinutes?}`
- `{kind: "pause"}`, `{kind: "resume"}`, `{kind: "achieve"}`, `{kind: "clear"}`
- `{kind: "report", status: "achieved" | "blocked", summary}` (the tool)

Clients read goals from `WatchSidebarPreferences`, which gains `goals`.

## 6. Desktop

`/goal <text>` in the composer sets a goal (the agent's own `/goal`, if it has one, is
hidden). The target button beside the Debug button arms the draft the same way Debug does
(DAN-108): the button takes the accent tint and a **Goal** chip joins the chip row. Clicking
either one again disarms it. Sending then sets the typed words as the goal instead of sending
them as a message. If the set fails, the words and the chip come back. A draft that leads
with a command goes out as typed and the chip waits, as Debug's does. The switch belongs
to the draft, so each session and the new-session canvas keep their own.

The button also shows on the new-session canvas. There the words do both jobs: they go
out as the new session's first message, and once that message is in the ledger the
composer sets them as its goal on the session's host. The loop waits for that first turn
(§2, a turn on its way), and the goal keeps the session going after it. Debug and Goal can
be armed together. On the canvas the first message carries the debug block and the goal is
the plain text; on an open session the goal takes the words and Debug waits for the next
message. The button hides on side chats, archived sessions, sessions that already have a
goal, and while a queued or sent message is being edited.

While a goal exists,
a strip in the composer dock, like the usage-limit strip, shows the goal, the elapsed time
and the turns used, with Pause, Resume, Mark achieved and Clear. A paused goal says why.

The phones and the web app show nothing new yet.

## 7. Modules

| Where | What |
| --- | --- |
| `crates/proto/src/goals.rs` | Types, defaults, the continuation text, the pure decision step |
| `crates/doc/src/registry/goals.rs` | `goal:<chatId>` rows |
| `crates/engine/src/goals.rs` | The loop, the host file, the RPC |
| `crates/mcp/src/goals.rs` | `goal_update` |
| `crates/ui/src/goal_strip.rs`, `goal_command.rs` | The strip, `/goal` and the button |
| `crates/ui/examples/goal-strip-fixture.rs` | The strip in its states |
