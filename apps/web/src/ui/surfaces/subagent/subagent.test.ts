import { describe, expect, test } from "bun:test";
import { parseSubagentParams, subagentKey } from "./logic";

describe("subagent params", () => {
  test("need the session and the subagent's doc; the title is tidied", () => {
    expect(parseSubagentParams({ chatId: "c1", ref: "sub-1", title: "  Map   every test " })).toEqual({ chatId: "c1", ref: "sub-1", title: "Map every test" });
    expect(parseSubagentParams({ chatId: "c1", ref: "sub-1" })).toEqual({ chatId: "c1", ref: "sub-1", title: "Subagent" });
    expect(parseSubagentParams({ chatId: "c1", title: "x" })).toBeUndefined();
    expect(parseSubagentParams({ chatId: "c 1", ref: "sub-1" })).toBeUndefined();
    expect(parseSubagentParams({ chatId: "c1", ref: "../x" })).toBeUndefined();
  });

  test("one tab per subagent doc", () => {
    expect(subagentKey({ chatId: "c1", ref: "sub-1", title: "a" })).toBe(subagentKey({ chatId: "c1", ref: "sub-1", title: "b" }));
    expect(subagentKey({ chatId: "c1", ref: "sub-1", title: "a" })).not.toBe(subagentKey({ chatId: "c1", ref: "sub-2", title: "a" }));
  });
});
