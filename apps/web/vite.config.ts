import react from "@vitejs/plugin-react";
import { defineConfig, type HtmlTagDescriptor, type Plugin } from "vite";

// The Bun server (apps/web/server, WA2) serves `dist/` and owns /auth and /api. In dev,
// Vite proxies those two prefixes to it when HALTERIO_WEB_SERVER is set; demo mode
// (?demo=1) needs no server at all.
const server = process.env.HALTERIO_WEB_SERVER;

export default defineConfig({
  plugins: [react(), preloadLiveBackend()],
  build: {
    target: "es2022",
    // No source maps in the build: the server would serve them, and with them the source.
    sourcemap: false,
    // No inline scripts or styles are emitted, so the app runs under a strict CSP.
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
  },
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: false,
    proxy: server ? { "/auth": server, "/api": server } : undefined,
  },
});

/**
 * main.tsx picks its backend with a dynamic import, which Vite doesn't modulepreload, so
 * the live backend's chunk would only start downloading once the entry chunk had run.
 * This adds modulepreload links for it (and the chunks it imports) to the built
 * index.html, so it downloads beside the entry. The demo's chunk stays on demand.
 */
function preloadLiveBackend(): Plugin {
  let base = "/";
  return {
    name: "halterio:preload-live-backend",
    apply: "build",
    configResolved(config) {
      base = config.base;
    },
    transformIndexHtml: {
      order: "post",
      handler(html, ctx) {
        const bundle = ctx.bundle;
        if (!bundle) return;
        const live = Object.values(bundle).find((c) => c.type === "chunk" && c.facadeModuleId?.endsWith("/src/lib/backend/live/index.ts"));
        if (!live || live.type !== "chunk") throw new Error("preloadLiveBackend: no chunk for src/lib/backend/live/index.ts");
        const files: string[] = [];
        const visit = (fileName: string) => {
          if (files.includes(fileName)) return;
          files.push(fileName);
          const chunk = bundle[fileName];
          if (chunk?.type === "chunk") chunk.imports.forEach(visit);
        };
        visit(live.fileName);
        return files
          .map((f) => base + f)
          .filter((href) => !html.includes(`"${href}"`))
          .map((href): HtmlTagDescriptor => ({ tag: "link", attrs: { rel: "modulepreload", crossorigin: true, href }, injectTo: "head" }));
      },
    },
  };
}
