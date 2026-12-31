// "@Scout" in a composer (H16): which bugs "@" offers (hive_mention.rs `bug_rows`), what a
// chip encodes to, and what a send with one does.
import { describe, expect, test } from "bun:test";
import { createDemoBackend } from "../../lib/backend/demo";
import { S } from "../../lib/backend/demo/data";
import { isHandoff } from "../../lib/model/hive-handoff";
import { encodeReferences } from "../composer/logic";
import { NothingToHand, bugRows, handOff } from "./handoff";

describe("handing a message to a bug (H16)", () => {
  test("the @ list: the Hive's bugs, oldest first, by name, not its own nor its conversation's bug", () => {
    const ws = createDemoBackend({ speed: 0 }).workspace.get();
    expect(bugRows(ws, undefined, "").map((r) => r.name)).toEqual(["Docs keeper", "Nightly builds", "Checkout", "Flaky tests", "Page load"]);
    expect(bugRows(ws, undefined, "release").map((r) => r.name)).toEqual(["Release train"]);
    expect(bugRows(ws, undefined, "CHECK").map((r) => r.chatId)).toEqual([S.lead]);
    expect(bugRows(ws, S.lead, "check")).toEqual([]);
    expect(bugRows(ws, S.leadThread, "check")).toEqual([]);
    expect(bugRows(ws, undefined, "src/")).toEqual([]);
    expect(bugRows(ws, undefined, "a.md")).toEqual([]);
  });

  test("a bug chip is encoded as its link whatever the host decodes", () => {
    const ref = { kind: "bug" as const, token: "@Docs keeper", chatId: S.keeper, name: "Docs keeper" };
    expect(encodeReferences("@Docs keeper look at this", [ref], false)).toBe(`[@Docs keeper](halterio-hive:${S.keeper}) look at this`);
    expect(encodeReferences("@Docs keeper look at this", [ref], true)).toBe(`[@Docs keeper](halterio-hive:${S.keeper}) look at this`);
  });

  test("a send with a chip queues a hand-off on the bug; refusals keep the draft", async () => {
    const backend = createDemoBackend({ speed: 0 });
    backend.start();
    const text = `[@Checkout](halterio-hive:${S.lead}) look at the flaky test`;
    expect(await handOff(backend, "no chip here", { attachments: 0 })).toBe(false);
    // In Checkout's own session a chip naming Checkout is sent as usual (hive_mention.rs `submit_hive_handoff`).
    expect(await handOff(backend, text, { source: S.lead, attachments: 0 })).toBe(false);
    await expect(handOff(backend, text, { source: S.relay, attachments: 1 })).rejects.toThrow("Images, files and comments can’t go to Checkout yet. Send them in the session.");
    await expect(handOff(backend, `[@Checkout](halterio-hive:${S.lead})`, { attachments: 0 })).rejects.toBeInstanceOf(NothingToHand);
    await expect(handOff(backend, "[@Gone](halterio-hive:gone-1) hi", { attachments: 0 })).rejects.toThrow("Gone isn’t in the Hive any more");
    const sent: { chatId: string; text: string }[] = [];
    const spy = { ...backend, session: (chatId: string) => ({ ...backend.session(chatId), queueMessage: async (input: { text: string }) => (sent.push({ chatId, text: input.text }), { id: "q1" }) }) } as typeof backend;
    expect(await handOff(spy, text, { source: S.relay, attachments: 0 })).toBe(true);
    expect(sent.map((s) => s.chatId)).toEqual([S.lead]);
    const queued = sent[0]?.text ?? "";
    expect(isHandoff(queued)).toBe(true);
    expect(queued.endsWith("\n\nCheckout look at the flaky test")).toBe(true);
    expect(queued).toContain(`chat ${S.relay}`);
    backend.dispose();
  });
});
