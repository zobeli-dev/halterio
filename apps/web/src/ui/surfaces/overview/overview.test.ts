import { describe, expect, test } from "bun:test";
import type { SessionView } from "../../../lib/model/view";
import type { SurfaceContext } from "../types";
import { overviewAvailability } from "./index";

const session = (bug: boolean) => ({ id: "c", ...(bug ? { bug: { sessionId: "c", species: "bee", spaceIds: [], githubRepos: [], createdAt: 1 } } : {}) }) as unknown as SessionView;
const ctx = (s: SessionView | undefined): SurfaceContext => ({ kind: "session", key: "s:c", chatId: "c", session: s, project: undefined, deviceId: "mac", device: undefined });

describe("Overview", () => {
  test("only a bug's session has one; until the row loads it counts as one", () => {
    expect(overviewAvailability(ctx(session(true))).state).toBe("available");
    expect(overviewAvailability(ctx(session(false))).state).toBe("hidden");
    expect(overviewAvailability(ctx(undefined)).state).toBe("available");
    expect(overviewAvailability({ kind: "computer", key: "d:mac", deviceId: "mac", device: undefined }).state).toBe("hidden");
  });
});
