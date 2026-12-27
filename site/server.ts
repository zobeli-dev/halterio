// Halterio landing: static files. Runs on Bun.
//
//   PORT            listen port (Railway sets it)
//   CANONICAL_HOST  www.<host> redirects here; other hosts are served with noindex
//   EDGE            the release edge; /download/* and /install.sh redirect to it
//   SESSION_SECRET, ACCOUNT_EDGE, WORKOS_CLIENT_ID, SITE_URL
//                   sign-in (account.ts, delete-account.ts)

import { readFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import path from "node:path";
import { promisify } from "node:util";
import zlib from "node:zlib";
import { accountConfig, handleAccount } from "./account";
import { type Checksums, checksumsFrom } from "./checksums";

const PORT = Number(process.env.PORT ?? 3000);
const PUBLIC_DIR = path.resolve(import.meta.dir, "public");
const CANONICAL_HOST = (process.env.CANONICAL_HOST ?? "").trim().toLowerCase();
const EDGE = (process.env.EDGE ?? "https://api.halterio.com").trim().replace(/\/+$/, "");
const ACCOUNT = accountConfig(process.env, PORT);
if (!ACCOUNT.secret) console.warn("SESSION_SECRET is unset: sign-in is off");

// Download routes: the page links these, never the edge itself. Each one redirects to the
// file of the latest release, so a new release needs no change here.
const DOWNLOADS: Record<string, (v: string) => string> = {
  macos: (v) => `halterio-${v}-macos-arm64.dmg`,
  windows: (v) => `halterio-${v}-windows-x86_64-setup.exe`,
  "windows-zip": (v) => `halterio-${v}-windows-x86_64.zip`,
  "linux-x86_64": (v) => `halterio-${v}-linux-x86_64.tar.gz`,
  "linux-arm64": (v) => `halterio-${v}-linux-aarch64.tar.gz`,
};
// Concurrent downloads share the refresh. Keep the last good value on a
// failed refresh, but let the next request retry immediately.
function cachedRelease<T>(load: () => Promise<T | null>) {
  let latest: { value: T; at: number } | undefined;
  let pending: Promise<T | null> | undefined;
  return async () => {
    if (latest && Date.now() - latest.at < 5 * 60 * 1000) return latest.value;
    pending ??= load().then((value) => {
      if (value !== null) latest = { value, at: Date.now() };
      return latest?.value ?? null;
    }).finally(() => {
      pending = undefined;
    });
    return pending;
  };
}

const latestVersion = cachedRelease(async () => {
  try {
    const res = await fetch(`${EDGE}/releases/latest.txt`, { signal: AbortSignal.timeout(5000) });
    const version = res.ok ? (await res.text()).trim() : "";
    if (/^\d+\.\d+\.\d+([-+][\w.]+)?$/.test(version)) return version;
    console.error(`latest.txt: unexpected answer (${res.status})`);
  } catch (err) {
    console.error(`latest.txt: ${err}`);
  }
  return null;
});

// Only a verified manifest can replace the cached checksums.
const latestChecksums = cachedRelease<Checksums>(async () => {
  try {
    const [manifest, signature] = await Promise.all(
      ["manifest.json", "manifest.json.sig"].map((name) => fetch(`${EDGE}/releases/${name}`, { signal: AbortSignal.timeout(5000) })),
    );
    if (manifest.ok && signature.ok) {
      const value = checksumsFrom(new Uint8Array(await manifest.arrayBuffer()), await signature.text(), DOWNLOADS);
      if (value) return value;
      console.error("manifest.json: the signature doesn't verify");
    } else {
      console.error(`manifest.json: unexpected answer (${manifest.status}, signature ${signature.status})`);
    }
  } catch (err) {
    console.error(`manifest.json: ${err}`);
  }
  return null;
});

function redirect(location: string): Response {
  return new Response(null, { status: 302, headers: { location, "cache-control": "no-store", ...SECURITY_HEADERS } });
}

const TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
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
  ".mp4": "video/mp4",
  ".webm": "video/webm",
};
const COMPRESSIBLE = new Set([".html", ".css", ".js", ".json", ".webmanifest", ".svg", ".txt", ".xml"]);
// Fonts and images keep their names when a release replaces them (screenshots do every
// release), so they are cached for an hour and then revalidated in the background (the ETag
// makes that a 304). Only public/vendor is immutable: its files carry their version in the
// name. The HTML, CSS and scripts are revalidated on every use.
const ASSET_CACHE = new Set([".woff2", ".png", ".webp", ".avif", ".jpg", ".svg", ".ico", ".mp4", ".webm"]);
const CACHE = {
  immutable: "public, max-age=31536000, immutable",
  asset: "public, max-age=3600, stale-while-revalidate=604800",
  revalidate: "public, max-age=0, must-revalidate",
} as const;
const brotli = promisify(zlib.brotliCompress);

