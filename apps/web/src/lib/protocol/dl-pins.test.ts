import { describe, expect, test } from "bun:test";
import { DL_PINS_KEY, DlPins } from "./dl-pins";

const memory = () => {
  const map = new Map<string, string>();
  return { map, getItem: (k: string) => map.get(k) ?? null, setItem: (k: string, v: string) => void map.set(k, v), removeItem: (k: string) => void map.delete(k) };
};

describe("Direct Link pins (WB-1)", () => {
  test("a computer once seen with relay-noise-v1 stays Direct Link when a later row drops it", () => {
    const storage = memory();
    const pins = new DlPins(storage);
    expect(pins.speaksDl("old-mac", false)).toBe(false);
    expect(pins.speaksDl("mac", true)).toBe(true);
    expect(pins.speaksDl("mac", false)).toBe(true);
    // A reload, or another tab, keeps the pin.
    expect(new DlPins(storage).speaksDl("mac", false)).toBe(true);
    expect(new DlPins(storage).speaksDl("old-mac", false)).toBe(false);
  });

  test("tabs merge their pins, and junk in storage pins nothing", () => {
    const storage = memory();
    const a = new DlPins(storage);
    const b = new DlPins(storage);
    a.pin("one");
    b.pin("two");
    expect(JSON.parse(storage.map.get(DL_PINS_KEY)!)).toEqual(["one", "two"]);
    storage.map.set(DL_PINS_KEY, "{not json");
    expect(new DlPins(storage).has("one")).toBe(false);
    // No storage at all: pins last for the page.
    const none = new DlPins(undefined);
    none.pin("mac");
    expect(none.has("mac")).toBe(true);
  });
});
