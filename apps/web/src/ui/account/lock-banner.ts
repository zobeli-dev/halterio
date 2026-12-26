// What the account lock banner shows (AccountLockBanner.tsx), apart from React so tests
// read it.

import type { AccountLockView, ApproverDevice, PendingDevice } from "../../lib/backend/backend";

export type LockBanner =
  | { kind: "none" }
  | { kind: "requests"; pending: PendingDevice[]; title: (d: PendingDevice) => string; kind_: (d: PendingDevice) => string }
  /** `copy` says where to approve it; with another device that can (`elsewhere`), the code
   * follows it, and `hint` says to compare it. */
  | { kind: "waiting"; code: string; copy: string; elsewhere: boolean; hint?: string }
  /** Put away with Later: a one-line pill that opens it again, never gone until approved. */
  | { kind: "waitingPill"; code: string }
  | { kind: "offer"; copy: string }
  /** A lock turned on by a device this browser didn't know (F3-4): Accept, or leave it. */
  | { kind: "confirm"; sig: string; title: string; body: string };

/** "Pixel 9 wants to join your account". */
export const joinTitle = (d: PendingDevice): string => `${d.name.trim() || "A device"} wants to join your account`;

/** "Phone", "Computer", "Browser", "Cloud computer". */
export const joinKind = (d: Pick<PendingDevice, "kind">): string =>
  d.kind === "phone" ? "Phone" : d.kind === "browser" ? "Browser" : d.kind === "cloud" ? "Cloud computer" : "Computer";

/** "MacBook Pro", "MacBook Pro or Pixel 9", "A, B, C or another of your devices". */
export function approverNames(approvers: readonly ApproverDevice[]): string | undefined {
  const names: string[] = [];
  for (const d of approvers) {
    const name = d.name.trim() || (d.kind === "phone" ? "your phone" : d.kind === "browser" ? "a browser you use" : "another computer");
    if (!names.includes(name)) names.push(name);
  }
  if (names.length === 0) return undefined;
  if (names.length === 1) return names[0];
  if (names.length <= 3) return `${names.slice(0, -1).join(", ")} or ${names[names.length - 1]}`;
  return `${names.slice(0, 3).join(", ")} or another of your devices`;
}

/** Where to approve this browser, or, with no device left that can, the recovery code. */
export function waitingCopy(approvers: readonly ApproverDevice[]): string {
  const names = approverNames(approvers);
  return names
    ? `Open Halterio on ${names} and approve this browser there.`
    : "None of your devices that could approve this browser is signed in. Use your recovery code.";
}

/** Under the code: "Check that MacBook Pro shows the same code." */
export function waitingHint(approvers: readonly ApproverDevice[]): string | undefined {
  const names = approverNames(approvers);
  if (!names) return undefined;
  return approvers.length === 1 ? `Check that ${names} shows the same code.` : "Check that the device you approve it on shows the same code.";
}

/** `hidden`: the person put the waiting notice away for now (it stays as a pill). */
export function lockBanner(view: AccountLockView, hidden: boolean): LockBanner {
  if (view.enabled && view.approved && view.pending.length > 0) return { kind: "requests", pending: view.pending, title: joinTitle, kind_: joinKind };
  if (view.enabled && !view.approved && view.joinCode) {
    if (hidden) return { kind: "waitingPill", code: view.joinCode };
    const approvers = view.approvers ?? [];
    const hint = waitingHint(approvers);
    return { kind: "waiting", code: view.joinCode, copy: waitingCopy(approvers), elsewhere: hint !== undefined, ...(hint ? { hint } : {}) };
  }
  if (!view.enabled && view.confirm) return { kind: "confirm", ...view.confirm };
  if (!view.enabled && view.offer === "existing") {
    return { kind: "offer", copy: "The devices signed in now stay approved. After that, a new device joins your account only once one of yours approves it." };
  }
  return { kind: "none" };
}

/** This browser went from waiting to approved: say so once. */
export const justApproved = (before: AccountLockView | undefined, after: AccountLockView): boolean =>
  !!before && before.enabled && !before.approved && after.enabled && after.approved;
