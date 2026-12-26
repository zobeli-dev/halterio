import { describe, expect, test } from "bun:test";
import type { MessagePart, SessionMessageEntry, TranscriptDelta, TranscriptUpdate } from "./types";
import {
  EMPTY_TRANSCRIPT,
  applyTranscriptUpdate,
  groupParts,
  latestTodos,
  normalizePart,
  pendingInput,
  utf8Length,
  withOptimisticEntries,
  type Transcript,
} from "./transcript";

const user = (id: string, text: string): SessionMessageEntry => ({
  id,
  role: "user",
  parts: [{ kind: "text", id: "t0", text }],
  createdAt: 1,
  deviceId: "mac",
});
const assistant = (id: string, parts: MessagePart[]): SessionMessageEntry => ({
  id,
  role: "assistant",
  status: "streaming",
  parts,
  createdAt: 2,
  deviceId: "mac",
});
const delta = (d: Partial<TranscriptDelta> & { count: number }): TranscriptDelta => ({
  upsert: [],
  append: [],
  remove: [],
  contextUsage: null,
  ...d,
});
const must = (prev: Transcript, u: TranscriptUpdate): Transcript => {
  const r = applyTranscriptUpdate(prev, u);
  if (!r.ok) throw new Error(`desync: ${JSON.stringify(r.desync)}`);
  return r.transcript;
};

const base = (): Transcript =>
  must(EMPTY_TRANSCRIPT, {
    reset: [user("u1", "Fix the flaky test"), assistant("a1", [{ kind: "text", id: "t1", text: "The test races on" }])],
    contextUsage: { tokens: 10, window: 200_000 },
  });

