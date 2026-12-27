/**
 * `PUT|GET|HEAD /blob/{chatId}/{partId}` — the R2 tool-output sidecar
 * (docs/chat2-sync.md A2): full tool outputs and diffs live here, keyed
 * `{chatId}/{partId}[.diff]`; the doc keeps only a one-line summary + this
 * key. Straight R2, no DO involvement — the doc stays thin whether or not
 * these uploads land. Per-user prefix = owner auth.
 *
 * Its own module so the workerd test tier runs the production route.
 */
import type { Verified } from "./auth";
import type { Env } from "./env";
import { json, readBody } from "./http";
import { inertContentType, inertHeaders } from "./inert-content";
import { runnerChatGate } from "./runner-access";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
/** Tool part ids are harness-minted (`tool-1`, `call_x`, `m1#c1`-style) —
 * wider than ID_RE but still no slashes, so a part id can't traverse keys. */
const PART_RE = /^[A-Za-z0-9._:#~-]{1,200}$/;
const MAX_TOOL_BLOB_BYTES = 1024 * 1024;
/** An upload is over by then: deleting an account waits that long before it
 * empties the person's folder (deletion-workflow.ts, `SETTLE`). */
export const MAX_UPLOAD_MS = 2 * 60_000;

/** `decodeURIComponent` that answers `undefined` for malformed %-escapes. */
export const safeDecode = (segment: string): string | undefined => {
  try {
    return decodeURIComponent(segment);
  } catch {
    return undefined;
  }
};

/** Handle a `/blob/*` route; undefined means "not a blob route". */
export const handleBlobRoute = async (
  request: Request,
  env: Pick<Env, "BLOBS" | "REGISTRY_ROOMS">,
  auth: Verified,
  parts: readonly string[]
): Promise<Response | undefined> => {
  if (parts[0] !== "blob" || parts.length !== 3 || !ID_RE.test(parts[1]!)) return undefined;
  // Percent-decode the part segment before validating: PART_RE allows
  // `#` (`m1#c1`-style harness ids), which HTTP clients cannot send raw
  // (fragment delimiter) — the host percent-encodes it. Decode-then-
  // validate keeps traversal shut: `%2F` decodes to `/`, fails PART_RE.
  const chatId = parts[1]!;
  const partId = safeDecode(parts[2]!);
  if (partId === undefined || !PART_RE.test(partId)) {
    return json({ error: "bad part id" }, 400);
  }
  const notHost = await runnerChatGate(env, auth, chatId);
  if (notHost) return notHost;
  const key = `blob/${auth.userId}/${chatId}/${partId}`;
  if (request.method === "PUT") {
    // Outputs are 4KiB-capped at the harness boundary; diffs can run
    // larger but a sidecar entry is one tool result, never a dump.
    const began = Date.now();
    const body = await readBody(request, MAX_TOOL_BLOB_BYTES, MAX_UPLOAD_MS);
    if (!body) return Date.now() - began >= MAX_UPLOAD_MS ? json({ error: "timeout" }, 408) : json({ error: "too_large" }, 413);
    await env.BLOBS.put(key, body, {
      httpMetadata: {
        contentType: inertContentType(request.headers.get("content-type") ?? "text/plain")
      }
    });
    return json({ ok: true, bytes: body.byteLength });
  }
  if (request.method === "GET" || request.method === "HEAD") {
    const object = request.method === "GET" ? await env.BLOBS.get(key) : await env.BLOBS.head(key);
    if (!object) return json({ error: "not_found" }, 404);
    // Never the stored metadata as is: objects written before E-01 carry
    // whatever type their uploader chose.
    const headers = inertHeaders(object.httpMetadata?.contentType);
    headers.set("etag", object.httpEtag);
    // Re-resolved tool parts overwrite their key, so short-lived caching only.
    headers.set("cache-control", "private, max-age=300");
    const body = request.method === "GET" && "body" in object ? (object as R2ObjectBody).body : null;
    return new Response(body, { headers });
  }
  return undefined;
};
