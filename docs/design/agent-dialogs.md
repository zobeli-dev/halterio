# Agent dialogs

An agent can ask the person something in a dialog it designs: what they need to see to
decide (text, screenshots, one picture per option), then what it asks (choices, fields, or
an approval). Any agent Halterio launched can do it, in the Hive or not.

```
 Checkout asks                                  ✕
 Which checkout button?
 The new checkout is ready except for its button…
 Button
 [picture]                 [picture]
 ● Green, full width       ○ Blue, on the right
   Suggested
 ○ Something else
 Skip                                        Send
```

The agent sends **blocks** from a fixed set, never HTML or code. Halterio draws them, so a
dialog always looks like Halterio, works in every theme and with a screen reader, and can't
pass itself off as one of Halterio's own approvals. (`show_html` stays off, DAN-101.)

## Flow

```
agent ── ask_with_dialog {title, blocks, approval?} ──▶ halterio mcp (reads the pictures)
halterio mcp ── OpenDialog {chatId, dialog, images} (IPC, local only) ──▶ chat's host engine
host engine: checks it, stores the pictures, a `dialog` part in the chat's doc,
             and the dialog on Session.openDialogs
agent: says so in one line and ends its turn
person ── ResolveDialog {chatId, dialogId, response | skip, targetDeviceId} ──▶ chat's host
host engine: a `dialogDone` part, and the answer queued as the person's next message
agent: its next turn starts with the answer
```

The tool never waits. An answer may come days later, and a turn held open that long would
be lost with the process. `request_secret` waits because a secret can't be a message.

## Rules

- **It never opens by itself.** The session goes to Needs you, a notification rings, and the
  person opens the dialog when they want to.
- **Closing isn't answering.** ✕ and Escape keep what was filled in, on this device, also
  over a restart. Skip tells the agent to go on without an answer.
- **Nothing is chosen for them.** The agent's pick says "Suggested" and stays unselected.
  Every choice also has "Something else".
- **A long one scrolls** between its title and its buttons, with a scrollbar that stays.
  Send with a question left open goes to that question, marks it “Needs an answer” and puts
  the keyboard there. Tab brings the question it reaches into view.
- **It says who asks:** the bug's face and name, or "Your agent".
- **An approval is only an answer.** "Approve" tells the agent what the person said. It
  changes no permission, and Halterio's own approvals don't use this window.
- **No secrets.** Answers are messages in the chat, and the tool tells the agent never to
  ask for passwords or keys. `request_secret` is for those.
- **Only the person answers.** `ResolveDialog` is refused for an agent, whose
  `OpenDialog` and `CloseDialog` are held to its own session.

## The blocks

`crates/proto/src/dialogs.rs` has the types and limits. Up to 16 blocks, 8 questions and 8
pictures; one session has at most 3 dialogs open.

| Block | What it holds |
| --- | --- |
| `text` | Markdown, up to 4,000 characters |
| `image` | a picture and a caption; click to enlarge |
| `choice` | 2 to 8 options, each with a description and a picture if it helps; one or several; may be optional |
| `input` | a field, one line or several, with a starting value to edit |

`approval: true` ends the dialog in "Ask for changes…" and "Approve" instead of "Send".
Asking for changes needs a comment, and leaves the other questions open.

`Dialog::validate` refuses what doesn't fit, with a sentence for the agent.
`Dialog::clipped` cuts what a doc holds to the same limits when it is read. A block this
build doesn't know becomes `Unknown`: the dialog shows, but can't be answered there.

Pictures are read by the MCP server, as the agent, and must be PNG, JPEG, GIF or WebP by
their bytes. The engine checks them again and stores them in the uploads folder, as
`show_image`'s; other devices read them with `ReadAttachmentChunk`.

## Where it is kept

- **The doc**: a `MessageRole::System` entry with one `dialog` part, and one with a
  `dialogDone` part once it ended (`crates/doc/src/dialog.rs`). An older build shows the
  first as a line of text and the second as nothing.
- **The host's list**, `agent-dialogs.json` in the profile's folder: which are open. It, not
  the transcript, decides whether one can be answered: a fork copies the entries, and nobody
  there waits. It rides on the session's row as `openDialogs`, so every device knows the
  session needs the person. The first answer wins; a later one hears it isn't open any more.
- **Drafts**: `dialog-drafts.json` in this device's settings folder.

An idle session with an open dialog reads as `AwaitingInput` however long ago its turn
ended (`chat_indicator`). While the agent works it reads as Working, and a message to it
isn't held up. Writing in the chat instead of answering leaves the dialog open; the agent
takes it back with `close_dialog`.

## Where it shows

Desktop: a card in the chat, "Needs you: <title> · Open" over the composer, and the Hive
page's Needs you, which opens the session and its dialog. After it ended, the card opens
the same window as a record of what was said.

## Not yet

- The web app: it shows the line of text for now. The answer can be given on the desktop.
- The phones show nothing in the chat.
- Blocks for a before and after, code changes, tables and charts.

## Code

| Piece | Where |
| --- | --- |
| Types, limits, checks, the answer's words | `crates/proto/src/dialogs.rs` |
| The doc's parts | `crates/doc/src/dialog.rs` |
| The host | `crates/engine/src/agent_dialogs.rs`, `crates/engine/src/rpc/agent_dialogs.rs` |
| MCP tools | `crates/mcp/src/dialogs.rs` |
| The window, its drafts, the line | `crates/ui/src/agent_dialog.rs` and `crates/ui/src/agent_dialog/` |
| The card, opening it | `crates/ui/src/transcript/agent_dialog.rs`, `crates/ui/src/shell/agent_dialog.rs` |
| Fixture | `crates/ui/examples/agent-dialog-fixture.rs` |
| Tests | `crates/engine/tests/agent_dialogs.rs`, `crates/ui/src/shell/agent_dialog_tests.rs` |
