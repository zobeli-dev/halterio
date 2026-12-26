import { describe, expect, it } from "vitest";
import { readBody, readJsonBody } from "./http";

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

  it("are JSON or nothing", async () => {
    expect(await readJsonBody(post('{"name":"é"}'), 100)).toEqual({ name: "é" });
    expect(await readJsonBody(post("{"), 100)).toBeUndefined();
    expect(await readJsonBody(post('{"name":"too long"}'), 10)).toBeUndefined();
  });
});
