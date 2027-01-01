import { describe, expect, test } from "bun:test";
import { popoverPosition, tabEdge } from "./overlay";

describe("dialog and popover keyboard boundaries", () => {
  const controls = ["help link", "name", "project picker", "cancel"];
  test("wraps at either edge and leaves Tab between controls to the browser", () => {
    expect(tabEdge(controls, "cancel", false)).toBe("help link");
    expect(tabEdge(controls, "help link", true)).toBe("cancel");
    expect(tabEdge(controls, "project picker", true)).toBeUndefined();
    expect(tabEdge(controls, "help link", false)).toBeUndefined();
  });

  test("an image preview or one remaining action cannot lose focus", () => {
    for (const backwards of [true, false]) {
      expect(tabEdge([], "preview", backwards)).toBe("preview");
      expect(tabEdge(["cancel"], "cancel", backwards)).toBe("cancel");
      expect(tabEdge(["cancel"], "field now disabled", backwards)).toBe("cancel");
    }
  });
});

describe("popover placement", () => {
  const anchor = { top: 310, bottom: 346, left: 250, right: 295 };
  const full = { width: 320, height: 640, top: 0 };
  const keyboard = { width: 320, height: 280, top: 100 };

  test("an on-screen keyboard flips a menu above its trigger and respects the scrolled viewport", () => {
    const menu = { width: 216, height: 180 };
    expect(popoverPosition(anchor, menu, full, "bottom-end", 6)).toEqual({ left: 79, top: 352, maxHeight: 624 });
    expect(popoverPosition(anchor, menu, keyboard, "bottom-end", 6)).toEqual({ left: 79, top: 124, maxHeight: 264 });
  });

  test("a large picker stays within the visible margins even when neither side fits", () => {
    const picker = { width: 304, height: 440 };
    for (const placement of ["bottom-start", "top-end", "right-start"] as const) {
      expect(popoverPosition(anchor, picker, keyboard, placement, 6)).toEqual({ left: 8, top: 108, maxHeight: 264 });
    }
  });

  test("a submenu near the right edge opens on the left", () => {
    expect(popoverPosition(anchor, { width: 160, height: 100 }, full, "right-start", 6)).toEqual({ left: 84, top: 306, maxHeight: 624 });
  });
});
