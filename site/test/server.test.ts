// Static serving: cache policy and compression, against the real server in production mode.
//   cd site && bun test

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { brotliDecompressSync, gunzipSync } from "node:zlib";
import { readFileSync } from "node:fs";
import path from "node:path";

const PORT = 20000 + Math.floor(Math.random() * 20000);
const SITE = `http://localhost:${PORT}`;
const PUBLIC = path.resolve(import.meta.dir, "..", "public");
let site: ReturnType<typeof Bun.spawn>;
let edge: ReturnType<typeof Bun.serve>;
let versionReads = 0;
const refreshStarted = Promise.withResolvers<void>();
const releaseVersion = Promise.withResolvers<void>();

beforeAll(async () => {
  edge = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(req) {
      if (new URL(req.url).pathname !== "/releases/latest.txt") return new Response(null, { status: 404 });
      if (++versionReads === 1) return new Response(null, { status: 503 });
      refreshStarted.resolve();
      await releaseVersion.promise;
      return new Response("1.2.3\n");
    },
  });
  site = Bun.spawn(["bun", "server.ts"], {
    cwd: path.resolve(import.meta.dir, ".."),
    // Production: files are cached and brotli is on. No SESSION_SECRET: account routes are off.
    env: { ...process.env, PORT: String(PORT), NODE_ENV: "production", SESSION_SECRET: "", EDGE: edge.url.origin },
    stdout: "ignore",
    stderr: "ignore",
  });
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(`${SITE}/healthz`)).ok) return;
    } catch {}
    await Bun.sleep(50);
  }
  throw new Error("the site didn't start");
});

afterAll(() => {
  site.kill();
  edge.stop(true);
});

test("downloads retry an unavailable release and share one refresh across platforms", async () => {
  const download = (platform: string) => fetch(`${SITE}/download/${platform}`, { redirect: "manual" });
  expect((await download("macos")).status).toBe(503);
  expect(versionReads).toBe(1);
  const responses = Promise.all(["windows", "linux-x86_64", "macos", "windows-zip"].map(download));
  await refreshStarted.promise;
  try {
    // Other requests must still be served while the downloads wait for the edge.
    expect((await fetch(`${SITE}/healthz`)).ok).toBe(true);
  } finally {
    releaseVersion.resolve();
  }
  for (const res of await responses) {
    expect(res.status).toBe(302);
    expect(res.headers.get("location")).toStartWith(`${edge.url.origin}/releases/halterio-1.2.3-`);
  }
  expect((await download("linux-arm64")).headers.get("location")).toEndWith("linux-aarch64.tar.gz");
  expect(versionReads).toBe(2);
});

const get = (pathname: string, encoding?: string) => fetch(`${SITE}${pathname}`, { headers: encoding === undefined ? {} : { "accept-encoding": encoding }, decompress: false });

describe("cache-control", () => {
  test("only versioned vendor files are immutable", async () => {
    expect((await get("/vendor/three-LICENSE.txt")).headers.get("cache-control")).toBe("public, max-age=31536000, immutable");
  });

  test("fonts and images are cached briefly and revalidated in the background", async () => {
    for (const p of ["/fonts/HankenGrotesk-Regular.woff2", "/img/web-app-session.webp", "/og-wings.jpg", "/favicon.ico", "/assets/marks/hermes.svg"]) {
      const res = await get(p);
      expect(res.status).toBe(200);
      expect(res.headers.get("cache-control")).toBe("public, max-age=3600, stale-while-revalidate=604800");
      expect(res.headers.get("etag")).toBeTruthy();
    }
  });

  test("pages, styles and scripts are revalidated every time", async () => {
    for (const p of ["/", "/pricing", "/styles.css", "/app.js"]) expect((await get(p)).headers.get("cache-control")).toBe("public, max-age=0, must-revalidate");
  });
});

describe("compression", () => {
  const source = readFileSync(path.join(PUBLIC, "styles.css"));

  test("brotli when the browser accepts it", async () => {
    const res = await get("/styles.css", "gzip, deflate, br, zstd");
    expect(res.headers.get("content-encoding")).toBe("br");
    expect(res.headers.get("vary")).toBe("accept-encoding");
    expect(Buffer.from(brotliDecompressSync(new Uint8Array(await res.arrayBuffer())))).toEqual(source);
  });

  test("gzip without br, or with br refused", async () => {
    for (const accept of ["gzip, deflate", "gzip, br;q=0"]) {
      const res = await get("/styles.css", accept);
      expect(res.headers.get("content-encoding")).toBe("gzip");
      expect(Buffer.from(gunzipSync(new Uint8Array(await res.arrayBuffer())))).toEqual(source);
    }
  });

  test("plain without either, and never for images", async () => {
    expect((await get("/styles.css", "identity")).headers.get("content-encoding")).toBeNull();
    expect((await get("/img/web-app-session.webp", "gzip, br")).headers.get("content-encoding")).toBeNull();
  });
});
