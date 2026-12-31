# Mesh

Status: M1 and M6 implemented (2026-10-28); M2 with Direct Link RC3a and M3 (2026-10-29). Tasks **M1–M6** below and in
[IMPLEMENTATION_PLAN.md](../IMPLEMENTATION_PLAN.md#mesh).

Mesh is the name for one agent running work on the user's other machines. A chat on the
laptop starts a side chat on the desktop, the desktop's Claude Code or Codex does the
work in the desktop's checkout, and the laptop's agent reads the reply, steers it, and
collects the result, all from one session.

Mesh starts new work on another machine, and an agent may do it. Taking a session the
person already has to another computer, with its conversation and its commit, is
[Continue on another computer](continue-on-another-computer.md): only the person starts that.

Moving a session itself, while it works and with its uncommitted files, is
[Session handoff](session-handoff.md).

## 1. What already worked

The routing was there before Mesh:

```
agent ─ stdio ─ halterio mcp ─ IPC ─ engine A ══ relay (DeviceRoom) ══ engine B ─ harness
                 create_chat {device: B}          targetDeviceId
```

- `create_chat {device}` writes the chat for host B (`Mutate createChat` with that
  `deviceId`). B's engine drains the first prompt and runs the harness there.
- Catalog reads (`list_harnesses`, `list_models`) and transcript reads carry
  `targetDeviceId`, which `crates/engine/src/rpc.rs::forwardable` sends to B through the
  account relay (`crates/rpc/src/device_room.rs`, `LinkCache`).
- Session status comes from the synced registry, so `wait_for_turn` sees B's turn end
  without a relay call.
- A side chat's parent may live on another device: the lanes card lists it under its
  parent like any local child.
- Offline devices fail fast. The registry-dark gate refuses to dial a device with no
  recent presence (`peer …: device is offline (no recent presence)`).

Checked by hand on 2026-10-28 between two signed-in engines on one Mac (a t3 worktree's
dev bundle and `halterio-perf`): a cross-device catalog read took 0.9 s, and
`create_chat {device, harness: "claude-code", prompt, wait: true}` came back with the
remote reply in 5.3 s.

## 2. Gaps found while checking

1. **An agent couldn't see the mesh.** `list_devices` gave no online state, only
   `lastSeenAt`, and nothing said what each device could run. Choosing a host took one
   `list_harnesses` and one `list_projects` per device, and dialing offline devices to
   find out.
2. **Same-named devices.** Every dev bundle on a computer is its own device with the
   computer's name, so `device: "<name>"` was ambiguous and only the full UUID worked.
   Chats accept a unique id prefix; devices didn't.
3. **Agents weren't told.** The server instructions mentioned `device` once, between
   project rules, and never said that a remote child can't see the parent's files.

## 3. M1: what this change adds

All in the MCP server (`crates/mcp`); no engine, RPC or edge change.

- **`mesh` tool** (`crates/mcp/src/mesh.rs`). One call returns every device: `label`
  (the name, plus a short id when names repeat), `local`, `online`, `lastSeenAt`,
  `version`, `working` (chats it is running now, from the synced registry), its
  `projects`, and for each online device the `harnesses` connected there.
  Online devices are probed at once, with an 8 s timeout each. A failed probe is
  reported as `error` on that row, never as a failed call. Offline devices aren't
  dialed, and this device's catalog doesn't cross the relay. Order: this device, then
  online ones, then by name.
- **`online` in `list_devices`.** This device is always online; another device is online
  within 70 s of its last heartbeat, the same window as Settings → Devices.
- **Device ids by unique prefix** (4+ characters, after exact id and exact name), so
  the 8-character ids the tools print work as `device` everywhere.
- **Instructions.** A Mesh paragraph in the server's `initialize` instructions: use
  `mesh`, pass `device` (and a project on it), remote children see only their own
  machine's files, results come back through git or the reply.

## 4. Trust model

Mesh adds no new authority. Every device signed in to the same account is already a
trusted peer with full workspace access (ARCHITECTURE.md, "Remote workspace file trust
boundary"), and a person on device A can already start a chat on device B from the
composer. An agent on A uses the same IPC surface the person does.

What it does change is who starts the work: an agent can now find and use every online
machine without being told about it. M3 gives the person a switch for that.

### M3: the switches

Settings → Devices → **Mesh** has "Let agents start chats on my other devices" (the
account-wide switch) and, per device, "Takes work from agents on other devices". Both
default to on. They live in the synced registry's `preferences` rows: `mesh` holds
`agents`, and `mesh:<deviceId>` holds that device's `takesWork` (the edge allows only
letters and digits in field names, so the device id goes in the row id). Every value is
last-writer-wins on its own, and any device may change any of them, like a rename.
`Mutate {op: setMesh}` writes them; `GetMeshSettings` / `WatchMeshSettings` read them
(`{agents, refusing}`). All three are local only over Direct Link.

The MCP server marks the calls an agent makes with `agentOrigin: {chatId}`. The engine
that takes the call fills in its own device id, so a forwarded call says which device's
agent asked. Enforcement:

- **Every engine, in `EngineRpc::handle`**, before routing: an agent's `createChat` on
  another device, a `run` or `steer` `QueueCommand` into another device's chat, or a
  `QueueMessage` there, is refused when the account switch is off or that device takes
  no work. That covers the agent's own engine, a paired Direct Link host receiving the
  forward (checked against the host's own registry), and the relay.
- **The host, in `DocHost::execute`**: a command carries the marker (`agent` on the
  command entry) through chat sync, so a host refuses a `Run` or `Steer` from another
  device's agent even when no engine checked first. It is marked `rejected` with the
  reason.
- **Every engine, for any call on its agent token** (`crates/engine/src/rpc/agent_gate.rs`,
  security audit 2026-12-05): reaching another device at all (a transcript read, a
  `get_chat`, an interrupt or answer, `run_automation` with `device`) needs the account
  switch on. An agent whose run is held to Read only or Can edit reaches no other device
  and no Cloud computer, switch or not.
- **The MCP server** says no before dialing: `create_chat` checks the switches first,
  and `mesh` reports `enabled` and each device's `takesAgentWork` (and doesn't probe a
  device agents may not use).

A Cloud chat isn't another of the person's devices, so the switches don't apply to it.
An agent working on its own device is never affected. Interrupts and answers to an
agent's question aren't new work and pass. The switches are the person's control, not
a security boundary: an agent with a shell on a trusted device can reach the IPC socket
the way the person can.

### M4: where a side chat runs, in the window

A side chat on another computer than its parent says so; one on the parent's own
computer stays unmarked (`crates/ui/src/side_chat_device.rs`). The text is "on" and the
computer's name as Settings → Devices shows it ("on another computer" when the device
list doesn't know it yet):

- **Lanes card.** The side chat's row gets a muted line "on Studio" under its branch
  line (or under its title when it has no branch of its own).
- **Sidebar.** Side chats are rolled up into their parent's row ("5 side · 1 needs
  you"), so the rollup gets a computer glyph whose tooltip says where they run: "on
  Studio" when all of them run there, "2 on Studio" when only some do, "3 on other
  computers" when they spread over several. A glyph, not the text, so the row's project
  keeps its room; compact rows leave it out. Ordinary sessions don't get it: their hover
  card already names the computer.
- **Tool chip.** A `create_chat` or `create_chats` call to the Halterio MCP server that
  passed `device` reads `halterio · create_chat · on Studio`. The value is resolved the
  way the server resolves it (id, exact name, unique id prefix of 4 or more); a value it
  can't resolve is shown as the agent wrote it. The session doc keeps no tool input, so
  `halterio_doc::sanitize_tool_call` lets exactly that `device` string through for these
  two tools (trimmed, at most 100 characters, at most 32 requests); the prompt stays in
  the host's journal. A session whose host runs an engine older than this keeps the
  plain chip.

### M5: a worktree for a child on another computer

`create_chat { device, project, worktree: true }` needs nothing new: the MCP server
builds the `WorktreeSpec` from the project's own path on that device and sends it with
the first `Run`, which travels to the host like any other; the host makes the
`halterio/<name>` worktree on its own disk when the turn starts
(`doc_host.rs` `materialize_worktree`) and stamps the chat's cwd and branch, which sync
back. `get_chat`'s checkout and `archive_chat { remove_worktree }` already address the
chat's host (`GetChatCheckout` and `RemoveChatWorktree` are forwardable and allowed over
Direct Link).

