// The Halterio web app's server. Runs on Bun: `bun server/main.ts` from apps/web.
// README.md has the environment and the HTTP contract.

import path from "node:path";
import { existsSync } from "node:fs";
import { createApp } from "./app";
import { ConfigError, loadConfig, type Config } from "./config";

let config: Config;
try {
  config = loadConfig(process.env, path.resolve(import.meta.dir, ".."));
} catch (err) {
  if (!(err instanceof ConfigError)) throw err;
  console.error(`halterio app server: ${err.message}`);
  process.exit(1);
}

if (config.authMode === "dev") {
  console.warn("AUTH_MODE=dev: sign-in is OFF. Anyone who can reach this port is signed in as any user of the edge. Local use only.");
} else if (!config.secret) {
  console.warn("SESSION_SECRET is unset: sign-in is off");
}
if (!config.viteDevServer && !existsSync(path.join(config.distDir, "index.html"))) {
  console.warn(`no build at ${config.distDir}: run \`bun run build\``);
}

const app = createApp(config);
const server = Bun.serve({
  port: config.port,
  ...(config.hostname ? { hostname: config.hostname } : {}),
  // Proxied edge calls may take up to 30 s.
  idleTimeout: 60,
  maxRequestBodySize: 1024 * 1024,
  fetch: (request) => app.fetch(request),
});

console.log(`halterio app on ${config.hostname ?? "*"}:${server.port} (${config.siteUrl}, edge ${config.edgeHttp}, auth ${config.authMode}, dist ${config.distDir})`);

void app.warm();

const stop = () => {
  void server.stop().then(() => process.exit(0));
  setTimeout(() => process.exit(0), 3000).unref();
};
process.on("SIGTERM", stop);
process.on("SIGINT", stop);
