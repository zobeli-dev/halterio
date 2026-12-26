import { describe, expect, it, vi } from "vitest";
import { handleReleaseRoute } from "./release-route";

const bucket = (objects: Record<string, string>) =>
  ({
    get: async (key: string) =>
      key in objects
        ? { size: objects[key]!.length, httpEtag: '"e"', body: new Response(objects[key]).body }
        : null
  }) as unknown as R2Bucket;

const get = (path: string, objects: Record<string, string> = {}) => {
  const url = new URL(`https://edge.test${path}`);
  return handleReleaseRoute(new Request(url), { RELEASES: bucket(objects) }, url);
};

describe("/releases", () => {
  it("serves a release file", async () => {
    const res = await get("/releases/latest.txt", { "latest.txt": "0.8.0" });
    expect(res?.status).toBe(200);
    expect(res?.headers.get("content-type")).toBe("text/plain; charset=utf-8");
    expect(await res?.text()).toBe("0.8.0");
  });

  it("uses only metadata for HEAD, with the same headers as GET", async () => {
    const url = new URL("https://edge.test/releases/installer.zip");
    const head = vi.fn(async (key: string) => key === "installer.zip" ? { size: 3, httpEtag: '"e"' } : null);
    const getBody = vi.fn(bucket({ "installer.zip": "zip" }).get);
    const releases = { head, get: getBody } as unknown as R2Bucket;
    const probe = (url: URL) => handleReleaseRoute(new Request(url, { method: "HEAD" }), { RELEASES: releases }, url);
    const response = await probe(url);
    expect(response?.status).toBe(200);
    expect(response?.body).toBeNull();
    expect(head).toHaveBeenCalledWith("installer.zip");
    const download = await get(url.pathname, { "installer.zip": "zip" });
    expect([...response!.headers]).toEqual([...download!.headers]);
    expect((await probe(new URL("/releases/missing.zip", url)))?.status).toBe(404);
    expect(getBody).not.toHaveBeenCalled();
  });

  it("serves a manifest's signature as text that may change, like the manifest", async () => {
    const res = await get("/releases/manifest.json.sig", { "manifest.json.sig": "c2ln\n" });
    expect(res?.headers.get("content-type")).toBe("text/plain; charset=utf-8");
    expect(res?.headers.get("cache-control")).toBe("public, max-age=60");
    const artifact = await get("/releases/halterio-0.8.0-linux-x86_64.tar.gz", { "halterio-0.8.0-linux-x86_64.tar.gz": "x" });
    expect(artifact?.headers.get("cache-control")).toContain("immutable");
  });

  // E-11 (docs/security/account-remote-review.md): a malformed %-escape
  // threw out of decodeURIComponent and answered 500.
  it("answers 400 for a malformed path, not 500", async () => {
    expect((await get("/releases/%E0%A4%A"))?.status).toBe(400);
    expect((await get("/releases/a%2F..%2Fb"))?.status).toBe(400);
  });

  it("leaves other paths alone", async () => {
    expect(await get("/release/latest.txt")).toBeUndefined();
  });
});
