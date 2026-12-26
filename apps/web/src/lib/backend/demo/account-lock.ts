// The demo's account lock and device directory (Settings → Account, the lock banner).
// `?demoLock=` picks the state it starts in:
//   (none)     on, this browser approved, five devices, nobody waiting
//   `pending`  the same, with Pixel 9 waiting to join (the banner's request card)
//   `waiting`  this browser waits for an approval (the banner's waiting card)
//   `off`      off, never offered
//   `offer`    off, and offered once (an account from before the lock)
// Approve, Deny, the recovery code and Turn on change it as the live one would.

import { KEYS_CHANGED } from "../../protocol/account-lock";
import { createStore } from "../../store";
import type { AccountDevice, AccountLockApi, AccountLockView, PendingDevice } from "../backend";
import { BOX, CLOUD, MAC } from "./data";

export type DemoLockState = "pending" | "waiting" | "off" | "offer";
export const DEMO_LOCK_STATES: readonly DemoLockState[] = ["pending", "waiting", "off", "offer"];

const BROWSER = "browser-demo-7d31c0e2";
const PIXEL = "android-pixel-2b84e0f1";
/** The demo account's recovery code: Turn on shows it, and a waiting browser takes it. */
const DEMO_RECOVERY = "GJWC-XD5J-9GT7-C24X-VRKZ-XEC7";
const BROWSER_CODE = "7316-0482-5590-2147";

interface Row extends PendingDevice {
  approved: boolean;
}

export function demoAccountLock(state: DemoLockState | undefined, sleep: (ms: number) => Promise<unknown>): AccountLockApi {
  let enabled = state !== "off" && state !== "offer";
  let offer: "existing" | undefined = state === "offer" ? "existing" : undefined;
  let hasRecoveryCode = enabled;
  let rows: Row[] = [
    { deviceId: BROWSER, name: "Chrome on macOS", kind: "browser", platform: "web", joinCode: BROWSER_CODE, approved: state !== "waiting" },
    { deviceId: MAC, name: "Mara’s MacBook Pro", kind: "computer", platform: "macos", joinCode: "1964-3301-8875-0429", approved: true },
    { deviceId: BOX, name: "build-box", kind: "computer", platform: "linux", joinCode: "5027-7781-3349-6612", approved: true },
    { deviceId: CLOUD, name: "Cloud computer", kind: "cloud", platform: "linux", joinCode: "8840-1176-2093-5538", approved: true },
    { deviceId: "ios-91be22c0", name: "Mara’s iPhone", kind: "phone", platform: "ios", joinCode: "3392-6604-1187-7720", approved: true },
    ...(state === "pending" ? [{ deviceId: PIXEL, name: "Pixel 9", kind: "phone", platform: "android", joinCode: "4821-0937-5512-6630", approved: false }] : []),
  ];

  const compute = (): AccountLockView => {
    const me = rows.find((r) => r.deviceId === BROWSER);
    const approved = enabled && !!me?.approved;
    const pending = approved ? rows.filter((r) => !r.approved).map(({ deviceId, name, kind, platform, joinCode }) => ({ deviceId, name, kind, platform, joinCode })) : [];
    const approvers = enabled ? rows.filter((r) => r.approved && r.deviceId !== BROWSER && r.kind !== "cloud").map(({ deviceId, name, kind, platform }) => ({ deviceId, name, kind, platform })) : [];
    const devices: AccountDevice[] = rows.map((r) => ({ deviceId: r.deviceId, name: r.name, kind: r.kind, platform: r.platform, self: r.deviceId === BROWSER, approved: !enabled || r.approved }));
    return {
      enabled,
      approved,
      ...(me ? { joinCode: me.joinCode } : {}),
      pending,
      ...(offer ? { offer } : {}),
      hasRecoveryCode: enabled && hasRecoveryCode,
      ...(approvers.length > 0 ? { approvers } : {}),
      devices,
    };
  };
  const view = createStore<AccountLockView>(compute());
  const update = () => view.set(compute());

  return {
    view,
    async approve(deviceId, joinCode) {
      await sleep(250);
      if (!view.get().approved) throw new Error("this browser isn’t approved");
      const row = rows.find((r) => r.deviceId === deviceId);
      if (!row) throw new Error("that device isn’t waiting any more");
      if (row.joinCode !== joinCode.trim()) throw new Error(KEYS_CHANGED);
      row.approved = true;
      update();
    },
    async deny(deviceId) {
      await sleep(250);
      rows = rows.filter((r) => r.deviceId !== deviceId);
      update();
    },
    async recover(code) {
      await sleep(400);
      const clean = code.toUpperCase().replace(/[\s-]/g, "");
      if (!/^[0-9A-HJKMNP-TV-Z]{24}$/.test(clean)) throw new Error("that isn’t a recovery code");
      if (clean !== DEMO_RECOVERY.replace(/-/g, "")) throw new Error("that recovery code isn’t right");
      const me = rows.find((r) => r.deviceId === BROWSER);
      if (me) me.approved = true;
      update();
    },
    async enable() {
      await sleep(300);
      enabled = true;
      offer = undefined;
      hasRecoveryCode = true;
      for (const r of rows) r.approved = true;
      update();
      return DEMO_RECOVERY;
    },
    async decline() {
      await sleep(150);
      offer = undefined;
      update();
    },
    async acceptLock() {
      await sleep(150);
      update();
    },
  };
}
