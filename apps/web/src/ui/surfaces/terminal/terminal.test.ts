import { afterEach, describe, expect, test } from "bun:test";
import { createDemoBackend } from "../../../lib/backend/demo";
import { S } from "../../../lib/backend/demo/data";
import type { SessionView } from "../../../lib/model/view";
import { contextKey } from "../context";
import { acceptParams, launcherEntries, surfaceById } from "../registry";
import { getPane, openInPane, resetSurfaceStore } from "../store";
import { MAX_TABS } from "../tabs";
import type { SurfaceContext } from "../types";
import { parseTerminalParams } from "./index";
import { beginOpen, cleanTitle, endOpen, tabClosed } from "./live-tabs";

function contexts(chatId: string): { session: SurfaceContext; computer: SurfaceContext } {
  const backend = createDemoBackend({ speed: 0 });
  const ws = backend.workspace.get();
  backend.dispose();
  const session = ws.byId.get(chatId) as SessionView;
  return {
    session: { kind: "session", key: contextKey({ chatId }), chatId, session, project: undefined, deviceId: session.deviceId, device: ws.deviceById.get(session.deviceId) },
    computer: { kind: "computer", key: contextKey({ computer: session.deviceId }), deviceId: session.deviceId, device: ws.deviceById.get(session.deviceId) },
  };
}

describe("the Terminal surface", () => {
  test("is listed for a session, with several tabs, and hidden on a computer", () => {
    const terminal = surfaceById("terminal");
    expect(terminal).toMatchObject({ label: "Terminal", icon: "terminal", shortcut: "T", multiple: true, keepMounted: true });
    const { session, computer } = contexts(S.relay);
    expect(launcherEntries(session).find((e) => e.surface.id === "terminal")?.availability).toEqual({ state: "available" });
    expect(launcherEntries(computer).some((e) => e.surface.id === "terminal")).toBe(false);
  });

  test("keeps a terminal id that looks like one and drops anything else", () => {
    expect(parseTerminalParams({})).toEqual({});
    expect(parseTerminalParams({ terminalId: "3f1c2a90-7b4e-4c55-9d1e-0a2b3c4d5e6f" })).toEqual({ terminalId: "3f1c2a90-7b4e-4c55-9d1e-0a2b3c4d5e6f" });
    expect(parseTerminalParams({ terminalId: "<img src=x onerror=alert(1)>" })).toEqual({});
    expect(parseTerminalParams({ terminalId: 42 })).toEqual({});
    expect(parseTerminalParams({ terminalId: "x".repeat(300) })).toEqual({});
    expect(acceptParams("terminal", { terminalId: "demo-term-1" })).toEqual({ terminalId: "demo-term-1" });
  });

  test("closing a tab closes its shell; an open still in flight is marked", async () => {
    const backend = createDemoBackend({ speed: 0 });
    const info = await backend.terminal.open(S.relay, { cols: 80, rows: 24 });
    const { session } = contexts(S.relay);
    const ticket = beginOpen(session.key, "terminal-2");
    surfaceById("terminal")?.onClose?.({ context: session, params: { terminalId: info.id }, tabKey: "terminal-2", backend });
    expect(ticket.closed).toBe(true);
    // The shell is gone: writing to it fails.
    await new Promise((r) => setTimeout(r, 0));
    await expect(backend.terminal.write(S.relay, info.id, new Uint8Array([97]))).rejects.toMatchObject({ code: "notFound" });
    const other = beginOpen(session.key, "terminal-3");
    endOpen(session.key, "terminal-3", other);
    tabClosed(session.key, "terminal-3");
    expect(other.closed).toBe(false);
    backend.dispose();
  });

  test("a shell's title is shown as plain, short text", () => {
    expect(cleanTitle("mara@studio: ~/src\x07\x1b[31m")).toBe("mara@studio: ~/src [31m");
    expect(cleanTitle("  a\n\tb  ")).toBe("a b");
    expect(cleanTitle("x".repeat(200))).toHaveLength(80);
  });

  describe("in a pane", () => {
    afterEach(() => resetSurfaceStore());

    test("a terminal tab is never dropped to make room; a pane of terminals opens no more", () => {
      const key = contextKey({ chatId: S.relay });
      expect(openInPane(key, "changes")).toBe(true);
      for (let i = 1; i < MAX_TABS; i++) expect(openInPane(key, "terminal", { newInstance: true })).toBe(true);
      // The 17th tab drops Changes (it holds nothing), not a terminal.
      expect(openInPane(key, "terminal", { newInstance: true })).toBe(true);
      const pane = getPane(key);
      expect(pane.tabs.map((t) => t.surface)).toEqual(Array(MAX_TABS).fill("terminal"));
      // Every tab holds a shell: nothing opens, and the pane is as it was.
      expect(openInPane(key, "terminal", { newInstance: true })).toBe(false);
      expect(openInPane(key, "changes")).toBe(false);
      expect(getPane(key)).toBe(pane);
      // An open terminal still focuses.
      expect(openInPane(key, "terminal")).toBe(true);
    });
  });
});
