import { describe, expect, test } from "bun:test";
import { isChunkLoadError } from "./stale-build";

describe("isChunkLoadError", () => {
  // Regression: after a deploy, an open page asked for a surface chunk under its old
  // hashed name (404) and the tab only said "Couldn’t show the cloud desktop tab."
  test("each browser's failed import()", () => {
    expect(isChunkLoadError(new TypeError("Failed to fetch dynamically imported module: https://app.halterio.com/assets/CloudScreen-BqdckN1g.js"))).toBe(true);
    expect(isChunkLoadError(new TypeError("error loading dynamically imported module: https://app.halterio.com/assets/Files-wgUcMkzg.js"))).toBe(true);
    expect(isChunkLoadError(new TypeError("Importing a module script failed."))).toBe(true);
    expect(isChunkLoadError(new Error("Unable to preload CSS for /assets/CloudScreen-abc.css"))).toBe(true);
    expect(isChunkLoadError(new TypeError("'text/html' is not a valid JavaScript MIME type."))).toBe(true);
  });

  test("a real crash is not one", () => {
    expect(isChunkLoadError(new TypeError("Cannot read properties of undefined (reading 'name')"))).toBe(false);
    expect(isChunkLoadError(new Error("Maximum update depth exceeded"))).toBe(false);
    expect(isChunkLoadError(undefined)).toBe(false);
    expect(isChunkLoadError({ message: "Failed to fetch dynamically imported module" })).toBe(false);
  });
});
