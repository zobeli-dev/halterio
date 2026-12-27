import { describe, expect, test } from "bun:test";
import { demoAccountLock } from "./account-lock";
import { demoOptionsFromQuery } from "./index";

const now = () => Promise.resolve();

describe("the demo's account lock", () => {
  test("`?demoLock=` picks the state, unknown values are ignored", () => {
    expect(demoOptionsFromQuery("?demo=1&demoLock=pending").lock).toBe("pending");
    expect(demoOptionsFromQuery("?demo=1&demoLock=bogus").lock).toBeUndefined();
  });

  test("on by default, with the devices and nobody waiting", () => {
    const view = demoAccountLock(undefined, now).view.get();
    expect(view).toMatchObject({ enabled: true, approved: true, pending: [], hasRecoveryCode: true });
    expect(view.devices?.filter((d) => d.self)).toHaveLength(1);
  });

  test("approve and deny change who waits", async () => {
    const lock = demoAccountLock("pending", now);
    expect(lock.view.get().pending.map((p) => p.name)).toEqual(["Pixel 9"]);
    const waiting = lock.view.get().pending[0]!;
    await expect(lock.approve(waiting.deviceId, "0000-0000-0000-0000")).rejects.toThrow("keys changed");
    await lock.approve(waiting.deviceId, waiting.joinCode);
    expect(lock.view.get().pending).toEqual([]);
    expect(lock.view.get().devices?.every((d) => d.approved)).toBe(true);
  });

  test("a waiting browser takes the recovery code; Turn on returns one", async () => {
    const waiting = demoAccountLock("waiting", now);
    expect(waiting.view.get()).toMatchObject({ enabled: true, approved: false, joinCode: "7316-0482-5590-2147" });
    await expect(waiting.recover("nope")).rejects.toThrow("isn’t a recovery code");
    await expect(waiting.recover("AAAA-AAAA-AAAA-AAAA-AAAA-AAAA")).rejects.toThrow("isn’t right");
    await waiting.recover("gjwc xd5j 9gt7 c24x vrkz xec7");
    expect(waiting.view.get().approved).toBe(true);

    const off = demoAccountLock("off", now);
    expect(off.view.get()).toMatchObject({ enabled: false, approved: false });
    expect(await off.enable()).toMatch(/^[0-9A-Z]{4}(-[0-9A-Z]{4}){5}$/);
    expect(off.view.get()).toMatchObject({ enabled: true, approved: true, hasRecoveryCode: true });
  });

  test("Turn off lets a waiting device in; a waiting browser can't", async () => {
    const lock = demoAccountLock("pending", now);
    await lock.disable();
    expect(lock.view.get()).toMatchObject({ enabled: false, pending: [], hasRecoveryCode: false });
    expect(lock.view.get().devices?.find((d) => d.name === "Pixel 9")?.approved).toBe(true);
    await expect(demoAccountLock("waiting", now).disable()).rejects.toThrow("isn’t approved");
  });
});