const SECURITY_HEADERS: Record<string, string> = {
  "x-content-type-options": "nosniff",
  "x-frame-options": "DENY",
  "referrer-policy": "strict-origin-when-cross-origin",
  "permissions-policy": "camera=(), microphone=(), geolocation=()",
  "strict-transport-security": "max-age=31536000; includeSubDomains",
  "content-security-policy":
    "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
};

const DEVELOPMENT = process.env.NODE_ENV === "development";
const cache = new Map<string, ReturnType<typeof readAsset>>();

async function readAsset(file: string) {
  const body = new Uint8Array(await readFile(file));
  const ext = path.extname(file).toLowerCase();
  const type = TYPES[ext] ?? "application/octet-stream";
  const compress = COMPRESSIBLE.has(ext);
  const gz = compress ? Bun.gzipSync(body, { level: 9 }) : null;
  // Brotli at its best quality, once per file and then cached (apps/web/server/static.ts
  // does the same). Skipped in development, where nothing is cached.
  const br = compress && !DEVELOPMENT ? new Uint8Array(await brotli(body, { params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 11, [zlib.constants.BROTLI_PARAM_SIZE_HINT]: body.length } })) : null;
  const etag = `"${Bun.hash(body).toString(16)}"`;
  return { body, gz, br, type, etag };
}

function load(file: string) {
  if (DEVELOPMENT) return readAsset(file);
  // Cache the promise before reading, so the first visitors only pay for
  // one read and one compression of the file.
  let entry = cache.get(file);
  if (!entry) {
    entry = readAsset(file);
    cache.set(file, entry);
    entry.catch(() => cache.delete(file));
  }
  return entry;
}

/** The cache-control for a file under public/. */
function cacheControlFor(file: string): string {
  if (file.startsWith(path.join(PUBLIC_DIR, "vendor") + path.sep)) return CACHE.immutable;
  return ASSET_CACHE.has(path.extname(file).toLowerCase()) ? CACHE.asset : CACHE.revalidate;
}

/** Whether an Accept-Encoding header lists `coding` with a non-zero weight. */
function accepts(header: string, coding: string): boolean {
  return header.split(",").some((part) => {
    const [name, ...params] = part.trim().toLowerCase().split(";");
    if (name !== coding) return false;
    const q = params.map((p) => p.trim()).find((p) => p.startsWith("q="));
    return !q || Number(q.slice(2)) > 0;
  });
}

function resolveFile(pathname: string): string | null {
  let p = decodeURIComponent(pathname);
  if (p.endsWith("/")) p += "index.html";
  const full = path.resolve(PUBLIC_DIR, "." + p);
  if (!full.startsWith(PUBLIC_DIR + path.sep) && full !== PUBLIC_DIR) return null;
  if (existsSync(full) && Bun.file(full).size > 0) return full;
  if (!path.extname(full) && existsSync(full + ".html")) return full + ".html";
  return null;
}

