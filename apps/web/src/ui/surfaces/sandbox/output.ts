// A run's output as the Sandbox surface holds it: lines between two byte offsets of the
// host's mirror, grown at the end by the live stream and at the start by "Load earlier
// output", and ANSI colour codes read into styled pieces. Pure.

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** Lines kept at most; the oldest go first (a run's output can be 256 MiB). */
export const MAX_LINES = 200_000;

export class OutputBuffer {
  /** Byte offset of `lines[0]`'s start. */
  start: number;
  /** Byte offset just past the last byte held. */
  end: number;
  /** Complete lines, then the last (possibly partial) one. */
  lines: string[] = [""];
  /** Bumped on every change, for React. */
  version = 0;
  /** Lines dropped from the start to stay under `MAX_LINES`. */
  dropped = 0;

  constructor(offset = 0) {
    this.start = offset;
    this.end = offset;
  }

  /** An empty buffer moves to start at `offset` (a page read from the end says where it starts). */
  startAt(offset: number): void {
    if (this.count > 0 || this.lines[0] !== "") return;
    this.start = offset;
    this.end = offset;
  }

  /**
   * Output from byte `offset`. What this buffer already holds is skipped; a gap is filled as
   * it comes. `nextOffset`, when the host gives it, is where the output ends exactly: the
   * text is lossy UTF-8, so its own byte count can be a byte or two off.
   */
  append(offset: number, data: string, nextOffset?: number): boolean {
    if (data === "") return false;
    let text = data;
    if (offset < this.end) {
      const bytes = encoder.encode(data);
      const skip = this.end - offset;
      if (skip >= bytes.length) return false;
      text = decoder.decode(bytes.subarray(skip));
      offset = this.end;
    }
    const parts = text.split("\n");
    const last = this.lines.length - 1;
    this.lines[last] = (this.lines[last] ?? "") + (parts[0] ?? "");
    for (let i = 1; i < parts.length; i++) this.lines.push(parts[i] ?? "");
    this.end = nextOffset !== undefined && nextOffset >= offset ? nextOffset : offset + encoder.encode(text).length;
    if (this.lines.length > MAX_LINES) {
      const cut = this.lines.length - MAX_LINES;
      this.start += encoder.encode(this.lines.slice(0, cut).join("\n") + "\n").length;
      this.lines = this.lines.slice(cut);
      this.dropped += cut;
    }
    this.version++;
    return true;
  }

  /** Earlier output, ending at `start`. */
  prepend(offset: number, data: string): boolean {
    if (data === "" || offset >= this.start) return false;
    const bytes = encoder.encode(data);
    const keep = Math.min(bytes.length, this.start - offset);
    const text = decoder.decode(bytes.subarray(0, keep));
    const parts = text.split("\n");
    const head = parts.pop() ?? "";
    this.lines[0] = head + (this.lines[0] ?? "");
    this.lines = [...parts, ...this.lines];
    this.start = offset;
    this.version++;
    return true;
  }

  /** Lines to draw: a trailing empty line (output ending in a newline) is not one. */
  get count(): number {
    const n = this.lines.length;
    return n > 1 && this.lines[n - 1] === "" ? n - 1 : n === 1 && this.lines[0] === "" ? 0 : n;
  }

  get hasEarlier(): boolean {
    return this.start > 0;
  }
}

/** The page to ask for to start reading from the end: the last `page` bytes. */
export const tailOffset = (total: number, page: number): number => Math.max(0, total - page);

export { ansiPieces, stripAnsi, type Piece } from "../../../lib/model/ansi";