describe("applyTranscriptUpdate", () => {
  test("opening tail, then the full reset", () => {
    const tail = must(EMPTY_TRANSCRIPT, {
      reset: [user("u2", "second")],
      contextUsage: null,
      historyPending: true,
      replayBaseline: { entries: { u2: { t0: 6 } } },
    });
    expect(tail.historyPending).toBe(true);
    expect(tail.replayBaseline?.entries.u2?.t0).toBe(6);
    const full = must(tail, { reset: [user("u1", "first"), user("u2", "second")], contextUsage: null });
    expect(full.historyPending).toBe(false);
    expect(full.entries.map((e) => e.id)).toEqual(["u1", "u2"]);
    // The entry the tail already had keeps its identity.
    expect(full.entries[1] === tail.entries[0]).toBe(true);
  });

  test("append grows a text part and checks the byte length", () => {
    const t = base();
    const next = must(
      t,
      delta({ append: [{ entry: "a1", part: "t1", text: " a shared port.", len: 32 }], count: 2, contextUsage: { tokens: 12, window: 200_000 } }),
    );
    expect((next.entries[1]?.parts[0] as { text: string }).text).toBe("The test races on a shared port.");
    expect(next.contextUsage?.tokens).toBe(12);
    // Untouched entries keep identity; the previous transcript is not mutated.
    expect(next.entries[0] === t.entries[0]).toBe(true);
    expect((t.entries[1]?.parts[0] as { text: string }).text).toBe("The test races on");
  });

  test("len is UTF-8 bytes, not UTF-16 units", () => {
    expect(utf8Length("é")).toBe(2);
    expect(utf8Length("😀")).toBe(4);
    expect(utf8Length("abc")).toBe(3);
    const t = must(EMPTY_TRANSCRIPT, { reset: [assistant("a", [{ kind: "text", id: "t", text: "" }])], contextUsage: null });
    expect(applyTranscriptUpdate(t, delta({ append: [{ entry: "a", part: "t", text: "é😀", len: 6 }], count: 1 })).ok).toBe(true);
    const wrong = applyTranscriptUpdate(t, delta({ append: [{ entry: "a", part: "t", text: "é😀", len: 3 }], count: 1 }));
    expect(wrong.ok).toBe(false);
    if (!wrong.ok) {
      expect(wrong.desync).toEqual({ kind: "length", entry: "a", part: "t", expected: 3, actual: 6 });
      expect(wrong.transcript).toBe(t);
    }
  });

  test("upsert inserts after its anchor, replaces by id, and null means index 0", () => {
    const t = base();
    const q = assistant("a2", [
      { kind: "input", id: "req_9", requestId: "req_9", resolved: false, questions: [] },
    ]);
    let next = must(t, delta({ upsert: [{ after: "a1", entry: q }], count: 3 }));
    expect(next.entries.map((e) => e.id)).toEqual(["u1", "a1", "a2"]);
    // Replace a1 in place: removed, then re-inserted after u1.
    const done = { ...assistant("a1", [{ kind: "text" as const, id: "t1", text: "Done." }]), status: "complete" as const };
    next = must(next, delta({ upsert: [{ after: "u1", entry: done }], count: 3 }));
    expect(next.entries.map((e) => e.id)).toEqual(["u1", "a1", "a2"]);
    expect(next.entries[1]?.status).toBe("complete");
    next = must(next, delta({ upsert: [{ after: null, entry: user("u0", "first") }], count: 4 }));
    expect(next.entries[0]?.id).toBe("u0");
  });

  test("remove runs before upsert and append", () => {
    const t = base();
    const next = must(t, delta({ remove: ["u1"], upsert: [{ after: "a1", entry: user("u2", "next") }], count: 2 }));
    expect(next.entries.map((e) => e.id)).toEqual(["a1", "u2"]);
  });

  test("tripwires report a desync and leave the transcript alone", () => {
    const t = base();
    const anchor = applyTranscriptUpdate(t, delta({ upsert: [{ after: "nope", entry: user("u2", "x") }], count: 3 }));
    expect(anchor.ok).toBe(false);
    if (!anchor.ok) expect(anchor.desync).toEqual({ kind: "missingAnchor", after: "nope" });

    const count = applyTranscriptUpdate(t, delta({ count: 5 }));
    expect(count.ok).toBe(false);
    if (!count.ok) expect(count.desync).toEqual({ kind: "count", expected: 5, actual: 2 });

    const entry = applyTranscriptUpdate(t, delta({ append: [{ entry: "zz", part: "t1", text: "x", len: 1 }], count: 2 }));
    if (!entry.ok) expect(entry.desync.kind).toBe("missingEntry");
    expect(entry.ok).toBe(false);

    const part = applyTranscriptUpdate(t, delta({ append: [{ entry: "a1", part: "zz", text: "x", len: 1 }], count: 2 }));
    if (!part.ok) expect(part.desync.kind).toBe("missingPart");
    expect(part.ok).toBe(false);
    expect(t.entries).toHaveLength(2);
  });

  test("append to a reasoning part; a tool part with the same id is not text", () => {
    const t = must(EMPTY_TRANSCRIPT, {
      reset: [
        assistant("a", [
          { kind: "reasoning", id: "r0", text: "Look" },
          { kind: "tool", id: "x", call: { kind: "exec", command: "ls" }, isError: false, resolved: true },
        ]),
      ],
      contextUsage: null,
    });
    const next = must(t, delta({ append: [{ entry: "a", part: "r0", text: "ing…", len: 10 }], count: 1 }));
    expect((next.entries[0]?.parts[0] as { text: string }).text).toBe("Looking…");
    expect(applyTranscriptUpdate(t, delta({ append: [{ entry: "a", part: "x", text: "y", len: 1 }], count: 1 })).ok).toBe(false);
  });

  test("optimistic entries are appended until the host echoes the id", () => {
    const t = base();
    const mine = user("m1", "mine");
    expect(withOptimisticEntries(t.entries, [mine]).map((e) => e.id)).toEqual(["u1", "a1", "m1"]);
    expect(withOptimisticEntries(t.entries, [user("u1", "dup")])).toBe(t.entries);
    expect(withOptimisticEntries(t.entries, [])).toBe(t.entries);
  });
});

