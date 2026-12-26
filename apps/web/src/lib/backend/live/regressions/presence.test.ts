// Regression tests from the protocol review of the live backend (before the first PR):
// each asserts the behaviour a review found missing.
// Presence with a host whose clock runs ahead: the Rust registry client expires a beat 30 s
// after it ARRIVED (crates/sync/src/registry.rs:36-38, 968); the browser keeps max(at, now).

import { describe, expect, test } from "bun:test";
import { boot, device, flush, keepAlive, oneDesktop, T0 } from "./helpers";

describe("LiveBackend review: presence", () => {
  test("a computer whose clock is an hour ahead reads offline a minute after its last beat", async () => {
    const edge = oneDesktop();
    edge.rows.push(device("fast", "Fast clock", { platform: "linux" }));
    // A real engine re-emits WatchDevices at least every 15 s (the canary).
    const mac = edge.engine("mac");
    mac.on("WatchDevices", (c) => {
      const tick = () => {
        if (c.cancelled) return;
        c.item(mac.devices);
        edge.clock.setTimeout(tick, 10_000);
      };
      tick();
    });
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);
    // One live beat, stamped with the sender's clock (1 h ahead). Then it goes away.
    edge.registry?.json({ t: "presence", device: "fast", at: edge.clock.now() + 3_600_000 });
    await edge.run(10);
    expect(backend.workspace.get().deviceById.get("fast")?.presence).toBe("online");
    for (let i = 0; i < 20; i++) {
      await edge.run(15_000);
      edge.registry?.json({ t: "presence", device: "mac", at: edge.clock.now() });
    }
    const presence = backend.workspace.get().deviceById.get("fast")?.presence;
    console.log(`5 min after its only beat: ${presence}; links: ${JSON.stringify([...backend.connection.get().links])}; home: ${backend.connection.get().home.deviceId}; fast sockets: ${edge.deviceSockets("fast").length}`);
    expect(presence).toBe("offline");
    backend.dispose();
  });
});
