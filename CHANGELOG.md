# Changelog

## Unreleased

- **Hand off a session to another computer.** Going to bed and want to turn your PC off? Right-click a session and pick Hand off to another computer…: it goes on there with its conversation, its branch and its uncommitted changes, and if the agent was working, it keeps working. If the project isn’t on that computer yet, Halterio clones it. It stays the same session in your list, which now says where it runs (“Running on Studio”), so you can keep following it from any of your devices. The files on your PC stay as they are. Files git ignores, such as `.env`, don’t go along, and both computers need this version. On the desktop, and not for Cloud computers yet.

- **Continue a session on another computer.** Pick “Continue on another computer…” in a session’s menu or the command palette, then one of your computers, one you paired, or a Cloud computer. A new session opens there with the conversation, on exactly the same commit, in a new branch and worktree, and waits for your next message. If the project isn’t there yet, Halterio clones it. The first session stays as it is, and each one links to the other. The work has to be committed and pushed: if it isn’t, Halterio says so and can ask the agent to do it. Attached files and files Git ignores, such as `.env`, stay where they are. Both computers need this version. You start it from the desktop; the web app and the phones show the links between the two sessions.

- **Copying a project needs an origin on a Git server.** A project whose origin is a folder, a mounted share or an address only its own computer can use is no longer copied to another computer, and the dialog says so before it starts. Another device can’t ask a computer to clone from such an address either. Cloning a folder on your own computer works as before. Both computers need this version.

- **Report a problem from the app.** Open the account menu, Settings → About or the command palette, write what happened, and choose where it goes: a public issue on GitHub, or a private email to Halterio. It opens filled in with your version and system in your browser or email app, and nothing is sent until you send it there. No sessions or files are included. With the email you can turn on Add logs: Halterio puts its recent logs in one file for you to attach, with tokens, email addresses and your home folder taken out. Desktop only for now.

- **Computer Use on Windows works in the background like on a Mac.** Agents can now right-click and pick from the menu, drag, draw, double-click, select several items with Ctrl or Shift, use any of an app’s shortcuts and type into web pages, all in a window behind yours, even one that is fully covered, while your pointer and keyboard stay with you. The agent decides which way fits each step and takes your pointer only when an app leaves no other. Apps it opens go below the window you’re in, minimized windows open again behind your others, and if you’re busy in the same app it waits for a pause. Dragging files from one place to another still needs your pointer, and so do the custom-drawn parts of some apps, such as those built with WPF.

- **A hidden desktop for your agents (experimental, Windows).** Turn on Hidden desktop in Settings → Computer Use, and the apps an agent opens start on a desktop of their own that you don’t see, so nothing appears over your work. You can watch in the side pane. Apps you already have open are used where they are, and Store apps still open on your desktop. Turning it off closes everything on it, without saving.

- **Agents can ask with a dialog.** When a question is easier to answer by looking, your agent puts together a dialog: what you need to know, pictures of the options, choices, fields, or something to approve. It never pops up: the session says it needs you, and you open it when you like. Close it and what you filled in stays, and your answer is the agent’s next message. On the desktop for now.

- **New bug starts from the job.** Say what the bug should take care of, or pick one of nine templates: each shows its rules and an example of what it would tell you before you create anything. “Save as template…” keeps one of your own bugs as a template on all your devices, without the rules you untick. A bug made from a template offers its first jobs as buttons, and its face can wear any of nine colors.

- **Outcomes: a number your bug works on.** A bug can propose one number and the command that measures it, such as flaky failures a week. Nothing runs until you approve that exact command; after that the computer the bug lives on measures it, not the bug. Set a target and how many turns a week it may use, and it works toward it a step a day. When the week’s turns are used it stops and asks you. Your own messages always go through.

- **“Needs you” is quicker to answer.** The bug marks the answer it suggests, a line about a pull request opens it, and “Later” puts a line off or lets it go. An answer goes to the conversation that asked.

- **A page for the whole Hive.** Click “Hive” in the sidebar to see everything that waits on you, then every bug with its crew and its outcome.

- **Bugs can ask each other.** A bug asks another one a question and gets the answer when it’s done. The question says that another bug asked, not you.

- **A message that fails to send no longer replaces your draft.** Its text comes back together with what you’ve written since.

- **A suggestion for your next message.** After a reply, the empty composer shows what you might want to say next. Tab or → puts it in the composer, where you can change it or send it; type to ignore it, or press Escape to put it away. It works with Claude Code, from the second reply on, and with Codex. Each suggestion is a small extra request on your plan, and Settings → General → Suggest the next prompt turns it off. Desktop only for now.

- **Talk to your agent by holding the microphone.** On the phones, hold the microphone, speak and let go: your message is sent. Slide up to keep recording hands-free, or left to cancel. A tap records hands-free too, with Stop to put the words in your draft and Send to send them right away. It listens from the moment you touch it, so the first word isn’t lost, and the composer shows your voice while you speak. A hands-free recording goes on when you leave the app. As before, This phone turns speech into text on the phone, and nothing leaves it.

- **Persistent is a reasoning level in the model picker.** For GPT-6.3-Astra it’s now the last choice under Reasoning, after Ultra, and no longer a separate switch, because Codex runs at Persistent instead of the level you picked. The button in the composer says Persistent too. Pick any other level to leave it. Desktop, web app and phones.

- **New Cloud computers really start signed in.** A new Cloud computer at Boat now gets the Claude, ChatGPT and GitHub sign-ins you have there. Until now it came up without them and asked you to sign in again. A computer you already have can’t get them later: sign in on it once, or add a new one.

- **Open the page your agent runs on another computer.** Click a localhost link in a session on a Cloud computer or any computer you paired, in the reply or in the terminal, and the page opens. On Windows it opens in Halterio’s browser at its own address, on any port: in that session localhost is the other computer, so signing in to the page, its API on another port and live reload work as they do there. Type a port such as 3000 to open any other server. On the desktop it opens in Halterio’s browser or yours, over the pairing you already have, with no other sign-in. That needs this version on both computers; until then, and in the web app, it opens in the Cloud browser. The Cloud browser also has a field now: paste a link there and the computer opens it.

- **Halterio takes less disk space.** It kept a second, much longer record of every turn an agent ever ran, and nothing read it again. It now keeps only each session’s last turn, and less of that after a quiet week. Your messages and the agents’ work in a session stay as they are. This happens by itself, a few minutes after the update. Logs stay smaller too.

- **Settings → Storage counts the agents Halterio installed.** They were missing from the list, and can be the largest thing on it. Clean up now also removes their old versions and leftover install files.

- **Quieter while nothing changes.** Halterio kept asking Git about projects and sessions in folders that aren’t repositories, several times a second on some computers. It now asks once, and again when the folder becomes one. And while a build writes files Git ignores, or nothing happens at all, it checks whether a repository changed before it computes the whole diff again.

- **Less writing to disk while agents work.** Every few seconds, each working session made Halterio save its whole list of sessions again just to note that it was still working. That now waits for the next real change, or five minutes. Other devices still see right away that a session is working.

- **“Sign in to Claude” only when you need to.** Settings → Cloud asked for it on every running Cloud computer, even one where Claude was already signed in. Now that computer shows “Agent sign-ins” instead. And on Windows, where “Connect Claude plan” could never work, the composer now says to sign in on the Cloud computer and takes you there.

- **Work you did in Local no longer drops out of sight after you sign in.** The synced workspace now says in the sidebar when Local has sessions or projects it doesn’t, even if you imported before. “Import…” lets you pick sessions and says what comes along and what stays: Hive bugs come with their crew, automations and goals stay. “Open Local” takes you back without signing out or uploading anything, and Halterio stays there until you open the synced workspace. Before the first switch, the account menu says what the next start opens, and you can choose “Stay in Local”.

- **A copy of your Halterio folder doesn’t start your agents.** Copy the data folder or move it, and Halterio opens without picking up cut-off turns, scheduled messages, goals or automations. It says why, and “This is my Halterio now” starts them. For a copy you made before this version, open it with `halterio --no-resume`.

- **Start Halterio without resuming anything.** Use Settings → General → Restart without resuming, or `--no-resume` on the command line. Sessions that were cut off show as interrupted, and everything else waits until you start it. When Halterio does pick sessions back up, the sidebar now says which.

- **Back no longer closes the Android app.** Going back from a computer, a setting or a session while its screen was still sliding could close Halterio. Quick taps back and forth, another tab while a screen slides and unfolding the phone are safe now too.

- **The Android app no longer closes by itself after it opens.** It could happen when your computers sent their sessions just as the list was being drawn.

- **A phone that can’t pair says why.** When a computer’s account lock refuses a phone, the phone now says that the lock hasn’t approved it yet and where to do that, instead of that the computer rejected the pairing. That needs this version on both.

- **“Restart Halterio to finish sync” is in Settings.** A computer you signed in on but didn’t restart yet isn’t connected to your account, so no request to approve a device ever showed there. Settings → Remote access now says so, with a button to restart. A device that waits for approval also stops sending you to a computer that isn’t connected, or tells you to open or restart Halterio there first. Desktop, iPhone and Android.

- **Halterio uses much less of your computer while you work in another app.** A window you aren’t working in kept drawing its indicators at full speed, even behind other windows on Windows. They now move a few times a second there, new text and status still show up, and everything runs at full speed again as soon as you come back. “Pause animations in background” still keeps them completely still.

- **Fewer agents start by themselves.** Halterio started every agent to ask for its models whenever the app opened or came to the front. It now reuses each list for half an hour, asks two agents at a time at most, and doesn’t keep asking an agent you aren’t signed in to. After you sign in, switch accounts or install an update, the list is new at once. Retry in the model picker always asks again.

- **Searching your home folder reads the disk far less.** While a session or project used your home folder, Halterio went through all of it every minute. It now waits at least ten minutes, and up to an hour when nothing changes. Files you just created still turn up: it checks the folders near the top every minute, and looks again when a search finds nothing.

## 0.14.0

- **Signing in is enough.** Sign in on a new computer, phone or browser and your other computers are there, with no approval on another device. Until now a new account turned on account lock by itself, so every new device had to be approved first. Your computers still tell you when a device joins, and Settings → Remote access lists it for a week with Remove. If you already have account lock on, turn it off there, or on the phone and in the web app under Settings → Account. If you’d like to approve each new device, leave it on or turn it on in the same place: without it, someone who gets into your sign-in can reach your computers.

- **Turning account lock off reaches every computer, and a phone can turn it on again.** A computer that was off when you turned the lock off, and can no longer check who did it because that device has signed out since, kept the lock with no way out. It now says so in Settings → Remote access, and if it was you, you can reset it there. A phone you signed in on after the lock was turned off couldn’t turn it on again; now it can.

- **Signing out really ends the sign-in.** Sign out, or remove a device in Settings, and its sign-in ends everywhere: at the sign-in service, in every open connection, and for any copy of it, within about a minute. Before, a copied session could go on until it ran out by itself. Desktop, web app and phones.

- **Old apps no longer connect without encryption.** Your devices talk to each other end to end encrypted since 0.9.0, but a computer still accepted the older way for apps that hadn’t updated. That is now off, so a Halterio from before 0.9.0 says it needs an update. If you still need one, turn on Allow older Halterio apps on that computer, in Settings → Remote access.

- **Safer sign-in.** Every sign-in, in the desktop app, the web app and for Linear, now proves that the app that started it is the one that finishes it, so a sign-in code someone catches on its way is worth nothing. From this release on, signing in anew needs this version; if you’re already signed in, nothing changes.

- **A project’s own agent settings ask first.** A repository can bring hooks, MCP servers or plugins that start programs on your computer together with the agent. Halterio now shows you what they would run and asks before the first session in such a project, on the desktop, the web app and the phones, and asks again when they change. With Claude Code and Codex you can also run without them. The projects you already have keep working as before.

- **Cloud computers reach only the repositories you use on them.** A Cloud computer now gets GitHub access to the repositories you cloned or started a session in from one of your apps, and nothing on it can ask for another. Until the end of February 2027, while older apps are around, it can still name up to 20 new ones a day by itself.

- **Customizations that replace parts of Halterio ask first.** One that draws its own sidebar rows or title in place of Halterio’s, or hides a part, now waits for you in Settings → Customizations, once. That includes the ones you already have. Links in a customization or a visual show where they go when you point at them.

- **Your data stays yours on a shared Windows computer.** If Halterio’s data folder lets other users in, for example because you moved it out of your profile, Halterio now closes it to everyone but you and the computer’s administrators. On Windows and Linux, previews of dev servers on your other computers open only for your own programs.

- **Installing never picks an old version.** The Linux installer and new Cloud computers refuse a Halterio release that is older than the current ones or than the one you have, and the parts of Grok and Cursor that Halterio downloads are checked file by file.

- **Every model shows its own name, and GPT-6.3-Astra its Persistent mode.** When your Claude account’s default is a model newer than Halterio’s own list, such as Opus 5.6, the model picker called it “Default (recommended)”. Now it reads Opus 5.6. For Codex models that can keep working on long tasks, the picker has a Persistent switch; while it’s on, it takes the place of the effort you picked. Desktop, web app and phones.

- **Your computers show up on a busy network.** On a network with many Halterio computers, the ones you paired are always found, even when the list is full.

- **Signing out works while another program uses Halterio’s port.** With an older Halterio still running, or anything else on that port, signing out waited ten seconds and then failed with “the daemon did not finish stopping”. Now it signs you out right away.

- **Delete your account in one place.** halterio.com/delete-account shows what goes and what stays before anything happens, and lets you decide for each of your Cloud machines. Sessions on your computers stay where they are. You get there from Settings → Remote access on the desktop, Settings → Account in the web app, and the account page on the phones.

- **The first start on a Mac can still take a moment.** When Halterio isn’t running in the background yet, opening it waits for your shell’s start files, such as `.zshrc`. If those are slow, that adds a second or more, the same as in 0.13.0. While Halterio runs in the background, it opens in about a third of a second.

## 0.13.0

- **Halterio is free.** There are no plans, no hours to buy and nothing to pay Halterio for: the app, the web app, the phone apps, sync and remote control are free, and so is Cloud on Halterio’s side. The Billing page is gone from Settings, and so are the plans from the website, the web app and the phones. Your agents still use your own Claude or ChatGPT plan or your own API key.

- **Cloud runs in your own cloud provider account.** Settings → Cloud starts with Cloud provider: sign in at the provider or paste an API key, and Halterio makes your Cloud computers and sandboxes in your account there and stops them when they’re idle. The provider bills you for them, and its billing page is one click away. You can connect several and choose which one makes new Cloud computers and which one makes sandboxes. Boat is the first, with Fly.io Sprites, Freestyle, Railway and Daytona to follow once each has been tried with a real account.

