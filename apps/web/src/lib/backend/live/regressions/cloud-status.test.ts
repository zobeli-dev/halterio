// Regression tests from the protocol review of the live backend (before the first PR):
// each asserts the behaviour a review found missing.
// A send to a session on a Cloud computer: the command is forwarded (the Cloud computer
// mints the commandId), but GetCommandStatus is not forwardable (relay-surface §4.13) and
// the home engine has no doc for a paired host's session (rpc.rs:3177-3185), so it answers
// {status: null}. Nothing then clears the "pending" overlay unless the transcript is open.

import { describe, expect, test } from "bun:test";
import { boot, keepAlive, MOCK, oneDesktop, steadyCanary } from "./helpers";

describe("LiveBackend review: Cloud sends", () => {
  test("a run on a Cloud computer does not leave the sidebar row reading 'sending' forever", async () => {
    const edge = oneDesktop();
    const mac = steadyCanary(edge, "mac");
    mac.on("Mutate", (c) => c.ok({ ok: true, deviceId: "cloud-7", cwd: "/home/user/app" }));
    mac.on("QueueCommand", (c) => c.ok({ commandId: "cmd-on-cloud" }));
    // The home engine's own copy has no such command (command_status, rpc.rs:185-199).
    mac.on("GetCommandStatus", (c) => c.ok({ status: null, resolution: null }));
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);

    const { chatId } = await backend.createSession({ prompt: "On Cloud", config: MOCK, target: { kind: "cloud" } });
    // The person moves on without opening the transcript (or closes it before the echo).
    await edge.run(10 * 60_000);
    const view = backend.workspace.get().byId.get(chatId);
    const polls = mac.of("GetCommandStatus");
    console.log(`after 10 min: sendState=${view?.sendState} indicator=${view?.indicator}; GetCommandStatus polls on the home engine: ${polls.length}, first params ${JSON.stringify(polls[0]?.params)}`);
    expect(view?.sendState).toBeUndefined();
    backend.dispose();
  });
});
