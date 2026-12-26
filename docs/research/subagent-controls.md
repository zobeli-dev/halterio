# Stopping and messaging one subagent

What Claude Code and Codex offer a host for ONE of their own subagents, probed
on 2026-11-20 against the real CLIs (Claude Code 2.1.329, Codex 0.171.0) on a
Linux sandbox, with no account: both CLIs talked to `scripts/fake-model-server.py`,
whose "spawn an agent" prompt makes the model call the CLI's own subagent tool and
whose "work slowly" task runs `$MOCK_AGENT_COMMAND` (a long sleep), so the subagent
is still working when the host acts on it.

Halterio builds Stop on these calls (`crates/harness/src/subagent_control.rs`,
`StopSubagent`, the Stop row on a subagent's tab). There is no message field.

## Claude Code (stream-json)

| Call | Result |
| --- | --- |
| `{"type":"control_request","request":{"subtype":"stop_task","task_id":"<id>"}}` | Works. The task is killed: `system/task_updated {status: killed}`, then `system/task_notification {status: "stopped"}` carrying the spawn's `tool_use_id`. The parent turn and the other tasks run on. |
| `{"subtype":"send_task_message","task_id":"<id>","message":"…"}` | `control_response {subtype: error, error: "Unsupported control request subtype: send_task_message", error_code: "unsupported_request"}`. The binary names the subtype, but in this mode it answers as unsupported. |

- The task id is `system/task_started.task_id` (for example `a227dd4074e06d2a1`),
  paired there with the spawning `Agent` call's `tool_use_id`. A shell the
  subagent runs has its own `task_started` (`task_type: local_bash`,
  `owned_by_subagent: true`, no `subagent_type`); it is not the subagent.
- Works for a background agent (`run_in_background: true`; the parent's turn
  may already be over, the runtime parked) and for a foreground one. A
  stopped foreground agent's `Agent` call returns `[Request interrupted by user
  for tool use]` to the parent, whose turn then continues and ends normally.
- The run must open with `initialize { perTaskStopAffordance: true }`, which
  Halterio already sends.
- Claude Code refuses a bare `sleep 300` in a Bash call ("Blocked: standalone
  sleep"); the probe's subagent sleeps through Python instead.

No message call: the only way to tell a Claude subagent something is the
parent's own `SendMessage` tool, which the model has to choose to call.
Routing a person's message through the parent was ruled out.

## Codex (app-server)

| Call | v1 agents | v2 agents |
| --- | --- | --- |
| `turn/interrupt {threadId: <child thread>, turnId: <child turn>}` | Works: the child's `turn/completed {status: interrupted}`; the parent and other children go on. | Same. |
| `turn/steer {threadId: <child>, expectedTurnId: <child turn>, input}` | Accepted (`{turnId}`) and delivered: the child's next model request carries the text as a user message, after its pending tool call. | Refused: `-32600 "direct app-server input is not allowed for multi-agent v2 sub-agents"`. |

- The child thread id comes from the parent's spawn item (`subAgentActivity
  {kind: started, agentThreadId}` in v2, `collabAgentToolCall.receiverThreadIds`
  in v1); its turn id from the child thread's own `turn/started`. A child
  between turns has nothing to interrupt (`-32600 "no active turn to
  interrupt"`).
- v2 hands a child its task as an `agent_message` input item whose payload is
  `encrypted_content` (plain text on this wire); the fake server reads it.
- v2 tools sit in a `collaboration` namespace (`spawn_agent`, `send_message`,
  `followup_task`, `interrupt_agent`, `list_agents`, …); a model's call to one
  carries `namespace: "collaboration"` on the Responses wire.
- Which version runs depends on the model and the `features.multi_agent_v2`
  switch, so a host can't count on `turn/steer` reaching a child.

## What Halterio does with it

- Stop: Claude Code (`stop_task`) and Codex (`turn/interrupt` on the child's
  turn in flight), v1 and v2. Other agents show no Stop.
- Message: none. Claude has no call; Codex has one for v1 children only, and
  refuses it for v2. A field that fails for most Codex sessions was left out;
  it could be added for v1 children only if that ever matters.

## Re-running the probe

```sh
MOCK_AGENT_COMMAND='python3 -c "import time; time.sleep(300)"' \
  MOCK_LOG=/tmp/log.jsonl python3 scripts/fake-model-server.py 8765 &
```

Claude: run `claude --print --input-format stream-json --output-format
stream-json --verbose --dangerously-skip-permissions` with `HOME` set to a
scratch folder, `ANTHROPIC_BASE_URL=http://127.0.0.1:8765` and
`ANTHROPIC_API_KEY=unused`; write the `initialize` request, then a user line
"Please spawn an agent."; on `task_started` write the control request.

Codex: give the scratch `HOME` a `.codex/config.toml` with a `mock` provider
(`base_url = "http://127.0.0.1:8765/v1"`, `wire_api = "responses"`, `env_key =
"MOCK_KEY"`), run `codex -c features.multi_agent=true -c
features.multi_agent_v2=<true|false> -c agents.enabled=true app-server`,
`initialize`, `thread/start`, `turn/start` with "Please spawn an agent.", and
act on the child thread's `turn/started`.

The engine test `crates/engine/tests/subagent_controls_live.rs` (ignored) runs
Halterio's own Stop against both CLIs this way; its module docs have the
command.
