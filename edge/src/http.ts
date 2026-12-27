/** Small HTTP helpers shared by the Cloud/vault route modules. */

export const json = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" }
  });

/** What an error says beside `{error, message}` (`billingUrl`, counts, what
 * is running). */
export type ErrorDetails = Readonly<Record<string, string | number | readonly Readonly<Record<string, string | undefined>>[]>>;

/** `{error, message}` — the error envelope of the Cloud/vault HTTP contract. */
export const jsonError = (status: number, error: string, message: string, details?: ErrorDetails): Response =>
  json({ ...details, error, message }, status);

/** A body is in by then. Deleting an account waits that long for what was let
 * in just before (deletion-workflow.ts, `SETTLE`). */
export const MAX_BODY_MS = 2 * 60_000;

/**
 * A body of at most `maxBytes`; `undefined` when it is larger, breaks off or
 * takes longer than `withinMs`. It stops reading at the limit, so a body that
 * doesn't say how long it is (or lies) never fills the memory (E-11).
 *
 * `null`: however long it takes. Only for a room's own big uploads, over a
 * slow line: erasing the room ends them (erase.ts).
 */
export const readBody = async (request: Request, maxBytes: number, withinMs: number | null = MAX_BODY_MS): Promise<Uint8Array<ArrayBuffer> | undefined> => {
  if (Number(request.headers.get("content-length") ?? "0") > maxBytes) return undefined;
  if (!request.body) return new Uint8Array(0);
  const reader = (request.body as ReadableStream<Uint8Array>).getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  let late = false;
  const timer =
    withinMs === null
      ? undefined
      : setTimeout(() => {
          late = true;
          reader.cancel().catch(() => undefined);
        }, withinMs);
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel().catch(() => undefined);
        return undefined;
      }
      chunks.push(value);
    }
  } catch {
    return undefined;
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
  if (late) return undefined;
  const body = new Uint8Array(total);
  let at = 0;
  for (const chunk of chunks) {
    body.set(chunk, at);
    at += chunk.byteLength;
  }
  return body;
};

/**
 * Parse a JSON body of at most `maxBytes`; `undefined` for oversized or
 * malformed input. Several of these routes are reachable without a bearer
 * (`/runner/*`), so the size cap applies before any parsing.
 */
export const readJsonBody = async (request: Request, maxBytes: number, withinMs?: number | null): Promise<unknown> => {
  const body = await readBody(request, maxBytes, withinMs);
  if (!body) return undefined;
  try {
    return JSON.parse(new TextDecoder().decode(body)) as unknown;
  } catch {
    return undefined;
  }
};
