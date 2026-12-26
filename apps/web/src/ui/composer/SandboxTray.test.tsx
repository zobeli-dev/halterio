// The sandbox line above the composer, rendered in each state it can be in.
import { describe, expect, test } from "bun:test";
import { stubIcons } from "../test/icon-stub";
stubIcons();
import { renderToStaticMarkup } from "react-dom/server";
const { BackendProvider } = await import("../../app/backend-context");
import { createDemoBackend } from "../../lib/backend/demo";
import { S } from "../../lib/backend/demo/data";
import { DEMO_SANDBOX_STATES, type DemoSandboxState } from "../../lib/backend/demo/fixtures/sandboxes";
const { SandboxTray } = await import("./SandboxTray");

function html(state: DemoSandboxState): string {
  const backend = createDemoBackend({ speed: 0, sandboxState: state });
  const record = backend.workspace.get().byId.get(S.bench)?.sandbox;
  if (!record) throw new Error("no record");
  const html = renderToStaticMarkup(
    <BackendProvider backend={backend}>
      <SandboxTray chatId={S.bench} record={record} />
    </BackendProvider>,
  );
  backend.dispose();
  return html;
}
const line = (state: DemoSandboxState): string =>
  html(state)
    .replace(/<[^>]+>/g, " ")
    .replace(/\s+/g, " ")
    .trim();

describe("the sandbox line", () => {
  test("running: the command, size, time and Stop", () => {
    const text = line("running");
    expect(text).toContain("Sandbox · running cargo bench --bench ingest · 8 cores · 2 min");
    expect(text).toContain("Stop");
    // Held changes get their own line, with the host's reason.
    expect(text).toContain("3 changed files weren’t applied · The folder changed while it ran. Review");
  });

  test("held for safety: the reason, and Review opens the surface where only Drop is offered", () => {
    const text = line("heldSafety");
    expect(text).toContain("4 changed files weren’t applied · Held for safety: it makes or changes a symbolic link");
    expect(html("heldSafety")).toContain('title="Held for safety: it makes or changes a symbolic link');
  });

  test("deleted: quiet, with the host's message and no actions", () => {
    const text = line("deleted");
    expect(text).toContain("Sandbox deleted · The sandbox was deleted (on another device");
    expect(text).not.toContain("Stop");
    expect(text).not.toContain("Review");
    expect(html("deleted")).toContain('data-tone="muted"');
  });

  test("background runs are counted", () => {
    expect(line("background")).toContain("+2 in background");
  });

  test("the other states in words, without Stop", () => {
    const cases: [DemoSandboxState, string][] = [
      ["creating", "Creating sandbox…"],
      ["starting", "Starting sandbox…"],
      ["syncing", "Syncing files… · Sending the session’s files (38 MB)"],
      ["idle", "Sandbox ready · 8 cores"],
      ["stopped", "Sandbox stopped"],
      ["error", "Sandbox · couldn’t run · Boat had no machine of that size free."],
    ];
    for (const [state, want] of cases) {
      const text = line(state);
      expect(text).toContain(want);
      expect(html(state)).not.toContain("Stop the run in the sandbox");
    }
  });

  test("every demo state renders", () => {
    for (const state of DEMO_SANDBOX_STATES) expect(line(state).length).toBeGreaterThan(0);
  });
});
