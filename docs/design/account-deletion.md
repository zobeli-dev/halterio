# Deleting an account

Decided 2026-12-27. Someone with a Halterio account can delete it, and everything Halterio's server
keeps for them, without writing to anyone. Both app stores ask for this. It is built in steps (§5) and
stays off until it has been tried on staging: **nothing deletes an account yet**.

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

A workspace with other members stays, with their data in it. If the person is its only admin, another
member becomes one first.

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

## 5. Order of work

1. **The list of rooms** (§3, §4). In place.
2. **One deletion, from start to end**: a fresh sign-in starts it; a machine's token never can. It ends
   every sign-in, and leaves a lasting mark that the account is deleted, so that an access token that
   still counts, or a computer that comes back, can't make its data again. It remembers what is done
   and goes on after a failure.
3. **Rooms, backups, tool output, tickets, bot, webhooks.** A room's alarm goes before its data, or it
   would write the backup again.
4. **Cloud**: machines first, as the person chose, while the connection still works. If the provider
   refuses, deleting goes on and names what is left there. Then running workflows, the Cloud account,
   its index rows, the vault.
5. **WorkOS**: memberships, admins, empty workspaces, and the account last.
6. **The page, the rows in the apps, the privacy policy**, and a trial on staging with a real account:
   every store in §2 is checked to be empty.
