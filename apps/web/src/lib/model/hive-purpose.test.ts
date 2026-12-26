// Parity with crates/proto/src/hive/purpose.rs (`a_purpose_is_one_short_line`) and
// crates/ui/src/shell/hive/dialog.rs (`purpose_to_send`).
import { describe, expect, test } from "bun:test";
import { PURPOSE_CHARS, cleanPurpose, purposeToSend } from "./hive-purpose";

describe("a purpose (purpose.rs)", () => {
  test("is one short line", () => {
    expect(cleanPurpose("  Keep\n the  checkout green ")).toBe("Keep the checkout green");
    for (const blank of ["", "   ", "\n\t", "“ ”", '""']) expect(cleanPurpose(blank)).toBeUndefined();
    expect(cleanPurpose("“Ship refunds”")).toBe("Ship refunds");
    expect(cleanPurpose('"Ship refunds"')).toBe("Ship refunds");
    // Only a pair that wraps the whole line goes.
    expect(cleanPurpose("The “new” checkout")).toBe("The “new” checkout");
    for (const quoted of ['"Checkout" and "billing"', "“Cart” and “payment”"]) expect(cleanPurpose(quoted)).toBe(quoted);
    const long = cleanPurpose("x".repeat(500)) ?? "";
    expect(Array.from(long)).toHaveLength(PURPOSE_CHARS);
    expect(long.endsWith("…")).toBe(true);
    // Cut at a space: the space goes before the ellipsis.
    expect(cleanPurpose(`${"a".repeat(198)} b${"c".repeat(10)}`)).toBe(`${"a".repeat(198)}…`);
  });
});

describe("what an Edit sends (dialog.rs `purpose_to_send`)", () => {
  test("a change, a clear, or a repair; untouched, nothing", () => {
    expect(purposeToSend("Old", "New", "Old")).toBe("New");
    expect(purposeToSend("Old", "", "Old")).toBe("");
    // Untouched and still the row's: sent again, so a host that missed it is repaired.
    expect(purposeToSend("Old", "Old", "Old")).toBe("Old");
    // Untouched while another device changed it meanwhile: left alone.
    expect(purposeToSend("Old", "Old", "Newer")).toBeUndefined();
    // Add: empty stays unsent; typed is sent.
    expect(purposeToSend("", "", "")).toBeUndefined();
    expect(purposeToSend("", "Keep it green", "")).toBe("Keep it green");
  });
});
