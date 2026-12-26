import { describe, expect, test } from "bun:test";
import { SIMPLE_RING_FROM, showsContextRing } from "./appearance";

describe("the simpler interface's context ring", () => {
  test("always shows in the full interface", () => {
    expect(showsContextRing(false, 5)).toBe(true);
  });
  test("waits until the window is filling up", () => {
    expect(showsContextRing(true, SIMPLE_RING_FROM - 1)).toBe(false);
    expect(showsContextRing(true, SIMPLE_RING_FROM)).toBe(true);
  });
});
