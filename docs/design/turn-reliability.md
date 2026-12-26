# Turn reliability (IM20)

A turn that fails because the provider was overloaded, had a server error or
dropped the connection is retried, and a turn the agent never starts ends with
a message instead of spinning. The idea comes from bb's 0.47–0.49 reliability
work (`docs/IMPROVEMENTS.md`, "From bb").

## What happens

| Case | Behavior |
| --- | --- |
| The provider is overloaded (529, 503, Codex's "high demand"), has a server error (5xx), or the connection drops, after the CLI's own retries gave up | The turn fails as before, then the host retries it after about 10 s, 30 s and 90 s, up to 3 times. A row at the foot of the transcript says "Retrying in 30 s (2 of 3)", with Cancel and Retry now. When the retries run out it says "Couldn’t finish this turn" and names the cause, with Dismiss and Retry now |
| No sign from the agent that a turn started, 5 minutes after it was accepted | The turn fails with "The agent didn’t start this turn within 5 minutes, so Halterio stopped it. Send your message again to retry." and the runtime is torn down. Not retried |
| A turn that started and is quiet (a long build) | Never timed out |
| Sign-in problems, usage limits (Q8 owns those), refusals, a full context, a crashed agent process, anything the person stopped | Not retried |

"A sign that it started" is any event from the model or the agent's work,
heartbeats included (Claude Code's `api_retry` notices and Codex's
"Reconnecting…" notices count, so a CLI busy retrying is never timed out). A
session starting, a steer's boundary, context and command reports don't count:
the CLI sends those before the provider has answered.

## How

- `crates/proto/src/turn_retry.rs`: which errors are transient
  (`transient_cause`), the delays, the row state (`TurnRetry` on
  `NativeTurnOutcome::retry`), the actions and the account-wide switch
  (`preferences` row `turnRetry`, Settings → General → Provider errors).
- `crates/engine/src/turn_retry.rs`: the `Book` (at most one retry per session,
  in `turn-retries.json` in the data dir so it survives a restart) and
  `TurnRetries`, which walks it once a second and sends what is due. Modelled on
  Q8's `limit_resume`.
- `crates/engine/src/sessions/turn_retry.rs`: the run loop's side: what a
  turn's end tells the book, the start timeout (`StartWatch`), and the resend,
  which shares Q8's path (`resend_turn`, a `ResendClaim` per book).
- The retry goes out under the failed message's own id, so the transcript
  gains no second copy. A provider session that holds part of the turn gets a
  continuation that says it is Halterio's, not the person's, with the request
  for reference; otherwise the request itself goes again.
- A message from the person takes the session over and ends the retry; Stop
  ends it too. The queue waits behind a pending retry, as it does behind a
  limit's resume.
- While a retry is pending the session doesn't read as failed
  (`Session::activity_status`): no failure ping, no side-chat failure report to
  the parent, no red dot. Goals (IM3) and auto-fix CI (IM4) wait for the
  retried turn's end instead of counting the failure.
- Knobs for tests: `HALTERIO_TURN_START_TIMEOUT_MS` (0 turns the timeout off),
  `HALTERIO_TURN_RETRY_DELAYS_MS` ("500,500,500").

## Tests

- Classification: `halterio-proto` `turn_retry::tests`.
- The book: `crates/engine/src/turn_retry_tests.rs`.
- End to end against a scripted harness (in `scripts/ci/test-core.sh`):
  `crates/engine/tests/turn_retry.rs`.
- Real Claude Code and Codex against `scripts/fake-model-server.py` with
  `$MOCK_FAULTS` (529, 500, a dropped connection, no answer, a killed CLI,
  Stop while starting): `crates/engine/tests/turn_reliability_live.rs`,
  ignored; its module docs have the command.
- The row: `crates/ui/examples/turn-retry-fixture.rs`.
