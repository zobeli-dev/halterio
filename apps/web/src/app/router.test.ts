import { describe, expect, test } from "bun:test";
import { parseRoute, routePath } from "./router";

describe("settings routes", () => {
  test("account is the default; appearance and notifications have their own pages", () => {
    expect(parseRoute("/settings")).toEqual({ name: "settings", section: "account" });
    expect(parseRoute("/settings/account")).toEqual({ name: "settings", section: "account" });
    expect(parseRoute("/settings/appearance")).toEqual({ name: "settings", section: "appearance" });
    expect(parseRoute("/settings/appearance/")).toEqual({ name: "settings", section: "appearance" });
    expect(parseRoute("/settings/notifications")).toEqual({ name: "settings", section: "notifications" });
    expect(routePath({ name: "settings", section: "notifications" })).toBe("/settings/notifications");
    expect(parseRoute("/settings/integrations")).toEqual({ name: "settings", section: "integrations" });
    expect(routePath({ name: "settings", section: "integrations" })).toBe("/settings/integrations");
    expect(parseRoute("/settings/other")).toEqual({ name: "notFound", path: "/settings/other" });
  });
});

describe("Cloud computer screen routes", () => {
  test("a computer's desktop and browser fill the window; anything else under it isn't a page", () => {
    expect(parseRoute("/computers/cc-079ab70d/browser")).toEqual({ name: "screen", computerId: "cc-079ab70d", view: "browser" });
    expect(parseRoute("/computers/cc-079ab70d/desktop/")).toEqual({ name: "screen", computerId: "cc-079ab70d", view: "desktop" });
    expect(routePath({ name: "screen", computerId: "cc-079ab70d", view: "desktop" })).toBe("/computers/cc-079ab70d/desktop");
    expect(routePath({ name: "screen", computerId: "a b", view: "browser" })).toBe("/computers/a%20b/browser");
    expect(parseRoute("/computers/a%20b/browser")).toEqual({ name: "screen", computerId: "a b", view: "browser" });
    expect(parseRoute("/computers")).toEqual({ name: "computers" });
    expect(parseRoute("/computers/cc-1/files")).toEqual({ name: "notFound", path: "/computers/cc-1/files" });
    expect(parseRoute("/computers/cc-1")).toEqual({ name: "notFound", path: "/computers/cc-1" });
  });
});

describe("the Hive page (H21)", () => {
  test("has a route of its own, so back, forward and a reload land on it", () => {
    expect(parseRoute("/hive")).toEqual({ name: "hive" });
    expect(parseRoute("/hive/")).toEqual({ name: "hive" });
    expect(routePath({ name: "hive" })).toBe("/hive");
    expect(parseRoute("/hive/x")).toEqual({ name: "notFound", path: "/hive/x" });
  });
});
