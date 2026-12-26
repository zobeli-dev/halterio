# Read aloud (IM31)

A finished answer from any agent can be read out loud, and the reply can be
dictated straight after. Codex realtime voice (`crates/voice-session`,
`crates/ui/src/voice.rs`) is separate and unchanged.

## What the person sees

- Settings → Voice, a card under the dictation cards, off by default:
  - **Read answers aloud**: adds a speaker button beside Copy under every
    finished answer (an assistant row with a timestamp and copy text) in
    the session's own transcript; side chat panes and subagent tabs don't
    get it, since the stop rules follow the focused session. A
    click reads the answer; a second click (the button shows a stop icon and
    "Stop reading") stops it. Clicking another answer's button replaces the
    reading. Without a voice on the computer the switch is disabled and the
    row says what to install (Linux) or that there is none.
  - **Read when an answer finishes**: reads the answer of the session you're
    looking at when its turn ends, once per answer, while a Halterio window
    is focused. Not tied to the notification level of the session.
  - **Reply by voice** (needs Dictation on): when reading reaches its end by
    itself, dictation starts in that session's composer, as a click on the
    microphone does, and only while Halterio is the active app. Nothing is
    sent; sending stays explicit, as
    [desktop-parakeet-v3.md](desktop-parakeet-v3.md) requires. A stopped
    reading, or a voice that failed, never starts dictation.
- Reading stops on any key press, a new turn in that session (one that
  starts after the reading did: an earlier answer can be read while the
  next turn works), a switch to another session, turning the setting off,
  or the second click.
- A voice program that exits with an error shows “Couldn’t read the answer
  aloud …” and counts as not read.

## The voice

The operating system's own voice, run as a child process the way
`crates/ui/src/sound.rs` runs its player. Nothing is downloaded and the text
never leaves the computer.

| OS | Program | Stop |
|---|---|---|
| macOS | `say -f -` | kill the process |
| Windows | `powershell.exe` with System.Speech (`SpeechSynthesizer.Speak`), stdin read as UTF-8 | kill the process |
| Linux | `espeak-ng --stdin`, else `espeak --stdin` | kill the process |

Not `spd-say`: its only stdin mode, `--pipe-mode`, runs a line starting with
`!-!` as a Speech Dispatcher command, and an agent's answer must only ever be
spoken.

The text always goes in on stdin (written from a thread, so a long answer
can't block on a full pipe), never as an argument. The program is looked up
on `PATH` once, the first time Settings → Voice is drawn or an answer is
drawn with the setting on; nothing runs at startup. While something is read, a 150 ms timer
checks whether the process ended; nothing polls otherwise.

It sits behind the `Speaker` / `Speech` traits in `crates/ui/src/read_aloud.rs`,
so a local neural voice can replace it later. Kokoro and Piper both need
espeak-ng (GPL-3) for phonemes, and a cloud voice would send answers to a
third party: both are an owner's choice, not taken here.

## What is read

`read_aloud/text.rs` turns the answer's Markdown (the same text Copy copies)
into speech: prose, headings, list items and inline code stay; code blocks,
tables, images, raw HTML, footnotes, math and bare link addresses are
skipped; a named link reads its name. Each block ends as a sentence so the
voice pauses. An answer with nothing left (only code) isn't read.

## Modules

- `crates/ui/src/read_aloud.rs`: settings (`readAloud` in `ui-settings.json`,
  local to this computer), the global `ReadAloud` entity (current reading,
  auto-read arming), stop rules, the transcript button, the `Finished` event.
- `read_aloud/speaker.rs`: the OS programs.
- `read_aloud/text.rs`: Markdown to spoken text.
- `read_aloud/settings_card.rs`: the Settings → Voice card.
- Hooks in shared files: `Transcript::render` (button beside Copy),
  `Transcript` row updates and `offer_read_aloud` (auto-read sees the settled
  answer), `Shell` (arms auto-read when the focused session's turn finishes;
  stops on switch or new turn; reply by voice through
  `Composer::reply_by_voice`).

## Auto-read timing

The session's status and its final message arrive separately. When the
focused session's status turns to done, auto-read is armed for it and the
transcript's current rows are offered at once; later row updates are offered
too. The answer read is the last row with copy text, unless the person's own
message comes after it (then it waits). Arming ends when the answer is read,
the session starts another turn, or another session is focused.

## Not done

- Phones and the web app.
- A voice or speed choice (the OS default voice is used).
- Verified only on Linux (espeak-ng on the sandbox, fake speaker in tests).
  The macOS and Windows programs and the spoken hand-over to dictation with a
  real microphone need a run on those systems.
