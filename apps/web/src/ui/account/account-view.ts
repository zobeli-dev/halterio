// What Settings → Account and the lock cards say about devices, and codes, apart
// from React so tests read it.

import type { AccountDevice, AccountLockView } from "../../lib/backend/backend";
import { joinKind } from "./lock-banner";

/** "4821-0937-5512-6630" → ["4821", "0937", "5512", "6630"]; a code without dashes is cut in fours. */
export function codeGroups(code: string): string[] {
  const parts = code
    .trim()
    .split(/[\s-]+/)
    .filter((p) => p !== "");
  if (parts.length !== 1) return parts;
  return parts[0]!.match(/.{1,4}/g) ?? [];
}

const PLATFORMS: Record<string, string> = { macos: "macOS", darwin: "macOS", windows: "Windows", linux: "Linux", ios: "iOS", ipados: "iPadOS", android: "Android" };

/** "macOS", "Android"; nothing for a browser's `web` or a Cloud computer's own `cloud`. */
export function platformLabel(platform: string): string | undefined {
  const p = platform.trim().toLowerCase();
  if (p === "" || p === "web" || p === "cloud") return undefined;
  return PLATFORMS[p] ?? platform.trim();
}

/** "Computer · macOS", "Phone · Android", "Browser", "Cloud computer · Linux". */
export function deviceLine(d: { kind: string; platform: string }): string {
  const platform = platformLabel(d.platform);
  return platform ? `${joinKind(d)} · ${platform}` : joinKind(d);
}

/** What a device's row says on the right. */
export type DeviceStatus = "self" | "approved" | "waiting" | "none";

export function deviceStatus(d: AccountDevice, lockOn: boolean): DeviceStatus {
  if (d.self) return "self";
  if (!lockOn) return "none";
  return d.approved ? "approved" : "waiting";
}

export const DEVICE_STATUS_LABEL: Record<DeviceStatus, string> = { self: "This browser", approved: "Approved", waiting: "Waiting for approval", none: "" };

const KIND_ORDER: Record<string, number> = { computer: 0, cloud: 1, phone: 2, browser: 3 };

/** This browser first, then the ones waiting (they need you), then the rest: computers,
 * Cloud computers, phones, browsers, each by name. */
export function sortDevices(devices: readonly AccountDevice[], lockOn: boolean): AccountDevice[] {
  const rank = (d: AccountDevice) => ({ self: 0, waiting: 1, approved: 2, none: 2 })[deviceStatus(d, lockOn)];
  return [...devices].sort(
    (a, b) => rank(a) - rank(b) || (KIND_ORDER[a.kind] ?? 4) - (KIND_ORDER[b.kind] ?? 4) || a.name.localeCompare(b.name, undefined, { sensitivity: "base" }) || a.deviceId.localeCompare(b.deviceId),
  );
}

/** The account's own devices: every listed one when the lock is off, the approved ones when on. */
export function memberDevices(view: Pick<AccountLockView, "enabled" | "devices">): AccountDevice[] {
  return (view.devices ?? []).filter((d) => !view.enabled || d.approved);
}

/** The badge's foot: "4 devices · Account lock on". */
export function badgeFooter(view: Pick<AccountLockView, "enabled" | "devices">): string {
  const n = memberDevices(view).length;
  const devices = n === 0 ? "" : `${n} ${n === 1 ? "device" : "devices"} · `;
  return `${devices}Account lock ${view.enabled ? "on" : "off"}`;
}
