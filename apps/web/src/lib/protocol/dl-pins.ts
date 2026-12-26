// Which computers this browser has seen speak Direct Link through the relay (WB-1).
//
// Whether a computer advertises `relay-noise-v1` comes from its registry row, which the
// edge serves, so an edge (or whoever controls it) could drop the capability and get
// this browser to refuse it as too old (before P6: to send it plaintext `rpc` frames).
// Once a computer has been seen with it, this browser remembers that for good and keeps
// dialing Direct Link, whatever a later row says.

import type { KeyValueStorage } from "./ids";

export const DL_PINS_KEY = "halterio.dlPinned.v1";
/** More computers than anyone has; past it the oldest pins go first. */
const MAX_PINS = 512;

export class DlPins {
  private readonly ids: string[];

  constructor(private readonly storage: KeyValueStorage | undefined) {
    this.ids = DlPins.read(storage);
  }

  private static read(storage: KeyValueStorage | undefined): string[] {
    try {
      const parsed = JSON.parse(storage?.getItem(DL_PINS_KEY) ?? "[]") as unknown;
      return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === "string") : [];
    } catch {
      return [];
    }
  }

  has(deviceId: string): boolean {
    return this.ids.includes(deviceId);
  }

  /** Remember that `deviceId` speaks Direct Link. */
  pin(deviceId: string): void {
    if (this.has(deviceId)) return;
    // Another tab may have pinned others since this one read.
    for (const id of DlPins.read(this.storage)) if (!this.ids.includes(id)) this.ids.push(id);
    this.ids.push(deviceId);
    while (this.ids.length > MAX_PINS) this.ids.shift();
    try {
      this.storage?.setItem(DL_PINS_KEY, JSON.stringify(this.ids));
    } catch {
      // Full or blocked storage: the pin holds for this page.
    }
  }

  /**
   * Whether to dial `deviceId` over Direct Link: when its row advertises it now (which
   * pins it), or when it was ever seen to (WB-1: never downgraded by a later row).
   */
  speaksDl(deviceId: string, advertised: boolean): boolean {
    if (advertised) this.pin(deviceId);
    return advertised || this.has(deviceId);
  }
}
