// A file a reply links to: `[a.ts](src/a.ts)`, `[a.ts](/Users/me/repo/src/a.ts#L12)`,
// `[a.ts](file:///…/a.ts)`, `src/a.ts:12`. The link's target is only ever read as a path
// to ask the session's computer for; it is never followed as a URL.

export interface FileLinkTarget {
  path: string;
  line?: number;
}

/** The path and line of a link that names a file, or undefined (a web link, an anchor, another scheme). */
export function fileLinkTarget(href: string | null | undefined): FileLinkTarget | undefined {
  if (typeof href !== "string") return undefined;
  let raw = href.trim();
  if (raw === "" || raw.startsWith("#") || raw.startsWith("//") || raw.length > 4096) return undefined;
  if (/^file:\/\//i.test(raw)) {
    raw = raw.replace(/^file:\/\/(localhost)?/i, "");
    if (!raw.startsWith("/")) return undefined;
  } else if (/^[a-z][a-z0-9+.-]*:/i.test(raw) && !/^[a-z]:[\\/]/i.test(raw)) {
    // Another scheme (`https:`, `javascript:`): not a file. A Windows drive path (`C:\repo\a.ts`)
    // is one; whether it opens depends on the session's folder (`linkPath`).
    return undefined;
  }
  let line: number | undefined;
  const hash = /#L(\d{1,7})(?:-L?\d{1,7})?$/.exec(raw);
  if (hash) {
    line = Number(hash[1]);
    raw = raw.slice(0, hash.index);
  } else {
    raw = raw.replace(/#.*$/, "");
    const colon = /:(\d{1,7})(?::\d{1,7})?$/.exec(raw);
    if (colon) {
      line = Number(colon[1]);
      raw = raw.slice(0, colon.index);
    }
  }
  raw = raw.replace(/\?.*$/, "");
  try {
    raw = decodeURI(raw);
  } catch {
    // Not percent-encoded after all: keep it as written.
  }
  if (raw === "" || raw.includes("\0")) return undefined;
  return line !== undefined && line >= 1 ? { path: raw, line } : { path: raw };
}
