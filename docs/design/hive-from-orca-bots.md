# What the Hive can take from Orca's bots

Status: review and proposal (2026-11-21); **built 2026-11-24/25.** The step numbers
**H6–H17** continue Phase 16's H1–H5 ([hive.md §7](hive.md#7-steps)). The proposals below
are left as written on 2026-11-21, and the Hive is described in them as it was on `main`
then (v0.7.0 plus what merged since).

**What was built.** Every step H6–H17 and all four "Smaller" rows, in the desktop app,
the engine and the Halterio MCP server, then in the web app and on the iPhone and Android,
followed by review fixes (PRs #355–#382). The rows are in
[IMPLEMENTATION_PLAN.md, Phase 16](../IMPLEMENTATION_PLAN.md#phase-16-the-hive); the Hive as
built is [hive.md](hive.md) (§7 for which client has what, §8 for the limits). All of it is in
the branch `feat/hive-orca`, which goes into `main` only on the owner's word, after the
owner has tried it by hand.

**What the owner decided (2026-11-24),** on the questions in §8:

1. H13: a bug is a home with several conversations. Built: the bug's session stays its home
   conversation and "New conversation" adds more ([hive.md §9](hive.md#9-more-than-one-conversation-h13)).
2. H15: the webhook slice only. A webhook trigger on automations, called on the bug's
   computer with `halterio automations deliver`; the edge intake for a Cloud computer is
   written but off and not deployed.
3. Slack: not built, so not answered.
4. H7: the five templates of §4 (bug investigation, pull request review, CI failures,
   release notes, a morning summary).
5. H11: what was held is delivered as one message on resume.
6. H14: built, both runs off by default, per bug, skipping when nothing changed.

**What was not built.** Slack, Linear and GitHub-mention intake (H15); a phone ringing for a
digest; the edge's webhook route switched on (`HOOKS_INTAKE` stays off, nothing deployed);
a timer or an outside call opening a new conversation (`hive_threads::create_thread` has no
caller yet); a look-around timer in any template.

## 1. What was read

- [orca.dev/bots](https://orca.dev/bots), the product page.
- The docs: [quickstart](https://orca.dev/docs/bots),
  [connectors](https://orca.dev/docs/bots/connectors),
  [import](https://orca.dev/docs/bots/import),
  [security](https://orca.dev/docs/bots/security), and
  [scheduled automations](https://orca.dev/docs/cli/automations).

Only public pages, read on 2026-11-21. The app wasn't run and the source
([stablyai/orca](https://github.com/stablyai/orca), MIT) wasn't read. What is known only
from the page's pictures is marked *(picture)*. Section 9 lists what the docs don't say.

## 2. An Orca bot in short

"A teammate that lives in Orca": a name, a picture, a purpose, a memory and automations.

| | Orca |
| --- | --- |
| What it is | A folder on one computer. Its "soul", memory and abilities are plain Markdown files there. It runs on the person's own Claude Code or Codex sign-in |
| Making one | Name, picture, an optional **Purpose** line, and one line that says which computer and agent it uses, with "Change". Or one of 24 templates: a purpose, some abilities and schedules that start turned off |
| First chat | It greets and asks what to work on, and looks at nothing before the answer. Then it does one small piece at once, shows the result, and writes down what it is for |
| Conversations | Many. Each job can be a new chat, because the purpose and memory are in files. Every scheduled run and every request from outside is a chat in its history. The panel has four tabs: Home, Connectors, Chats, Files *(picture)* |
| Code work | It hands code to a worker: a Claude Code or Codex session in a new git worktree. Workers show under the bot in the sidebar and their pull requests come back to it |
| Needs you | A decision, a sign-in or an approval waits under **Needs you**. On the phone a question has its answers as buttons, and an "Up next" list shows the coming scheduled runs *(picture)* |
| Home list | Numbered work items in four groups: Needs you, In progress, Planned, Closed *(picture)* |
| Schedules | Asked for in chat ("every weekday at 9"). They show in the bot's panel with pause and resume |
| From outside | Slack (each bot is its own Slack app), GitHub (a mention; a failed check or a review request), Linear (`@Orca <handle>` or the label `bot:<handle>`), new mail, a meeting about to start, a webhook URL |
| Transport | The computer dials out to Orca Cloud and collects requests. A request waits up to a day for a sleeping computer. An always-on bot needs a paired server |
| Who can ask | Only the owner by default. People added under **Who can ask** run their requests on the owner's access and plan: "add only people you'd trust at your keyboard" |
| Safety page | Two lists: what Orca enforces, and what the bot is only told |
| Upkeep | A nightly memory tidy-up that has no tools. A scheduled "look around" run that can only read and suggests next steps |
| Other bots | Type `@` in any chat to bring a bot in. A bot can propose another bot; nothing is made until the person presses Create |
| Import | From OpenClaw or Hermes: a plan in three groups (comes over, changes, stays behind), automations arrive paused, key files are skipped |
| Off switch | Settings → Bots → Enable bots. Off hides them and stops new messages and runs. Folders, memory and chats stay |

## 3. Side by side

| | Orca bot | A bug in the Hive |
| --- | --- | --- |
| Identity | Name, picture, purpose | Name, face, projects. No purpose field |
| Shape | One home, many chats | One session, for good ([hive.md §2](hive.md#2-what-a-bug-is)) |
| Memory | Soul, memory, abilities as files; editable by hand | `RULES.md`, `CREW.md`, `NOTES.md`, `DIGEST.md`, `reports/`. A view may only read them |
| Workers | Sessions in worktrees under the bot | The crew, the same. Plus adopt and release, and crew rules the engine puts in every brief |
| Pull requests | "Come back to the bot" | Checks, reviews and merges wake the lead, batched, once each (H4) |
| Needs you | A list, with answer buttons on the phone | The digest's lines in the row, the Overview, Next needs you and a banner. Plain text |
| Schedules | In the bot's panel, pause and resume | An automation that messages the bug. Only an agent can make one, and the Overview doesn't list it |
| From outside | Slack, GitHub, Linear, mail, calendar, webhooks | Nothing. [halterio-bot.md](halterio-bot.md) proposes it, for automations, not for bugs |
| Where it lives | One computer that must be awake | The Cloud computer when Cloud is on (the edge can wake it), else one computer |
| Several repositories | Not described | Yes |
| Templates | 24 | None |
| Pause | Per schedule, and one switch for all bots | Pull request news per bug. Nothing else |
| Other devices | Desktop, iOS, Android | Desktop, web, iOS, Android |

## 4. What to take

Each item says what Orca does, what the Hive has, and the proposal.

### H6. A purpose, set once and kept by the engine (S)

- **Orca:** an optional Purpose line when the bot is made. After the first job the bot
  writes down what it is for, so later chats start from the same place.
- **Hive:** the greeting asks what the bug is for, and the answer should land in
  `NOTES.md`. Nothing checks that it does, and the live run's lead didn't write its notes
  ([hive.md §8](hive.md#8-limits)).
- **Proposal:** the dialog gets one optional line, "What is it for?". The engine, not the
  agent, saves it: a `purpose` field on the `hive:<chatId>` row (so every device shows it
  under the name) and a line at the top of `LEAD.md`, which is rewritten before every run.
  With a purpose given, the greeting asks only what to start on. Without one, the lead
  saves it with `hive_file purpose` after the first answer, and its Halterio server writes
  the row as it does for `needs`. "Edit…" can change it.
- One sentence more in the guide, from Orca's first chat: after the first answer, do one
  small piece and show it before planning the rest.

### H7. Templates (M)

- **Orca:** 24 templates. Four are shown: bug investigation, pull request review, CI
  failures, meeting prep. Each "reports first and acts once you say so". Template
  schedules start off and are set up in the first chat.
- **Hive:** none. Automations have templates (A10).
- **Proposal:** "Start from" in the dialog, with five to begin: bug investigation, pull
  request review, CI failures, release notes, a morning summary. A template is data in
  `halterio_proto::hive`, so the web app gets it too: a purpose, lines for `RULES.md` and
  `CREW.md`, and timers that are proposed in the first chat and arrive paused, through the
  approval automations already have. Every template's first rule: report first, change
  nothing outside a crew worktree until told.
- A template doesn't pick the face. A species stays a face only.

### H8. The schedule in the Overview, and a timer the editor can make (S–M)

- **Orca:** a bot's schedules are in its panel, with pause and resume, and the phone
  lists what is "up next".
- **Hive:** a timer is an automation with the `message_chat` action. Only an agent's
  `create_automation` can make one, and neither the bug's row nor its Overview shows it
  (two of the limits in [hive.md §8](hive.md#8-limits)).
- **Proposal:** a **Schedule** block in the Overview: each automation that messages this
  bug, in plain words ("Weekdays at 9:00"), with its next run, its last outcome and a
  switch. "Add…" opens the automation editor with the bug chosen, so the editor learns the
  `message_chat` action for a bug. The phones' Overview sheet shows the same list.

### H9. Done, in the Overview (S)

- **Orca:** the Home list keeps Closed items *(picture)*.
- **Hive:** a settled crew session leaves the Overview and isn't in the Settled shelf
  either. Its result is still in `reports/`, among the files.
- **Proposal:** a **Done** block under Crew: settled crew sessions, the newest first, each
  with the first line of its report and its pull request, five shown and "Show more". The
  engine has all of it already (`reports/`, the session rows, the pull request links). A
  row opens the session.
- Orca's "Planned" group would need the lead to keep one more list. Not proposed.

### H10. Answer from the list (S–M)

- **Orca:** on the phone a question comes with its answers as buttons ("Behind a flag",
  "To everyone"; "Start worker", "Not now") *(picture)*.
- **Hive:** a "Needs you" line is text. The person opens the bug and types. A decision
  the lead asks with its question tool does get choices, but in that session's question
  panel, not in the list.
- **Proposal:** a "Needs you" line may end with up to three choices:
  `- Ship the Safari fix behind a flag, or to everyone? [Behind a flag | To everyone]`.
  `digest_needs` already cuts the lines to 8 of 200 characters; it would read the choices
  too, and the row would carry them. The Overview, the banner and the phones draw them as
  buttons. A tap sends the lead an ordinary message that quotes the line and the choice.
- With it, the two gaps the limits already name: the phones and the web app ring for a
  digest.

### H11. Pause a bug (S–M)

- **Orca:** each schedule pauses, and one switch stops every bot's new messages and runs
  while keeping its folder, memory and chats.
- **Hive:** only pull request news has a switch. "A lead wakes on every crew report.
  Nothing here limits that yet."
- **Proposal:** "Pause" in a bug's menu (`paused` on its row). While paused, crew reports
  are still saved to `reports/` but don't wake the lead, pull request news is held, and
  its timers skip with the reason "paused". The row says "Paused · 3 waiting". Resume
  sends the lead one message with everything held. "Pause the Hive" in the section's menu
  does it for every bug. The crew keep working: pausing stops the lead's turns, which is
  where the cost is.

### H12. The engine keeps what needs no judgement (M)

- **Orca:** the security page separates what Orca enforces from what the bot is told,
  and says plainly that the second list is no guarantee.
- **Hive:** the same split exists and isn't written down. The engine writes the guide,
  the briefs' rules, `reports/` and the pull request news. The lead is asked to keep the
  notes and the whole digest, and the limits admit that nothing checks either.
- **Proposal, two parts:**
  1. Move the mechanical half to the engine. `LEAD.md` is rewritten before every run, so
     it can carry a "Crew now" table (session, state, pull request, last report) and
     "Since your last turn". The lead then keeps no crew lines in `NOTES.md`, and
     `DIGEST.md` shrinks to what needs judgement: "Needs you" and "New". The Overview
     already draws "In progress" from the sessions.
  2. Add the two lists to [hive.md](hive.md): kept by the engine, asked of the lead.
- Fewer writes for the lead in every wake, and fewer facts that can be stale.

### H13. More than one conversation with a bug (L, decide first)

- **Orca:** a bot is its home, not a chat. A new job can be a new chat, and each
  scheduled run and each outside request is a chat of its own in the bot's history.
- **Hive:** a bug is one session. Every crew report, every piece of pull request news and
  every timer lands in that one transcript, for weeks.
- **Why it matters here:**
  - Cost. A lead is the session that sits idle and is then woken. After an hour its whole
    transcript is read again without the cache (the reason the idle resume prompt, IM1,
    exists). A short conversation over the same files is cheap to wake.
  - History. A failed 9:00 run and yesterday's planning share one scroll.
  - It is what H8 and H15 want: a scheduled run or an outside request with a transcript
    of its own.
- **Proposal:** keep the bug's session as its home conversation. Add *threads*: top-level
  sessions that carry `hiveBugId`, lead with the bug's home (the line in the prompt, the
  guide, `hive_file`) and may start crew. They sit under the bug in the sidebar, marked
  apart from crew. "New conversation" in the bug's menu makes one; a timer can choose "in
  a new conversation".
- **To settle before building:**
  - Two leads writing one home. Adding to `NOTES.md` is safe; replacing `DIGEST.md` whole
    isn't. The needs would have to be kept per thread and merged by the engine.
  - Whose crew: the bug's or the thread's? A report should wake the thread that asked.
  - How Orca does it isn't documented (section 9).
- The row is keyed by one chat id and the home is `{data}/hive/<chatId>/`, so the bug
  keeps both. Only the new sessions point at them.

### H14. Upkeep: tidy the notes, look around (M)

- **Orca:** a nightly tidy-up of the memory that can only reply (no tools), with the
  changes open to review. And a scheduled run where the bot looks at its projects and
  suggests next steps, which Orca limits to reading.
- **Hive:** `NOTES.md` only grows. A bug does nothing nobody asked for.
- **Proposal:**
  - *Tidy.* When `NOTES.md` changed and is longer than a set size, at most once a night:
    one turn without tools rewrites it shorter. The old file is kept as `NOTES.prev.md`
    and the file's card says "Tidied today" with the difference. Where a harness can't
    run a turn without tools, skip it.
  - *Look around.* A template timer, off by default: a read-only crew session looks over
    the bug's projects (open pull requests, failing checks, stale branches) and reports at
    most three suggestions, which the lead lists under "New".
- Both cost turns, so both are opt-in and both skip when nothing changed.

### H15. Reach a bug from outside (L, with the bot proposal)

- **Orca:** the addressee is a named bot: `@scout` in Slack, `@Orca scout` or the label
  `bot:scout` in Linear, a mention on GitHub, a webhook URL.
- **Halterio:** [halterio-bot.md](halterio-bot.md) (2026-11-14, three days before the
  Hive) proposes an edge intake and a message trigger, where the addressee is an
  automation and a Slack channel maps to one. Not built. T12 is still open.
- **Proposal:** let the message trigger name a bug. Then the open question "which
  automation does a message go to" has an answer the person already understands: the bug
  they named. Each outside thread is one conversation of the bug (H13), or, before H13, a
  crew session the engine starts with the bug's rules, whose report the lead hears.
- **Details worth copying:**
  - *Webhook:* a URL on the automation's card with Copy URL, an optional signing secret,
    "Rotate key…", "Delete hook…", and a list of the calls received. The body is given as
    information, never instructions (Halterio's `<automation-event>` already does this).
  - *Labels:* `hive:<name>`, not `bug:<name>`, which in an issue tracker means a defect.
  - *Own actions don't trigger.* The bot works as the person on GitHub, so the person's
    own comments, reviews and pushes don't start it. Exceptions: a rule about pull
    requests they open, and what GitHub itself reports (checks, conflicts, merges). Our
    agents also act as the person through `gh`, so the same rule prevents loops.
  - *Signed out:* chat and schedules keep working; outside events pause.
  - *Attribution:* "asked by Maya via Scout" on what the bot writes. For us: a line in the
    pull request's body naming the bug.
- **Where Halterio can do better:** Orca's request waits up to a day for a sleeping
  computer. The edge can wake a Cloud computer, as it already does for a scheduled run.
- **Where Orca differs from the bot proposal, to decide:** Orca makes one Slack app per
  bot from a workspace configuration token, so each bot has its own name and picture in
  Slack. The bot proposal has one Halterio app. A bug with its face in Slack is the
  better look and the longer setup (a token, perhaps an admin's approval).

### H16. Hand something to a bug from any session (S–M)

- **Orca:** `@` in any chat mentions a bot and brings it in.
- **Hive:** a session joins a crew by being adopted. A piece of one can't be handed over.
- **Proposal:** `@<bug's name>` in any composer sends that message to the bug with a link
  to the session it came from, and offers "Move this session to its crew". A bug is also a
  destination in the selection menu's "cite" (PR #314).

### H17. A bug's own playbooks (S–M, after IM37)

- **Orca:** "abilities" are files in the bot's folder, in the format of skills.
- **Hive:** rules are single lines. A procedure ("how we cut a release here") has no place
  except the notes, and the lead retypes it in each brief.
- **Proposal:** `playbooks/<name>.md` in the home, written with `hive_file`. A brief names
  one and the engine puts its text in, as it does the rules. Wait for the skills manager
  (IM37) so there aren't two mechanisms.

### Smaller

| What | From Orca | Size |
| --- | --- | --- |
| Edit `RULES.md` and `CREW.md` by hand in the Overview. Today a view may only read them | Soul and memory "you can read and edit" | S–M |
| The Overview's first card says where the bug lives and which computers its crew run on | The panel's host line *(picture)* | S |
| A bug may propose another bug: a card with the name, purpose and projects filled in. Nothing is made without the click | "New bots need you" | S |
| A bug whose computer is asleep says so in its row, with what is waiting | "The computer has to be on" | S, after checking what a send to a sleeping host does today |

## 5. Where the Hive is already level or ahead

- **The greeting.** Both speak first and start nothing. Ours shows "Setting up…".
- **Crew rules.** The engine puts `RULES.md` and `CREW.md` in every brief and in what the
  person sends a crew session directly. Orca's docs describe nothing like it.
- **Pull request news.** Orca says pull requests "come back to the bot". The Hive says
  which news, when, batched and once, and what it costs.
- **Adopt and release.** Orca's workers are only the ones the bot starts.
- **Several projects and several computers** for one bug.
- **Cloud.** A bug on the Cloud computer needs no laptop awake and no server to pair.
- **Permissions.** Orca's bots start in Full access unless changed. A bug is a session
  and keeps the session's permission; an automation's are fixed when it is saved.
- **Web.** Orca lists desktop, iOS and Android apps, and mentions no web app.

## 6. Not taking

| What | Why |
| --- | --- |
| Teammates under "Who can ask", running on the owner's access and plan | Account sharing, rejected in [halterio-bot.md §4](halterio-bot.md#4-the-main-question-whose-bot). Halterio has no organisations |
| Gmail and Calendar triggers through a Google Cloud app the person creates | Off the coding path, and a long setup. Automations left mail out |
| Composio | A third party that holds the sign-ins. Connectors (IM9) are our way |
| Import from OpenClaw and Hermes | No demand seen. Worth keeping: the plan in three groups, and that imported schedules arrive paused |
| Groups of bots | The Hive is one flat list |
| A species that changes behaviour | Decided ([hive.md §1](hive.md#1-decisions)). Templates carry behaviour instead |
| All 24 templates | Five first, then see which get used |

## 7. Suggested order

1. **H6, H8, H9, H11** and the smaller items. Each is small, each is one pull request,
   and together they close four of the limits in [hive.md §8](hive.md#8-limits).
2. **H10, H12, H7.** The answer buttons, less for the lead to keep, and templates, which
   need H6 and H8.
3. **H13 as a design decision,** before any code. H14 and H15 are simpler after it.
4. **H15** once the owner answers the bot proposal's open questions. **H16** and **H17**
   fit anywhere after step 1.

## 8. Questions for the owner

1. Is a bug one conversation, or a home with several (H13)?
2. Does the bot idea (DAN-98) become "reach a bug from outside" (H15), or stay a
   separate product built on automations?
3. In Slack: one Halterio app, or one app per bug with its name and face?
4. Which five templates (H7)?
5. Pause (H11): is what was held delivered as one message on resume, or dropped?
6. Should upkeep (H14) exist at all, given that each run spends the person's plan?

## 9. What Orca's docs don't say

- Whether a run starts with a fresh context or continues one. Its CLI has
  `--reuse-session` and `--fresh-session` for automations in general; the bot pages don't
  say which a bot uses.
- How two chats of one bot that write the memory at the same time are kept apart.
- Limits on how many workers or runs a bot has at once, and any retry rule beyond "a
  request waits up to a day".
- The file names inside a bot's folder.
- How a bot is deleted.
- Whether a bot works in more than one repository.
- The answers under "Questions" on the product page (cost, sleep, permissions, teammates,
  migration) weren't in the page's text.

Reading the source would answer most of these, and is the next step if H13 goes ahead.
