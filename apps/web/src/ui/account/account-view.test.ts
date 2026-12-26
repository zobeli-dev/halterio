import { describe, expect, test } from "bun:test";
import type { AccountDevice } from "../../lib/backend/backend";
import { badgeFooter, codeGroups, deviceLine, deviceStatus, memberDevices, platformLabel, sortDevices } from "./account-view";
import { waitingHint } from "./lock-banner";

const dev = (deviceId: string, kind: string, name: string, extra: Partial<AccountDevice> = {}): AccountDevice => ({ deviceId, kind, name, platform: "", self: false, approved: true, ...extra });

describe("codes", () => {
  test("a join code reads in its four groups, a recovery code in six", () => {
    expect(codeGroups("4821-0937-5512-6630")).toEqual(["4821", "0937", "5512", "6630"]);
    expect(codeGroups(" GJWC-XD5J-9GT7-C24X-VRKZ-XEC7 ")).toHaveLength(6);
    expect(codeGroups("4821093755126630")).toEqual(["4821", "0937", "5512", "6630"]);
    expect(codeGroups("1111 2222")).toEqual(["1111", "2222"]);
    expect(codeGroups("")).toEqual([]);
  });
});

describe("devices", () => {
  test("a device's kind and platform", () => {
    expect(deviceLine({ kind: "computer", platform: "macos" })).toBe("Computer · macOS");
    expect(deviceLine({ kind: "phone", platform: "android" })).toBe("Phone · Android");
    expect(deviceLine({ kind: "browser", platform: "web" })).toBe("Browser");
    expect(deviceLine({ kind: "cloud", platform: "linux" })).toBe("Cloud computer · Linux");
    expect(platformLabel("ios")).toBe("iOS");
    expect(platformLabel("FreeBSD")).toBe("FreeBSD");
    expect(platformLabel("")).toBeUndefined();
  });

  test("status: this browser, approved or waiting while the lock is on, nothing when off", () => {
    expect(deviceStatus(dev("me", "browser", "Chrome", { self: true, approved: false }), true)).toBe("self");
    expect(deviceStatus(dev("mac", "computer", "Mac"), true)).toBe("approved");
    expect(deviceStatus(dev("pixel", "phone", "Pixel", { approved: false }), true)).toBe("waiting");
    expect(deviceStatus(dev("pixel", "phone", "Pixel", { approved: false }), false)).toBe("none");
  });

  test("this browser first, then the ones waiting, then computers, Cloud, phones and browsers by name", () => {
    const list = [
      dev("b2", "browser", "Safari on iOS"),
      dev("p1", "phone", "Mara’s iPhone"),
      dev("pixel", "phone", "Pixel 9", { approved: false }),
      dev("c2", "computer", "studio"),
      dev("cloud", "cloud", "Cloud computer"),
      dev("me", "browser", "Chrome on macOS", { self: true }),
      dev("c1", "computer", "build-box"),
    ];
    expect(sortDevices(list, true).map((d) => d.deviceId)).toEqual(["me", "pixel", "c1", "c2", "cloud", "p1", "b2"]);
    // With the lock off nobody waits: Pixel 9 sorts with the phones.
    expect(sortDevices(list, false).map((d) => d.deviceId)).toEqual(["me", "c1", "c2", "cloud", "p1", "pixel", "b2"]);
  });

  test("the badge counts the account's own devices", () => {
    const devices = [dev("me", "browser", "Chrome", { self: true }), dev("mac", "computer", "Mac"), dev("pixel", "phone", "Pixel", { approved: false })];
    expect(memberDevices({ enabled: true, devices })).toHaveLength(2);
    expect(badgeFooter({ enabled: true, devices })).toBe("2 devices · Account lock on");
    expect(badgeFooter({ enabled: false, devices })).toBe("3 devices · Account lock off");
    expect(badgeFooter({ enabled: true, devices: [devices[0]!] })).toBe("1 device · Account lock on");
    expect(badgeFooter({ enabled: false })).toBe("Account lock off");
  });
});

describe("the waiting card's hint", () => {
  test("names the one device to compare with, or says it generally", () => {
    const d = (name: string) => ({ deviceId: name, name, kind: "computer", platform: "macos" });
    expect(waitingHint([d("MacBook Pro")])).toBe("Check that MacBook Pro shows the same code.");
    expect(waitingHint([d("A"), d("B")])).toBe("Check that the device you approve it on shows the same code.");
    expect(waitingHint([])).toBeUndefined();
  });
});
