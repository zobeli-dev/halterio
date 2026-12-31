# Deleting an account

Decided 2026-12-27. Someone with a Halterio account can delete it, and everything Halterio's server
keeps for them, without writing to anyone. Both app stores ask for this. It is on in production and on
staging since 2026-12-29 (`ACCOUNT_DELETION` in `edge/wrangler.jsonc`), after a trial on staging (§6).
On a server of your own it stays off until you set that to `on`; run the sweep (§4) first.

## 1. What a person sees

- One page, `https://halterio.com/delete-account`. It can be read signed out. The desktop app, both
  phone apps, the web app and the website's account page have a **Delete account** row that opens it.
- It says what goes, what stays, and what can't be undone, then asks for a **fresh sign-in**, made for
  this alone.
- It happens **at once**, with no waiting time to change one's mind. It takes a quarter of an hour as a
  rule and 30 days at most; the page shows how far it is, and says when it is done.
- **Machines in the person's own cloud account** are listed by name, each with the warning that work
  that isn't pushed is lost with it. The person says whether to delete or keep them. Neither is picked
  beforehand: deleting can lose work, and keeping costs money every month. One that is kept stays as it
  is, and the provider bills it: nothing stops it any more when it is idle. Halterio forgets it and lets
  go of the account there. A machine on Halterio's own account always goes. One that is being deleted
  already isn't asked about.
- **Only what the person said to delete is deleted.** If a provider won't delete a machine, or one was
  made after they had chosen, the rest goes on. The page then says what kind of machine is left where,
  and what the provider calls it, not its name here: whoever has the page's link can see that. It also says where one **may** be: a machine that was being made when the provider
  stopped letting Halterio in, so that nobody knows whether it was (`unsure`).
- The Halterio app on **GitHub** stays installed until the person removes it there. Halterio's access
  through it is deleted.
- Computers and phones that were signed in are signed out. **What is on them stays**: chats, projects
  and settings on a computer aren't the server's to delete.

## 2. What is deleted, and where it is

| Data | Where | Found by |
| --- | --- | --- |
| Chats | `ChatRoom`, backup `backup/chat2/{object id}/{user}/` | the list of rooms (§3) |
| Chats from before `chat2` | `SessionRoom`, backup `backup/{chat id}/{user}/` | the list of rooms |
| Computers' relay rooms, waiting messages | `DeviceRoom` | the list of rooms |
| Sidebar, projects, push targets, by workspace | `RegistryRoom` `reg1/{org}/{user}`, backup `backup/registry/{object id}/` | the list of rooms, and by name (§3) |
| Preview addresses, by workspace | `PreviewRoom` `preview1/{org}/{user}` | the list of rooms, and by name |
| Unused connection tickets | `RegistryRoom` `tkt1/{hash of the user}` | its name |
| Tool output and changes | R2 `blob/{user}/` | its name |
| Cloud: computers, sandboxes, connections, use, settings | `CloudAccount` `cloud1/{org}/{user}` | by name; the Cloud index alone isn't enough, since settings are kept there before anything is made |
| The bot's links, tasks and app tokens; webhooks; which machine is whose | `BotIndex`, `CloudIndex` | the person's rows |
| Keys and sign-ins kept for Cloud, the devices that may use them, the log of that | the vault (`forgetPerson`), which also ends sign-ins at a Cloud provider | the person's id |
| Devices, sign-ins, the account lock, the list of rooms | `RegistryRoom` `acct1/{user}` | its name; goes last |
| The account, and workspaces nobody else is in | WorkOS | the person's id |

A chat's backup is under its owner's id since 27 December 2026, because the apps make the ids of chats:
once a room is erased, somebody else may have one of the same id, days before the backups go. The place
from before that, without the owner, is deleted as well, and with the first new backup.

A workspace with other members stays, with their data in it. If the person is its only admin, the
member who has been in it longest becomes one first. An invitation nobody accepted isn't a member.

