# Message search (IM5)

The command palette finds sessions by what was said in them, not only by their
title, project, branch, device or pull request. Type two or more characters and a
**Messages** section lists, under the title matches, the sessions whose saved
messages contain every word, each with its best match as a one-line excerpt.
Opening one opens the session with Find in session on the query, so the match is
on screen.

## What is searched

- The text parts of user and assistant messages. Not reasoning, tool calls, tool
  output, images, or system rows.
- Every session whose snapshot this computer's engine holds: the ones it hosts,
  and the ones from other computers it has opened. Sessions on other computers
  that were never opened here, and Cloud computers' sessions, are not searched
  (v1). `SearchMessages` is device-addressable (`targetDeviceId`), so a later
  version can ask another computer; nothing fans out today.
- A session in Recently deleted keeps its rows but isn't returned; restored, it
  is found again. Delete now (and the 30-day purge, and an immediate delete)
  removes its rows.
- Side chats are indexed, but the palette lists only top-level sessions, as the
  title search does.
- Each word matches as a word prefix (`deplo` finds “deployed”), case and accents
  folded (`cafe` finds “café”). Text in scripts without spaces between words
  (Chinese, Japanese) matches only from the start of a run.

## The index

`crates/engine/src/message_index.rs`.

- An SQLite FTS5 table in its own file, `search.db`, beside `docs.sqlite3` in the
  profile's store. It's a cache: delete it, or change `SCHEMA_VERSION`, and it is
  rebuilt from the snapshots. A damaged file is thrown away and rebuilt. The
  bundled SQLite (rusqlite `bundled`) has FTS5; no new dependency.
- One row per message: the text (cut at 32 KB), the session and entry ids, the
  author and the time. An `indexed` table keeps, per session, the snapshot's
  `saved_at` it was indexed from.
- No memory while idle: every operation opens a connection and closes it. One
  operation runs at a time.

## When it is updated

- **When a run goes idle.** The engine follows the sessions it runs
  (`SessionsEngine::watch_sessions`); two seconds after one leaves Working it is
  indexed again, from its live doc when it's open here, else from its snapshot.
  A run that starts again before then waits for its own end. Only messages that
  are new or changed since the last time are written (each indexed message
  keeps a fingerprint of its text), so a turn's end costs that turn, not the
  whole session. Nothing happens on the 1 s snapshot flushes.
- **At start (the backfill).** Ten seconds after the engine starts, every session
  in the workspace whose snapshot's `saved_at` differs from the stamp it was
  indexed at is indexed again, one at a time on the blocking pool. Then, if the
  replica has heard the account, rows of sessions that are neither in the
  workspace nor in the trash are dropped. Until the backfill is done,
  `SearchMessages` says `indexing` and the palette shows “Indexing…” and asks
  again every 2 s.
- **Purge.** `DocHost::purge_chat` removes a session's rows.

A session another computer runs is indexed here at the next start, from the
snapshot this computer saved when it last had it open.

## The RPC

`SearchMessages {query, limit?}` → `{hits: [{chatId, entryId, author, createdAt,
snippet, ranges, matches}], indexing}` (`halterio_proto::message_search`). Best
first: each session's best message by BM25, ties to the newer one; `matches`
counts the session's matching messages among the best thousand. Direct Link
scope: Observe, as the transcript watch. Forwardable, not refused over the
account relay: it reads message text, which the relay's session rooms carry
anyway.

## The palette

`crates/ui/src/shell/command_palette/message_search.rs`.

- Under All and Sessions, after the title matches, leaving out the sessions the
  title matches already list. Two characters or more, 80 ms after typing pauses,
  as the file-contents search.
- A row: the session title, “You:” or “Agent:” and the excerpt with the matched
  words marked (cut to keep the match in view), how many messages match, and
  when the best one was written.
- An engine older than this app answers `UnknownMethod`: the section stays away
  without a message. Other failures show “Couldn’t search messages” in the
  section header.

## Cost

Measured 2026-11-21 on a Boat sandbox (Linux, 8 vCPU), `release-tests` builds of
the engine before (`feat/open-work-2026-11` at 93d0e8c2) and after, on a data dir
of 300 sessions made by `scripts/engine-seed-sessions.mjs` (each one turn of the
bundled replay, about 54 KB of message text per session; 74 MB in all).

- Backfill of 300 sessions with no index: 1.1–1.3 s wall, about 1.1 s CPU, once,
  starting 10 s after the engine. With the index in place, a start checks the
  stamps in about 0.13 s.
- `search.db` is the message text plus about 30% (21 MB, next to a 28 MB
  `docs.sqlite3`).
- Cold start (`scripts/engine-cold-start.mjs`, medians of 8, three alternating
  rounds): ready at 32/32/32 ms after, 30/32/32 ms before. Nothing of the index
  runs before the 10 s delay.
- Idle memory (anonymous RSS sampled 20–120 s after start, three runs each):
  38.0 MiB on average after, 42.8 MiB before. The backfill's memory is handed
  back (`malloc_trim` on glibc). Idle CPU after the backfill is the same.
- Soak (`scripts/engine-soak.mjs`, 20 runs, two each): slope 0.48 and 0.40
  MiB/run after, 0.55 and 0.58 before; final footprint 28.0 and 27.9 MiB after,
  28.8 and 28.3 before.
- The engine binary grows by about 175 KB.
