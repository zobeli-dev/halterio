// The two ends of a continuation (DAN-130), rendered on the demo's own pair.
import { describe, expect, test } from "bun:test";
import { stubIcons } from "../test/icon-stub";
stubIcons();
import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
const { BackendProvider } = await import("../../app/backend-context");
import { createDemoBackend } from "../../lib/backend/demo";
import { S } from "../../lib/backend/demo/data";
import type { ForkPart } from "../../lib/model/types";
const { ContinuedTray } = await import("../composer/ContinuedTray");
const { ForkMarker } = await import("./Cards");

type Demo = ReturnType<typeof createDemoBackend>;
const html = (backend: Demo, node: ReactNode): string => renderToStaticMarkup(<BackendProvider backend={backend}>{node}</BackendProvider>);
const words = (markup: string): string => markup.replace(/<[^>]+>/g, "").replace(/\s+/g, " ").trim();
const seam = (backend: Demo): ForkPart => {
  const part = backend
    .session(S.coldStartMac)
    .transcript.get()
    .entries.flatMap((e) => e.parts)
    .find((p): p is ForkPart => p.kind === "fork" && p.seam?.kind === "continued");
  if (!part) throw new Error("no seam");
  return part;
};

describe("a session continued on another computer", () => {
  test("the original says where, links there, and Dismiss is for good", async () => {
    const b = createDemoBackend({ speed: 0 });
    const line = html(b, <ContinuedTray chatId={S.coldStart} />);
    expect(words(line)).toBe("This work went on in “Crash on cold start when offline (continued)” on Mara’s MacBook ProDismiss");
    expect(line).toContain(`href="/s/${S.coldStartMac}"`);
    const link = b.workspace.get().byId.get(S.coldStart)?.chat.continuedTo;
    if (!link) throw new Error("no link");
    await b.dismissContinuation(S.coldStart, link);
    expect(b.workspace.get().byId.has(S.coldStartMac)).toBe(true);
    expect(html(b, <ContinuedTray chatId={S.coldStart} />)).toBe("");
    // The continuation has no such line, and neither has any other session.
    expect(html(b, <ContinuedTray chatId={S.coldStartMac} />)).toBe("");
    b.dispose();
  });

  test("a deleted continuation leaves the line as plain text", async () => {
    const b = createDemoBackend({ speed: 0 });
    await b.deleteSession(S.coldStartMac);
    const line = html(b, <ContinuedTray chatId={S.coldStart} />);
    expect(words(line)).toContain("This work went on in “Crash on cold start when offline (continued)” on Mara’s MacBook Pro");
    expect(line).not.toContain("href=");
    b.dispose();
  });

  test("the seam names the computer and links to the original while it is here", async () => {
    const b = createDemoBackend({ speed: 0 });
    const part = seam(b);
    const divider = html(b, <ForkMarker part={part} />);
    expect(words(divider)).toBe("Continued from build-boxCrash on cold start when offlineCodex’s own session stays on build-box. With your first message, it gets a summary and the messages above.");
    expect(divider).toContain(`href="/s/${S.coldStart}"`);
    await b.deleteSession(S.coldStart);
    expect(html(b, <ForkMarker part={part} />)).not.toContain("href=");
    b.dispose();
  });
});
