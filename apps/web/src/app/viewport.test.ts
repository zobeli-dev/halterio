import { describe, expect, test } from "bun:test";
import { appViewport } from "./viewport";

describe("appViewport (#root on the visual viewport)", () => {
  test("no visual viewport, or nothing covering the window: the window", () => {
    expect(appViewport(1024, undefined)).toEqual({ top: 0, height: 1024, keyboard: false });
    expect(appViewport(1024, { height: 1024, offsetTop: 0, scale: 1 })).toEqual({ top: 0, height: 1024, keyboard: false });
  });

  test("iPadOS keyboard: the box shrinks to what's above it and follows Safari's scroll", () => {
    // iPad Pro 11" portrait (1194 tall) with the keyboard up, Safari scrolled 120px down.
    expect(appViewport(1194, { height: 796.4, offsetTop: 120, scale: 1 })).toEqual({ top: 120, height: 796, keyboard: true });
  });

  test("a collapsing toolbar is not a keyboard", () => {
    expect(appViewport(1000, { height: 940, offsetTop: 0, scale: 1 }).keyboard).toBe(false);
  });

  test("pinch-zoomed: the window decides, so zooming never shrinks the app", () => {
    expect(appViewport(1024, { height: 512, offsetTop: 300, scale: 2 })).toEqual({ top: 0, height: 1024, keyboard: false });
  });

  test("never taller than the window, never above it", () => {
    expect(appViewport(800, { height: 820, offsetTop: -4, scale: 1 })).toEqual({ top: 0, height: 800, keyboard: false });
    expect(appViewport(800, { height: 0, offsetTop: 0, scale: 1 })).toEqual({ top: 0, height: 800, keyboard: false });
  });
});