describe("groupParts", () => {
  const tool = (id: string, call: MessagePart & { kind: "tool" } extends infer T ? (T extends { call: infer C } ? C : never) : never, over = {}) =>
    ({ kind: "tool", id, call, isError: false, resolved: true, ...over }) as Extract<MessagePart, { kind: "tool" }>;

  test("consecutive tools fold into one group with a summary", () => {
    const blocks = groupParts([
      { kind: "reasoning", id: "r", text: "Thinking" },
      tool("a", { kind: "exec", command: "cargo test" }),
      tool("b", { kind: "editFile", path: "src/a.rs" }, { isError: true }),
      tool("c", { kind: "readFile", path: "src/b.rs" }, { resolved: false }),
      { kind: "text", id: "t", text: "Fixed." },
      tool("d", { kind: "exec", command: "git status" }),
    ]);
    expect(blocks.map((b) => b.kind)).toEqual(["part", "toolGroup", "part", "toolGroup"]);
    const group = blocks[1];
    if (group?.kind !== "toolGroup") throw new Error("expected a tool group");
    expect(group.id).toBe("a");
    expect(group.tools).toHaveLength(3);
    expect(group.running).toBe(true);
    expect(group.failed).toBe(1);
    expect(group.summary).toBe("Ran 1 command · edited 1 file · read 1 file · 1 failed");
  });

  test("a subagent spawn stands alone; empty text is dropped", () => {
    const blocks = groupParts([
      tool("a", { kind: "exec", command: "ls" }),
      tool("s", { kind: "unknown", name: "Agent: Map the relay" }, { subagentRef: "doc1", subagentStatus: "running" }),
      { kind: "text", id: "t", text: "" },
      tool("b", { kind: "exec", command: "pwd" }),
    ]);
    expect(blocks.map((b) => b.kind)).toEqual(["toolGroup", "subagent", "toolGroup"]);
  });

  test("pending question and latest todos", () => {
    const entries: SessionMessageEntry[] = [
      assistant("a1", [
        { kind: "input", id: "q0", requestId: "q0", resolved: true, questions: [] },
        tool("t1", { kind: "todo", items: [{ text: "one", done: true }] }),
      ]),
      assistant("a2", [
        tool("t2", { kind: "todo", items: [{ text: "one", done: true }, { text: "two", done: false }] }),
        { kind: "input", id: "q1", requestId: "q1", resolved: false, questions: [] },
      ]),
    ];
    expect(pendingInput(entries)?.part.requestId).toBe("q1");
    expect(pendingInput(entries.slice(0, 1))).toBeNull();
    expect(latestTodos(entries)?.id).toBe("t2");
  });

  test("unknown part kinds are tolerated", () => {
    expect(normalizePart({ kind: "hologram", id: "h1" })).toEqual({ kind: "unknownPart", id: "h1", wireKind: "hologram" });
    expect(normalizePart({ kind: "text", id: "t", text: "x" })).toEqual({ kind: "text", id: "t", text: "x" });
  });
});

// ───────────── added with the contract review ─────────────
import { baselineLength, normalizeEntry, normalizeTranscriptUpdate } from "./transcript";

