# Send later (IM14)

A message can be sent at a time the person picks. The idea comes from bb's
"Send later" plugin and send menu ([IMPROVEMENTS.md](../IMPROVEMENTS.md), "From
bb").

## What the person sees

- **The send menu.** A caret beside the composer's send button, or a right-click
  on the button, opens it. In a composer narrower than 520 px the caret would
  squeeze the one-line draft, so it hides there and the right-click remains. The
  menu gathers what the composer already did:
  - **Send** while the session is idle, **Queue** while a turn runs (what Enter does);
  - **Send in background** on the new-session canvas (⌘↩, T6);
  - **Save as draft** (⌘S, the drafts tray, T8);
  - **Send later**, in sessions only.
- **Send later** offers In 5 minutes, In 10 minutes, In 1 hour, Tomorrow morning
  (9:00, the hour Snooze uses) and "Pick a time…", which is the Snooze picker
  (IM13). Each choice shows when it would send. The last choice is remembered
  (`{data_dir}/send-later-choice.json`): it is marked on the page, named on the
  menu's Send later row, and a picked time is where the picker starts next time.
- **In the queue** a scheduled message shows a clock and its time (`18:05`,
  `Tomorrow 9:00`), or "Due" once its time has come and it waits for a turn. A
  click on the time changes it or removes it ("Remove the time" makes it an
  ordinary queued message). Edit, Remove and the send-now button work as for any
  queued message.
- For a session on a Cloud computer the page says that a computer that has
  stopped by then sends the message when it next starts. It isn't woken for it.
- Phones and the web app show a scheduled message as an ordinary queued one.

## How it works

- A scheduled message is a queue row on the session doc with a `sendAt` time
  (epoch milliseconds, [`crates/doc/src/send_later.rs`](../../crates/doc/src/send_later.rs)).
  `QueueMessage` takes `sendAt`; `SetQueuedMessageTime { chatId, id, sendAt }`
  changes or clears it. Both are local doc writes, like retyping a row.
- The chat's host holds it. Its drain sends the first row that may go
  (`next_sendable`): a row whose time hasn't come is passed over, and the rows
  behind it go first; a due row waits its turn like any other, behind a running
  turn and the rows ahead of it.
- A paused queue (after a Stop, a restart or a failed send) holds every row but a
  due scheduled one: its time was chosen, and nobody may be there to send the
  message that would thaw the queue. Shutdown freezes it too.
- The host keeps a book of the chats it has to come back to and when
  (`{data_dir}/send-later.json`, [`crates/engine/src/send_later.rs`](../../crates/engine/src/send_later.rs)),
  kept up to date each time the drain reads a queue. Its runner reads the wall
  clock at least every 15 seconds, so a laptop's sleep doesn't stretch the wait,
  and a time that passed while the engine was off is due at the next boot: late
  rather than dropped.
- Times are worked out in the person's time zone when they pick: "In 1 hour" is
  sixty minutes across a daylight saving change, "Tomorrow morning" is 9:00 on the
  next calendar day.
- When it goes it is the person's message: an active goal (IM3) pauses for it, and
  a waiting one doesn't pause the goal. The "ask before resuming a large idle
  session" card (IM1) doesn't ask: nobody is there to answer.
- A scheduled message that fails to send goes back to the queue, paused, without
  its time.
- Older hosts would send a scheduled row at once, so the desktop offers Send later
  only when the session's host advertises `send-later-v1`.

## Not done

- New sessions: the first message of a new session starts it, so it can't wait in
  a queue. Send later is offered in sessions only.
- Phones and the web app can't schedule or change a time.
- A Cloud computer that stopped when idle isn't woken to send.
