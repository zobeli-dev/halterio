// Halterio updates over the LiveBackend, against the fake edge of the review tests: the
// `UpdateStatus` stream, `ApplyUpdate`'s params and long wait, and its refusals.

import { describe, expect, test } from "bun:test";
import { boot, device, keepAlive, oneDesktop, rejection, steadyCanary, T0 } from "../regressions/helpers";

const STATUS = { currentVersion: "0.8.0", latestVersion: "0.9.0", updateAvailable: true, checkedAt: T0, remoteApply: true };

describe("LiveBackend: updates", () => {
  test("the status stream asks the computer itself and reads its items", async () => {
    const edge = oneDesktop();
    const mac = steadyCanary(edge, "mac");
    mac.on("UpdateStatus", (c) => c.item(STATUS));
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);

    const store = backend.updates.watch("mac");
    expect(backend.updates.watch("mac")).toBe(store);
    const stop = keepAlive(store);
    await edge.run(100);
    expect(mac.last("UpdateStatus").params).toEqual({});
    expect(store.get()).toEqual({ status: "ready", data: { currentVersion: "0.8.0", latestVersion: "0.9.0", updateAvailable: true, checkedAt: T0, remoteApply: true } });

    // A change: the app installed 0.9.0 beside the running engine.
    mac.last("UpdateStatus").item({ ...STATUS, installedVersion: "0.9.0", remoteApplyBlocker: "  " });
    await edge.run(10);
    expect(store.get().data).toMatchObject({ installedVersion: "0.9.0" });
    expect(store.get().data?.remoteApplyBlocker).toBeUndefined();
    stop();
    backend.dispose();
  });

  test("an older engine's status, without remoteApply, reads as not updatable from here", async () => {
    const edge = oneDesktop();
    const mac = steadyCanary(edge, "mac");
    mac.on("UpdateStatus", (c) => c.item({ currentVersion: "0.7.0", latestVersion: "0.9.0", updateAvailable: true }));
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);
    const store = backend.updates.watch("mac");
    keepAlive(store);
    await edge.run(100);
    expect(store.get().data?.remoteApply).toBe(false);
    backend.dispose();
  });

  test("apply: only if idle, waits minutes for the download, and reads the reply", async () => {
    const edge = oneDesktop();
    const mac = steadyCanary(edge, "mac");
    mac.on("ApplyUpdate", (c) => edge.clock.setTimeout(() => c.ok({ ok: true, version: "0.9.0", how: "install" }), 5 * 60_000));
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);

    let result: unknown;
    void backend.updates.apply("mac", { onlyIfIdle: true }).then((r) => (result = r));
    await edge.run(100);
    expect(mac.last("ApplyUpdate").params).toEqual({ onlyIfIdle: true });
    // Well past the usual 30 s deadline.
    for (let i = 0; i < 10; i++) await edge.run(31_000);
    expect(result).toEqual({ version: "0.9.0", how: "install" });

    // Without onlyIfIdle, the param is left out.
    mac.on("ApplyUpdate", (c) => c.ok({ ok: true, version: "0.9.0" }));
    const second = backend.updates.apply("mac");
    await edge.run(100);
    expect(mac.last("ApplyUpdate").params).toEqual({});
    expect(await second).toEqual({ version: "0.9.0" });
    backend.dispose();
  });

  test("apply refused: busy, a missing scope, and anything else name the computer", async () => {
    const edge = oneDesktop();
    const mac = steadyCanary(edge, "mac");
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);

    mac.on("ApplyUpdate", (c) => c.err("busy: sessions or terminal programs are running on this computer"));
    let error = await rejection(backend.updates.apply("mac", { onlyIfIdle: true }));
    expect(error.code).toBe("busy");
    expect(error.message).toBe("Couldn’t update Halterio on Studio because sessions or terminal programs are running on Studio.");

    mac.on("ApplyUpdate", (c) => c.err("permission denied: ApplyUpdate needs the drive scope"));
    error = await rejection(backend.updates.apply("mac"));
    expect(error.code).toBe("scope");
    expect(error.message).toContain("isn’t allowed to start or steer agents on Studio");

    mac.on("ApplyUpdate", (c) => c.err("unknown method: ApplyUpdate"));
    error = await rejection(backend.updates.apply("mac"));
    expect(error.code).toBe("outdated");
    // The version its devices row reports.
    expect(error.message).toBe("Couldn’t update Halterio on Studio. Studio runs Halterio 0.5.0, which needs an update.");
    backend.dispose();
  });

  test("another computer is asked through the home engine, with targetDeviceId", async () => {
    const edge = oneDesktop();
    edge.rows.push(device("box", "build-box", { platform: "linux", version: "0.8.0" }));
    // Seen a little before the Mac, so the Mac stays the home engine.
    edge.presence.box = T0 - 5_000;
    const mac = steadyCanary(edge, "mac");
    mac.on("UpdateStatus", (c) => c.item({ ...STATUS, currentVersion: "0.8.0" }));
    mac.on("ApplyUpdate", (c) => c.ok({ ok: true, version: "0.9.0" }));
    const backend = boot(edge, { directHostLinks: false });
    keepAlive(backend.workspace);
    await edge.run(100);

    keepAlive(backend.updates.watch("box"));
    await edge.run(100);
    expect(mac.last("UpdateStatus").params).toEqual({ targetDeviceId: "box" });
    await backend.updates.apply("box", { onlyIfIdle: true });
    expect(mac.last("ApplyUpdate").params).toEqual({ onlyIfIdle: true, targetDeviceId: "box" });
    backend.dispose();
  });
});