What changed is the hand-back. The branch exists only on the child's computer, so
"merge with git in your checkout" can't work from the parent's. When the child runs on
another computer than its parent, the parent's report and the wait's `handBack` name
that computer and say to have the child push the branch (or open a pull request), then
fetch it before merging; `archive_chat`'s description says the same
(`halterio_proto::remote_worktree_hand_back`, used by `crates/mcp/src/tools/handback.rs`
and `crates/engine/src/parent_wake.rs`). A pushed branch's commits exist on the remote,
so `remove_worktree` then lets the worktree go. A Cloud child keeps the general text,
since `remove_worktree` doesn't reach it.

Proved by two in-process engines: over the device relay with the real MCP server
(`crates/engine/tests/remote_worktree_on_run.rs`: worktree and branch on B's disk, the
turn run there, the parent's report and `handBack`, the checkout read on B, the
worktree removed on B) and over a Direct Link (`remote_link.rs`,
`a_paired_computer_makes_a_worktree_on_the_host`). A run between two real computers is
still to do.

## 5. Limits

- **Paired computers only as hosts.** A computer this one paired with over Direct Link
  ([remote-control.md](remote-control.md) §6) is in the mesh, but the host only answers
  for its own rows: its own account devices and paired hosts stay out of reach (the
  host's policy denies any other `targetDeviceId`).
- **One level deep.** A chat with a parent can't create chats, on any device.
- **Files don't travel.** A remote child works in its host's checkout, or in a worktree
  of its own there (M5). The prompt carries the context; the result comes back as a
  pushed branch, a PR or the reply.
- **No wake.** A sleeping or closed laptop isn't in the mesh. The agent sees it as
  offline and should pick another host or tell the person.

## 6. Next

| # | Task | Size | Deps |
| --- | --- | --- | --- |
| M1 | `mesh` tool, `online` in `list_devices`, device id prefixes, instructions ✅ | S | — |
| M2 | Paired Direct Link hosts in the mesh: they show in `mesh` and take `targetDeviceId` routing ✅ | M | RC3 |
| M3 | Settings → Devices → **Mesh**: "Let agents start chats on my other devices" (default on) and, per device, "Take work from agents on other devices". Enforced by the host engine on `createChat` and `Run` from an agent origin (the MCP server marks agent calls), not only by the MCP server ✅ | M | — |
| M4 | Mesh in the UI: a device badge on remote side chats in the lanes card and sidebar ("on Studio"), and the device in the `create_chat` tool card ✅ (§4, M4) | S | — |
| M5 | Remote worktrees: O1's `worktree` option on a remote project, so parallel children on another machine get their own `halterio/<name>` checkout ✅ (§4, M5) | S | O1 |
| M6 | Load-aware hints: `mesh` reports each device's working chats, so an agent spreads work to idle machines ✅ | S | — |

M3 should land before Mesh is mentioned anywhere public, since it is the person's only
control over agents using their other machines.
