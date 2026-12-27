import { afterEach, describe, expect, it, vi } from "vitest";
import { MAX_BODY_MS, readBody, readJsonBody } from "./http";

const post = (body: BodyInit, headers: Record<string, string> = {}) =>
  new Request("https://edge.example/x", { method: "POST", body, headers, ...(body instanceof ReadableStream ? { duplex: "half" } : {}) } as RequestInit);

/** A body that never says how long it is; `pulled` counts what was read. */
const endless = (chunk: number) => {
  const read = { pulled: 0, cancelled: false };
  const stream = new ReadableStream<Uint8Array>({
    pull(controller) {
      read.pulled++;
      controller.enqueue(new Uint8Array(chunk));
    },
    cancel() {
      read.cancelled = true;
    }
  });
  return { stream, read };
};

afterEach(() => vi.useRealTimers());

describe("bodies", () => {
  it("are read whole up to the limit, and not at all past it", async () => {
    expect(await readBody(post("12345"), 5)).toEqual(new TextEncoder().encode("12345"));
    expect(await readBody(post("123456"), 5)).toBeUndefined();
    expect(await readBody(new Request("https://edge.example/x"), 5)).toEqual(new Uint8Array(0));
  });

  it("stop at the limit when the sender doesn't say how long it is (E-11)", async () => {
    const { stream, read } = endless(1000);
    expect(await readBody(post(stream), 10_000)).toBeUndefined();
    expect(read.pulled).toBeLessThan(20);
    expect(read.cancelled).toBe(true);
  });

  it("refuse one that says it is too long before reading any", async () => {
    const { stream, read } = endless(1000);
    const before = read.pulled;
    expect(await readBody(post(stream, { "content-length": "20000" }), 10_000)).toBeUndefined();
    expect(read.pulled).toBeLessThanOrEqual(before + 1);
  });

  it("end in their time, unless they may take as long as they like", async () => {
    vi.useFakeTimers();
    const slow = () => {
      let more!: ReadableStreamDefaultController<Uint8Array>;
      const stream = new ReadableStream<Uint8Array>({ start: (c) => void (more = c).enqueue(new Uint8Array(3)) });
      return { stream, more };
    };
    const late = readJsonBody(post(slow().stream), 100);
    const patient = slow();
    const big = readBody(post(patient.stream), 100, null);
    await vi.advanceTimersByTimeAsync(MAX_BODY_MS);
    expect(await late).toBeUndefined();
    patient.more.enqueue(new Uint8Array(2));
    patient.more.close();
    expect(await big).toHaveLength(5);
  });

  it("are JSON or nothing", async () => {
    expect(await readJsonBody(post('{"name":"é"}'), 100)).toEqual({ name: "é" });
    expect(await readJsonBody(post("{"), 100)).toBeUndefined();
    expect(await readJsonBody(post('{"name":"too long"}'), 10)).toBeUndefined();
  });
});
