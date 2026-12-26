import { describe, expect, test } from "bun:test";
import { createDemoBackend } from "../../../lib/backend/demo";
import { parseServers, type DevServer } from "../../../lib/backend/apis/servers";
import { contextKey } from "../context";
import type { SurfaceContext } from "../types";
import { orderServers, serverAddress, serverDetail, serverKind, serversAvailability } from "./logic";

const vite: DevServer = { id: "web", port: 5173, name: "Vite", agent: true };

describe("servers", () => {
  test("a row says where it listens, what it is, who started it and when", () => {
    const titles = (id: string) => (id === "other" ? "Fix the login redirect loop on Safari" : undefined);
    const detail = (server: DevServer, now = 10 * 60_000) => serverDetail(server, "open", titles, now);
    expect(serverAddress(vite)).toBe("localhost:5173");
    expect(serverKind(vite)).toBe("Vite");
    expect(detail(vite)).toBe("Agent");
    expect(detail({ ...vite, agent: false })).toBe("Not from an agent");
    expect(detail({ ...vite, chatId: "open", startedAt: 5 * 60_000 })).toBe("This session · 5m ago");
    expect(detail({ ...vite, chatId: "other", startedAt: 10 * 60_000 })).toBe("Fix the login redirect loop on… · now");
    expect(detail({ ...vite, chatId: "gone" })).toBe("Another session");
    const generic: DevServer = { id: "w", port: 8788, name: "Node HTTP server", agent: false, command: "node wrangler dev" };
    expect(serverKind(generic)).toBe("node wrangler dev");
    expect(serverKind({ ...generic, command: undefined })).toBe("Node HTTP server");
  });

  test("rows put the open session's servers first, then other sessions', newest first", () => {
    const row = (id: string, chatId: string | undefined, startedAt: number, agent = chatId !== undefined): DevServer => ({ id, port: 1, name: "Vite", agent, chatId, startedAt });
    const order = orderServers(
      [row("outside", undefined, 9), row("other-old", "other", 1), row("open-old", "open", 1), row("agent", undefined, 9, true), row("other-new", "other", 2), row("open-new", "open", 2)],
      "open",
    ).map((s) => s.id);
    expect(order).toEqual(["open-new", "open-old", "other-new", "other-old", "agent", "outside"]);
  });

  test("a WatchPreviews snapshot becomes rows, agent-started first, malformed ones skipped", () => {
    const rows = parseServers({
      services: [
        { id: "api", port: 8787, name: "Node HTTP server", halterioOwned: false, hostname: "api.x.localhost", pid: 4 },
        { id: "web", port: 5173, name: "Vite", halterioOwned: true },
        { id: "wrk", port: 8788, name: "Node HTTP server", halterioOwned: true, chatId: "c1", command: "node wrangler dev", startedAt: 42 },
        { id: "bad", port: 70000, name: "x" },
        { port: 1, name: "no id" },
        null,
      ],
      proxyPort: 7331,
      error: null,
    });
    expect(rows).toEqual([
      vite,
      { id: "wrk", port: 8788, name: "Node HTTP server", agent: true, chatId: "c1", command: "node wrangler dev", startedAt: 42 },
      { id: "api", port: 8787, name: "Node HTTP server", agent: false },
    ]);
    expect(parseServers(null)).toEqual([]);
    expect(parseServers({ services: "nope" })).toEqual([]);
  });

  test("a session's surface: hidden on a computer, unavailable while its computer is offline", () => {
    const computer: SurfaceContext = { kind: "computer", key: contextKey({ computer: "d" }), deviceId: "d", device: undefined };
    expect(serversAvailability(computer)).toEqual({ state: "hidden" });
    const session = (presence: "online" | "offline"): SurfaceContext => ({
      kind: "session",
      key: contextKey({ chatId: "c" }),
      chatId: "c",
      session: undefined,
      project: undefined,
      deviceId: "d",
      device: { name: "Studio", presence } as never,
    });
    expect(serversAvailability(session("online"))).toEqual({ state: "available" });
    expect(serversAvailability(session("offline"))).toEqual({ state: "unavailable", reason: "Studio is offline." });
  });

  test("the demo lists a session's servers while subscribed", async () => {
    const backend = createDemoBackend({ speed: 0 });
    const ws = backend.workspace.get();
    const kestrel = [...ws.byId.values()].find((s) => s.chat.spaceId === "sp-kestrel-mac" && s.devicePresence === "online");
    expect(kestrel).toBeDefined();
    const store = backend.servers.watch(kestrel!.chat.id);
    const un = store.subscribe(() => {});
    for (let i = 0; i < 20 && store.get().status !== "ready"; i++) await new Promise((r) => setTimeout(r, 5));
    expect(store.get().data?.map((s) => s.port)).toEqual([5173, 8787]);
    un();
    backend.dispose();
  });
});
