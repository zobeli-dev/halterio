/**
 * `GET|HEAD /releases/{key}` — the public release artifacts the `curl | sh`
 * installer (and Cloud computers) download, served from the RELEASES bucket
 * on the edge's own host. No bearer.
 */
import type { Env } from "./env";
import { json } from "./http";
import { safeDecode } from "./blob-route";

/** Handle a `/releases/*` route; undefined means "not a release route". */
export const handleReleaseRoute = async (
  request: Request,
  env: Pick<Env, "RELEASES">,
  url: URL
): Promise<Response | undefined> => {
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "releases" || parts.length < 2 || (request.method !== "GET" && request.method !== "HEAD")) {
    return undefined;
  }
  // A malformed %-escape is the caller's mistake: 400, not a thrown 500 (E-11).
  const key = safeDecode(url.pathname.slice("/releases/".length));
  if (key === undefined || key.length === 0 || key.includes("..")) return json({ error: "bad request" }, 400);
  const download = request.method === "GET" ? await env.RELEASES.get(key) : null;
  const object = request.method === "HEAD" ? await env.RELEASES.head(key) : download;
  if (!object) return json({ error: "not_found" }, 404);
  // latest.txt / manifest.json and its signature (manifest.json.sig) flip on
  // release; artifacts are immutable by name.
  const mutable = key.endsWith(".txt") || key.endsWith(".json") || key.endsWith(".sig");
  const headers = new Headers({
    "content-type": key.endsWith(".txt") || key.endsWith(".sig")
      ? "text/plain; charset=utf-8"
      : key.endsWith(".json")
        ? "application/json"
        : "application/octet-stream",
    "content-length": String(object.size),
    "cache-control": mutable ? "public, max-age=60" : "public, max-age=86400, immutable",
    etag: object.httpEtag
  });
  return new Response(download?.body ?? null, { headers });
};
