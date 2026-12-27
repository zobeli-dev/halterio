# Deleting an account

Decided 2026-12-27. Someone with a Halterio account can delete it, and everything Halterio's server
keeps for them, without writing to anyone. Both app stores ask for this. It is built in steps (§6) and
stays off (`ACCOUNT_DELETION` unset, so the routes answer 404) until it has been tried on staging:
**nothing deletes an account yet**.

## 1. What a person sees

- One page, `https://halterio.com/delete-account`. It can be read signed out. The desktop app, both
  phone apps, the web app and the website's account page have a **Delete account** row that opens it.
- Deleting asks for a **fresh sign-in**, then says what goes, what stays, and what it can't undo.
- It happens **at once**, with no waiting time to change one's mind. It takes minutes as a rule and 30
  days at most; the page shows how far it is, and says when it is done.
- **Machines in the person's own cloud account** are listed by name, each with the warning that work
  that isn't pushed is lost with it. The person says whether to delete or keep them. Neither is picked
  beforehand: deleting can lose work, and keeping costs money every month.
- Computers and phones that were signed in are signed out. **What is on them stays**: chats, projects
  and settings on a computer aren't the server's to delete.

## 2. What is deleted, and where it is

| Data | Where | Found by |
| --- | --- | --- |
| Chats | `ChatRoom`, backup `backup/chat2/{object id}/` | the list of rooms (§3) |
| Chats from before `chat2` | `SessionRoom`, backup `backup/{chat id}/` | the list of rooms |
| Computers' relay rooms, waiting messages | `DeviceRoom` | the list of rooms |
| Sidebar, projects, push targets, by workspace | `RegistryRoom` `reg1/{org}/{user}`, backup `backup/registry/{object id}/` | the list of rooms, and by name (§3) |
| Preview addresses, by workspace | `PreviewRoom` `preview1/{org}/{user}` | the list of rooms, and by name |
| Unused connection tickets | `RegistryRoom` `tkt1/{hash of the user}` | its name |
| Tool output and changes | R2 `blob/{user}/` | its name |
| Cloud: computers, sandboxes, connections, use, settings | `CloudAccount` `cloud1/{org}/{user}` | by name; the Cloud index alone isn't enough, since settings are kept there before anything is made |
| The bot's links, tasks and app tokens; webhooks | `BotIndex`, `CloudIndex` | the person's rows |
| Keys and sign-ins kept for Cloud | the vault | the person's id |
| Devices, sign-ins, the account lock, the list of rooms | `RegistryRoom` `acct1/{user}` | its name; goes last |
| The account, and workspaces nobody else is in | WorkOS | the person's id |

A workspace with other members stays, with their data in it. If the person is its only admin, the
member who has been in it longest becomes one first. An invitation nobody accepted isn't a member.

What stays: the mark that the account is deleted (a random id and two dates, in a room named after a
hash of the user's id), for good, so that nothing of it can come back; the parameters of the work,
which hold the user's id, for a month; and what Cloudflare can restore of a room's storage, for up to
30 days.

## 3. The list of rooms

The apps make the ids of chats and devices, and a chat's row leaves the sidebar 30 days after the chat
is deleted, while its room and backup stay. So the server had no way to name every room of one person.

Now each room keeps itself on a list in its owner's directory room, by its object id
([owned-rooms.ts](../../edge/src/owned-rooms.ts)): once, the next time its owner uses it, in the
background. It first notes who its owner is, so that if the rest fails, the request goes on, a later one
tries again, and the sweep (§4) finds it if nobody comes back.

Rooms named by workspace and person (`reg1`, `preview1`, `cloud1`) are also looked up **by name**, for
every workspace of the person that WorkOS, their directory room or the Cloud index knows.

## 4. Rooms from before the list

A room nobody opens again doesn't add itself. `edge/scripts/owned-rooms.mjs` asks Cloudflare for the
id of every room, and the edge whether each is on its owner's list. It never sees who that is.
Cloudflare keeps no names of rooms, only these ids, so there is no shorter way.

```bash
cd edge
openssl rand -hex 32                                # a key, for this only
npx wrangler secret put MAINTENANCE_KEY             # that key; add --env staging for staging
export MAINTENANCE_KEY=…                            # the same key
export CLOUDFLARE_ACCOUNT_ID=… CLOUDFLARE_API_TOKEN=…   # a token that may read Workers scripts
node scripts/owned-rooms.mjs --script <worker name> --url https://<your-edge>           # only looks
node scripts/owned-rooms.mjs --script <worker name> --url https://<your-edge> --write   # lists them
npx wrangler secret delete MAINTENANCE_KEY          # closes the route again
```

- **listed**: on its owner's list. **unlisted**: has an owner, and `--write` puts it there.
- **none**: knows no owner. Among registry and preview rooms that is expected: the directory and ticket
  rooms are of that class, and a room from before the list doesn't know its own name. Those of
  workspaces the person is or was in are found by name (§3). A chat, session or device room without
  an owner needs a look before the first deletion on that server: `--ids` prints them, and
  `--ownerless <n>` says that this many have been looked at.
- **failed**: the room couldn't be asked. Run it again.

It ends with **Ready** and exit code 0 only when nothing is left to do. That has to have happened once
before deleting is turned on there.

## 5. How it runs

[account-deletion.ts](../../edge/src/account-deletion.ts). `POST /account/deletion` with the words
`delete my account` starts it, from a person's own sign-in (never a machine's token) that WorkOS says
began less than ten minutes ago. The page gets such a sign-in with `max_age=0`. The answer is a random
id; `GET /account/deletion/{id}` says `running`, `done` or `failed` to whoever has it, since no sign-in
works by then.

The work is a Workflow, so it survives restarts, and each step can run again:

1. **The mark** goes into the directory room, and every sign-in ends. Every request, token refresh and
   open socket asks that room about its sign-in, a machine's token too, and hears that it has ended.
   Such an answer counts for a minute, so the work waits two before it deletes anything.
2. The bot's and the webhooks' rows; every room on the list, then the ones found by name; tool output.
   A room closes its sockets, and deletes its alarm, its storage and its backup, in that order.
3. Workspaces and the user, at WorkOS.
4. The rooms once more, for a backup that was being written the moment its room was emptied, and the
   directory room, down to the mark.

A step that fails is tried again for about a week. After that the page says `failed`; find the
instance with `npx wrangler workflows instances list halterio-account-delete`, and once the cause is
gone, `npx wrangler workflows instances restart halterio-account-delete <id>` runs it from the start.

## 6. Order of work

1. **The list of rooms** (§3, §4). In place.
2. **The deletion** (§5) of everything but Cloud. In place, switched off.
3. **Cloud**: machines first, as the person chose, while the connection still works. If the provider
   refuses, deleting goes on and names what is left there. Then running workflows, the Cloud account,
   its index rows, the vault.
4. **The page, the rows in the apps, the privacy policy**, and a trial on staging with a real account:
   every store in §2 is checked to be empty. Then `ACCOUNT_DELETION` goes `on`.