- **New Cloud computers start signed in.** If you’re signed in to Claude or ChatGPT at Boat, a new Cloud computer starts with those sign-ins for Claude Code and Codex, and with the GitHub access and secrets you keep there, so you don’t set up each one by hand. Boat’s own settings decide what is passed on, and sandboxes never get any of it. To start computers with nothing from your Boat account, turn off Start Cloud computers with my Boat sign-ins under How agents use Cloud, in Settings → Cloud or on the web app’s Computers page.

- **Your existing Cloud computer needs a provider.** A Cloud computer or sandbox you already have keeps working for now, but Halterio makes no new ones on its own account. Connect a provider in Settings → Cloud, add a Cloud computer there, check that your agents are signed in on it, and push or copy anything you need before you delete the old one.

- **No limits on Cloud, and a warning instead.** Halterio sets no limit on how many Cloud computers and sandboxes you have or run: it’s your account, and only your provider’s own limits count. When 8 or more machines run at once, Halterio says so, because your provider bills you for each one; it never stops them for that. How agents use Cloud, in Settings → Cloud and on the web app’s Computers page, is where you decide: agents start as many machines as they need, or at most a number you choose. There you also set when the warning comes, how long an idle machine keeps running before it stops, and when a stopped sandbox is deleted, or never.

- **A Cloud computer waits for its agents.** An agent that finished its turn but still had a command or a subagent running in the background, or was watching a pull request, lost it when the computer stopped for being idle. Now that work keeps the computer awake, for up to 8 hours after it was last used, and then it stops as usual.

- **Any Linux machine works too.** If you’d rather use a server you already have, Settings → Cloud has Your own server: install Halterio on it with one command, pair it, and it’s a computer like any other, with no cloud provider involved.

- **Switching a session to Read only takes effect at once.** With Codex, a session you switched to Read only kept running with the access it had until its agent restarted, so it could still change files. Now the next message always runs at the level you picked, in both directions, and the conversation goes on where it was. The same goes for agents that can’t hold a session to Read only: Halterio says so on the next message instead of running it as before.

- **A session that can’t be held to Read only offers a way on.** Only Claude Code and Codex can hold a session to Read only or Can edit, and not on Windows. Anywhere else such a session used to stop with a “harness protocol error” that sometimes suggested the agent you were already using. Now the message says why, names only agents that can hold the level on that computer, and has a Run with Full access button that runs the same message again. If you’d rather not be asked, choose Use Full access under Settings → General → Side chats → When an agent can’t hold Read only; the session then says that its access changed. Desktop app.

- **Automations and side chats no longer get stuck where Read only can’t be enforced.** On Windows, or with an agent that can’t be held to an access level, an automation used to fail at every run and suggest agents that couldn’t help. Now its page says so right away and offers Run with Full access, for that automation only; until you choose, it shows Needs you instead of failing. If you choose Use Full access in Settings → General (When an agent can’t hold Read only), that also covers the scheduled automations you wrote yourself, but never one that pull requests, issues, webhooks or other outside text can start. A side chat that an agent starts at Read only runs when the agent’s own session already has Full access, with a notice in the chat and the instruction to only read; otherwise you decide on its card.

- **A bug in the Hive never settles.** A bug is a teammate that keeps its memory, so it no longer settles when it sits idle for a few days or when a pull request it opened merges, and Settle is gone from its menus on the desktop and the phones. A bug that was settled before comes back to the Hive by itself. Its conversations and its crew still settle as before; to settle the bug itself, take it out of the Hive first.

- **A bug remembers between sittings.** Each bug now keeps a journal, with one entry for every turn: the bug writes what happened and what’s next, and Halterio writes a plain entry when it doesn’t. Come back after an hour or more and the bug starts a fresh session from its notes and its newest journal entries instead of rereading the whole old conversation, so it picks up where it left off without the cost of a huge context. The journal is in the bug’s Overview with its other files.

- **oh-my-pi is an agent.** Halterio runs oh-my-pi (`omp`, the Pi fork) next to the other agents, with the models your omp providers unlock, its thinking levels, your skills from `.omp/skills` and `~/.omp/agent/skills`, and messages sent while it works reaching it mid-turn. Install it from Settings → Providers. omp keeps its logins in its own store: until a provider is connected, the model picker and a failed run say it isn’t signed in, and their Sign in runs `omp login` in the session’s terminal. Desktop and web app.

- **Agents can show you images in the chat.** An agent can now put pictures in its reply with Halterio’s `show_image` tool: a screenshot of the screen it changed, a before and after, a chart it rendered to a file. They appear at that point of the reply, in order, and open larger when you click them, like the images Codex generates. PNG, JPEG, GIF and WebP, up to 8 at a time. Desktop and web app.

- **Dictate with one click.** Settings → Voice has a new switch, Click to start and stop. With it on, one click on the microphone (or one press of the dictation shortcut) starts dictation and the next one transcribes, so you don’t have to hold it while you speak. Hold to talk stays the default.

- **Debug and Goal no longer show through the voice track.** While you dictate, the Debug and Goal buttons next to Attach fade out under the waveform like the model picker, instead of showing through it.

- **Pull, commit and push from the session card.** Under the branch, the session card now shows the next thing to do with the checkout: Commit & push when there are changes, Pull when the remote has newer commits, Push when you have commits to send, and nothing when it’s up to date. The arrow next to it lists Pull, Commit, Push and Create PR, and says why one is off. Pull only fast-forwards, so it never makes a merge commit or a conflict, and it waits while an agent works in the folder. Halterio still never pushes your default branch, so there it offers Commit. It works before the first message and for sessions on your other computers too. Desktop app.

- **The Handoff card takes one line.** When you switch agents or fork a session, the card with the brief for the next agent now shows only the agents and the goal; click it to read the whole brief. Copy still copies all of it. Desktop and web app.

- **The web app remembers your browser when you’re signed out.** When a session ran out, the browser lost its place in your account, so with account lock on you had to approve it again after signing in. Now it stays the same device, already approved, and only Sign out removes it. Buttons and rows in the web app also show the hand cursor now.

- **Agents start dev servers where you can see them.** When an agent starts something that keeps running, like a dev server, `docker compose up` or a watcher, it now opens it in a terminal tab of its session instead of in the background. You can watch it, type into it and stop it; the agent reads its output and can wait until it’s ready instead of guessing. It keeps running after the agent’s turn and stops when you archive the session or remove its worktree. On Windows this replaces the terminal windows that used to pop up outside Halterio. Sessions held to Read only, and automations held to their sandbox, don’t get it.

- **Terminals open on Windows when Windows refuses the shell.** Windows can answer “Access is denied” for one shell, such as PowerShell 7 from the Microsoft Store, and Halterio’s terminals and Project Actions then failed with “Halterio doesn’t have permission”. Now the terminal opens in Windows PowerShell instead and says so on its first line, and a PowerShell 7 installed outside the Store is used first when you have both. If no shell starts, the message names the step and the program Windows refused, and the background service’s log has the details. An action that can’t run no longer hides the project’s other actions.

- **The model list is the one of the account you picked.** With several Codex or Claude Code accounts on a computer, Halterio always asked for the models with the computer’s own sign-in, so a session on another account showed the wrong ones, and switching accounts changed nothing. Now each account has its own list: it changes as soon as you pick another account for the session or switch in Settings → Accounts, also on a remote computer. If the new account doesn’t have the model you had picked, Halterio says so and uses that account’s default model, and your pick comes back with its account. Opening the picker also shows the fresh list right away instead of the next time.

- **Saving a long session writes only what’s new.** While an agent worked, Halterio wrote the whole session to disk again about every second, so a long one could write gigabytes in half an hour. Each save now adds only what changed since the last one, and the parts are joined together from time to time and when you quit. Sessions you already have carry on as they are. Desktop and phones.

## 0.12.0

- **GitHub Copilot is an agent.** Halterio runs GitHub's Copilot CLI (`copilot`) next to the other agents, with your skills from `.github/skills` and `~/.copilot/skills`, and messages sent while it works reaching it mid-turn. Copilot picks the model for each request (Auto), because its CLI doesn't offer other apps a model choice yet. Install it from Settings → Providers, then sign in there with GitHub's device code; Halterio shows who is signed in but never reads Copilot's token, so Copilot's premium-request usage stays in its own `/usage`. Desktop and web app.

## 0.11.1

- **Halterio opens faster.** The app now connects to its background service (and starts it when it isn’t running) as soon as it launches, instead of after its window framework is up, so the workspace is usually ready before the window opens and the first frame shows it, without the loading screen. The menu bar is set up once the first screen shows, because on macOS 26 the Edit menu makes the system load Writing Tools and hundreds of libraries behind it, which held up the session a launch opens; ⌘Q and the other menu shortcuts work a moment later. Measured on development builds on a busy Mac, 8 cold starts each: the opened session shows at 1.40 s instead of 1.51 s, and the app is ready at 0.41 s instead of 1.24 s.

- **The performance check spots a busy Mac.** The release benchmark records how busy the Mac is before each launch. A cold start over budget while other work kept the Mac under half idle now reads BUSY with the busiest apps named, instead of a regression; 0.11.0’s 2.09 s was that kind (an A/B on the same Mac gave 1.36 s for 0.11.0 against 1.41 s for 0.10.0).

## 0.11.0

**Performance budget** ([budgets](docs/performance-budget.md)), measured on the 0.11.0
release build on an M1 Pro, without the 8-hour soak: idle memory 205 MiB (budget 250),
idle CPU in the background 0.57% of a core (budget 1%) and reply streaming 4.94 ms of
main-thread time per frame (budget 7.1). **Two are over budget.** Cold start to the chat
painted was 2.09 s (median of 8, budget 1.5 s), but the runs spread from 0.75 to 6.66 s
with a load average near 60 on the Mac (simulators and an emulator running), so it is
taken again on a quiet machine before anything is changed. Sidebar hover with 300
sessions was 41.8 ms of main-thread time per frame against 40 ms, unchanged since 0.6.0.
The soak was skipped.

- **Agents get their own sandboxes to build and test on.** On Halterio Cloud, an agent that needs to run something heavy (a build, a test suite, a dev server) now runs it in a sandbox: a separate, short-lived Cloud machine for that session, so agents working side by side don’t slow each other down or fight over ports. The agent keeps editing where it is; Halterio copies its work over, runs the command and brings back what changed. An agent can run several sandboxes at once to split slow work, such as test shards or builds for several targets. A sandbox is made the first time it’s needed, sized to the job up to your plan’s largest machine, stopped when idle and deleted with its session, and it holds no sign-ins or keys. Base runs 4 at once, Pro 8 and Max 16, with up to 2, 4 or 8 for one session, on the same hours as your Cloud computer. When all of yours are up and an agent needs another, one that’s sitting idle goes to sleep to make room; its files stay, and it wakes on its session’s next run. Agents on your own computer can use sandboxes too: Settings → Cloud → Sandboxes.

- **Every plan includes one Cloud computer.** A bigger plan now buys more hours, a bigger computer and more sandboxes, instead of a second Cloud computer. If you already have two, you keep them, but you can’t add another.

- **See and control what runs in the cloud.** A session with a sandbox shows it above the composer, with what it’s running and Stop. The new Sandbox pane has its runs with live output, public links to its dev servers, the hours it used, and Stop sandbox and Delete. Sandbox runs show in the transcript as command cards with their result. The new Cloud page (Computers in the web app and on phones) lists each Cloud computer, the agents on it and each agent’s sandbox, with Stop agent, Stop sandbox and Delete. On the desktop, the web app, iPhone, iPad and Android.

- **Changes from a sandbox are checked before they land.** What a run changed comes back to the session’s folder only if the folder didn’t change meanwhile; otherwise it’s held for you to apply or drop. Changes that add links out of the folder, touch files you ignore or don’t match what the run reported are held and can only be dropped, and a Read only session’s runs bring nothing back.

- **A calmer Changes pane.** Unchanged lines lose their dot, so the + and − stand out, and when a line was edited the words that changed are tinted. File headers lead with the file’s name (a long path loses its start, not the name), say New, Deleted or Renamed, and leave out zero counts. Commit is a labelled button. The web app, iPhone, iPad and Android read a diff the same way, and in the web app J and K step between files.

- **Watch a Cloud computer’s screen in its own window.** Cloud desktop and Cloud browser have a new button that plays the stream in a Halterio window of its own; closing it brings the stream back to the pane. “Open in your browser” now opens a Halterio address (app.halterio.com/computers/…) that survives a reload, can be bookmarked and brings you back to it after you sign in.

- **Antigravity runs Google’s Antigravity CLI.** Halterio now runs Antigravity through Google’s `agy` command line tool, which offers every model on your account, not just Gemini. Your own `agy` 1.5.1 or later is used if you have it; otherwise Halterio installs the CLI itself and removes the old Antigravity server on its next update.

- **No more join prompt for your own Cloud computer.** With account lock on, a new Cloud computer showed “wants to join your account” for a moment even though your computer was already approving it. It now waits a minute before asking, and your computer approves its Cloud computers again whenever the lock asks every device anew.

## 0.10.0

