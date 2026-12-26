import { describe, expect, test } from "bun:test";
import { parseTerminalEvent } from "./terminal";

describe("SubscribeTerminal items", () => {
  test("data is base64 bytes, kept as bytes", () => {
    const e = parseTerminalEvent({ type: "data", seq: 3, data: "aGkg4pyTCg==" });
    expect(e?.type).toBe("data");
    expect(e?.seq).toBe(3);
    expect(e?.type === "data" && new TextDecoder().decode(e.data)).toBe("hi ✓\n");
  });

  test("exit carries the code and the signal", () => {
    expect(parseTerminalEvent({ type: "exit", seq: 9, exitCode: 130, signal: "SIGINT" })).toEqual({ type: "exit", seq: 9, exitCode: 130, signal: "SIGINT" });
    expect(parseTerminalEvent({ type: "exit", seq: 9, exitCode: 0 })).toEqual({ type: "exit", seq: 9, exitCode: 0 });
  });

  test("anything else is ignored", () => {
    for (const bad of [null, 1, {}, { type: "data", seq: -1, data: "" }, { type: "data", seq: 1, data: "%%%" }, { type: "data", seq: 1.5, data: "" }, { type: "resize", seq: 1 }]) {
      expect(parseTerminalEvent(bad)).toBeUndefined();
    }
  });
});