async function serve(req: Request, file: string, status = 200, noindex = false): Promise<Response> {
  const entry = await load(file);
  const headers: Record<string, string> = { "content-type": entry.type, etag: entry.etag, vary: "accept-encoding", ...SECURITY_HEADERS };
  headers["cache-control"] = cacheControlFor(file);
  // The Railway domain and previews serve the same page; only halterio.com is indexed.
  if (noindex) headers["x-robots-tag"] = "noindex";
  if (status === 200 && req.headers.get("if-none-match") === entry.etag) return new Response(null, { status: 304, headers });
  const encodings = req.headers.get("accept-encoding") ?? "";
  if (entry.br && accepts(encodings, "br")) {
    headers["content-encoding"] = "br";
    return new Response(entry.br, { status, headers });
  }
  if (entry.gz && accepts(encodings, "gzip")) {
    headers["content-encoding"] = "gzip";
    return new Response(entry.gz, { status, headers });
  }
  return new Response(entry.body, { status, headers });
}

Bun.serve({
  // Longer than any answer of the edge may take (delete-account.ts): the default drops the
  // connection after 10 s without a byte.
  idleTimeout: 60,
  port: PORT,
  async fetch(req) {
    const url = new URL(req.url);
    if (url.pathname === "/healthz") return new Response("ok", { headers: { "cache-control": "no-store" } });
    const host = (req.headers.get("host") ?? "").toLowerCase().split(":")[0];
    // www → apex. Other hosts (the Railway domain, health checks) are served but not indexed.
    if (CANONICAL_HOST && host === `www.${CANONICAL_HOST}`) {
      return Response.redirect(`https://${CANONICAL_HOST}${url.pathname}${url.search}`, 308);
    }
    // A path that starts with // (or /\) would make the relative redirects below protocol-relative,
    // an open redirect to another host. Collapse the leading slashes first; what's left is a path here.
    const collapsed = url.pathname.replace(/^[/\\]+/, "/");
    if (collapsed !== url.pathname) return Response.redirect(collapsed + url.search, 301);
    const account = await handleAccount(req, url, ACCOUNT);
    if (account) return account;
    // The account page is personal: never indexed.
    const noindex = (Boolean(CANONICAL_HOST) && host !== CANONICAL_HOST && host !== "localhost") || url.pathname === "/account";
    if (req.method !== "GET" && req.method !== "HEAD") return new Response("Method not allowed", { status: 405 });
    if (url.pathname === "/install.sh") return redirect(`${EDGE}/install.sh`);
    if (url.pathname === "/download/checksums") {
      const value = await latestChecksums();
      const headers = { "content-type": "application/json; charset=utf-8", "cache-control": "no-store", ...SECURITY_HEADERS };
      if (!value) return new Response(JSON.stringify({ error: "unavailable" }), { status: 503, headers: { ...headers, "retry-after": "60" } });
      return new Response(JSON.stringify(value), { headers });
    }
    const download = url.pathname.match(/^\/download\/([\w-]+)\/?$/);
    if (download && Object.hasOwn(DOWNLOADS, download[1])) {
      const version = await latestVersion();
      if (!version) return new Response("The release server can't be reached. Try again in a minute.", { status: 503, headers: { "retry-after": "60", "cache-control": "no-store" } });
      return redirect(`${EDGE}/releases/${DOWNLOADS[download[1]](version)}`);
    }
    // Canonical paths: /pricing, never /pricing.html or /pricing/; / for /index.html.
    if (url.pathname.endsWith(".html")) {
      const bare = url.pathname.endsWith("/index.html") ? url.pathname.slice(0, -"index.html".length) : url.pathname.slice(0, -".html".length);
      return Response.redirect(bare + url.search, 301);
    }
    if (url.pathname.length > 1 && url.pathname.endsWith("/")) return Response.redirect(url.pathname.replace(/\/+$/, "") + url.search, 301);
    const file = resolveFile(url.pathname);
    if (file) return serve(req, file, 200, noindex);
    const notFound = path.join(PUBLIC_DIR, "404.html");
    if (existsSync(notFound)) return serve(req, notFound, 404, noindex);
    return new Response("Not found", { status: 404 });
  },
});

console.log(`halterio.com listening on :${PORT} (public ${PUBLIC_DIR})`);
