# The Hive, after a look at Devin's Bots

Devin's Bots were driven on 2026-12-28 (the web app and the desktop app 3.18, a paid
account, one QA Bot asked for an outcome). This is what the Hive takes from them, in
Halterio's own words, and what it leaves. The mockup is
[`designs/hive-from-devin-bots.html`](../../designs/hive-from-devin-bots.html). The spec is
[hive.md](hive.md); its §10 is the outcome.

## What Devin does that the Hive didn't

- **Outcomes.** A Bot can work toward one number. It proposes what to measure and how; the
  person approves the tracking; it takes a baseline; then the person approves a target and a
  budget. One open outcome a Bot. When the budget is spent it stops starting work, and the
  person's own messages still go through.
- **Creation starts from the job.** Templates first, as cards that say what the Bot would
  tell you. The face and the name come after.
- **First jobs to click.** A new Bot's first message ends with three jobs to start on, one of
  them "create an outcome".
- **One page for all Bots**, with what waits on you in one list, answered in place.
- **You talk to the Bot.** Its face is on its conversation, and the message box says its name.
- **A line can wait.** What needs you can be answered, opened, put off or dismissed.

## What the Hive takes

| Step | What | Where |
| --- | --- | --- |
| H18 | Goal-first creation: "What should it take care of?" first, nine templates in view, each with an example; the face, its colour and the name in a preview beside it. Starters: the template's first jobs as buttons under the bug's first message. Templates of the person's own, saved from a bug. The switches (pull request news, tidy notes, pause) in the Overview too | hive.md §3, §4, §6 |
| H19 | Better "Needs you": the suggested answer, a button for the pull request a line names, put off and let go; a conversation's line shows its buttons, not its brackets. The bug's face on its session, and "Message Checkout…" in the composer | hive.md §5, §6 |
| H20 | Outcomes: a number the bug tries to move, measured by its host, with two approvals and a weekly budget in turns | hive.md §10 |
| H21 | The Hive page: a click on "Hive" in the sidebar | hive.md §4 |
| H22 | A bug asks another bug and hears back | hive.md §5 |

## What it doesn't take

- **Budgets in dollars.** Halterio shows no token use (the owner's choice) and runs on the
  person's own subscriptions. A budget is in turns, as a goal's is.
- **Sharing a Bot with a team, and who may see it.** Halterio has no organisations.
- **iMessage and Slack.** What reaches a bug from outside stays the webhook slice (H15) until
  the edge intake is turned on.
- **A canvas of Bots.** The page is two lists. [IMPROVEMENTS.md](../IMPROVEMENTS.md) turned
  down a board as a second large surface beside the inbox; the page exists because the owner
  asked for it, and it stays small: nothing on it that isn't in a bug's Overview.
- **Uploading a picture as a face.** Colour is enough to tell two ants apart.
