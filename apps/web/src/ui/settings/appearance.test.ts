import { describe, expect, test } from "bun:test";
import { DEFAULT_SIDEBAR_VIEW, parseSidebarView } from "../../app/appearance";
import { clampWidth, DEFAULT_APPEARANCE, parseAppearance, WIDTH, widthProperties } from "./appearance";

describe("conversation width", () => {
  test("stays inside 560–1200", () => {
    expect(clampWidth(100)).toBe(560);
    expect(clampWidth(560)).toBe(560);
    expect(clampWidth(1200)).toBe(1200);
    expect(clampWidth(5000)).toBe(1200);
    expect(clampWidth(-1)).toBe(560);
  });

  test("snaps to the 8px grid", () => {
    expect(clampWidth(739)).toBe(736);
    expect(clampWidth(741)).toBe(744);
    expect(clampWidth(1199)).toBe(1200);
  });

  test("anything that is not a number is the default", () => {
    expect(clampWidth("800")).toBe(WIDTH.default);
    expect(clampWidth(Number.NaN)).toBe(WIDTH.default);
    expect(clampWidth(Number.POSITIVE_INFINITY)).toBe(WIDTH.default);
    expect(clampWidth(null)).toBe(WIDTH.default);
  });

  test("the default sets no custom property, so the tokens stay in charge", () => {
    expect(widthProperties(WIDTH.default)).toBeUndefined();
    expect(widthProperties(960)).toEqual({ "--transcript-w": "960px", "--composer-max-w": "992px" });
  });
});

describe("stored appearance", () => {
  test("bad values fall back one by one", () => {
    expect(parseAppearance(null)).toEqual(DEFAULT_APPEARANCE);
    expect(parseAppearance("compact")).toEqual(DEFAULT_APPEARANCE);
    expect(parseAppearance({ density: "tiny", transcriptWidth: 2000, organize: "project", extra: 1 })).toEqual({ density: "comfortable", transcriptWidth: 1200, organize: "project" });
    expect(parseAppearance({ density: "compact", organize: "shuffle" })).toEqual({ density: "compact", transcriptWidth: 736, organize: "attention" });
  });

  test("the sidebar’s view keeps valid fields and defaults the rest", () => {
    expect(parseSidebarView(null)).toEqual(DEFAULT_SIDEBAR_VIEW);
    expect(parseSidebarView({ organize: "device", sort: "created", compact: true, showBranch: false })).toEqual({ organize: "device", sort: "created", compact: true, showBranch: false });
    expect(parseSidebarView({ organize: "shuffle", compact: "yes" })).toEqual(DEFAULT_SIDEBAR_VIEW);
  });
});
