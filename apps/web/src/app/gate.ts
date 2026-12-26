// What the sign-in gate and the account menu offer. Pure, so the rules have tests
// (the components import Vite-only modules and cannot render under `bun test`).
//
// The demo has no account. Nothing it offers may sign a person "in" to the demo again
// when they asked to sign in, and nothing may keep `?demo=1` on the way out.

/** One button on the sign-in gate, in order; the first is the primary one. */
export type GateAction =
  /** The real sign-in (`backend.signIn()` on the live backend). */
  | "signIn"
  /** Leave the demo for the real app, which signs the person in (`leaveDemo`). */
  | "signInFromDemo"
  /** The link into the demo (`/?demo=1`). */
  | "openDemo"
  /** Return to the demo's sessions without a reload. */
  | "backToDemo";

export function gateActions(demo: boolean, signInAvailable: boolean): GateAction[] {
  if (demo) return ["signInFromDemo", "backToDemo"];
  return signInAvailable ? ["signIn", "openDemo"] : ["openDemo"];
}

/** The last row of the account menu: the way out of the demo, or of the account. */
export function accountExit(demo: boolean, signedIn: boolean): "exitDemo" | "signOut" | undefined {
  if (demo) return "exitDemo";
  return signedIn ? "signOut" : undefined;
}
