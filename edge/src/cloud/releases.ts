/**
 * The Halterio release a Cloud computer's installer moves it to
 * (`releases/latest.txt` under `CLOUD_RELEASES_URL`, published with the signed
 * `manifest.json` that computer-script.ts installs from), so
 * Settings → Cloud can offer "Update" to one behind it (HC13).
 */
import type { Env } from "../env";

const VERSION_RE = /^[A-Za-z0-9._+-]{1,64}$/;

/** Where Cloud computers download releases from: `CLOUD_RELEASES_URL`, else
 * `CLOUD_EDGE_URL`, else this edge. No trailing slash. */
export const releasesUrlFor = (env: Pick<Env, "CLOUD_RELEASES_URL" | "CLOUD_EDGE_URL">, requestUrl: string): string =>
  (env.CLOUD_RELEASES_URL ?? env.CLOUD_EDGE_URL ?? new URL(requestUrl).origin).replace(/\/+$/, "");

/**
 * The latest release at `releasesUrl`, or undefined when it can't be read
 * (then nothing offers an update; a start still installs whatever is
 * there). This edge's own releases come straight from its bucket; another
 * origin's are fetched, briefly cached.
 */
export const latestRelease = async (
  env: Pick<Env, "RELEASES">,
  releasesUrl: string,
  selfOrigin: string
): Promise<string | undefined> => {
  try {
    let text: string | undefined;
    if (new URL(releasesUrl).origin === selfOrigin) {
      text = await (await env.RELEASES.get("latest.txt"))?.text();
    } else {
      const response = await fetch(`${releasesUrl}/releases/latest.txt`, {
        signal: AbortSignal.timeout(3000),
        cf: { cacheTtl: 60 }
      });
      text = response.ok ? await response.text() : undefined;
    }
    const version = text?.trim();
    return version && VERSION_RE.test(version) ? version : undefined;
  } catch (e) {
    console.warn("cloud: couldn't read the latest release", String(e));
    return undefined;
  }
};
