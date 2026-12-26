// Ids the browser mints: UUID v4 for sessions, messages and sockets; the stable
// `web-{8 hex}` id of this browser profile on the registry (registry-and-bff §A7).

export function uuid(): string {
  const c = globalThis.crypto;
  if (c && typeof c.randomUUID === "function") return c.randomUUID();
  const bytes = new Uint8Array(16);
  if (c && typeof c.getRandomValues === "function") c.getRandomValues(bytes);
  else for (let i = 0; i < 16; i++) bytes[i] = Math.floor(Math.random() * 256);
  bytes[6] = ((bytes[6] as number) & 0x0f) | 0x40;
  bytes[8] = ((bytes[8] as number) & 0x3f) | 0x80;
  const hex = [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export function randomHex(chars: number): string {
  const bytes = new Uint8Array(Math.ceil(chars / 2));
  const c = globalThis.crypto;
  if (c && typeof c.getRandomValues === "function") c.getRandomValues(bytes);
  else for (let i = 0; i < bytes.length; i++) bytes[i] = Math.floor(Math.random() * 256);
  return [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("").slice(0, chars);
}

export interface KeyValueStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

/** `localStorage`, or undefined where there is none or it throws (private mode, tests). */
export function browserStorage(): KeyValueStorage | undefined {
  try {
    const s = (globalThis as { localStorage?: KeyValueStorage }).localStorage;
    if (!s) return undefined;
    s.getItem("halterio.probe");
    return s;
  } catch {
    return undefined;
  }
}

const WEB_ID = /^web-[0-9a-f]{8}$/;
export const WEB_DEVICE_KEY = "halterio.web.deviceId";

/**
 * The registry socket's device id: stable per browser profile, because the room keeps a
 * push counter per id forever. Never `cloud-` or `ios-`. Without storage it is per load.
 */
export function webDeviceId(storage: KeyValueStorage | undefined = browserStorage()): string {
  try {
    const kept = storage?.getItem(WEB_DEVICE_KEY);
    if (kept && WEB_ID.test(kept)) return kept;
  } catch {
    // fall through to a per-load id
  }
  const id = `web-${randomHex(8)}`;
  try {
    storage?.setItem(WEB_DEVICE_KEY, id);
  } catch {
    // a per-load id is fine
  }
  return id;
}

/** The HLC writer suffix: the device id plus four hex per tab, so two tabs never mint the same clock. */
export const hlcSuffix = (deviceId: string): string => `${deviceId}-${randomHex(4)}`;

/** Percent-encode a URL component the way the Rust clients do (unreserved = alphanumerics and `-_.~`). */
export const encodeComponent = (value: string): string =>
  encodeURIComponent(value).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
