// Regression tests from the protocol review of the live backend (before the first PR):
// each asserts the behaviour a review found missing.
// A host that beats presence but whose engine does not answer the readiness probe: the
// session's streams should settle on the home engine, not bounce between the two.

import { describe, expect, test } from "bun:test";
import { boot, chat, device, flush, keepAlive, oneDesktop, space, steadyCanary, T0 } from "./helpers";

const user = (id: string, text: string) => ({ id, role: "user", parts: [{ kind: "text", id: "t0", text }], createdAt: T0, deviceId: "mac", status: "complete" });

describe("LiveBackend review: routing", () => {
  test("a host that beats presence but cannot be reached does not make the transcript stream bounce", async () => {
    const edge = oneDesktop();
    edge.rows.push(device("lin", "Tower", { platform: "linux" }), space("sp2", "lin", "/srv/app"), chat("c2", "lin", { cwd: "/srv/app", spaceId: "sp2" }));
    edge.presence.lin = T0 - 2_000;
    edge.presence.mac = T0 - 500;
    const mac = steadyCanary(edge, "mac");
    const lin = edge.engine("lin");
    lin.on("ListHarnesses", () => {}); // wedged: the probe never answers (echo still works)
    mac.on("WatchDocMessages", (c) => c.item({ reset: [user("m1", "hello")], contextUsage: null }));
    const backend = boot(edge);
    keepAlive(backend.workspace);
    backend.setHomeEngine("mac");
    const session = backend.session("c2");
    keepAlive(session.transcript);

    // Both computers beat every 15 s for 3 minutes.
    let unwatched = 0;
    for (let t = 0; t < 180_000; t += 15_000) {
      for (let s = 0; s < 15; s++) {
        await edge.run(1_000);
        if (!mac.of("WatchDocMessages").some((c) => !c.cancelled)) unwatched++;
      }
      for (const id of ["lin", "mac"]) edge.registry?.json({ t: "presence", device: id, at: edge.clock.now() });
      await flush();
    }
    const onHome = mac.of("WatchDocMessages").length;
    const linSockets = edge.deviceSockets("lin").length;
    console.log(`seconds of 180 with no live transcript stream on the home engine (routed to the unreachable host): ${unwatched}; WatchDocMessages subscriptions on the home engine in 3 min: ${onHome}; sockets dialed to lin: ${linSockets}; link: ${backend.connection.get().links.get("lin")}`);
    expect(onHome).toBeLessThanOrEqual(2);
    backend.dispose();
  });
});
