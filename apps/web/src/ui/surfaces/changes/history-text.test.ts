import { describe, expect, test } from "bun:test";
import { formatTimeAgo } from "../../../lib/model/view";
import { historyAgo, historyComparison } from "./history-text";

describe("History's words", () => {
  test("the comparison with the integration branch", () => {
    expect(historyComparison(undefined)).toBeUndefined();
    expect(historyComparison({ base: "origin/main", ahead: 2, behind: 1 })).toBe("Compared with origin/main: 2 ahead, 1 behind");
  });

  test("times", () => {
    const now = Date.parse("2026-11-11T12:00:00Z");
    expect(historyAgo("2026-11-11T09:00:00Z", now, formatTimeAgo)).toBe("3h ago");
    expect(historyAgo("2026-11-11T12:00:00Z", now, formatTimeAgo)).toBe("just now");
    expect(historyAgo("garbage", now, formatTimeAgo)).toBe("");
  });
});
