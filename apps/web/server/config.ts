// Configuration from the environment. See README.md for the table.

import path from "node:path";

export interface Config {
  readonly port: number;
  /**
   * The address to listen on. Loopback in dev mode, with Vite proxied, and in development,
   * so a dev server is never reachable from the network; every interface otherwise.
   */
  readonly hostname: string | undefined;
  /** This app's public origin, no trailing slash. */
  readonly siteUrl: string;
  /** The edge, `http(s)://host`, and the same host for WebSockets. */
  readonly edgeHttp: string;
  readonly edgeWs: string;
  readonly clientId: string;
  readonly workosBase: string;
  /** Seals the cookies. Undefined = sign-in is off. Always set in dev mode. */
  readonly secret: string | undefined;
  readonly authMode: "workos" | "dev";
  /** Dev mode: sign in as this `user@org` without asking. */
  readonly devBearer: { user: string; org: string } | undefined;
  /** Send `returnTo` with a cloud provider's sign-in (the edge must list this origin). */
  readonly cloudReturn: boolean;
  readonly distDir: string;
  readonly viteDevServer: string | undefined;
  readonly development: boolean;
}

export class ConfigError extends Error {}

export const ID = /^[A-Za-z0-9_-]{1,128}$/;

const DEV_SECRET = "halterio-app-dev-mode-secret-not-for-production";

/** The shortest SESSION_SECRET a production server takes (W-05). */
export const MIN_SECRET_BYTES = 32;

/** `http` on this computer. */
export const isLocalOrigin = (origin: string): boolean => /^http:\/\/(localhost|127\.0\.0\.1)(:\d{1,5})?$/.test(origin);

const origin = (name: string, value: string, schemes: readonly string[]): string => {
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    throw new ConfigError(`${name} is not a URL: ${value}`);
  }
  if (!schemes.includes(url.protocol)) throw new ConfigError(`${name} must start with ${schemes.map((s) => `${s}//`).join(" or ")}`);
  if (url.pathname !== "/" || url.search || url.hash || url.username || url.password) throw new ConfigError(`${name} must be an origin with no path: ${value}`);
  return url.origin;
};

export const loadConfig = (env: Record<string, string | undefined>, baseDir: string): Config => {
  const trim = (v: string | undefined) => (v ?? "").trim().replace(/\/+$/, "");
  const port = Number(env.PORT ?? 3000);
  if (!Number.isInteger(port) || port < 0 || port > 65535) throw new ConfigError(`PORT is not a port: ${env.PORT}`);
  const development = env.NODE_ENV === "development";
  const mode = (env.AUTH_MODE ?? "").trim() || "workos";
  if (mode !== "workos" && mode !== "dev") throw new ConfigError(`AUTH_MODE must be workos or dev, not ${mode}`);

  const siteUrl = origin("SITE_URL", trim(env.SITE_URL) || (development || mode === "dev" ? `http://localhost:${port}` : "https://app.halterio.com"), ["http:", "https:"]);
  if (siteUrl.startsWith("http://") && !isLocalOrigin(siteUrl)) throw new ConfigError("SITE_URL must be https, or http on localhost");
  if (mode === "dev" && !isLocalOrigin(siteUrl)) throw new ConfigError("AUTH_MODE=dev is only for a localhost SITE_URL");
  // Dev mode signs anyone in as anyone: never on a deployed server, and only when it was
  // asked for in full (an unset SITE_URL or EDGE_URL would fall back to a real host).
  if (mode === "dev") {
    if (env.NODE_ENV === "production" || Object.keys(env).some((k) => k.startsWith("RAILWAY_"))) throw new ConfigError("AUTH_MODE=dev is refused on a production server");
    if (!trim(env.SITE_URL) || !trim(env.EDGE_URL)) throw new ConfigError("AUTH_MODE=dev needs SITE_URL and EDGE_URL set explicitly");
  }

  const edgeHttp = origin("EDGE_URL", trim(env.EDGE_URL) || "https://api.halterio.com", ["http:", "https:"]);
  if (mode === "dev" && !isLocalOrigin(edgeHttp)) throw new ConfigError("AUTH_MODE=dev is only for a local edge (EDGE_URL on localhost)");

  let devBearer: Config["devBearer"];
  const bearer = (env.DEV_BEARER ?? "").trim();
  if (mode === "dev" && bearer) {
    const [user, org, ...rest] = bearer.split("@");
    if (!user || !org || rest.length || !ID.test(user) || !ID.test(org)) throw new ConfigError("DEV_BEARER must be user@org");
    devBearer = { user, org };
  }

  // W-05: the session key is SHA-256 of this, so a short secret is a guessable key. A
  // deployed server refuses one under 32 bytes; local runs and tests may use anything.
  const secret = env.SESSION_SECRET?.trim() || undefined;
  const deployed = env.NODE_ENV === "production" || Object.keys(env).some((k) => k.startsWith("RAILWAY_"));
  if (secret !== undefined && deployed && new TextEncoder().encode(secret).length < MIN_SECRET_BYTES) {
    throw new ConfigError(`SESSION_SECRET must be at least ${MIN_SECRET_BYTES} bytes on a production server`);
  }

  const vite = trim(env.VITE_DEV_SERVER);
  const loopbackOnly = mode === "dev" || development || vite !== "";
  return {
    port,
    hostname: loopbackOnly ? "127.0.0.1" : env.HOST?.trim() || undefined,
    siteUrl,
    edgeHttp,
    edgeWs: edgeHttp.replace(/^http/, "ws"),
    clientId: (env.WORKOS_CLIENT_ID ?? "").trim() || "client_01M5VYEARPK8GTADHY01FMACQX",
    workosBase: trim(env.WORKOS_API_BASE) || "https://api.workos.com",
    secret: secret || (mode === "dev" ? DEV_SECRET : undefined),
    authMode: mode,
    devBearer,
    cloudReturn: env.CLOUD_RETURN === "1",
    distDir: path.resolve(baseDir, env.DIST_DIR?.trim() || "./dist"),
    viteDevServer: vite ? origin("VITE_DEV_SERVER", vite, ["http:"]) : undefined,
    development,
  };
};