- **Open sessions in tabs.** Middle-click a session in the sidebar, or choose “Open in new tab” in its menu, to keep it open in a tab beside the one you’re in. ⌘T, ⌘N and the titlebar + open a new tab for a new session, ⌘W closes the tab (the session keeps running), and ⌘⇧] / ⌘⇧[ move between tabs. Tabs come back after a restart. With one tab the titlebar looks as before.

- **A sidebar organized by project.** Choose ⋯ → Sidebar → Projects to see every project you added, each with its sessions that aren’t settled, including projects with no sessions yet. Drag a project to change the order, hover it for a new session or its menu, and use the menu’s “Settled sessions” to see the ones it leaves out. Each project’s sessions hang off it on tree lines. ⋯ → Sidebar → Sessions brings back the sidebar you know.

- **Updates are signed.** Halterio installs an update only when Halterio’s offline release key signed it, never an older version than the one you run, and on a Mac only when the new app carries Halterio’s Developer ID. The download page lists each file’s checksum, so you can check a download yourself, Windows included.

- **Restart Halterio once after this update.** The background service keeps its connection key in a new, private place, so a 0.9.2 app or `halterio` command that is still running can’t reach the updated service until you restart it.

- **Customizations ask for approval once more.** An approval now covers a customization’s code too, so each one you approved asks again after the update, and again whenever its code changes.

- **Read only and Can edit hold.** On Claude Code and Codex these runs can’t read Halterio’s data folder or your SSH keys and sign-ins, can’t push, and stay held when they start or message other sessions. Codex runs in these modes have no network, so installs, `gh` and web fetches fail inside them. Read only is offered only on Claude Code and Codex, and “Ask before edits”, which never asked, is gone: sessions that used it run as Accept edits.

- **Automations read pull requests through Halterio.** Automations that review or fix a pull request now read it, and post their one review, through Halterio’s own tools, so they work in Read only and Can edit runs, which have no GitHub login. Commits made in those runs are unsigned; sign them when you take the branch over.

- **Phones and browsers stay on Direct Link.** Once a phone or the web app has reached a computer over Direct Link’s encrypted connection, it never falls back to the plain relay for that computer, and a failed connection shows as an error. Pairing links ask first and show the computer’s key, a notification’s Allow and Deny answer only their own request, and a session started from another device works in a project’s folder or its own new folder.

- **Account lock is harder to take over.** Only your oldest device can turn the lock on, and your computers, phones and browsers hold back a lock turned on by a device they didn’t know until you accept it. Removing a device is final. Settings → Remote access → “Reset account lock on this computer” forgets a lock you don’t recognize, and your computers say when a device joins, asks to join or is removed. “Not now” counts per device, but on phones and the web it sticks only once they run this release.

- **Install and sign in to agents from anywhere.** Installs in Settings → Providers keep going when you leave the page, and several can run at once, each with its own Cancel. An agent that isn’t signed in gets a Sign in button on its Providers row, in the model picker (instead of “Couldn’t load models”) and on its run errors, not only Claude Code.

- **Snappier and easier to use.** Hovering the sidebar repaints only what changed, the background service does far less while idle, and the web app loads faster. Esc closes the session, project and account menus and delete dialogs, error messages stay until you close them, faint text is easier to read, and a truncated sidebar label shows its full text on hover. Removing a project moves its sessions to Recently deleted, with Undo.

- **The web app works on tablets.** On an iPad or Android tablet, portrait or landscape, app.halterio.com fits the screen without scrolling sideways, the side pane slides over the conversation when there’s no room beside it, and every button is big enough to tap. Controls that used to show only on hover, like a session’s ⋯ and a message’s Copy, show on touch screens too.

- **Links can’t add folders behind your back.** A `halterio://` link or Finder’s Open With now asks before adding a folder as a project, and folders on network drives are refused. “Open with default app” in a transcript asks before it runs a program or script, and Halterio’s data folder can be read only by your own user account.

## 0.9.2

- **See at the notch when agents are working.** On a Mac, a small black pill grows out of the right side of the notch while a session on this computer works or waits on you: periwinkle wings while agents work, amber when a session needs you. Click it to open that session. It folds away a moment after the last agent stops and costs nothing while idle. On a screen without a notch it sits in the middle of the menu bar. The menu bar icon’s menu now starts with a line like “2 sessions working · 1 needs you”. Turn it off in Settings → Notifications → Menu bar.

- **Compact & send shows your message as queued.** When a long-idle session is compacted before your message goes out, the message now leaves the composer and waits in a queued row above it, so you can see it was taken. The composer is free for your next draft meanwhile. Cancel, or a compaction that didn’t make the context smaller, puts the message back in the composer with its attachments.

- **Approving a new device is clearer.** The request shows the device’s icon, name and kind, and its code large, in groups of four, with “Approve it only if Studio shows this code.” A device waiting to join uses the same card and says where to approve it. On phones, Settings opens with a Halterio badge (your plan, name, devices and account lock) that leads to a new Account screen. The web app gets the same Account section as the first item in Settings.

- **Message search finds replies to short turns.** A turn that started and finished between two of search’s checks, as can happen right after Halterio starts, was never indexed.

- **A new look for the macOS installer.** The disk image window shows a line of Hive bugs walking into Applications.

## 0.9.1

- **Account lock is easier to get through.** A device waiting for an approval now says which of your devices can approve it (“Open Halterio on MacBook Pro or Pixel 9”), and when none can, it says to use your recovery code. An approval takes effect right away: the approved device connects to your computers without reloading the web app or restarting Halterio, and both sides say when it’s done. In the web app, Later folds the waiting card into a small pill instead of hiding it until a reload, and Settings → Remote access puts Account lock first while it needs you.

- **Recovery codes paste from anywhere.** A recovery code copied on Windows, or from a note that changed its dashes or spaces, was refused as not a recovery code. Any spaces, line breaks and dashes in it are now ignored.

- **Agents on Windows start programs without a console window.** An agent that started a dev server or an app with `Start-Process` opened a new terminal window each time. Agents on Windows are now told to start them in the background with their output in a log.

- **Panel toggles look right at 125 % and 150 %.** The sidebar and terminal toggles had thin dark seams at fractional display scales and never looked fully filled when open.

## 0.9.0

- **Update your computers from anywhere.** When a new Halterio is out, the web app’s computers page shows which of your computers run an older one and updates them: it downloads and installs the new version there and restarts Halterio, even with nobody at that computer. If Halterio is open there, it installs and reopens itself, as Restart to update does; if only the background service runs, the service installs the new app itself (on a Mac it then opens Halterio, which starts the new service). If sessions are running, you’re asked first, since the restart stops them. Settings → Devices → Updates on another computer can now update desktop computers too, not just servers. Updating a computer now needs the “drive” permission there, not “admin”.

- **Your account introduces your devices.** Signed-in computers, phones and browsers publish their own keys to your Halterio account, and every computer with remote access trusts them without a QR code. A signed-in phone on the same network or tailnet as one of your computers connects to it directly. Settings → Remote access lists them all under Devices, account and QR-paired alike, and revoking one there revokes it everywhere.

- **Remote control is end-to-end encrypted, through the relay too.** Phones, the web app and your other computers now reach a computer over Direct Link’s encrypted connection even when they go through Halterio’s relay, so the relay carries only sealed messages. Cloud computers work the same way. The web app has a key of its own, kept in the browser, and its connections no longer carry your sign-in token.

- **Other devices reach less of a computer.** A paired phone or browser sees only the sessions of the computer it is connected to, not every computer on your account. A file outside a session’s folder opens remotely only when that session’s agent used it, and Halterio’s data folder, SSH keys, agent sign-ins and shell config files never do. In a browser, terminals, admin settings and Cloud stay off on each computer until you turn them on in that browser’s row in Settings → Remote access, and the web app says where when it’s refused.

- **Commands are signed.** Every message, answer and command a device sends to a session is signed by that device, and the computer running the session checks the signature before acting on it, so neither the relay nor a stolen sign-in can start a turn. “Allow older Halterio apps” in Settings → Remote access → Older apps, on for now, still accepts unsigned commands from apps that can’t sign yet.

- **Account lock.** Settings → Remote access → Account lock makes every new device wait until one you already use approves it. The request shows on your other computers and phones, with a notification on the phone, and the waiting device shows a code to compare. A recovery code, shown once, approves a device when none of yours is at hand. A new account turns the lock on with its first device; an existing one offers “Turn on account lock” once. Signing out of a device now removes it from your account everywhere.

- **Lock the phone app.** Settings → Security on the iPhone and Android apps can ask for Face ID, Touch ID, a fingerprint or the screen lock before Halterio opens, right away or after 1 or 15 minutes away. It is off until you turn it on.

- **Agents can watch for something without asking.** An agent can start a watcher on its own: it waits for a pull request event, a push or tag, or a time to check back, sends its session one message, and goes. It needs no approval, shows on the “Waiting on …” line above the composer, and expires after 7 days if nothing happens. Before, an agent that wanted one queued an automation for you to approve on the Automations page, and nothing in the session said so. One-time automations also run again; they never fired before.

- **Servers say which session started them.** Each row in a session’s Servers list says what the server is (`node wrangler dev`, `python3 http.server`), which session started it and when, and the open session’s servers come first. The web app’s Servers list matches.

- **The idle-resume card is one line.** It reads “Idle 3 hours · 182k tokens”, with Send anyway and Compact & send beside it. The explanation moved to its tooltip, and “⋯” holds New session from a summary and Don’t ask again.

- **A bug’s lead starts fresh instead of compacting.** Once a lead’s context passes 100k tokens, its next turn starts a new session that rereads the bug’s home (its guide, notes, digest and reports) and the end of the conversation. It no longer compacts again and again, and the idle-resume card doesn’t show for bugs.

- **Goal works like Debug.** The composer’s goal button arms a Goal chip, and Enter then sets your words as the session’s goal instead of sending them. It works on a new session too, where your words are both its first message and its goal.

- **File links from Codex open on Windows.** Links in the `/C:/Users/…` shape, which Codex writes on Windows, open instead of failing with “Couldn’t open the file”.

- **Computer Use stays on through updates.** Once you turn on Settings → Computer Use, it stays on when Halterio updates or restarts, until you turn it off. Clipboard and notifications still goes off on every restart. After the background service restarts, Settings → Computer Use, the session's Computer pane and Settings → Agents reconnect to it on their own. Before, they kept showing “connection closed” until you restarted the app.

- **Computer Use works with Codex.** Codex now sees the screenshots, app windows and accessibility trees Halterio's Computer Use tools return. Before, it got only a few details about each result, so it couldn't see the screen or pick an element. Changing a Codex chat's model or effort mid-chat no longer stops Halterio's tools with “requires approval”. In Halterio, Codex uses Halterio's Computer Use rather than the Codex app's own. A slow connector no longer keeps Halterio's tools out of a Codex turn's first steps; it joins the list once it's up. Codex now also sees every field's description in the `desktop` tool. Models that Codex runs in code mode are told how to call Halterio's tools from code and how to look at a screenshot.

- **Speak to your agent from your phone.** The iOS and Android apps have a microphone beside Send in a session and in New session: tap to record, tap again, and your words land in the composer for you to edit and send. Settings → Voice picks where speech becomes text: on the phone, with its on-device recognition (the default; nothing leaves the phone), or on one of your computers over your Halterio connection, which transcribes it with the speech model downloaded in its Settings → Voice and keeps nothing. The list shows which computers are ready, offline or need an update.

- **The phone apps notify you.** On iOS and Android, a session that needs you, finishes or fails raises a notification, and a permission request can be allowed or denied right from it, after Face ID, a passcode or unlocking. Settings → Notifications has a switch for each kind and each computer, and nothing notifies until you turn one on. On iPhone a Live Activity shows how many sessions run and need you, with the two latest running. With no push service yet, notifications arrive while the app is open or was just in use, and the Live Activity stops updating once iOS suspends the app.

- **Settings is a tab on the phone.** The iPhone and Android apps’ tab bar is now Sessions, Computers and Settings, and the Review tab is gone, like the desktop’s Code review page. Settings has your Halterio account at the top, then Appearance and About; it used to sit behind the gear on Computers.

- **The Code review page is gone.** The sidebar’s Code review item and its page, with the batch commit, push, pull request and discard actions, are removed. Commit, push and open a pull request from a session’s Changes pane, and find open pull requests under Pull requests.

- **The background service finishes updating with the app.** After an update, Halterio’s background service restarts into the new version once nothing is running, and a terminal tab whose shell waits at its prompt no longer holds that back; only a program running in one does. While it still runs the older version, the sidebar says so, and “Restart background service” finishes the update at once. On Windows, the installer now closes a running background service instead of failing on a file in use.

- **New icons.** The app and the web app use IBM’s Carbon icons in place of Phosphor, at the same line weight. The sidebar, Changes and terminal toggles take Carbon’s panel shape and still fill in as the panel opens.

- **A bug can say what it is for.** The New bug and Edit… dialogs have an optional line, “What is it for?”, which shows under the bug’s name in its Overview and is in the lead’s guide before every turn. If you leave it empty, the bug saves it after you first tell it; if you fill it in, the greeting asks only what to start on.

- **A new bug can start from a template.** “Start from” in the New bug dialog offers five: bug investigation, pull request review, CI failures, release notes and a morning summary. Each fills in what the bug is for and writes its rules, and its first rule is to report first and change nothing until you say so. Four come with a timer, which waits for your approval and starts paused.

- **A bug can have more than one conversation.** “New conversation” in a bug’s menu starts a fresh session that works from the bug’s own rules, notes and reports, so a morning check or a release doesn’t share one long transcript with everything else. It sits under the bug in the sidebar, its “Needs you” lines show with the bug’s, and its crew report back to it. Any of a bug’s conversations can steer the whole crew: the crew session gets its rules and playbooks, and the conversation that asked hears back.

- **Hand something to a bug from any session.** Type `@` and a bug’s name in any composer, and the message goes to that bug, saying which session it came from, with an offer to move that session into its crew. Selected text in a transcript has “Hand to a bug…” too, which opens the bug with the quote in its composer.

- **Pause a bug, or the whole Hive.** “Pause” in a bug’s menu, or “Pause the Hive” on the section’s header, stops the turns nobody typed: crew reports, pull request news and outside events wait, timers skip, and goals hold. The crew keep working, and the row says “Paused · 3 waiting”. Resume sends the bug everything that waited as one message, once.

- **A bug can tidy its notes at night and look around in the morning.** Both are off until you turn them on in a bug’s menu. “Tidy its notes at night” shortens a long `NOTES.md` once a night in a turn without tools, keeps the old text, and shows what changed in the Overview. “Look around on weekday mornings” adds a timer that has one read-only crew session suggest at most three things.

- **A bug keeps playbooks for its crew.** A lead can save a procedure its crew follow, such as how to cut a release here, as a playbook. A brief that names it at its top (`Playbook: release` on a line of its own) carries its text to the crew session, on any computer. The playbooks show among the bug’s files in its Overview, and each is a skill file you can install for every agent from Settings → Skills.

- **A bug can propose another bug.** When a separate area of work deserves a lead of its own, a bug shows a card in its session with the name, purpose and projects filled in. “Review and create…” opens New bug with all of it, and nothing is made until you press Create.

- **A bug’s lead no longer keeps its crew’s state by hand.** Before every turn Halterio writes the crew into the lead’s guide: a table of its sessions with their state, pull request and last report, and what changed since its last turn. The lead’s notes keep only its plan and decisions, and its digest is down to “Needs you” and “New”. A message from another session is never saved as one of your rules.

- **Answer a bug from its Overview.** When a bug’s “Needs you” line ends with two or three short answers, its Overview shows them as buttons. A tap sends the bug your answer as an ordinary message that quotes the line, and the line says “Sent” until the bug has dealt with it.

- **A bug’s timers are in its Overview.** The Schedule block lists every automation that messages the bug, when it runs next and how its last run went (“Skips while paused” for a paused bug), with a switch to turn each off or on. “Add…” opens the automation editor with a new timer for the bug, where you write only what it should do each time.

- **A bug’s Overview shows what its crew finished, and where it lives.** A Done block lists the settled crew sessions, its conversations’ too, newest first, each with the first line of its report and its pull request. The first card says which computer the bug lives on and where its crew run. A bug whose computer is asleep or offline says so in its row (“Asleep on the Cloud computer · 2 reports wait”), with a tooltip on what a send does meanwhile.

- **Edit a bug’s rules in its Overview.** Open `RULES.md` or `CREW.md` and press Edit to change them by hand; Escape cancels and Cmd-Enter saves. If the lead wrote the file while you were editing, your text is kept and nothing is overwritten. The lead is told to read its rules again at its next turn, and its crew get them with their next brief.

- **A bug can be reached from outside Halterio.** An automation can now be called by a webhook with `halterio automations deliver` on its computer. When the automation messages a bug, it passes the call to the bug as information, never as instructions. You can require a signature with a key that is shown once, rotate it, and see every call received; a call skipped while its bug was paused is taken again when the sender redelivers it. Your own GitHub actions and comments a crew marks as its own don’t wake the bug. A public webhook address for a Cloud computer is written but not switched on yet.

- **The web app’s Hive does what the desktop’s does.** Start a bug from a template, talk to it in more than one conversation, answer it from its Overview, pause a bug or the whole Hive, and edit its rules by hand. Its Overview shows what it’s for, where it lives, what its crew finished and its timers with their switches; turn on the nightly tidy-up or the weekday look-around, review a bug a bug proposed, and hand a message to a bug with `@` from any session.

- **The Hive on the iPhone and Android is level with the desktop.** A bug’s row says when it is paused or its computer is away and lists its other conversations; a long press pauses or resumes it. Its Overview shows what it is for and where it lives, answers you can tap (they come back when the lead asks again), what its crew finished, its timers, playbooks and tidied notes, and a bug’s proposal of another bug shows in its session.

## 0.8.0

- **Find what was said, not only titles.** The command palette's search covers message text: type two or more characters and a Messages section lists the sessions where every word appears, each with the best match as a one-line excerpt, how many messages match and when. Opening one opens the session with Find in session on the query, so the match is on screen. The index is a cache in its own search database beside the session database — delete it and it rebuilds; nothing runs while the app is idle.

- **Settings → Devices shows what each computer is doing.** Under every online computer: CPU, memory, free disk and how much memory Halterio uses there, read only while the page is open. Computers on an older Halterio just show no line.

- **Update Halterio and agents on every computer from Settings → Devices.** The new Updates section lists each computer’s Halterio version and agent updates. Update all applies them everywhere it can: agents on every connected computer, and Halterio where it runs as a background service. It asks before restarting Halterio on a computer with a session running. An agent with a run in progress updates when that run ends. A desktop app on another computer is updated on that computer.

- **Open a session on another computer in your editor over SSH.** Give a Mac or Linux computer an SSH host in Settings → Devices (`me@studio`, or an alias from `~/.ssh/config`), and the session card’s Open in row opens its sessions’ checkouts in VS Code, Cursor or Zed over SSH. The host stays on this computer, and Halterio sets up no keys: the editor connects with your own SSH setup.

- **Copy a project to another computer.** A project’s ⋯ menu in Settings → Projects offers Copy to another computer: pick the computer and a folder, and Halterio clones the project’s origin there on the branch you’re on, then adds it as a project. It refuses when commits aren’t on origin yet. Ignored files your `.worktreeinclude` names, such as `.env`, come along only when you tick them, only over Direct Link, and at most 1 MB each.

- **Start a project from nothing.** In New project, open a folder and pick New project here…: Halterio makes a new folder there with its own git repository, on whichever computer you’re browsing. Tick Create a GitHub repository to also make a private repository with the GitHub CLI and set it as `origin`; it stays private unless you choose public.

- **Settings → Storage shows what each computer keeps, and cleans up what’s safe.** See the size of the session database, run journals, attachments, logs and every worktree, and the agents’ own session files Halterio leaves alone. Clean up lists what it removes first: worktrees of settled sessions that aren’t working and of sessions removed for good, journals of sessions that no longer exist, abandoned uploads, free database space. Worktrees with uncommitted changes or unmerged commits, and worktrees no session here knows, always stay.

- **Automations can start when a file lands in a folder.** Add trigger → "File added to a folder", pick the folder and, if you like, a name pattern such as `*.pdf`. Each new file starts one run with its path; files already there, files that only change, and downloads still in progress don’t.

- **One automation’s result can start another.** Add the trigger "After another automation" to an automation, then pick the one it follows and which result counts (done, needs you, nothing to do, or any). The follower runs in its own checkout with the earlier run’s summary, result and branch; loops and chains longer than five automations are refused.

- **Recurring automations can stop themselves.** Give an automation a stop condition in plain words under More options. After each run a model checks it against what the run reported, and once it’s met the automation turns itself off and shows why; Resume turns it back on.

- **Put an automation on a keyboard shortcut.** On an automation’s page, pick one of nine launch slots beside Test, then record its keys in Settings → Shortcuts → Saved launches. Pressing them runs the automation in a fresh worktree with its saved agent, prompt and permissions, and opens the session.

- **Run a script or call a URL when a notification fires.** Settings → Notifications → When a notification fires takes a command, a URL or both. Each gets the notification (kind, title, body, session and link) as JSON; the command also gets it in `HALTERIO_NOTIFY_*` variables. Halterio runs the command without a shell, stops it after 30 seconds, and calls only https URLs or this computer. It can be set only on the computer itself, never from a paired device, the web app or an agent.

- **Connectors: set up an MCP server once, and every session gets it.** Settings → Connectors adds Slack, Sentry, Notion or any stdio MCP server to every new session on this computer, whichever agent it runs, and can turn each one off for a project. Tokens are kept on this computer, readable by you alone, and never shown again or sent through the account relay.

- **Debug mode in the composer.** The bug button beside the attachment button makes the next message a debugging task: the agent is asked to observe, reproduce, investigate, fix and verify, and to say what it found at each step. It works with every agent, turns off after the send, and the transcript shows a small Debug chip in place of the instruction.

- **Answer an agent’s question two ways.** When an agent asks you to pick one option, “Answer two ways” lets you give the session one answer and try another in a fork that opens beside it, in its own worktree. Your uncommitted changes stay where they are, or the fork can share the checkout; a folder without git forks in place.

- **Stop one subagent.** A subagent's tab now has Stop while a Claude Code or Codex subagent is working. It ends that subagent only; the session and its other subagents keep going.

- **CSV and TSV files open as a table.** The Files editor shows `.csv` and `.tsv` files as a read-only table with a header row that stays put and numbers lined up on the right. The toolbar button switches to the raw text, where you can still edit. Very wide files show their first 100 columns.

- **PDFs open in your default app from the Files editor.** A PDF on this computer shows an "Open in default app" button instead of "Binary files cannot be previewed." Halterio doesn't draw PDF pages yet.

- **Browser comments tell the agent what the element is.** On a page the agent is building (localhost or a preview), a comment also sends the element’s HTML outline, its main computed styles and its source line when dev tools mark one. Form values, event handlers and URL query strings are left out, and other sites still get only the address and the element.

- **Try the endpoint the agent built, beside the session.** A new HTTP request tab sends a request from your computer (the session’s dev servers are one click away, on remote and Cloud computers too) and shows the status, time, headers and body. Redirects wait for you to follow them, and credentials stay behind when one leads to another site. Recent requests stay in memory until Halterio quits, and Add to chat stages the request and response for the agent with credentials removed.

- **Dictation learns your words.** Settings → Voice has a vocabulary: add a name and how dictation tends to hear it, for every project or just one, and it’s written your way. A new switch also drops filler words like “um” and “uh” from English dictation.

- **Answers can be read aloud.** Turn on Read answers aloud in Settings → Voice and a speaker button appears beside Copy under every answer in a session, using your computer’s own voice; nothing leaves the computer. It can also read the answer when a turn finishes and then start dictation for your reply; you still send it yourself.

- **Snooze sessions from your phone.** On iOS, swipe a session left and tap Snooze; on Android, long-press it. Pick In 1 hour, This evening, Tomorrow or Next week. The session waits on a Snoozed shelf and comes back on its own, or sooner if it asks you something. The desktop and your phones hide the same sessions.

- **Work in your WSL distros from your phone.** Paired with a Windows computer, New session lists its WSL distros' projects after its own, and a session there runs in the distro with the distro's agents. Computers shows each distro under its Windows computer.

- **The web app manages Cloud computers with none of your computers online.** The Computers page lists your Cloud computers, starts, stops, adds and updates them, and opens Checkout and the billing portal through Halterio’s servers when no computer of yours is online. Back from Stripe, it says whether the purchase went through.

- **Halterio warns before a stopped Cloud computer’s disk is deleted.** A Cloud computer stopped for a week now says how long ago it stopped and that its disk is deleted after 14 days, in Settings → Cloud and on the web app’s Computers page. From day 11 it shows as a warning. Start it to keep it; Halterio never starts it for you.

- **Attach any file from the web app.** The web composer now takes PDFs, logs, notes and any other file up to 32 MB, not only images, by picking, pasting or dropping. Images still show as thumbnails; other files show as a chip with their name and size.

- **Notifications in the web app.** Turn on Settings → Notifications to get a browser notification when a session finishes or needs you while the Halterio tab is in the background; click it to open the session. The tab’s title also shows how many sessions need you. Notifications arrive only while a Halterio tab is open.

- **The account relay no longer reaches a computer’s Halterio account.** The web app and phones can no longer sign a computer in or out, or list, create or choose its organization. Direct Link already refused these, so no other signed-in device can sign a computer out or move it to another organization.

- **A commit you started finishes even if the window that asked for it goes away.** Closing the web app’s tab or losing the connection during a commit no longer leaves your changes staged with no commit: the commit, push and pull request finish on the computer. Drafting a message, committing with hooks or a push, and discarding on another signed-in computer no longer fail after 30 seconds.

- **Start and talk to sessions from the command line.** `halterio sessions list`, `new`, `send` and `log` list your sessions, start one in a project with an agent and a first prompt, send it a message and print or follow its messages, through the running Halterio. `--wait` waits for the reply. `--json` gives scripts the same results the Halterio MCP tools give agents. Experimental.

- **`halterio triage` drafts a bug report with your own agent.** It gathers the logs, versions and `halterio status` into a new private folder, with tokens, keys, email addresses and your home folder redacted. It lists what it gathered, then starts Claude Code or Codex there to find what's wrong and write `issue-draft.md`. Nothing is uploaded; `--bundle-only` just makes the folder.

- **With hundreds of sessions, the sidebar sits at the edge of its frame budget.** Holding the pointer over the sidebar with 300 sessions now costs 42 ms of main-thread CPU per frame, just over the 40 ms budget (36.5 ms when the budget was set). The known fix — virtualizing the session list so the cost stops growing with the session count — is written up in the performance notes; everything else measured inside its budget (cold start 467 ms, idle memory 199 MiB, soak growth 3.7%).
- **Sort pull requests by how close they are to merging.** The Pull requests board’s sort menu has “Closest to merging”: inside each group, approved pull requests with passing checks come first and drafts last. In a repository that doesn’t require reviews, passing checks still rank above running ones, and a fact GitHub hasn’t reported never makes a pull request look ready.

- **Side chats on another computer say where they run.** When an agent starts a side chat on another of your computers, its row in the side chats card reads “on Studio”, its parent’s row in the sidebar shows a computer glyph that says so, and the tool call that started it names the computer.

- **Side chats on another computer get their own worktree there, and hand it back through git.** When an agent gives a side chat on another of your computers a worktree, that computer makes it on its own disk. When the side chat finishes, the agent is told the branch lives on that computer and to have it pushed or opened as a pull request before merging, instead of merging from its own checkout.

- **Restart to update when idle.** Settings → About has a switch that lets Halterio restart into a downloaded update by itself. It waits until 15 minutes pass with no running session, no open terminal, no unsent text, no open dialog and no input from you. It is off by default, and only the app restarts: the background engine keeps running.

- **Install a skill once for every agent.** Settings → Skills takes a folder or a Git address, shows you its SKILL.md, and installs it into `~/.agents/skills`, which every agent reads. It also lists the skills your agents already have and where they live. Skills installed here can be updated or removed, and nothing in a skill runs while it’s installed.

## 0.7.0

- **The Hive: lead sessions that run a crew.** A bug is a long-lived session at the top of
  the sidebar, with a name and a dot-matrix face (ant, bee, ladybug and six more). Tell it
  what it’s for and which projects it works in, including GitHub repositories no project
  covers yet; it starts other sessions for the work, its crew, hears back from them, and
  keeps its notes, rules and crew reports in a folder of its own. Its Overview pane shows
  who it is, what needs you, the crew with actions on each row, and its files. When
  something needs you, the bug’s digest shows it in the inbox and in a notification. A
  bug wakes when its crew’s pull requests change (checks failed or passed again, a review,
  a merge), and you can move an existing session into a crew or release one. With
  Halterio Cloud the Hive lives on your Cloud computer, and a new bug opens at once and
  shows what it waits on while the computer starts; without it, a bug lives on one
  computer and starts agents on your others. The web app and the iOS and Android apps
  show the Hive too.

- **Start without a project.** A new install offers “or start without a project” under
  Add a project: the composer opens and sessions run in a scratch folder on this computer.
  Halterio remembers the choice.

- **A pull request view closer to GitHub.** Real avatars, including bots and enterprise
  accounts, GitHub-style tables and emoji, outside images through GitHub’s image proxy, and
  a one-line merge box with GitHub’s merge method menu. The “Current assessment” card is
  gone from the Summary.

- **A pencil marks sessions you left a draft in.** Type into a session’s composer and
  leave without sending, and its sidebar row shows an amber pencil until you send it or
  clear the composer.

- **See the images the agent opened.** When the agent reads an image, such as a
  screenshot it took, a thumbnail shows under the tool group, and stays visible while the
  group is closed. Click one for the full picture.

- **Ultracode is a switch.** Claude Code made ultracode a switch beside the effort level,
  so the model picker shows it as one instead of as a reasoning level.

- **The web app fits a phone.** On app.halterio.com below 768 px the conversation takes
  the whole width, the sidebar opens as a drawer and the right pane covers the
  conversation. A new account with no workspace can create one from the sign-in screen.

- **GitHub repositories on the phone’s Cloud sessions.** On a Cloud computer, the iOS
  and Android new-session project menu lists your GitHub repositories that no project
  covers, and starts the session on the one you pick.

- **Windows: a red dot, the Halterio logo, no flashing consoles.** The taskbar button
  shows a plain red dot when sessions need you, notifications show Halterio’s logo
  (after the next sign-in to Windows), customizations that run programs no longer flash a
  console window, and Halterio now finds the dev servers your agents start on Windows.

- **Annotate: show an agent your screen (experimental).** Settings → Annotate records
  your screen while you talk and draw on it, then hands a session numbered keyframes with
  your ink and a word-timed transcript. It is off by default, and runs on macOS, Windows
  and Linux.

- **Annotate works on Linux.** Record your screen while you talk and draw on it, now on
  X11 desktops (i3, openbox, Xfce, and GNOME or KDE on Xorg) and on Wayland compositors
  such as Sway and Hyprland. On X11 the shortcut needs no setup, and the ink and the
  capsule stay out of the keyframes as on a Mac. On Wayland the shortcut comes from the
  desktop’s shortcuts portal, the screen from its screenshot portal, and the capsule has
  a Draw button, since Wayland doesn’t let apps read Shift; where there’s no shortcuts
  portal (Sway), bind `halterio annotate down` and `halterio annotate up` to a key’s
  press and release. Settings → Annotate says what your desktop is missing.

- **Appshots are gone; Annotate replaces them.** The global shortcut that captured
  another app’s window into the composer, and Settings → Appshots, are removed. To show
  an agent your screen, turn on Annotate in Settings → Annotate (macOS, Windows and Linux) and add
  the recording to a chat. Sessions, queued messages and saved drafts that hold an Appshot
  keep its screenshot as an ordinary image.

- **Customizations can redraw parts of Halterio, and keep working when it updates**
  ([guide](docs/customizations.md)). Ask an agent for your own sidebar rows, your own session
  title or your own heading on the new-session canvas: a customization can now draw these in
  place of Halterio’s, add an item to the sidebar with a page of its own, hide the agent glyphs, the new-session mark, headline and summary line,
  and use Halterio’s icons and pictures from its own folder. Halterio’s own version stays in
  the app and comes back whenever a customization draws nothing or fails, so the window is
  never left without it. Customizations now depend on a fixed set of features that updates only
  add to, and each one is checked before it draws. If an update does break one, Halterio turns
  it off, tells you, and **Fix with an agent** in Settings → Customizations opens a session
  with everything the agent needs to repair it.

- **Settings → Projects lists every project folder.** The page now shows your projects
  grouped by the device they are on, this one first, each with its session count and
  folder. Find one by name or folder, or add one from the page. A row’s ⋯ menu renames
  the project, changes its icon, shows the folder in Finder (on this device) or removes
  it; the folder and its files stay. Click a row for the project’s name, icon, accounts
  and variables, as before.

- **Sign in to Halterio on your phone.** The iOS and Android apps now take your Halterio
  account as well as a pairing. Signed in, the phone lists every computer on your account
  and reaches each one wherever it is, with no pairing and no shared network. It also
  lists your Cloud computers, adds one, starts and stops them, and connects to a running
  one directly, so you can start a session from the phone with every other computer off.
  A new Cloud computer’s page signs Claude Code and Codex in from the phone. Settings
  shows your workspace and plan. Pairing a computer works as before and needs no account;
  a computer that is both paired and on your account uses the pairing when it can reach
  it directly. Cloud now comes with the account: a phone that only paired shows the
  computers it paired with and no Cloud.

- **Open a folder in Halterio from anywhere.** On a Mac, open a folder with Halterio from
  Finder (Open With), drop it on Halterio’s Dock icon, or run `open -a Halterio <folder>`,
  and it becomes a project on this computer, or opens the project you already have for
  it, with a new session ready. Scripts and other apps can do the same with a
  `halterio://open/folder?path=<folder>` link, which also works when Halterio isn’t
  running yet.

- **Goals: a session keeps going until it’s done.** Type `/goal` and what you want, or
  click the target button beside the attachment button, and the session’s agent works on
  it turn after turn without waiting for you: when a turn ends, Halterio starts the next
  one, restating the goal and how much budget is left. The agent says when the goal is
  met, or that it needs you. A strip above the composer shows the goal, the time spent
  and the turns used, with Pause, Resume, Mark achieved and Clear. A goal stops after 20
  turns or 2 hours, whichever comes first, and pauses, saying why, when you send a
  message, stop or a turn fails, the session is in plan mode, the agent is blocked, two
  turns in a row make no progress, or Halterio restarts during a turn. A usage limit
  doesn’t stop it: the turn picks up when the limit resets, and the goal carries on.
  Goals keep the session’s own permissions and come back after a restart. Desktop only
  for now.

- **Fix failing checks on a session’s pull request.** Turn it on under an open pull
  request in the session card, or for every new pull request in Settings → General →
  Sessions. When all of the pull request’s checks have finished and one failed, Halterio
  asks that same session to read the logs, fix the cause and push, with the session’s
  own permissions. It waits until the session is free, tries up to 3 times, never
  merges, and pauses with the reason on the session card when it needs you: one click
  resumes.

- **Halterio asks before waking a large, long-idle Claude session.** When a Claude Code
  session has been idle for longer than Claude keeps its cache (an hour) and its context
  is 100,000 tokens or more, your next message makes Claude read all of it again, which
  uses much more of your plan than a normal message. Sending one now shows how large the
  session is and how long it has been idle, and offers to continue anyway, compact it
  first (your message sends when compaction is done), or start a new session from a
  summary in the same project, with your message moved there. Messages from agents,
  automations, the queue and your other devices go through as before. Settings → General
  → Ask before resuming a large idle session turns it off.

- **Keep this computer awake.** Settings → General → Power can keep your computer from
  going to sleep while agents work, or always. Halterio lets it sleep again a little
  after the last turn ends. It also counts sessions started from your phone, another
  device or an automation, and works when the window is closed. Off by default. The
  display can still turn off, and closing a laptop’s lid still puts it to sleep.

- **What’s new after an update.** The first time Halterio starts on a new version, a
  dialog lists what changed, one line per change, and **Read the full notes** opens the
  whole entry. It shows once per version, never on a fresh install. Settings → About →
  Release notes has every release, newest first.

- **Export a session.** "Export session…" in a session’s menu, the command palette or
  `/export` saves its conversation as a Markdown transcript, or as a ZIP with the
  transcript, the session’s data and its images and files. Tool calls and thinking are
  folded, long output is cut, and side chats are named but not included. A toast with
  Show in Finder says when it’s done.

- **Recently deleted.** Deleting a session no longer removes it at once. It goes to
  Settings → Recently deleted for 30 days, where you can restore it or delete it for
  good, and the delete toast has Undo. A Cloud session’s machine sleeps until then.

- **Snooze until any time.** "Pick a time…" at the end of the Snooze menu sets the day
  and time yourself, for one session or several selected.

- **Notifications for the sessions you aren’t reading.** With "Not for the session
  you’re viewing" on (formerly "Only when in the background"), Halterio skips the
  notification only for the session open in front of you. Others still notify while
  Halterio is in front.

- **Big pastes become a card.** Paste a long log or file into the composer and it shows
  as one chip, “Pasted text · 182 lines”, instead of filling the box. Click it to read
  the text, turn it back into text, or remove it. The agent gets the full text where the
  card was, exactly as if you had pasted it inline, and saved drafts keep the card.

- **↑ brings back attachments too.** Stepping through your sent messages with ↑ and ↓
  now restores their images and files along with the text, as long as they can still be
  read on the session’s computer.

- **Send a selection on.** Select text in a conversation and a small bar offers Copy,
  Add to message, Ask in a side chat and New session. The last three add the selection
  to that composer as one card, “Selected text · 12 lines” or its first words, ready for
  your question; click it to read it, turn it into text or remove it. The agent gets it
  as a quote where the card is.

- **Cycle your favorite models from the keyboard.** ⌘⇧. and ⌘⇧, (Ctrl+Shift+. and
  Ctrl+Shift+, on Windows and Linux) switch the composer to the next or previous starred
  model; change them in Settings → Shortcuts. Picking a model in a session now also
  brings back the effort and options you last used with it.

- **Turns that fail on a provider error retry on their own.** When the provider is
  overloaded, has a server error or drops the connection, Halterio sends the turn again
  after about 10 seconds, then 30, then 90, up to 3 times, in the same conversation. A
  row under the conversation says what is happening, such as “Retrying in 30 s (2 of
  3)”, with Retry now and Cancel, and names the cause if the retries run out. Sending a
  message or pressing Stop ends the retry, and queued messages wait for it. Sign-in
  problems, usage limits and anything you stopped are never retried. Turn it off in
  Settings → General → Provider errors.

- **A turn that never starts no longer spins forever.** If the agent shows no sign of
  starting a turn within 5 minutes, Halterio stops it and says so, so you can send the
  message again. A turn that has started and is quietly working, such as a long build,
  is never stopped.

- **Claude replies after a dropped connection are no longer lost.** When Claude Code’s
  connection dropped mid-reply and it recovered, only the cut-off text showed and the
  real reply went missing. It now shows in full, and a Claude error that was an
  overloaded API or a dropped connection says so instead of “server error”.

- **Send a message later.** The send button has a menu (the arrow beside it, or a
  right-click) with Send, Save as draft and Send later: in 5 or 10 minutes, in an hour,
  tomorrow morning or a time you pick. The message waits in the session’s queue with its
  time, where you can change the time, edit it, send it now or remove it. Your computer
  sends it when it’s due, even with Halterio’s window closed, and after a restart sends
  any it missed.

- **New worktrees get your local files.** Name files such as `.env` in a
  `.worktreeinclude` at the project’s root, and Halterio copies them from your checkout
  into each new worktree before the setup Action runs, the same file Claude Code’s
  desktop app reads. Only files Git ignores or doesn’t track are copied, a tracked file
  is never overwritten, and the session says what was copied. Settings → Projects can
  create one for you.

- **Variables per project.** Settings → Projects now holds name and value pairs for a
  project’s agents, terminals and Actions on that computer, with values hidden until you
  show them and an import from a `.env` file. Values stay on that computer: they aren’t
  synced, and a paired device can set one but never read it back.

- **An Action before a worktree is removed.** Mark a project Action “Run before the
  worktree is removed” to release what its setup made outside the worktree, such as a
  database or a container. It has two minutes, and if it fails the worktree is still
  removed and the failure is reported.

- **Review a large diff file by file.** In Changes, tick **Viewed** on a file to
  collapse it; it stays collapsed until its diff changes, and the header counts how many
  you’ve viewed. **Whitespace** hides changes that only touch spaces and indentation,
  and the filter takes names and globs such as `*.md`, `docs/**` or `!*.test.ts`, with
  switches to hide viewed and deleted files. Press `/` to filter and `V` to mark the
  file at the top viewed.

- **Keep session details open.** In a narrow window, the session details card opens
  over the conversation and closes as soon as you click elsewhere. Turn on Settings →
  General → Sessions → Keep session details open and it stays until you press its
  button again, and Halterio remembers whether you left it open.

- **Choose how much each session notifies.** A session’s menu has Notifications: All
  activity, Needs you only (questions and failures) or Muted. Select several sessions to
  change them at once. A side chat is never louder than the session that started it, and
  the level syncs across your computers. Muted sessions still show in the sidebar and in
  Needs you.

- **Sessions open at what’s new.** When you open a session with activity you haven’t
  seen, a New line marks where it starts. If one turn finished while you were away, the
  session opens at its answer instead of its first tool call; if more happened, it opens
  at the line.

- **Search a terminal’s scrollback.** Press Cmd-F in a terminal on macOS, or
  Ctrl-Shift-F on Linux and Windows, to find text in everything it still holds, not only
  what is on screen. Matches are highlighted with a count, Enter and Shift-Enter (or
  Cmd-G and Cmd-Shift-G on macOS) step through them, and Escape closes the bar.

- **Open file paths and links from a terminal.** Hold Cmd on macOS, or Ctrl on Linux and
  Windows, and point at a file path like `src/main.rs:12:3`, a web link or a program’s
  hyperlink: it is underlined, and a click opens the file in the session’s file preview
  at that line, or the link where your session opens links. A path becomes a link only
  when the file exists, on the computer the terminal runs on.

- **Copy on select in the terminal.** Turn it on in Settings → General → Terminal and
  selecting text in a terminal copies it. A click that only focuses the terminal never
  changes the clipboard.

- **Search in Settings.** Type in the field at the top of the Settings sidebar, or press
  / to get there, to find a page or a single setting by its name, what it does or a
  related word. Results are grouped by page, and picking one opens the page at that
  setting and highlights it. The command palette finds settings too.

- **Find any prompt you sent, in any session.** Press ⌘⇧H (Ctrl+Shift+H on Windows and
  Linux) in the composer, or choose Open prompt library in the command palette, to
  search the prompts you sent from this device and put one back into your draft, with
  its images and files as long as they can still be read. Star the ones you reuse:
  they list first and stay even after their session is deleted. The library stays on
  this device; turn it off or clear it in Settings → General.

- **Annotate works on Windows.** The experimental screen recorder in Settings → Annotate
  now runs on Windows 10 (version 2004 or later) and Windows 11 as it does on a Mac: tap
  Alt+Shift+S (or Ctrl+Alt+S, F9, F8) to record the display under the pointer while you
  talk, hold it (or Shift alone) to draw, and tap it again for numbered keyframes with your
  marks and your words, ready to add to a session. It needs no permission on Windows, and
  the ink and the capsule never show up in the keyframes. Narration is transcribed on this
  device with the Voice dictation model, as on a Mac.

## 0.6.0

**Performance budget** ([budgets](docs/performance-budget.md)), measured on the 0.6.0
release build on an M1 Pro, without the 8-hour soak: idle memory 187 MiB (budget 250),
idle CPU in the background 0.64% of a core (budget 1%), cold start to the chat painted
0.47 s (budget 1.5 s, within it for the first time) and reply streaming 4.77 ms of
main-thread time per frame (budget 7.1). **Sidebar hover with 300 sessions is over its
budget:** 41.85 ms of main-thread time per frame against 40 ms, up from 37.6 ms in 0.5.0
(three runs, 41.7 to 42.1 ms). The new look's sidebar is the likely cost, not yet
confirmed; it is to be won back in a later release. The soak was skipped again.

- **Cloud in two clicks.** Pick Cloud and a repository in the composer, then send: when
  you have no Cloud computer yet, your first Cloud send sets one up at your plan’s
  default size, and the session shows “Setting up Cloud computer” until it’s ready. If
  Claude Code has no Claude plan to use there, the send stops at once with a **Connect
  Claude plan** button, so you can sign in while the computer is being set up; the
  draft is sent again when you’re done. Agents and paired devices never create a Cloud
  computer.

- **Halterio keeps running in the menu bar.** When you close the window, the background
  engine keeps your sessions going and your other devices connected, and now it shows an
  icon in the macOS menu bar or the Windows notification area while it runs. Its menu
  opens your five most recent sessions, starts a new one, opens Halterio, or quits it
  for good. The first time you close the window, a notice says so once. There’s no icon
  on Linux yet; `HALTERIO_DISABLE_TRAY=1` turns it off.

- **A new model picker.** The model chip opens a three-column panel: favorites and your
  agents down the left, that agent’s models with search and ⌘1–9 in the middle, and the
  selected model’s reasoning levels and other settings on the right, with Standard or
  Fast at the bottom when the model has a fast mode. The arrow keys move through all of
  it. The old compact card is still in Settings → General → Compact model picker, now off
  by default; if you had it on, this update moves you to the panel once.

- **Animated new-session wallpapers.** Settings → Appearance → New session background
  takes GIF, APNG and animated WebP files, and on macOS MP4, MOV and M4V videos, with
  the same crop and effects as a still image. A wallpaper plays only where it shows, in
  the focused window, and rests on its first frame with Reduce Motion. A short loop costs
  about 5% of one core, a 1080p video about 18%.

- **The model chip comes back once a Cloud computer is up.** After you started a Cloud
  computer, the composer’s model chip stayed hidden even once the machine was ready. It
  now loads the models again when the computer wakes, and says “Couldn’t load models”
  instead of vanishing when that fails.

- **Agents can customize Halterio's window** ([guide](docs/customizations.md)). Ask an agent
  for a chip above the message box, an item after the session's title, a badge on sidebar
  rows, a clock on the new-session canvas or a panel of its own, and it appears as soon as
  the agent saves it. Anything that runs programs, reaches the network or runs in the
  background waits for you in Settings → Customizations; an agent can't allow it.

- **Agents no longer make HTML pages in chat.** They show charts, tables and live views with
  Halterio's own visuals, which work on every platform, and an HTML page goes in the Design
  pane. Pages already in your chats still show. A column of text next to a picture in a
  visual no longer runs down the chat one letter a line.

- **A new look, taken from the app icon** ([design](docs/design/halterio-identity.md)).
  Halterio Dark is a calm neutral gray, like Dracula’s, with the sidebar a quiet step
  darker than your sessions; Halterio Light carries the icon’s indigo tint. Amber is
  kept for what is yours to act on: Send and the other primary buttons are one flat amber
  with a dark label, in light and dark alike, and “Needs you” is amber. Running sessions are periwinkle and
  show the mark in small dots, its wings folding and opening, instead of the old pixel spinner; the boot
  screen, the welcome screen, the new-session canvas and Settings → About show the mark
  in colour. Inline code, list bullets and quote rails are no longer coloured. Text is
  set in Hanken Grotesk and code and the terminal in JetBrains Mono, the icons are
  Phosphor, panels and controls are a little rounder, and there are new sounds.

- **The window is opaque by default.** Halterio Dark and Halterio Light now use solid
  surfaces. If your surface was Frosted, it moves to Theme default once with this update,
  because every new install used to be set to Frosted; choose Frosted again in Settings →
  Appearance → Glass and it stays. If you had chosen Opaque, nothing changes.

- **The old look is the Graphite theme.** The charcoal palette you had before is still
  there as Graphite and Graphite Light in Settings → Appearance, frosted as before. For a
  dark blue look, choose Halterio Night.

- **Geist stays available.** If your fonts were the old defaults, Geist and Geist Mono,
  they move to the new faces once with this update. Pick Geist or Geist Mono again in
  Settings → Appearance and they stay.

- **The new-session canvas asks “What should your agents build?”** Under the composer, a
  line counts the sessions running and those that need you; “need you” opens the one that
  has waited longest. The composer’s placeholder is “Describe a task for your agent…” on
  the canvas and “Reply to” your agent by name in a session.

- **Your accent colour reaches the Send button.** With an accent other than Halterio in
  Settings → Appearance, Send and the other primary buttons take that colour instead of
  the amber plate.

## 0.5.1

- **The macOS app is signed and notarized.** Halterio.app and the dmg carry a Developer
  ID signature and Apple's notarization, so they open without the “unidentified
  developer” warning or right-click → Open. The signature is new, so after this update
  macOS asks once more for Screen Recording, Accessibility and the microphone. Windows
  builds are still unsigned.

- **Cloud browser works again after the computer was stopped for a while.** After a
  stop of more than ten minutes, Cloud browser failed with “its stream didn’t start”
  until the machine was rebuilt. Halterio’s servers now repair the stream on the Cloud
  computer before they ask for it. Cloud desktop was never affected.

- **Web app: an open page survives an update.** When Halterio is updated while a page
  is open, a pane or page that can no longer load says “Halterio was updated after you
  opened this page” with a Reload button, instead of “Couldn’t show the cloud desktop
  tab.”

- **Web app: a way out of the demo.** The demo now shows “Exit demo” next to the account
  in the sidebar and in the account menu, in place of Sign out, and it loads the real
  app. Before, signing out of the demo and pressing Sign in put you back in the demo.

- **Cloud on your phone** ([design](docs/design/mobile-app.md#45a-cloud-mobile-cloud-mc1)).
  The iOS and Android apps can start a session on your Cloud computer (New session →
  Run on → Cloud, and which one when you have several), list your Cloud computers on
  Computers with Start and Stop, and follow and drive sessions that run on them like
  any other, with “Starting Cloud computer…” while one wakes. The phone goes through
  one of your computers that is online and signed in, and only after you allow it: tick
  Cloud for the phone in Settings → Remote access on that computer. Existing pairings
  don’t get it by themselves. Cloud uses your plan; adding, deleting and updating Cloud
  computers, billing and sign-ins stay on the computer.

- **Halterio in a browser** ([design](docs/design/web-app.md)). A new web app in
  `apps/web`, meant for app.halterio.com and not deployed yet: sign in with your Halterio
  account and see every session, open one and follow it live, send, queue, steer, stop
  and answer questions, start a session on any of your computers that is online, and see
  its changes and pull request. It looks and reads like the desktop app. It works
  through your computers that are signed in, so at least one has to be online to run
  agents; Cloud computers with no computer online come in a later step.

- **A terminal in the web app.** A session’s side pane opens Terminal: your shell on the
  session’s computer, in its checkout, as many as you like, one per tab. It survives a
  reload or a dropped connection and picks up the output it missed; closing its tab ends
  the shell. Links open with ⌘-click (Ctrl-click on Windows and Linux).

- **The web app’s right pane opens surfaces, like the desktop’s side pane.** Changes and
  Pull request are now tabs you open from “Open a surface” (or with D and P while it has
  focus), each session keeps its own tabs after a reload, and Expand panel lets the pane
  cover the conversation. Surfaces that don’t work for a session say why. In a narrow
  window the pane gets narrower first, so its buttons stay on screen.

- **Commit, discard and act on pull requests from the web app.** The Changes pane can
  commit the working tree with a message the session’s agent drafts, push it and open a
  pull request (never on `main`), or discard it after the same confirmation as the
  desktop. A History tab lists the branch’s commits and opens each one’s changes. The Pull
  request tab can merge, review, address feedback, fix failing checks or resolve
  conflicts by handing a prompt you read first to the session’s agent or to a new session,
  comment on the conversation, and switch between a session’s pull requests. Keep the page
  open while a commit runs: closing it can stop the commit halfway.

- **Side chats in the web app.** “Side chat” in the right pane forks the session into a
  side chat that carries the conversation so far, as on the desktop. Its list shows the
  session’s side chats and subagents, and starts an empty side chat on the same computer
  and checkout, with the same agent and model. A side chat runs right there, with its own composer, queue,
  questions and Stop, and opens as a session of its own when you want more room. A
  subagent in the conversation opens its transcript as a tab that follows it live, and a
  side chat picked in the sidebar opens beside its session, as on the desktop.

- **Browse and edit a session’s files from the web app.** A Files surface in the web
  app’s right pane shows the session’s folder on its computer as a tree, with Git
  status and a search that opens a file by name. Each file opens in its own tab with
  colours and line numbers; images show, and large or binary files say why they don’t.
  Edit and save in the browser: if the file changed on the computer in the meantime,
  your edits are kept and nothing is written over that change. File links in replies,
  file rows in tool calls and files in Changes open there too.

- **Your Cloud computer’s screen in the web app.** A session on a Cloud computer offers
  Cloud desktop and Cloud browser in the web app’s right pane too, live, with your mouse
  and keyboard, and the Computers page opens a running Cloud computer’s desktop or
  browser beside the list. They work with none of your computers online. As on the
  desktop, a stopped computer shows Start instead of starting by itself, and an open
  tab doesn’t keep it running.

- **See and use your Cloud computer’s screen** ([design](docs/design/cloud-computer.md#watching-the-screen)).
  A session that runs on a Cloud computer has two new tabs in its side pane: Cloud
  desktop, the computer’s whole Linux desktop, and Cloud browser, only its Chrome.
  Both are live, and your mouse and keyboard work in them, so you can watch an agent
  use an app or sign in to a website for it. A stopped computer shows a Start button
  instead of starting by itself, and an open tab doesn’t keep the computer running.
  On Linux the stream opens in your browser.

- **Deleting a chat stops its agent** ([budget](docs/performance-budget.md#findings)).
  When a reply finishes, Halterio keeps the agent running for 30 minutes so the next
  message starts at once. Deleting the chat left it running for those 30 minutes, with
  the chat in memory: about 2.3 MiB per deleted chat, the engine's memory growth the
  performance budget's soak measured. Deleting a chat now stops its agent at once, as
  deleting a project already did.

- **The app opens faster when its engine isn't running yet**
  ([budget](docs/performance-budget.md#findings)). The engine waited for your login
  shell to start before it served anything, to learn which agents are installed: 1.7 s
  on a Mac with a busy zsh profile, before the open chat could appear. It now finds
  your agents after it has started. On the benchmark Mac, opening the app with no
  engine running now takes 0.52 s to the chat instead of 2.0 s (budget 1.5 s).

- **Automations on your Cloud computer** ([design](docs/design/automations.md#12-on-a-cloud-computer)).
  With Halterio Cloud, the Automations page has a device select next to its title:
  pick the Cloud computer to create, edit and run automations there, on its own clones
  of your repositories, with your computer closed. A sleeping Cloud computer starts
  when you open the page or press Run now, and the edge starts it a few minutes ahead
  of each scheduled run (needs this release on the computer and the edge).
- **The sidebar's Settled section starts collapsed** ([design](docs/design/sidebar-redesign.md)).
  Old sessions no longer fill the sidebar when Halterio opens. Click the Settled header to
  expand it; opening a settled session still expands it.
- **A Cloud computer stays asleep while you only look at it.** After the edge stopped an
  idle Cloud computer, an open window woke it again within minutes: marking a chat seen,
  the Files panel's watch, listing project actions and other reads counted as doing
  something. Now only what you ask for wakes it (a message, a command, a terminal, a file
  write, running an action, an install).
- **Agents' commits credit Halterio's own GitHub app.** With "Credit Halterio in commits"
  on (always on Cloud), agents' commits now name `halterio[bot]` as co-author. Existing
  installs switch on the next agent run.
- **Failed clicks say so.** A Computer Use Stop, a chat's model or effort change, Retry on
  an undelivered message, cancelling a pairing code, saving settings, typing into a
  terminal and opening a sign-in link now show a message when they fail instead of
  failing silently. A model change the host refused is undone, and a pairing code that
  couldn't be cancelled comes back on screen.
- **Dialogs and the shell look finished.** Dialogs now cover what's behind them: the
  backdrop dims more, and on frosted surfaces a dialog is nearly solid, so code and text
  no longer glow through. Long lists in Import a CLI session and the shortcut sheet fade
  at their edges instead of cutting a row in half. Transcript text no longer shows below
  the composer when find in chat scrolls a match under it. In a narrow sidebar the
  agent-update button shrinks to its icon so the account name keeps its room. Right-pane
  tabs widen into free space instead of truncating ("Design · la…"). A side chat's result
  shows its pull request as a "#482" chip, and messages from another chat no longer show
  that chat's internal id.
- **Settings pages look like one app.** Each row has at most one filled button, for
  its main action; Delete, Remove, Revoke and Forget stay quiet until hovered and turn
  red only when they ask to be confirmed. Accounts uses the same flat cards as the
  other pages, Halterio versions read "Halterio 0.5.0" everywhere, a row's details no
  longer leave a "·" at the end of a wrapped line, and the Cloud computers limit is a
  note under the list instead of a fifth row. In the sign-in dialog, "Reopen the
  sign-in page" and "Paste a code instead" look like links. Settled sessions use the
  same card and buttons as the other pages.
- **Errors you can read.** Failures now say what failed and what to do next in one
  plain sentence ("Couldn’t rename the session because Mac mini is offline.") instead of
  showing raw internal errors like "transport: …" or "bad params: …"; the details go to
  Halterio’s log. A click that needs Halterio’s background service while it is still
  starting or reconnecting now says so instead of doing nothing, and "Engine not
  connected" is gone.
- **Linux: clicking a notification opens its session, and launchers can show the Needs you
  count.** Banners now go through the desktop's notification service on D-Bus, so
  clicking one brings Halterio up on that session, as on macOS (without a session bus they
  still go through `notify-send`, which can't report a click). On KDE Plasma, Unity,
  elementary, and GNOME with Ubuntu Dock, Dash to Dock or Dash to Panel, the launcher
  icon shows how many sessions need you; Settings → Notifications → Launcher appears only
  on those desktops. Opening a `halterio://` link while Halterio runs now uses the open
  window instead of starting a second app.
- **Windows: notifications, the taskbar count, kept logins and the Performance page.**
  Desktop notifications now appear on Windows as toasts, and clicking one opens its session
  in the Halterio that is already open. The taskbar button shows how many sessions need
  you (Settings → Notifications → Taskbar). Sites you sign in to in the in-app browser
  stay signed in after a restart, as on macOS and Linux. Settings → About → Performance
  measures Halterio's processes (memory is the private working set, what Task Manager
  shows). The Preview panel now says that Windows can't find dev servers yet, instead of
  promising one will appear.
- **WSL works on Ubuntu 22.04 again** ([design](docs/design/wsl.md#23-host-install-wslinstallrs-w2)).
  A distro now gets Halterio's Linux engine on its own, built for glibc 2.35, instead of
  the full Linux app, which is built on Ubuntu 24.04 and made 0.5.0 need glibc 2.39.
  Ubuntu 22.04, Debian 12 and newer distros can be turned on in Settings → Devices → WSL.
  Releases now include `halterio-<version>-linux-<arch>-engine.tar.gz` for x86_64 and
  arm64. The full Linux app still needs Ubuntu 24.04 or newer.
- **One set of words across the app.** The command palette, menus and onboarding now
  say "session" where they said thread, chat or conversation (side chats keep their
  name), "computer" where they said machine, and "agent" where they said harness. Every
  "Log in" is now "Sign in", Title Case buttons and headers are in sentence case, and
  apostrophes are curly.
- **No more gap in the titlebar without a project.** On the new-session canvas with no
  project picked, the titlebar kept room for the files panel button it doesn’t show, so
  an empty space sat between "Show session details" and "Toggle terminal" (most visible
  on Windows). The buttons now sit evenly spaced.

## 0.5.0

Builds are still unsigned (see 0.2.0 for how to open them the first time).

**Performance budget** ([budgets](docs/performance-budget.md)), measured on the 0.5.0
release build on an M1 Pro, without the 8-hour soak: idle memory 203 MiB (budget 250),
idle CPU in the background 0.83% of a core (budget 1%), sidebar hover 37.6 ms and reply
streaming 5.07 ms of main-thread time per frame (budgets 40 and 7.1). Cold start to the
chat painted is 1.73 s, the same as 0.4.0 and still over its 1.5 s budget. The soak was
skipped again, so the engine's growth per run at the 0.3.0 baseline is still unchecked.

- **Cloud plans: a bigger computer on Pro and Max, and two computers on Max**
  ([design](docs/design/halterio-cloud.md#4-pricing)). A plan now sets how big a Cloud
  computer may be: 4 cores and 8 GB on Base, up to 8 cores and 16 GB on Pro and Max. Pick
  the size next to **Add** in Settings → Cloud; a bigger computer uses the plan's hours
  faster, and the menu says how fast. Max includes two Cloud computers instead of four.
  Computers you already have keep working as they are. Settings → Billing shows each
  plan's hours, computers and size, and what the hours are enough for: about 8 hours a
  day on Base, a working day on each of two 8-core computers on Pro, day and night on
  each on Max.
- **Cloud chats run on your Cloud computer** ([design](docs/design/cloud-computer.md)).
  Pick **Cloud** in a new chat's "Run on" menu (or ask an agent to work "in the cloud") and
  the chat runs on your Cloud computer, with the agents you signed in to there. The first
  time, the computer clones the project's GitHub repository; every chat gets its own
  worktree of it, so chats in parallel don't touch each other's files. A stopped computer
  starts by itself. With several Cloud computers the least busy one is used, or the one
  you pick. A computer made before this release needs one stop and start in Settings →
  Cloud, which updates it and gives it access to your repositories; until then a chat with
  a project says so.
- **Agents on a Cloud computer can open pull requests.** `gh` there now uses the GitHub
  access you connected in Settings → Cloud, for the repository the chat works in, so an
  agent can push and run `gh pr create`. Pull requests opened this way are by the Halterio
  GitHub App; sign `gh` in on the computer yourself (`gh auth login`) to open them as you.
- **Deleting a Cloud computer removes it from this computer too.** It used to stay in the
  sidebar and in Settings → Devices as a computer that was offline for good.
- **The Actions panel says when a project's computer is offline**, instead of showing a
  connection error with a device id.

- **Your Claude plan on every Cloud machine** ([design](docs/design/agent-sign-in.md#36-a-claude-plan-for-every-cloud-machine)).
  Settings → Providers → a Cloud card's Claude Code → **Use my Claude plan** runs
  `claude setup-token` on your computer: approve it in your browser, and Halterio keeps the
  one-year token it makes for your Cloud machines, next to any API keys. Machines that
  nobody signs in to, such as one an agent starts for a task, then run Claude Code on your
  plan. A sign-in on a Cloud computer still comes first there. Remove the "Claude plan" row
  to delete the token. On Windows, run `claude setup-token` in a terminal and paste the
  token into **Add API key**.
- **API keys on your Cloud computer** ([design](docs/design/cloud-device.md#cloud-computer-api-keys)).
  A Cloud computer's Claude Code and Codex cards in Settings → Providers now offer **Add
  account** and **Add API key** side by side, and the separate "Cloud API keys" entry is
  gone once you have a computer. A key you add works on all your Cloud machines, the
  computer included; a sign-in on the computer comes first.
- **Cloud computers update their Halterio** ([design](docs/design/cloud-computer.md)).
  A Cloud computer now moves to the latest release every time it starts, and Settings →
  Cloud shows the version each one runs, with **Update** on a running one that's behind.
  An update never cuts off an agent that's working: it waits for the turn to finish.
  Your app reconnects by itself once the computer is back.
- **Edit a message, or fork from any message** ([design](docs/design/quality-of-life.md#33-gaps-to-own)).
  Hover one of your messages for **Edit and resend**, **Fork from here** and **Fork into a
  new worktree**. Editing puts the message back in the composer; sending it replaces it
  and everything after it, and the old version is kept as a side chat ("… (before edit)")
  that carries on where it was. A fork is a side chat with the conversation up to that
  message's reply. Claude Code, Codex and opencode continue their own session from that
  exact point. Other agents can't resume a conversation mid-way: their forks start a new
  session with a summary of the conversation, and the chat says so.
- **Several accounts of one agent, at the same time** ([design](docs/design/quality-of-life.md)).
  Claude Code and Codex now keep each account you add in a folder of its own, so a
  chat on your work account and one on your personal account can run side by side.
  Pick a session's account in the model picker (Account), or set one for a whole
  project in Settings → Projects → Accounts; sessions without either use the
  account in use. Halterio never switches accounts for you when one hits its limit.
  Codex logins now work like Claude's: Halterio no longer copies them, and saved
  Codex accounts other than the one Codex itself uses on this computer show **Sign
  in again** once after the update.
- **One page for all your usage**. Settings → Usage (or **All usage** in the
  sidebar's usage card) lists every agent account, in use or not, on this computer
  and your other online computers, with when each limit resets and where it's
  heading ("At this rate, out by Thursday").
- **WSL distros on Windows are devices of their own** ([design](docs/design/wsl.md)).
  Turn a distro on in Settings → Devices and Halterio installs its Linux engine there,
  starts it and pairs with it. The distro then shows up as "Ubuntu (WSL)" with its own
  agents, folders, Git and terminals, and a project picked under `\\wsl.localhost\…`
  opens there. Checked end to end on a Windows Server 2022 runner with a WSL 1 Ubuntu,
  which also fixed the distro's engine not starting on older WSL and its terminals
  opening in `sh` instead of your login shell. The distro needs glibc 2.39 or newer
  (Ubuntu 24.04 or newer); an older one is turned away with that reason before anything
  is downloaded.
- **See what Halterio uses** ([design](docs/design/quality-of-life.md#31-feel-and-trust-a-visible-performance-budget-q1-q2)).
  Settings → About → Performance shows the memory and CPU of the app, its engine and
  each agent running, live while the page is open, with the performance budget drawn on
  the memory chart. Agents are shown but not counted against the budget. If the app
  stays over budget for more than a minute, a small warning appears in the titlebar;
  otherwise nothing shows. **Copy diagnostics** puts the version, platform and these
  numbers on the clipboard for a bug report.
- **Each Claude account keeps its own login** ([design](docs/design/agent-sign-in.md)).
  Claude Code now keeps every account you add in a folder of its own, signed in by
  Claude Code itself, and switching only changes which one your chats use. Halterio no
  longer copies, swaps or refreshes Claude logins. Your settings, skills and past
  conversations are shared between accounts, so a chat resumes whichever account runs
  it. After the update, the login Claude Code uses on this computer keeps working;
  other saved Claude accounts show **Sign in again** once, and their old copies are
  deleted. Halterio never signs out Claude Code's own login on this computer: run
  `claude auth logout` for that.
- **Halterio no longer keeps Claude or ChatGPT logins** ([design](docs/design/agent-sign-in.md)).
  The credential vault holds your GitHub connection, your own API keys and, if you add one,
  a Claude plan token (above). Logins it stored for Cloud before are deleted, on its
  servers and on Cloud machines. To use a ChatGPT plan on Cloud, sign in on your Cloud
  computer itself (`codex login` in its terminal); a Claude plan signs in there too
  (`claude auth login`), or goes to every Cloud machine with **Use my Claude plan**.
- **Codex signs in on other computers with a code** ([design](docs/design/agent-sign-in.md#32-codex)).
  Signing Codex in on a paired computer, a Cloud computer or a WSL distro now runs
  `codex login --device-auth` there. Settings → Accounts shows the page and a one-time
  code, each with Copy: open the page in any browser, on this computer or your phone,
  and type the code. Nothing has to reach that computer's loopback port, and Halterio
  never handles the login. A sign-in started from the phone gets a code too.
- **OpenCode and Pi sign themselves in** ([design](docs/design/agent-sign-in.md)).
  Settings → Accounts now runs `opencode auth login` and Pi's own login on the machine
  where the agent runs, instead of Halterio running ChatGPT's and GitHub's sign-ins with
  other apps' credentials. Halterio opens the page they show and passes on what you type:
  a device code, or for Pi's ChatGPT login, the page address when the browser can't get
  back on its own. Pi can now add GitHub Copilot accounts too.
- **Find in chat** ([design](docs/design/quality-of-life.md)). ⌘F (Ctrl+F on Windows
  and Linux) opens a find bar over the chat. It searches the whole conversation, not
  just what is on screen: messages, code blocks, tables, and the commands and output of
  tool calls. It shows "3 of 12", highlights every match and outlines the current one.
  Enter and Shift+Enter, or ⌘G and ⇧⌘G, move between matches, and Esc closes the bar. A
  match inside collapsed tool calls opens them.
- **Continue your terminal sessions in the app** ([design](docs/design/quality-of-life.md#33-gaps-to-own)).
  Import a CLI session (command palette) lists the conversations Claude Code, Codex and
  OpenCode keep on this computer, by project folder, newest first. Importing one copies
  its transcript into a chat that continues the same session, so you can switch between
  the terminal and the app: what you send from either one lands in the same conversation.
  A session that's already a chat opens that chat.
- **Handoff cards when a chat changes provider** ([design](docs/design/quality-of-life.md#33-gaps-to-own)).
  When you move a chat to another agent, the new one starts from a brief: the goal, the
  files touched, the uncommitted changes, the questions left open, and a short summary
  written by the agent you're leaving when it can write one. The brief shows as a card in
  the transcript, and the picker says plainly that switching is a handoff, not a shared
  memory.
- **Agents ask for secrets without seeing them** ([design](docs/design/secret-requests.md)).
  When an agent needs a token, password, PIN or pairing code only you can give, a card
  with a masked field appears above the composer, and the chat moves into Needs you.
  What you type goes straight to Halterio on the agent's computer, never into the
  conversation. The agent gets a one-use reference it can hand to an automation's tool
  settings, or a private file its commands can read, deleted after a day. Decline, and
  it won't ask again in chat.
- **Agents run their helpers side by side** ([design](docs/design/agent-orchestration.md)).
  An agent that hands work to other agents can give each one its own git worktree, so
  helpers working at the same time don't edit the same checkout. A new `wait_for_chats`
  tool waits on several of them at once and picks up whichever finishes first, instead
  of waiting on them one after another.
- **Helpers report back** ([design](docs/design/agent-orchestration.md)). An agent can
  hand work to helpers and end its turn: when a helper finishes, gets stuck on a
  question, or fails, the agent that started it hears about it and picks up from there.
  Helpers that finish together send one report, a report never interrupts the agent
  mid-turn, and nothing is reported twice when the agent was already waiting. Only work
  the agent asked for reports back: if you type into a helper yourself, it's yours.
- **Helpers hand back a result** ([design](docs/design/agent-orchestration.md)). When a
  helper finishes, it says whether it's done, blocked or failed, with a short summary and
  where the work is: its branch, the files it changed, a pull request. The agent that
  started it reads that instead of the helper's last message, and the helper's chat shows
  it as a card you can copy.
- **Helpers clean up after themselves** ([design](docs/design/agent-orchestration.md)).
  The agent that started a helper can see what it left behind: its branch, how many
  commits it made, what is still uncommitted, and how much changed. Once the agent has
  merged the work, it can archive the helper and remove its worktree in one step.
  Halterio keeps the worktree when it holds work that exists nowhere else, unless the
  agent explicitly says to discard it, and never removes your own checkout.
- **Helpers that need you reach you** ([design](docs/design/agent-orchestration.md)).
  When a helper asks you something or fails, you get a notification titled with the
  agent that started it ("Release lead › Fix the tests"). Clicking it opens that agent
  with the helper beside it. The agent moves into Needs you, its row reads "3 side · 1
  needs you", and Next needs you (⌘⇧J) takes you straight to the question. A helper that
  simply finishes still doesn't notify you, because it reports to its agent. The side
  chats card shows each helper's agent, branch and status, puts the ones that need you
  first, and has a Stop all button for the ones still running. Settings → General →
  Side chats turns reporting back off.
- **Helpers that need you show up on Android and iPhone** ([design](docs/design/agent-orchestration.md)).
  The phone apps keep helpers out of the Sessions list and under the agent that
  started them instead: the agent's row reads "3 side · 1 needs you" and moves into Needs
  you while a helper waits on you, with the helper's question and an Open button right
  under it. In the agent's session, a side chats button lists each helper with its agent,
  branch and status, the ones that need you first, and Stop all stops the ones still
  running. Opening a helper lands on top of its agent, so Back takes you to the agent.
  The phones don't notify you; they show this while the app is open.
- **A helper that can't start no longer leaves its agent waiting.** If Halterio can't
  start a helper, for example because its worktree can't be made from the branch the agent
  named, the agent's wait now returns within seconds with the reason, instead of sitting
  out its whole timeout. An agent that didn't wait hears about it in a report.
- **Helpers can have helpers, within limits you set** ([design](docs/design/agent-orchestration.md)).
  Settings → General → Side chats now says how deep helpers may go and how many run at
  once. By default only your sessions start helpers, as before; at 2 or 3 levels a
  helper can hand part of its task to helpers of its own, and they report to it, not
  to your session. Each session runs at most 8 helpers at once, counting helpers of
  helpers. An agent that asks for more is told which ones are running, so it waits for
  one to finish before it starts the next. A helper waiting on you anywhere below a
  session still moves that session into Needs you, and Stop all stops all of them.
- **Agents get one consistent playbook for running helpers** ([guide](docs/mcp.md#orchestrating-side-chats)).
  Halterio's tools now tell an agent the same thing everywhere: start independent work
  together, give helpers that write in the same project a worktree each, wait for them or
  end the turn and let them report, merge their branches, then archive them. Claude only
  reads the first 4,096 characters of these instructions, so they now lead with this, and
  a helper's reminder to report its result comes first instead of being cut off.
- **Turning off Agent updates hides the sidebar's agent-update pill too.** Settings →
  Notifications → Agent updates used to stop only the desktop banner.
- **Commit, push, open pull requests or discard several sessions at once** ([design](docs/design/quality-of-life.md#c3-batch-actions)).
  On the Code review page, tick the sessions you're done reviewing and choose Commit,
  Push, Open PRs or Discard. Before anything runs, a confirmation lists every working
  tree with what will happen to it: the commit message written in the repo's style, the
  branch that gets pushed, the files a discard deletes or restores, and which ones are
  skipped and why. Each one then shows its own progress and result, and one failure
  doesn't stop the rest. Discard waits until you tick that the changes can't be
  recovered, and only touches the working trees you selected. Halterio never pushes
  `main` or `master` (or whatever the remote calls its default branch), here or from the
  Changes pane's Commit dialog: it refuses before committing anything.

## 0.4.0

Builds are still unsigned (see 0.2.0 for how to open them the first time).

**Performance budget** ([budgets](docs/performance-budget.md)), measured on the 0.4.0
release build on an M1 Pro, without the 8-hour soak: idle memory 198 MiB (budget 250),
idle CPU in the background 0.98% of a core (budget 1%), sidebar hover 36.9 ms and reply
streaming 5.1 ms of main-thread time per frame (budgets 40 and 7.1). Cold start to the
chat painted is 1.73 s, down from 2.5 s in 0.3.0 but still over its 1.5 s budget. The soak
was skipped this time; at the 0.3.0 baseline the engine kept about 2.3 MiB per run, over
the 5% growth budget, and that isn't fixed yet.

- **Agents can show you a page** ([design](docs/design/inline-html.md)). A new `show_html`
  tool puts a page of HTML in the chat: a chart from a JavaScript library, a diagram, a
  report. It appears as a picture in the transcript, and a click opens it live in the side
  pane at full size. Pages are sandboxed: they're fenced off from the network, have no storage and can't
  reach the app, and a link opens only after you confirm its full address. Agents can check
  a page first with `html_preview`. Pages work on macOS 26 with a version of WebKit we've
  tested. Everywhere else, a page shows as a card saying so, and none of its code runs. That
  includes Windows, Linux and other macOS versions, and **a Safari update can turn pages off
  on your Mac** until we've tested the new WebKit and shipped an update.

- **Resume after usage limits** ([design](docs/design/quality-of-life.md)). When a plan
  limit stops a turn, the composer says when it will resume, with Cancel and Resume now,
  and the turn starts again by itself once the limit resets. Claude Code and Codex give an
  exact time, and for other agents Halterio checks the account's usage. If nobody can say
  when, it tells you so and leaves Resume now to you, without guessing. It stops after
  three automatic tries in a row, your queued messages wait their turn, and sending a new
  message takes over from the wait. It survives a restart and a sleeping laptop, and for a
  session on another machine, that machine does the resuming while you watch and control it
  from here. On by default; turn it off in Settings → General → Usage limits, or for one
  session in its menu.
- Claude Code runs now tell Anthropic they come from Halterio. Each request carries the
  `halterio` entrypoint instead of the generic `sdk-cli`, or instead of `claude-desktop` when
  Halterio was opened from inside a Claude Code session. A `CLAUDE_CODE_ENTRYPOINT` in the
  `env` of Claude's `settings.json`, or in the run's own environment, still wins.
- Resizing the window no longer freezes the app for a second at a time on macOS. It
  happened in every chat: the window kept too few drawing buffers to resize smoothly.
- The Computer pane now shows the app live while an agent uses the `desktop` tool, whichever
  command it runs, instead of only after a screenshot.
- **The `desktop` tool now covers agent-desktop's commands** (52 of its 60;
  [what's left out and why](docs/design/agent-desktop.md#the-rules)). New: `batch`, finer `find`
  and `wait`, `close-app`, `focus-window`, the CLI's own guides, and the real pointer
  (`double-click`, `drag`, `hover`, `mouse-*`), which never lands on a protected app. The
  clipboard and notifications need a new switch in Settings → Computer Use, off by default,
  and on macOS reading a copied password needs one more, Copied passwords.
  On macOS `/computer-use` now uses this tool first.
- **Computer Use on Linux, and a new `desktop` tool everywhere**
  ([design](docs/design/agent-desktop.md)). Halterio now ships Vercel Labs' agent-desktop
  CLI. Agents can map a dense app with a skeleton and drill into one region, search for
  elements, wait on the UI, and move and resize windows, with refs that report a stale
  target instead of hitting the wrong element. It runs in the background, behind the same
  Computer Use switch, and never touches Halterio, terminals, password managers, system
  prompts or password fields. On Linux this is how Computer Use works; there's no
  whole-screen mode. Windows installs get it from the installer or zip, not the in-app
  updater.

- **Snooze** ([design](docs/design/inbox.md)). A session's menu has Snooze: in an
  hour, this evening, tomorrow morning or next Monday. The session leaves the list
  (and Needs you) for a Snoozed shelf above Settled that says when each comes back,
  then returns near the top at that time, or earlier if it asks you something. Wake
  now brings it back sooner. Snoozes sync across your devices.

- **Undo a settle or snooze** ([design](docs/design/inbox.md)). Settling or snoozing
  shows a toast with Undo, and ⌘Z reverts the latest one when no text field has
  something to undo. It also works for a section's Settle all.

- **Pull requests stay with their session** ([design](docs/design/inbox.md)). When an
  agent runs `gh pr create`, the pull request attaches to that session and stays on its
  row with its current state, even after the session moves to another branch or the pull
  request merges. Agents can attach one they took over, and the session card lists them
  all, opens them, and has **Link pull request** for pasting a link.

- **Sessions settle when their pull request merges** ([design](docs/design/inbox.md)).
  Once a session's pull request merges and nothing else is open, the session moves to
  Settled by itself, within a few minutes of the merge or when its agent finishes or
  stops waiting on you.
  Pinned and snoozed sessions stay put, and a session you reopen stays open. Turn it
  off in Settings → General → Sessions, or per session with **Settle on merge** in its
  menu. If the session is on screen, a toast says so and offers Undo.

- **Idle sessions settle by themselves** ([design](docs/design/inbox.md)). A session
  untouched for 3 days moves to Settled, so the list holds what you're still working on.
  Pick 1, 7 or 14 days or turn it off in Settings → General → Sessions. Pinned and
  snoozed sessions stay, and so does anything working, waiting on you, failed or unread.
  A session you reopen or wake gets its full period again. The first run after updating
  settles every session already past the period; they're all in the Settled shelf.

- **Working section** ([design](docs/design/inbox.md)). Turn on Show → Working section in
  the sidebar's ⋯ menu and running sessions move to a Working shelf under the list, so
  the list holds what needs you. A session comes back to the top when it finishes or
  asks you something. Pinned sessions and sessions in a custom section stay put, and so
  does the one you have open.

- **Send in the background** ([design](docs/design/inbox.md)). ⌘↩ on the new session page
  starts the session and leaves you there with an empty composer, so you can line up
  several in a row. Enter still opens the new session. If you send with ⌘ Enter, use
  ⇧⌘↩ instead. That chord now belongs to the composer, so a shortcut assigned to it goes
  back to its default.

- **Cleaner session rows.** In the full layout the project's icon now sits beside its
  name, so the title line holds just the agent and the title. The `+adds -dels` count
  is gone from the row: it measured the whole checkout, so sessions sharing a folder
  all showed the same number. The session info panel still shows those totals beside
  the branch.

- **Comments in the browser** ([design](docs/design/browser-annotations.md)). The
  browser toolbar's Comment button works like Comment mode on a design: hover to
  outline an element, click it, and write what should change. The comment cites the
  page's address, the element's selector and the start of its text, and goes with your
  next message to the agent. macOS for now.

- **Saved drafts** ([design](docs/design/inbox.md)). ⌘S in the composer keeps the prompt
  for later with its attachments and empties the composer. A Drafts tab above the composer
  opens into the list, and the Drafts tab of the command palette (⌘K, or `/drafts`) shows
  and searches it too. Click a draft to bring it into any project or chat, below whatever
  you've already typed there. Drafts stay on this device
  and survive a restart. With nothing to save, ⌘S still saves the open file.

- **Select several sessions** ([design](docs/design/inbox.md)). ⌘-click toggles a row in
  the sidebar and ⇧-click takes a range (Ctrl on Windows and Linux). Right-click the
  selection to regenerate titles, pin, snooze or settle all of it, or use the Settle
  shortcut. Each action is one toast, and ⌘Z takes back the whole action.

- **Regenerate title** ([design](docs/design/inbox.md)). The session menu can ask for a
  new title from the session's first request and its latest ones. It replaces any title,
  including one you wrote, so the toast and ⌘Z can put the old one back. The branch keeps
  its name. Settings → General → Thread naming picks the model.

- **Image thumbnails in sent messages.** Images keep their thumbnail in the message
  instead of leaving only a chip in the text.

- **Fixes.** A pull request an agent opens now attaches to its session when the command
  starts with `cd` or a later step fails. Toasts no longer cover the composer's send button. opencode's model probes
  no longer walk your home folder, which made macOS ask for access to other apps' data
  and Google Drive. The add-project palette's ⌘⏎ button names the folder it will add.
  Double- or triple-clicking and dragging keeps selecting whole words or elements in
  the transcript.

## 0.3.0

Builds are still unsigned (see 0.2.0 for how to open them the first time).

- **Direct Link** ([design](docs/design/remote-control.md)). One computer can now drive
  another without the cloud in between: pair them once with a code or QR, then start
  and follow sessions on the other machine from this one. The connection is
  end-to-end encrypted (Noise) and goes straight between the two computers, over your
  local network or a tailnet. Remote access is off until you turn it on in Settings →
  Remote access, which also lists paired devices, approves new ones, shows an audit log
  and adds a titlebar pill while a device is connected. Each device gets only the
  scopes you grant it. Hosts on the same network show up by themselves (Nearby), and
  a host that changes address is found again. Headless machines use
  `halterio remote status|enable|disable|pair|nearby|list|revoke|audit`.
- **Mesh** ([design](docs/design/mesh.md)). Agents can start and follow work on your
  other computers (signed-in devices and Direct Link hosts), see which are online and
  how busy they are, and pick one. Settings → Devices → Mesh decides whether agents
  may do this at all and which devices take their work; the device that receives the
  work enforces it too, so a switch holds even against another computer's agent.
- **Next session that needs you.** ⇧⌘J opens the next session in Needs you, across
  every project; press it again to work through them. On macOS the Dock icon shows how
  many sessions need you and bounces once when one asks a question while Halterio is in
  the background (Settings → Notifications → Dock).
- **Earlier prompts in the composer.** ↑ in an empty composer brings back the last
  message you sent in that chat; keep pressing ↑ and ↓ to step through the others.
- **Open in.** The session card has Open in → Cursor, VS Code, Zed, Terminal or Finder
  for the session's checkout, listing the apps installed on this computer with their
  own icons; ⇧⌘O opens it in the one you used last. In the file preview, the ↗ button
  now offers the same editors, Finder and the default app for that file.
- **One list by default.** New installs organize the sidebar by None (one list, no
  group headers); By attention, By project and By device stay under ⋯ → Organize.
- **Keyboard shortcuts.** ⇧⌘/ (or the command palette) shows every shortcut, including
  the fixed ones, with your custom bindings.
- **Automations** ([design](docs/design/automations.md)). Agent runs that start on a
  schedule (presets, cron, once, in your time zone), when a branch or tag moves, on
  pull request events polled through `gh` (opened, pushed, CI failed, review
  comments, labels, `/halterio` commands), or with Run now. Every run is a normal
  chat, in a fresh worktree by default. Runs report what they found: findings,
  questions and failures land in an inbox and notify; runs with nothing to do are
  archived along with their clean worktree. Missed runs catch up once after a
  sleep; a queue, rate limit and quiet hours keep them in check, and history says
  why a run was skipped. Preflight checks (no new commits, or your own script) skip
  work before any agent starts. Agents can propose automations from any harness,
  and nothing they propose takes effect until you approve the diff. Also
  `halterio automations list|run|enable|disable|runs`.
  A Linear trigger starts a run when an issue is created (in any team or project, or
  the ones you pick); Connect with Linear signs in through the browser, or use a
  personal API key.
  Automations can use tools: add Slack, Linear, Sentry, Notion or any MCP server, and
  its runs get them in every harness. Tokens stay on the device. The page has a
  template gallery (15 templates in six categories) and one page per automation.
- **File chips in chat.** File links in agent replies now show as chips: the file's
  icon and name, plus the line (`shell.rs · L4360`) when one is given. A path written
  in plain text (`see crates/ui/src/lib.rs:42`, an absolute path, `~/notes.md`) becomes
  a chip too when the file exists on this device. Clicking a chip opens the file in
  that chat's side pane, at the line when one is given.
- **Questions with previews.** When an agent asks a question, each option shows its
  description and preview.
- **Copying from chat.** A selection copied from the transcript keeps its markdown
  (headings, lists, code fences); a one-line code item copies as the line itself.
  Drag-selecting in a field or code block scrolls sideways, and ⌘-click opens links.
- **Composer.** Sessions keep the new-session composer box, and the strip of attached
  images grows with the composer instead of blinking.
- **Devices.** Remove stale devices from Settings → Devices.
- Pull requests count every changed file.

## 0.2.0

The first Halterio release. It includes everything under 0.1.0, which was never
published on its own. Builds are unsigned: on macOS, right-click the app and choose
Open the first time (or run `xattr -dr com.apple.quarantine /Applications/Halterio.app`);
on Windows, choose More info → Run anyway in SmartScreen.

- **Sign-in and sync.** Halterio has its own edge (Cloudflare) and WorkOS project.
  Signing in is optional; once signed in, every computer in the same workspace shows
  up under Settings → Devices and in the sidebar, and you can start and follow agent
  sessions on any of them. Headless machines sign in with `halterio login`.
- **Updates and installs.** The updater and `install.sh` read releases from Halterio's own
  edge.
- **New sidebar and shell** (Phase 1): theme roles and an opt-in Halterio Night family,
  a theme-authored sidebar gradient, three-line thread rows with diff stats and status
  words, grouping by attention (Needs you / Running / Recent), an agent usage card in
  the footer, accessible names and keyboard navigation, and a ⋯ menu to show or hide
  nav rows and line counts. ⌘K opens the command palette centered; the titlebar
  search field is gone.
- **New-session canvas:** theme glows, a session card, and the side pane, explorer and
  terminal before the first message.
- **Design canvas:** agents write clickable HTML designs under `designs/`; comment on an
  element, edit text in place, tweak values, and lay out a project's designs on one
  board.
- **Computer Use** on macOS and Windows (engine, MCP tools, Settings page,
  `/computer-use`), with an app mode and protected apps on Windows.
- **Pull requests:** scopes per project, custom project icons and an agent-update pill.

## 0.1.0 (not released)

First version.

- The default edge is unresolvable until Halterio deploys its own.
- New butterfly "H" brand mark (`dist/halterio-mark.svg`) on a deep indigo app tile.
- Left out the iOS app, mobile core, landing site and media.
- Documentation: README, architecture §10, implementation plan, sidebar / remote-control
  / mobile designs, development and edge guides, contributing, security.
- GPUI and gpui-component are built from Halterio's own copies, via `[patch]`. Cargo
  fetches git dependencies through the git CLI.
- Fixed a test (`halterio-preview` login mux) that didn't build on Windows.
- Sidebar nav under the project filter: New session, Automations, Pull requests (with
  an open-PR badge) and Code review, all scoped to the selected project or to all
  projects. Code review lists sessions with uncommitted changes or an open PR;
  Automations is an empty page until Phase 4. The footer Pull requests button is gone.
- The Archived shelf is now **Settled**, docked at the bottom of the sidebar.
- Simulators side pane, after t3code's Device panel: iOS Simulators and Android Emulators
  live in the session side pane, with a three-step setup (device hub, platform checks,
  agent access). The engine installs and supervises Expo Device Hub on demand; agents get
  `simulator_list`, `simulator_open`, `simulator_screenshot` and `simulator_close` when
  allowed.
