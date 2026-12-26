import { describe, expect, test } from "bun:test";
import { accountExit, gateActions } from "./gate";

describe("the sign-in gate's buttons", () => {
  test("live: sign in first, then the demo", () => {
    expect(gateActions(false, true)).toEqual(["signIn", "openDemo"]);
  });

  test("live, with sign-in not set up: only the demo", () => {
    expect(gateActions(false, false)).toEqual(["openDemo"]);
  });

  // Regression: in the demo, Sign in called the demo's own signIn and the demo link
  // kept ?demo=1, so someone who signed out of the demo could only get back into it.
  test("demo: Sign in leaves for the real app, and no button reopens the demo by URL", () => {
    expect(gateActions(true, true)).toEqual(["signInFromDemo", "backToDemo"]);
    expect(gateActions(true, false)).toEqual(["signInFromDemo", "backToDemo"]);
  });
});

describe("the account menu's last row", () => {
  test("the demo offers Exit demo, never Sign out", () => {
    expect(accountExit(true, true)).toBe("exitDemo");
    expect(accountExit(true, false)).toBe("exitDemo");
  });

  test("live: Sign out only when signed in", () => {
    expect(accountExit(false, true)).toBe("signOut");
    expect(accountExit(false, false)).toBeUndefined();
  });
});
