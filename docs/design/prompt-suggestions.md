# Suggested next prompts

After a reply, the empty composer shows what the person may want to say next, in place of
its placeholder, with a `tab` key at the end of the row:

```
yes, go ahead and write it                                                     [tab]
```

Tab, → or a click on the key puts it in the composer, to edit or send. Typing replaces it,
Escape puts it away until the next reply. Nothing is sent by itself. The idea and the split
between providers come from T3 Code (reviewed 2026-12-29).

## Where the text comes from

| Agent | How | Seen live |
| --- | --- | --- |
| Claude Code | `promptSuggestions: true` in the `initialize` request; the CLI sends `{"type":"prompt_suggestion","suggestion":…}` after a turn's `result` | About 1 s after the reply, from the session's second reply on (2.1.346) |
| Codex | `thread/sample` over the finished turn with our `INSTRUCTION`, effort low. It adds nothing to the thread and runs no tools | About 5 s; 14k of 16k input tokens cached (0.177.4) |
| Others | Nothing | |

Claude Code also has a `--prompt-suggestions` flag. We don't use it: a CLI from before the
flag would refuse to start, while an unknown `initialize` field is ignored. A Codex without
`thread/sample` answers with an error, which means no suggestion.

## Flow

```
engine: run starts → HALTERIO_PROMPT_SUGGESTIONS in RunRequest::env (host only)
harness: Done, then AgentEvent::PromptSuggestion { text }
engine: offerable(text) → meta.promptSuggestion = { after: <reply's entry id>, text }
every device: TranscriptUpdate.promptSuggestion → offered_suggestion(…) → the composer
```

- `after` is what keeps it honest: a suggestion counts only while the reply it follows is the
  last thing said, so nothing has to be cleared. Halterio's own system entries don't count.
- It isn't activity: a parked session stays parked, and nothing goes to the run journal.
- Codex's answer is dropped when another turn starts first.
- `offerable` folds it to one line and drops what isn't a message: no words, over 240
  characters, or an imitation of Halterio's own messages (`[Halterio …`).

## When

Only in top-level sessions: a side chat, a bug's crew and an automation mostly run with nobody
there, and each prediction is one more request on the person's plan. Not while a goal is
active. The composer shows it only where the resting placeholder would show: not while the
agent works, a question waits, or a message is queued, staged or being edited.

## The switch

Settings → General → Suggest the next prompt, on by default, synced (`preferences` row
`promptSuggestions`, `setPromptSuggestions`, local only). Turned off, suggestions stop showing
at once. The agent is told at launch, so a session already open keeps predicting until its
agent restarts, and one opened while it was off starts to then.

## Not done

The phones and the web app get the value in the session's doc and show nothing yet.

## Code

| Piece | Where |
| --- | --- |
| Type, instruction, `offerable` | `crates/proto/src/prompt_suggestion.rs` |
| Doc value, `offered_suggestion` | `crates/doc/src/prompt_suggestion.rs` |
| Drivers | `crates/harness/src/claude/wire.rs`, `crates/harness/src/codex/suggestion.rs` |
| Run loop | `crates/engine/src/sessions/suggestion.rs` |
| Composer | `crates/ui/src/composer/prompt_suggestion.rs`; fixture `prompt-suggestion-fixture` |
| Live check | `cargo run -p halterio-harness --example prompt_suggestion_probe -- claude` |
