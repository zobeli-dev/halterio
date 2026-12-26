// The Agents block under a computer on the Computers page.
import { describe, expect, test } from "bun:test";
import { stubIcons } from "../test/icon-stub";
stubIcons();
import { renderToStaticMarkup } from "react-dom/server";
const { BackendProvider } = await import("../../app/backend-context");
import { createDemoBackend } from "../../lib/backend/demo";
import { CLOUD, S } from "../../lib/backend/demo/data";
import { BUSY_SHARDS } from "../../lib/backend/demo/fixtures/sandboxes";
const { AgentsBlock } = await import("./Agents");
import { cloudPicture, sandboxRoomText } from "./sandbox-rules";

const text = (html: string) => html.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();

describe("the Agents block", () => {
  test("a Cloud computer with nothing running says so in one line", () => {
    const backend = createDemoBackend({ speed: 0, sandbox: "none" });
    const ws = backend.workspace.get();
    const html = renderToStaticMarkup(
      <BackendProvider backend={backend}>
        <ul>
          <AgentsBlock device={ws.deviceById.get(CLOUD)} deviceId={CLOUD} rows={[]} kind="cloud" offered={false} />
        </ul>
      </BackendProvider>,
    );
    expect(text(html)).toBe("Agents No agents running here.");
    backend.dispose();
  });

  test("an agent at work with its sandbox: status, Stop, the sandbox's state and actions", () => {
    const backend = createDemoBackend({ speed: 0 });
    const ws = backend.workspace.get();
    const picture = cloudPicture({ sessions: ws.sessions, cloud: new Set([CLOUD]), now: ws.now });
    const html = renderToStaticMarkup(
      <BackendProvider backend={backend}>
        <ul>
          <AgentsBlock device={ws.deviceById.get(CLOUD)} deviceId={CLOUD} rows={picture.agents.get(CLOUD) ?? []} kind="cloud" offered={false} />
        </ul>
      </BackendProvider>,
    );
    const t = text(html);
    expect(t).toContain("Speed up the ingest benchmark");
    expect(t).toContain("Claude Code · Opus 4.5 Working 3 min");
    expect(t).toContain("Sandbox Running cargo bench --bench ingest");
    expect(t).toContain("8 cores, 16 GB · Awake 1 h 30 min in total");
    // The agent's Stop and the sandbox's say which they stop.
    expect(t).toContain("Stop agent");
    expect(html).toContain('aria-label="Stop agent, Speed up the ingest benchmark"');
    // Without the edge's list there's no id to act on: Open only.
    expect(html).toContain('aria-label="Open sandbox, Speed up the ingest benchmark"');
    expect(t).not.toContain("Stop sandbox");
    backend.dispose();
  });

  test("with the edge's list the sandbox's actions say “sandbox”, and a phone gets them in a menu", () => {
    const backend = createDemoBackend({ speed: 0 });
    const ws = backend.workspace.get();
    const sandboxes = { sandboxes: [{ id: "sb-1", sessionId: S.bench, hostDeviceId: CLOUD, state: "ready", machine: "large", size: { id: "large", vcpu: 8, memoryGb: 16 }, clamped: false, createdAt: 0, seconds: 5_400, ports: [] }], limit: 8, running: 1, sessionLimit: 4, machines: [], gpu: false, available: true };
    const picture = cloudPicture({ sessions: ws.sessions, cloud: new Set([CLOUD]), sandboxes, now: ws.now });
    const html = renderToStaticMarkup(
      <BackendProvider backend={backend}>
        <ul>
          <AgentsBlock device={ws.deviceById.get(CLOUD)} deviceId={CLOUD} rows={picture.agents.get(CLOUD) ?? []} kind="cloud" offered={false} />
        </ul>
      </BackendProvider>,
    );
    expect(text(html)).toContain("Stop sandbox Delete… Open");
    expect(html).toContain('aria-label="Stop sandbox, Speed up the ingest benchmark"');
    expect(html).toContain('aria-label="Delete sandbox, Speed up the ingest benchmark"');
    expect(html).toContain('aria-label="Sandbox actions, Speed up the ingest benchmark"');
    // The sandbox's own glyph, not a globe.
    expect(html).not.toContain('data-icon="remote-server"');
    backend.dispose();
  });

  test("a session with several sandboxes has a row for each, the named ones by name", () => {
    const backend = createDemoBackend({ speed: 0, sandbox: "busy" });
    const ws = backend.workspace.get();
    const picture = cloudPicture({ sessions: ws.sessions, cloud: new Set([CLOUD]), now: ws.now });
    const shards = (picture.agents.get(CLOUD) ?? []).filter((r) => r.session.id === BUSY_SHARDS);
    const html = renderToStaticMarkup(
      <BackendProvider backend={backend}>
        <ul>
          <AgentsBlock device={ws.deviceById.get(CLOUD)} deviceId={CLOUD} rows={shards} kind="cloud" offered={false} />
        </ul>
      </BackendProvider>,
    );
    const t = text(html);
    expect(t).toContain("Sandbox Running pnpm test:e2e --shard 2/4");
    expect(t).toContain("Sandbox “shard-3” Running pnpm test:e2e --shard 3/4");
    expect(t).toContain("Sandbox “shard-4” Stopped");
    expect(html).toContain('aria-label="Open sandbox, Shard the end-to-end suite · shard-3"');
    backend.dispose();
  });

  test("a Cloud computer's switch says how many may run", () => {
    expect(sandboxRoomText({ limit: 1000, sessionLimit: 1000 }, { maxRunning: null })).toBe("Agents start as many as they need.");
    expect(sandboxRoomText({ limit: 5, sessionLimit: 5 }, { maxRunning: 5 })).toBe("You let agents run at most 5 at once.");
    // An edge from before the setting, and one from before several per session.
    expect(sandboxRoomText({ limit: 16, sessionLimit: 8 })).toBe("Up to 16 run at once, 8 for one session.");
    expect(sandboxRoomText({ limit: 2, sessionLimit: 0 })).toBe("Up to 2 run at once.");
  });

  test("an own computer without sandboxes shows nothing", () => {
    const backend = createDemoBackend({ speed: 0 });
    const html = renderToStaticMarkup(
      <BackendProvider backend={backend}>
        <ul>
          <AgentsBlock device={undefined} deviceId="mac" rows={[]} kind="own" offered={true} />
        </ul>
      </BackendProvider>,
    );
    expect(html).toBe("<ul></ul>");
    backend.dispose();
  });
});
