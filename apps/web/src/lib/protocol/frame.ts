// The device-room frame codec (relay-surface §2.2). One binary WebSocket message is
//   uleb128(headerByteLength) ‖ header (UTF-8 JSON {s, k, to?, from?}) ‖ payload
// A client never sets `to` or `from`; the relay stamps and strips them.

export interface DeviceFrameHeader {
  /** Stream id. `"rpc"` for RPC, `"echo"` for the liveness echo. */
  s: string;
  /** Kind: `rpc`, `echo`, `dl` (Direct Link through the relay), or `" relay"` (leading space) for the relay's own control frames. */
  k: string;
  to?: string;
  from?: string;
}

export interface DeviceFrame {
  header: DeviceFrameHeader;
  payload: Uint8Array;
}

export const KIND_RPC = "rpc";
export const KIND_ECHO = "echo";
export const KIND_RELAY = " relay";
/** Direct Link through the relay (one-connection-model.md §5.1): `s` and `k` are both `dl`; the payload is one Direct Link message, an empty one closes the conn. */
export const KIND_DL = "dl";

const encoder = new TextEncoder();
const decoder = new TextDecoder();
const EMPTY = new Uint8Array(0);

export class FrameError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "FrameError";
  }
}

export function encodeUleb128(value: number): number[] {
  if (!Number.isInteger(value) || value < 0) throw new FrameError("uleb128: not a non-negative integer");
  const out: number[] = [];
  let n = value;
  do {
    let byte = n & 0x7f;
    n >>>= 7;
    if (n !== 0) byte |= 0x80;
    out.push(byte);
  } while (n !== 0);
  return out;
}

/** Keys in the wire order `s, k, to, from`; absent keys omitted, never null. */
export function encodeFrame(header: DeviceFrameHeader, payload: Uint8Array = EMPTY): Uint8Array {
  const ordered: DeviceFrameHeader = { s: header.s, k: header.k };
  if (header.to !== undefined) ordered.to = header.to;
  if (header.from !== undefined) ordered.from = header.from;
  const json = encoder.encode(JSON.stringify(ordered));
  const len = encodeUleb128(json.length);
  const out = new Uint8Array(len.length + json.length + payload.length);
  out.set(len, 0);
  out.set(json, len.length);
  out.set(payload, len.length + json.length);
  return out;
}

export function decodeFrame(bytes: Uint8Array): DeviceFrame {
  let offset = 0;
  let length = 0;
  let shift = 0;
  for (;;) {
    if (offset >= bytes.length) throw new FrameError("frame: truncated length");
    if (shift >= 32) throw new FrameError("frame: length too long");
    const byte = bytes[offset++] as number;
    length += (byte & 0x7f) * 2 ** shift;
    if ((byte & 0x80) === 0) break;
    shift += 7;
  }
  if (offset + length > bytes.length) throw new FrameError("frame: truncated header");
  let header: unknown;
  try {
    header = JSON.parse(decoder.decode(bytes.subarray(offset, offset + length)));
  } catch {
    throw new FrameError("frame: header is not JSON");
  }
  if (typeof header !== "object" || header === null) throw new FrameError("frame: header is not an object");
  const h = header as Record<string, unknown>;
  if (typeof h.s !== "string" || typeof h.k !== "string") throw new FrameError("frame: header lacks s or k");
  const out: DeviceFrameHeader = { s: h.s, k: h.k };
  if (typeof h.to === "string") out.to = h.to;
  if (typeof h.from === "string") out.from = h.from;
  return { header: out, payload: bytes.subarray(offset + length) };
}

export const encodeText = (text: string): Uint8Array => encoder.encode(text);
export const decodeText = (bytes: Uint8Array): string => decoder.decode(bytes);
