// Static serving of the Vite build, with the SPA fallback. Adapted from site/server.ts.

import { existsSync, readdirSync, statSync } from "node:fs";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { promisify } from "node:util";
import { brotliCompress, constants as zlib } from "node:zlib";
import type { Config } from "./config";

const TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".map": "application/json; charset=utf-8",
  ".webmanifest": "application/manifest+json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".webp": "image/webp",
  ".avif": "image/avif",
  ".ico": "image/x-icon",
  ".woff2": "font/woff2",
  ".txt": "text/plain; charset=utf-8",
  ".xml": "application/xml; charset=utf-8",
  ".wasm": "application/wasm",
};
const COMPRESSIBLE = new Set([".html", ".css", ".js", ".mjs", ".json", ".map", ".webmanifest", ".svg", ".txt", ".xml", ".wasm"]);
// Fonts and images are immutable by file name; everything else is revalidated.
const LONG_CACHE = new Set([".woff2", ".png", ".webp", ".avif", ".jpg", ".svg", ".ico"]);
const IMMUTABLE = "public, max-age=31536000, immutable";
const brotli = promisify(brotliCompress);

interface Entry {
  readonly body: Uint8Array;
  readonly gz: Uint8Array | null;
  readonly br: Uint8Array | null;
  readonly type: string;
  readonly etag: string;
  readonly ext: string;
}

export interface StaticFiles {
  /** A response for a GET or HEAD outside /auth and /api. */
  respond(request: Request, pathname: string): Promise<Response>;
  /** Read and compress the shell and its scripts and styles ahead of the first visitor. */
  warm(): Promise<void>;
}

/** Whether the client lists `coding` with a non-zero weight. */
const accepts = (header: string, coding: string): boolean =>
  header.split(",").some((part) => {
    const [name, ...params] = part.trim().toLowerCase().split(";");
    if (name !== coding) return false;
    const q = params.map((p) => p.trim()).find((p) => p.startsWith("q="));
    return !q || Number(q.slice(2)) > 0;
  });

export const createStatic = (config: Config, headers: { app: Record<string, string>; plain: Record<string, string> }): StaticFiles => {
  const root = config.distDir;
  const cache = new Map<string, Promise<Entry>>();

  const read = async (file: string): Promise<Entry> => {
    const body = new Uint8Array(await readFile(file));
    const ext = path.extname(file).toLowerCase();
    const compress = COMPRESSIBLE.has(ext) && body.length >= 256;
    return {
      body,
      ext,
      type: TYPES[ext] ?? "application/octet-stream",
      etag: `"${Bun.hash(body).toString(16)}"`,
      gz: compress ? Bun.gzipSync(body, { level: config.development ? 6 : 9 }) : null,
      // Once per file, then cached. Skipped in development, where nothing is cached.
      br:
        compress && !config.development
          ? new Uint8Array(await brotli(body, { params: { [zlib.BROTLI_PARAM_QUALITY]: body.length > 1_000_000 ? 5 : 11, [zlib.BROTLI_PARAM_SIZE_HINT]: body.length } }))
          : null,
    };
  };

  const load = (file: string): Promise<Entry> => {
    if (config.development) return read(file);
    let entry = cache.get(file);
    if (!entry) {
      entry = read(file);
      cache.set(file, entry);
      entry.catch(() => cache.delete(file));
    }
    return entry;
  };

  /** The file for a path, never outside the build directory. */
  const resolve = (pathname: string): string | null => {
    let decoded: string;
    try {
      decoded = decodeURIComponent(pathname);
    } catch {
      return null;
    }
    if (decoded.includes("\0")) return null;
    const full = path.resolve(root, `.${decoded}`);
    if (!full.startsWith(root + path.sep)) return null;
    try {
      return existsSync(full) && statSync(full).isFile() ? full : null;
    } catch {
      return null;
    }
  };

  const serve = async (request: Request, file: string, cacheControl: string, base: Record<string, string>): Promise<Response> => {
    const entry = await load(file);
    const out: Record<string, string> = { ...base, "content-type": entry.type, etag: entry.etag, vary: "accept-encoding", "cache-control": cacheControl };
    if (request.headers.get("if-none-match") === entry.etag) return new Response(null, { status: 304, headers: out });
    const encodings = request.headers.get("accept-encoding") ?? "";
    let body = entry.body;
    if (entry.br && accepts(encodings, "br")) {
      out["content-encoding"] = "br";
      body = entry.br;
    } else if (entry.gz && accepts(encodings, "gzip")) {
      out["content-encoding"] = "gzip";
      body = entry.gz;
    }
    out["content-length"] = String(body.length);
    return new Response(request.method === "HEAD" ? null : (body as Uint8Array<ArrayBuffer>), { status: 200, headers: out });
  };

  const notFound = (): Response => new Response("Not found", { status: 404, headers: { ...headers.plain, "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" } });

  return {
    async warm() {
      if (config.development) return;
      const assets = path.join(root, "assets");
      const names = existsSync(assets) ? readdirSync(assets).filter((name) => /\.(js|css)$/.test(name)).map((name) => path.join(assets, name)) : [];
      const index = path.join(root, "index.html");
      await Promise.all([...(existsSync(index) ? [index] : []), ...names].map((file) => load(file).catch(() => undefined)));
    },
    async respond(request, pathname) {
      const underAssets = pathname.startsWith("/assets/");
      const file = pathname === "/" || pathname === "/index.html" ? null : resolve(pathname);
      if (file) {
        const ext = path.extname(file).toLowerCase();
        if (ext === ".html") return serve(request, file, "no-cache", headers.app);
        return serve(request, file, underAssets || LONG_CACHE.has(ext) ? IMMUTABLE : "public, max-age=0, must-revalidate", headers.plain);
      }
      // A stale chunk URL answered with HTML would break module loading silently.
      if (underAssets) return notFound();
      const last = pathname.slice(pathname.lastIndexOf("/") + 1);
      if (last.includes(".") && pathname !== "/index.html") return notFound();
      const index = path.join(root, "index.html");
      if (!existsSync(index)) {
        return new Response("The app isn’t built yet. Run `bun run build`.", { status: 503, headers: { ...headers.plain, "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" } });
      }
      return serve(request, index, "no-cache", headers.app);
    },
  };
};
