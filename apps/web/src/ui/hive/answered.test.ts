// Answering from the list (answer.rs): what a tab remembers it sent, and when it forgets.
import { describe, expect, test } from "bun:test";
import { answered, choicesState, forget, markQueued, markSending, prune, pruneAnswered, type Sent } from "./answered";

const LINE = "Stripe webhook retries: keep retrying three times, or page you after the first failure?";
const ROW = `${LINE} [Retry three times | Page me]`;
const key = LINE.toLowerCase();
const entries = (sent: Sent) => new Map([[key, sent]]);

describe("what a tap remembers (answer.rs `prune_answered`)", () => {
  test("it goes when the line leaves the row", () => {
    const sent: Sent = { choice: "Page me", needsAt: 1, at: { kind: "delivered" } };
    expect(prune(entries(sent), { needs: ["Something else"], needsAt: 1, indicator: "idle" }).size).toBe(0);
  });

  test("on its way it stays, and follows the row's needsAt", () => {
    const sending: Sent = { choice: "Page me", needsAt: 1, at: { kind: "sending" } };
    const out = prune(entries(sending), { needs: [ROW], needsAt: 2, indicator: "idle" });
    expect(out.get(key)).toEqual({ ...sending, needsAt: 2 });
    // Queued and not in the transcript yet: kept, and only moved along when the transcript is in view.
    const queued: Sent = { choice: "Page me", needsAt: 1, at: { kind: "queued", id: "q1" } };
    expect(prune(entries(queued), { needs: [ROW], needsAt: 2, indicator: "idle" }).get(key)).toEqual(queued);
    expect(prune(entries(queued), { needs: [ROW], needsAt: 2, indicator: "idle", transcriptIds: new Set(["m0"]) }).get(key)).toEqual({ ...queued, needsAt: 2 });
  });

  test("once it reached the bug, a rewrite after its turn clears it; while it works, it stays", () => {
    const queued: Sent = { choice: "Page me", needsAt: 1, at: { kind: "queued", id: "q1" } };
    const seen = new Set(["q1"]);
    // In the transcript now, list unchanged: delivered, kept.
    const delivered = prune(entries(queued), { needs: [ROW], needsAt: 1, indicator: "working", transcriptIds: seen });
    expect(delivered.get(key)?.at).toEqual({ kind: "delivered" });
    // The lead rewrites the list while it works: kept.
    expect(prune(delivered, { needs: [ROW], needsAt: 5, indicator: "working", transcriptIds: seen }).size).toBe(1);
    // Its turn is over and the list was rewritten, the line kept: the buttons come back.
    expect(prune(delivered, { needs: [ROW], needsAt: 5, indicator: "idle", transcriptIds: seen }).size).toBe(0);
    // Unchanged: same map back.
    expect(prune(delivered, { needs: [ROW], needsAt: 1, indicator: "idle" })).toBe(delivered);
  });

  test("the buttons: open, waiting on its own question, or sent", () => {
    expect(choicesState(undefined, LINE, "idle")).toEqual({ kind: "open" });
    expect(choicesState(undefined, LINE, "awaitingInput")).toEqual({ kind: "asking" });
    expect(choicesState(entries({ choice: "Page me", needsAt: 1, at: { kind: "sending" } }), `  ${LINE.toUpperCase()} `, "awaitingInput")).toEqual({ kind: "sent", choice: "Page me" });
  });

  test("a line whose words end in brackets keeps its entry (the key is its words, not parsed again)", () => {
    const row = "Deploy now [staging | prod] [Yes | No]";
    const text = "Deploy now [staging | prod]";
    markSending("deploy", text, "Yes", 1);
    pruneAnswered("deploy", { needs: [row], needsAt: 1, indicator: "idle" });
    expect(choicesState(answered.get().get("deploy"), text, "idle")).toEqual({ kind: "sent", choice: "Yes" });
    forget("deploy", text);
    expect(answered.get().has("deploy")).toBe(false);
  });

  test("the tab's store: a tap, its reply, a failure", () => {
    markSending("bug", LINE, "Page me", 1);
    expect(answered.get().get("bug")?.get(key)?.at).toEqual({ kind: "sending" });
    markQueued("bug", LINE, "q1");
    expect(answered.get().get("bug")?.get(key)?.at).toEqual({ kind: "queued", id: "q1" });
    pruneAnswered("bug", { needs: [ROW], needsAt: 1, indicator: "idle", transcriptIds: new Set(["q1"]) });
    expect(answered.get().get("bug")?.get(key)?.at).toEqual({ kind: "delivered" });
    forget("bug", LINE);
    expect(answered.get().has("bug")).toBe(false);
  });
});