What stays: the mark that the account is deleted (a random id and two dates, in a room named after a
hash of the user's id), for good, so that nothing of it can come back; the parameters and answers of
the work, which hold the ids of the user, their workspaces, rooms and machines, for a month; and what Cloudflare can restore of a room's storage, for up to 30 days.

## 3. The list of rooms

The apps make the ids of chats and devices, and a chat's row leaves the sidebar 30 days after the chat
is deleted, while its room and backup stay. So the server had no way to name every room of one person.

Now each room keeps itself on a list in its owner's directory room, by its object id
([owned-rooms.ts](../../edge/src/owned-rooms.ts)), once. A **new** room is listed before it is anybody's:
if that can't be done, nothing begins (503, and the apps try again). A room from **before the list** is
listed the next time its owner uses it, in the background. It first notes who its owner is, so that if
the rest fails, the request goes on, a later one tries again, and the sweep (§4) finds it if nobody
comes back.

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
  workspaces the person is or was in are found by name (§3), with one exception: the directory room
  remembers the last 32 workspaces, so the sidebar of one that a person left long ago, and never opened
  since the list, isn't found. Nobody can open it either. A chat, session or device room without
  an owner needs a look before the first deletion on that server: `--ids` prints them, and
  `--ownerless <n>` says that this many have been looked at.
  **A device room without an owner is empty.** Its socket, its sidecar slots and its nudges all refuse
  until it has one, and did in every version of `device-room.ts`; but asking about a device that never
  connected (`/status`, a client's `/ws`) already makes the room, with empty tables. So those can be
  counted in without opening them. Chat and session rooms can't.
- **failed**: the room couldn't be asked. Run it again.

It ends with **Ready** and exit code 0 only when nothing is left to do. That has to have happened once
before deleting is turned on there.

## 5. How it runs

**The routes** are in [account-deletion.ts](../../edge/src/account-deletion.ts), for a person's own
sign-in, never a machine's token:

- `GET /account/deletion`: the Cloud machines to ask about. If any workspace's can't be listed, 503.
  Each comes with what its provider calls it, and with its workspace if there are machines in more than
  one: two may have the same name here.
- `POST /account/deletion` `{confirm: "delete my account", keep, delete, code, codeVerifier, id}` starts it.
  The page makes up the `id`, one for each sign-in made for this, so it can ask how it went even if it
  never hears the answer.
  Every machine must be in one of the two lists, and every one to keep must still be there; otherwise
  409 with the machines there are now. `code` and `codeVerifier` are what a WorkOS sign-in with
  `max_age=0` came back with a moment ago. The edge trades the code in itself. It must be
  the same person's, and the access token that comes back must say they proved who they are in the last
  quarter of an hour (`auth_time`, which a refresh doesn't move): `max_age` is only what the page asked
  for. The bearer token isn't enough: one that was copied would do, and it says nothing about when its
  owner last signed in.

  Then the deletion asks the directory room for **the claim**. One deletion has it at a time, for a
  quarter of an hour, and only that one can begin: a second one is told so (409 `under_way`), or is
  given the id of the one that has begun. With the claim, each Cloud is **held** (below), which looks at
  the answers once more: if a machine was made or began to go since, that is a 409 too. So is a sandbox
  that is just being exchanged for a bigger machine (`busy`), since its disk is about to go. The work and
  the mark only begin with every Cloud held. If they don't, the claim is dropped and the Clouds are let
  go. Starting the work can fail and still have started it, so dropping the claim says whether the
  deletion has begun: then the Clouds stay held, and the answer is its id as usual. If the directory
  can't be asked, they stay held too, and the person is told that it isn't clear yet (503 `unsure`).

  **An `id` gets the claim once, ever.** The work of a deletion that was called off can still turn up,
  much later, with the answers it was given. If its `id` had the claim again by then, it would begin in
  the new one's place and could delete a machine the person has since chosen to keep. So the directory
  room remembers each `id` that had the claim, until it is emptied, and one that comes back is a 403
  `sign_in_again`. A second request under the `id` of one that is under way changes nothing about it: it
  only calls off a claim it was given itself, and once the deletion has begun, it gets its `id`.
- The website stands in between ([delete-account.ts](../../site/delete-account.ts)). It keeps the unspent
  code in an encrypted cookie, for the person who was signed in when they asked and with the `id`. The
  page sends back whom it shows and that `id`. If somebody else has signed in since, or the same person
  has confirmed again, nothing is asked of the edge: a tab that was left open deletes nobody.
- `GET /account/deletion/{id}`: `running`, `done` (with `left`, machines a provider wouldn't delete),
  `failed`, or `not_begun` when the claim was over before the work got to it and nothing was deleted, for
  whoever has the random id that starting it answered. No sign-in works by then. It answers with
  `ACCOUNT_DELETION` off too, since what has begun goes on. **A 404 says nothing about the account**: the
  work may not be there yet, or it ended over 30 days ago. Only `not_begun` means that nothing was
  deleted, and only then does the page say so. The page has the `id` in its address from before it asks,
  so a reload at any moment leads back to it.

**The work** is a Workflow, [deletion-workflow.ts](../../edge/src/deletion-workflow.ts), so it survives
restarts, and each step can run again:

1. **The mark** goes into the directory room in place of the claim, and every sign-in ends. Without the
   claim there is no mark, and the work stops here. Every request, token refresh and open socket asks
   that room about its sign-in, a machine's token too, and hears that it has ended. From then on no new
   room is listed, so none begins.
2. **The Clouds are held** ([leaving.ts](../../edge/src/cloud/leaving.ts)), now for good. They do nothing
   by themselves any more but go on with deletes that had begun. Otherwise a sandbox that has been
   stopped for its seven days, or whose computer goes, would be deleted though the person keeps it. Nor
   is anything made, disconnected, exchanged or turned off for whoever asks: a delete of a machine that
   isn't on the list to delete is refused where deletes begin, also one that was let in before and got
   there late. A Cloud takes the directory's word for which deletion to listen to. One that is held and
   hears nothing more asks it after a quarter of an hour, and lets go only when that deletion can't begin
   any more. While it can't ask, it stays held. A resize that exchanges the machine asks its Cloud right
   before it deletes the old one. One whose start seemed to fail was given up, and may do so no more: by
   the time it comes after all, the person may have been told that they keep that machine.
3. **A wait of eleven minutes**, for what was let in just before: an answer about a sign-in counts for
   one, a request's body is in after two, and connecting a Cloud provider in the browser takes ten. Where
   accounts can be deleted, someone whose sign-in can't be checked gets a 503 for everything, reads too:
   some of those leave something behind, such as who a room or a vault belongs to. Two things go on
   without an answer. A token refresh does, because WorkOS has spent the old token by then and refusing
   the new one would sign the person out; whatever is asked with the new one is checked. And a socket
   that is open stays open until the next check, at the latest until its room is emptied, which closes it.
   A token that names no sign-in is asked about as a machine's is, on requests and on sockets: only
   deleting the account ends it.
4. The bot's and the webhooks' rows.
5. **Cloud**, while the connections still work. The machines to delete are deleted as they always are,
   with the same retries; the others aren't touched. The work looks in for ten minutes and then for six
   hours, or until a provider doesn't let Halterio in any more, and notes what is left. Then the Cloud
   accounts, their index rows and the vault are emptied.
6. **The rooms**, those found by name and then everyone on the list. Each says where its backups are,
   and that is noted, before it closes its sockets and deletes its alarm and storage. Then it starts anew
   ([erase.ts](../../edge/src/erase.ts)), which ends whatever was still under way in it, a big upload for
   one. It leaves the list once that is done.
7. **WorkOS**: the person leaves each workspace. Who is in it is read right before, and its only admin
   hands it over first. The user is deleted; then each workspace they were in is looked at once more. One
   nobody is in goes, with its invitations. One without an admin gets one: somebody who was leaving too
   may have been handed it.
8. **The directory room**, down to the mark and the notes, at a moment when the list is empty. If a room
   from before the list was added meanwhile, step 6 comes first again.
9. A minute later the backups and tool output, so that a backup that was being written the moment its
   room was emptied goes too. The notes go last.

**The notes** are a table in the directory room: the workspaces, where erased rooms had their backups, and
the machines that are left. The work learns these from what it then deletes, and starting it over forgets
what its steps had answered.

A step that fails is tried again for about a week. After that the page says `failed`; find the
instance with `npx wrangler workflows instances list halterio-account-delete`, and once the cause is
gone, `npx wrangler workflows instances restart halterio-account-delete <id>` runs it from the start.

## 6. Order of work

1. **The list of rooms** (§3, §4). In place.
2. **The deletion** (§5) of everything but Cloud. In place.
3. **Cloud**, and the vault. In place. The vault is deployed before the edge.
4. **The page, the rows in the apps, the privacy policy**, and a trial on staging with a real account:
   every store in §2 is checked to be empty. Then `ACCOUNT_DELETION` goes `on`. Done on 2026-12-28: three
   accounts went to the end, after a fix to the last step (#27). They had no Cloud machine and no connected
   provider, so that part has only its tests behind it.
