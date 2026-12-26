// Regression tests from the protocol review of the live backend (before the first PR):
// each asserts the behaviour a review found missing.
// Soundness checks: device-frame codec edge cases, RPC envelope handling, transcript byte lengths.

import { describe, expect, test } from "bun:test";
import { decodeFrame, decodeText, encodeFrame, encodeText, encodeUleb128 } from "../../../protocol/frame";
import { RpcClient } from "../../../protocol/rpc";
import { FakeClock } from "../../../protocol/testing";
import { applyTranscriptUpdate, baselineLength, EMPTY_TRANSCRIPT, normalizeTranscriptUpdate, utf8Length } from "../../../model/transcript";

describe("frame codec", () => {
  test("multi-byte header lengths (2, 3 bytes) and non-ASCII headers round-trip", () => {
    for (const n of [127, 128, 300, 16_383, 16_384, 70_000]) {
      const s = "é".repeat(n); // 2 bytes each: the length is in bytes, not characters
      const payload = new Uint8Array([1, 2, 3]);
      const bytes = encodeFrame({ s, k: "rpc" }, payload);
      const f = decodeFrame(bytes);
      expect(f.header.s).toBe(s);
      expect([...f.payload]).toEqual([1, 2, 3]);
    }
    expect(encodeUleb128(16_384)).toEqual([0x80, 0x80, 0x01]);
  });

  test("a 5-byte length is accepted, a 6-byte one rejected (Rust: shift >= 32)", () => {
    const five = new Uint8Array([0xff, 0xff, 0xff, 0xff, 0x0f]);
    expect(() => decodeFrame(five)).toThrow("truncated header");
    const six = new Uint8Array([0x80, 0x80, 0x80, 0x80, 0x80, 0x01]);
    expect(() => decodeFrame(six)).toThrow("length too long");
  });

  test("a large binary payload (8 MiB) and a subarray input decode without copying errors", () => {
    const payload = new Uint8Array(8 * 1024 * 1024).map((_, i) => i & 0xff);
    const bytes = encodeFrame({ s: "rpc", k: "rpc" }, payload);
    const view = new Uint8Array(bytes.length + 10);
    view.set(bytes, 5);
    const f = decodeFrame(view.subarray(5, 5 + bytes.length));
    expect(f.payload.length).toBe(payload.length);
    expect(f.payload[payload.length - 1]).toBe((payload.length - 1) & 0xff);
  });

  test("an RPC payload with several envelopes and emoji in strings", async () => {
    const sent: string[] = [];
    const rpc = new RpcClient((l) => sent.push(l), new FakeClock());
    const a = rpc.call("A");
    const b = rpc.call("B");
    const text = `${JSON.stringify({ id: 1, ok: "😀\nline" })}\n${JSON.stringify({ id: 2, ok: { t: "中文" } })}`;
    rpc.receive(decodeText(encodeText(text)));
    expect(await a).toBe("😀\nline");
    expect(await b).toEqual({ t: "中文" });
  });
});

describe("transcript bytes", () => {
  test("appends with emoji and CJK count UTF-8 bytes, and baselines cut on character starts", () => {
    let t = EMPTY_TRANSCRIPT;
    const reset = normalizeTranscriptUpdate({ reset: [{ id: "a", role: "assistant", parts: [{ kind: "text", id: "t1", text: "café" }], createdAt: 0, deviceId: "d" }], contextUsage: null });
    t = (applyTranscriptUpdate(t, reset) as { transcript: typeof t }).transcript;
    const chunk = "😀中文";
    const len = utf8Length("café") + utf8Length(chunk);
    expect(len).toBe(5 + 4 + 6);
    const r = applyTranscriptUpdate(t, normalizeTranscriptUpdate({ upsert: [], append: [{ entry: "a", part: "t1", text: chunk, len }], remove: [], count: 1, contextUsage: null }));
    expect(r.ok).toBe(true);
    const r2 = applyTranscriptUpdate(r.transcript, normalizeTranscriptUpdate({ upsert: [], append: [{ entry: "a", part: "t1", text: "!", len: len + 1 }], remove: [], count: 1, contextUsage: null }));
    expect(r2.ok).toBe(true);
    const part = { id: "t1", text: "café😀中" };
    expect(baselineLength({ entries: { a: { t1: 7 } } }, "a", part)).toBe(4); // inside 😀: round down
    expect(baselineLength({ entries: { a: { t1: 9 } } }, "a", part)).toBe(6); // after 😀 (2 UTF-16 units)
  });
});
