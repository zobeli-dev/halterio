# Notification hook (IM38)

Run a command or call a URL each time Halterio shows a desktop notification, so a
person can forward "a run finished" or "an agent is waiting on you" to a phone push
service, a chat channel, a smart light or their own script. Idea from Traycer
(docs/IMPROVEMENTS.md, IM38).

## What the person sees

Settings → Notifications → **When a notification fires**, under Desktop:

- **Run a command**: a program and its arguments, for example
  `~/bin/on-notification --quiet`.
- **Call a URL**: `https://…`, or `http://localhost…` / `http://127.0.0.1…`.
- **Save** appears while a field differs from what is saved; **Send test** runs the
  saved hook once and says how it went on the card ("The command ran. The URL
  answered 200.").

Both empty (the default) is off. The card only shows on a computer that shows
notifications; it is hidden on Cloud computers.

## When it fires

Exactly when a desktop banner is posted. Every banner the engine posts goes through
`notify_hook::post` (`crates/engine/src/notify_hook.rs`), from three places:

| Where | Banners | `kind` |
| --- | --- | --- |
| `desktop_notify.rs` | run finished / waiting on your input / run failed | `done` / `request` / `attention` |
| | a bug's digest ("Checkout: 1 needs you") | `request` |
| | connection unavailable | `attention` |
| | agent updates available | `notice` |
| `automations/host.rs` | an automation run waiting on input | `request` |
| | other automation notices (finished, failed, paused, change to approve) | `notice` |
| `managed_tray.rs` | "Halterio is still running" | `notice` |

So "Desktop notifications" off, a session's notification level, "Not for the session
you’re viewing" and the rest all hold the hook back too. Only desktop engines post
banners (`desktop_notify::enable`): servers and Cloud computers never fire a hook
and refuse to store one. `HALTERIO_DISABLE_NOTIFICATIONS` silences only the OS banner,
not the hook.

## What the hook gets

The same JSON object, on one line, on the command's standard input and as the URL's
POST body (`Content-Type: application/json`):

```json
{"kind":"request","title":"Fix the build","body":"Waiting on your input",
 "chatId":"5f0c…","link":"halterio://notification/5f0c…","test":false}
```

The command also gets `HALTERIO_NOTIFY_KIND`, `_TITLE`, `_BODY`, `_CHAT_ID`, `_LINK`
(empty when there is none) and, for Send test, `HALTERIO_NOTIFY_TEST=1`. `chatId` is
null for banners about no session (agent updates keep their `link`).

## Security

The hook runs code on this computer, so the rules are strict:

- **Only this computer’s app sets it.** `GetNotifyHook`, `SetNotifyHook` and
  `TestNotifyHook` are `LocalOnly` in the Direct Link policy, refused by the account
  relay (`notify_hook::refuse_over_relay`, wrapped around both the relay service and
  the Direct Link service), not in `rpc.rs::forwardable`, and not an MCP tool. A
  paired phone, the web app, another computer or an agent tool can’t read, set or test
  it. (An agent running as this user could still edit files in the data folder, as it
  could edit any of the user’s startup scripts; that is not a new capability.)
- **Stored for this user only.** `notify-hook.json` in the engine’s data folder,
  written with mode 0600 and never synced. On Unix a file that other users could
  write (group or world writable, or another owner) isn’t run until it is saved again
  from Settings.
- **The notification is data, never code.** The command is split into a program and
  arguments by Halterio (`split_command`: shell-style quotes on Unix, double quotes
  and literal backslashes on Windows; no variables, globs, pipes or `;`) and started
  directly, never through `sh` or `cmd`. Titles and bodies, which agents and
  repositories influence, reach it only through the variables and standard input,
  never its command line. A command that wants a shell writes `sh -c '…'` itself and
  reads `"$HALTERIO_NOTIFY_TITLE"`, which a shell expands as a value, not as code.
  Only a leading `~/` in the program is expanded.
- **Bounded.** A command has 30 s, then it and its process group are killed. At most
  two commands and two URL calls run at once; a notification that finds them busy
  skips that part and logs it. Output (its last 2 KB) goes to the engine log.
- **URLs.** `https` anywhere, `http` only to loopback (`localhost`, `127.0.0.0/8`,
  `::1`). 10 s timeout, no redirects, no retry, no credentials or cookies added; the
  system proxy is skipped for loopback.

## Not done

- One hook per computer; no per-kind filter (the script can check `kind`).
- No hook for the banners the app posts itself, which it does only for an engine
  that doesn’t post its own (no `desktop-notifications-v1` capability). Such an engine
  doesn’t know the hook’s RPCs either.
- Servers and Cloud computers: no banners, so no hook.
