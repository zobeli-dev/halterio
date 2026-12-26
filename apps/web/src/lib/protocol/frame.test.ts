import { describe, expect, test } from "bun:test";
import { decodeFrame, encodeFrame, encodeUleb128, FrameError, KIND_RELAY } from "./frame";

describe("device frame codec", () => {
  test("matches the Rust reference vector", () => {
    const bytes = encodeFrame({ s: "a", k: "rpc" }, new Uint8Array([1, 2]));
    const hex = [...bytes].map((b) => b.toString(16).padStart(2, "0")).join(" ");
    expect(hex).toBe("13 7b 22 73 22 3a 22 61 22 2c 22 6b 22 3a 22 72 70 63 22 7d 01 02");
  });

  test("a long stream id needs a two-byte length and round-trips", () => {
    const s = "x".repeat(200);
    const bytes = encodeFrame({ s, k: "rpc" }, new Uint8Array([9]));
    expect(bytes[0]! & 0x80).toBe(0x80);
    expect(bytes[1]! & 0x80).toBe(0);
    const frame = decodeFrame(bytes);
    expect(frame.header).toEqual({ s, k: "rpc" });
    expect([...frame.payload]).toEqual([9]);
  });

  test("uleb128 groups seven bits, low group first", () => {
    expect(encodeUleb128(0)).toEqual([0]);
    expect(encodeUleb128(127)).toEqual([127]);
    expect(encodeUleb128(128)).toEqual([0x80, 1]);
    expect(encodeUleb128(300)).toEqual([0xac, 2]);
  });

  test("header keys keep the wire order and absent keys are omitted", () => {
    const bytes = encodeFrame({ k: "rpc", s: "rpc" } as never);
    expect(new TextDecoder().decode(bytes.subarray(1))).toBe('{"s":"rpc","k":"rpc"}');
    const routed = decodeFrame(encodeFrame({ s: "rpc", k: "rpc", to: "c1", from: "c2" }));
    expect(routed.header).toEqual({ s: "rpc", k: "rpc", to: "c1", from: "c2" });
  });

  test("an empty payload and the relay kind decode", () => {
    const frame = decodeFrame(encodeFrame({ s: "", k: KIND_RELAY }, new TextEncoder().encode('{"error":"host_closed"}')));
    expect(frame.header.k).toBe(" relay");
    expect(new TextDecoder().decode(frame.payload)).toBe('{"error":"host_closed"}');
    expect(decodeFrame(encodeFrame({ s: "echo", k: "echo" })).payload.length).toBe(0);
  });

  test("rejects truncated and malformed frames", () => {
    expect(() => decodeFrame(new Uint8Array([]))).toThrow(FrameError);
    expect(() => decodeFrame(new Uint8Array([5, 0x7b]))).toThrow(FrameError);
    expect(() => decodeFrame(new Uint8Array([0x80, 0x80, 0x80, 0x80, 0x80, 0x01]))).toThrow(FrameError);
    expect(() => decodeFrame(new Uint8Array([2, 0x5b, 0x5d]))).toThrow(FrameError);
    expect(() => decodeFrame(encodeFrame({ s: "a" } as never))).toThrow(FrameError);
  });
});
