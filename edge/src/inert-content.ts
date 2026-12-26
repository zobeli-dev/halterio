/**
 * Headers for serving bytes a signed-in user uploaded (the `/blob` tool
 * sidecar, chat2's `/tail` and `/diff`) back from the edge's own origin.
 * That origin is same-site with the web app, so an upload must never render
 * as a page there (E-01, docs/security/account-remote-review.md).
 *
 * Only the types clients actually upload survive (the engine sends
 * `text/plain; charset=utf-8` tool output and `application/json` diffs and
 * tails); anything else is served as bytes. Every reader is `fetch` or
 * reqwest, so `attachment` and the sandbox CSP change nothing for them.
 */

const SAFE_TYPES: Readonly<Record<string, string>> = {
  "text/plain": "text/plain; charset=utf-8",
  "application/json": "application/json",
  "application/octet-stream": "application/octet-stream"
};

/** The served content type for a stored one: safe types normalized,
 * everything else (HTML, SVG, XML, script, missing) as bytes. */
export const inertContentType = (stored: string | null | undefined): string => {
  const essence = (stored ?? "").split(";")[0]!.trim().toLowerCase();
  return SAFE_TYPES[essence] ?? "application/octet-stream";
};

/** Response headers that keep an upload inert in a browser. */
export const inertHeaders = (stored: string | null | undefined): Headers =>
  new Headers({
    "content-type": inertContentType(stored),
    "x-content-type-options": "nosniff",
    "content-security-policy": "sandbox; default-src 'none'",
    "content-disposition": "attachment"
  });
