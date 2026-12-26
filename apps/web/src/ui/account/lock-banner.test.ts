import { describe, expect, test } from "bun:test";
import { approverNames, joinKind, joinTitle, justApproved, lockBanner, waitingCopy } from "./lock-banner";

const phone = { deviceId: "pixel", name: "Pixel 9", kind: "phone", platform: "android", joinCode: "4821-0937-5512-6630" };
const base = { enabled: false, approved: false, pending: [], hasRecoveryCode: false };

describe("the account lock banner", () => {
  test("an approved browser shows who wants to join", () => {
    const banner = lockBanner({ ...base, enabled: true, approved: true, pending: [phone] }, false);
    expect(banner.kind).toBe("requests");
    expect(joinTitle(phone)).toBe("Pixel 9 wants to join your account");
    expect(joinTitle({ ...phone, name: " " })).toBe("A device wants to join your account");
    expect(joinKind(phone)).toBe("Phone");
    expect(joinKind({ ...phone, kind: "cloud" })).toBe("Cloud computer");
    expect(lockBanner({ ...base, enabled: true, approved: true }, false).kind).toBe("none");
  });

  test("a waiting browser shows its code, and Later folds it into a pill", () => {
    const mac = { deviceId: "mac", name: "MacBook Pro", kind: "computer", platform: "macos" };
    expect(lockBanner({ ...base, enabled: true, joinCode: "1111-2222-3333-4444", approvers: [mac] }, false)).toEqual({
      kind: "waiting",
      code: "1111-2222-3333-4444",
      copy: "Open Halterio on MacBook Pro and approve this browser there.",
      elsewhere: true,
      hint: "Check that MacBook Pro shows the same code.",
    });
    // Nobody that could approve it: the recovery code.
    const alone = lockBanner({ ...base, enabled: true, joinCode: "1111-2222-3333-4444" }, false);
    expect(alone.kind === "waiting" && !alone.elsewhere && alone.copy.includes("recovery code")).toBe(true);
    expect(lockBanner({ ...base, enabled: true, joinCode: "1111-2222-3333-4444" }, true)).toEqual({ kind: "waitingPill", code: "1111-2222-3333-4444" });
    // Waiting browsers never see others' requests.
    expect(lockBanner({ ...base, enabled: true, pending: [phone], joinCode: "1" }, false).kind).toBe("waiting");
  });

  test("it names where to approve, and notices the approval", () => {
    const d = (name: string, kind = "computer") => ({ deviceId: `${name}-${kind}`, name, kind, platform: "" });
    expect(approverNames([])).toBeUndefined();
    expect(approverNames([d("MacBook Pro"), d("Pixel 9", "phone")])).toBe("MacBook Pro or Pixel 9");
    expect(approverNames([d("A"), d("B"), d(" ", "browser"), d("D")])).toBe("A, B, a browser you use or another of your devices");
    expect(waitingCopy([])).not.toContain("'");
    const waiting = { ...base, enabled: true, joinCode: "1" };
    expect(justApproved(waiting, { ...waiting, approved: true })).toBe(true);
    expect(justApproved(undefined, { ...waiting, approved: true })).toBe(false);
    expect(justApproved({ ...waiting, approved: true }, { ...waiting, approved: true })).toBe(false);
  });

  test("an older account is asked once; a new one isn't asked (it turns on by itself)", () => {
    const offer = lockBanner({ ...base, offer: "existing" }, false);
    expect(offer.kind).toBe("offer");
    if (offer.kind === "offer") expect(offer.copy).not.toContain("'");
    expect(lockBanner({ ...base, offer: "new" }, false).kind).toBe("none");
    expect(lockBanner(base, false).kind).toBe("none");
  });

  test("a lock this browser holds back asks the person first (F3-4)", () => {
    const confirm = { sig: "s", title: "Account lock was turned on from “Mac mini”", body: "…" };
    expect(lockBanner({ ...base, offer: "existing", confirm }, false)).toEqual({ kind: "confirm", ...confirm });
  });
});