describe("byte lengths", () => {
  test("a long run of appends with multi-byte text stays in step with the host's byte count", () => {
    let t = must(EMPTY_TRANSCRIPT, { reset: [assistant("a1", [{ kind: "text", id: "t1", text: "" }])], contextUsage: null });
    const chunks = ["Grüße ", "— ", "日本語", " 👩‍👩‍👧 ", "naïve ", "🚀", "\n", "plain ascii "];
    let bytes = 0;
    let text = "";
    for (let i = 0; i < 400; i++) {
      const chunk = chunks[i % chunks.length] as string;
      bytes += new TextEncoder().encode(chunk).length;
      text += chunk;
      t = must(t, delta({ append: [{ entry: "a1", part: "t1", text: chunk, len: bytes }], count: 1 }));
    }
    const part = t.entries[0]?.parts[0];
    expect(part?.kind === "text" && part.text).toBe(text);
    expect(utf8Length(text)).toBe(bytes);
    // UTF-16 length is the wrong ruler for this text.
    expect(text.length).not.toBe(bytes);
  });

  test("an append after an upsert of the same part measures the new text, not a cached one", () => {
    let t = base();
    t = must(t, delta({ append: [{ entry: "a1", part: "t1", text: " é", len: 20 }], count: 2 }));
    // The host re-sends the entry with different text for the same part id.
    t = must(t, delta({ upsert: [{ after: "u1", entry: assistant("a1", [{ kind: "text", id: "t1", text: "ça" }]) }], count: 2 }));
    t = must(t, delta({ append: [{ entry: "a1", part: "t1", text: " va", len: 6 }], count: 2 }));
    const r = applyTranscriptUpdate(t, delta({ append: [{ entry: "a1", part: "t1", text: "!", len: 6 }], count: 2 }));
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.desync).toMatchObject({ kind: "length", expected: 6, actual: 7 });
  });

  test("the replay baseline is bytes: slice history with baselineLength", () => {
    const baseline = { entries: { a1: { t1: 5, r0: 0 }, u1: { t0: 99 } } };
    // "né 👍 ok": n=1, é=2, space=1, 👍=4 bytes.
    const part = { id: "t1", text: "né 👍 ok" };
    expect(baselineLength(baseline, "a1", part)).toBe(3); // 4 bytes fit ("né "), the emoji does not
    expect(baselineLength({ entries: { a1: { t1: 8 } } }, "a1", part)).toBe(5); // through the emoji (2 units)
    expect(baselineLength(baseline, "a1", { id: "r0", text: "thinking" })).toBe(0);
    expect(baselineLength(baseline, "a1", { id: "new", text: "x" })).toBe(0);
    expect(baselineLength(baseline, "u1", { id: "t0", text: "short" })).toBe(5);
    expect(baselineLength(null, "a1", part)).toBe(0);
  });
});

describe("normalising wire frames", () => {
  test("a delta from the wire: missing lists default, parts are normalised", () => {
    const raw = JSON.parse(
      '{"upsert":[{"after":"a1","entry":{"id":"b2","role":"assistant","status":"streaming","createdAt":3,"deviceId":"mac","parts":[' +
        '{"kind":"tool","id":"x","call":{"kind":"teleport","to":"mars"}},' +
        '{"kind":"hologram","id":"h"},' +
        '{"kind":"input","id":"req_9","requestId":"req_9","questions":[{"id":"q1","header":"Approve","question":"Run?","options":["Allow","Deny"],"multiSelect":false,"multiline":false}]}]}}],' +
        '"count":3,"contextUsage":null}',
    );
    const update = normalizeTranscriptUpdate(raw);
    const t = must(base(), update);
    expect(t.entries).toHaveLength(3);
    const parts = t.entries[2]?.parts ?? [];
    expect(parts[0]).toMatchObject({ kind: "tool", isError: false, resolved: false, call: { kind: "unknown", name: "teleport" } });
    expect(parts[1]).toEqual({ kind: "unknownPart", id: "h", wireKind: "hologram" });
    expect(parts[2]).toMatchObject({ kind: "input", resolved: false });
    expect(pendingInput(t.entries)?.part.requestId).toBe("req_9");
    // The grouping rules can run on what came out.
    expect(groupParts(parts).map((b) => b.kind)).toEqual(["toolGroup", "part", "part"]);
  });

  test("a reset from the wire keeps its flags; an older host's frame has no contextUsage", () => {
    const update = normalizeTranscriptUpdate({ reset: [user("u1", "hi")], replayBaseline: { entries: { u1: { t0: 2 } } }, historyPending: true });
    const t = must(EMPTY_TRANSCRIPT, update);
    expect(t.historyPending).toBe(true);
    expect(t.contextUsage).toBeNull();
    expect(t.replayBaseline?.entries.u1?.t0).toBe(2);
    // A frame that is neither is a desync, not a crash.
    expect(applyTranscriptUpdate(t, normalizeTranscriptUpdate({})).ok).toBe(false);
    // A delta that omits its lists (serde defaults) applies.
    expect(applyTranscriptUpdate(t, { count: 1, contextUsage: null } as unknown as TranscriptUpdate).ok).toBe(true);
  });

  test("a well-formed entry keeps its identity", () => {
    const entry = assistant("a1", [
      { kind: "text", id: "t1", text: "x" },
      { kind: "tool", id: "c", call: { kind: "editFile", path: "a.rs", old_string: "a", new_string: "b" }, isError: false, resolved: true },
    ]);
    expect(normalizeEntry(entry)).toBe(entry);
  });
});
