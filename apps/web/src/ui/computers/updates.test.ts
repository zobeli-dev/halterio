import { describe, expect, test } from "bun:test";
import type { UpdateStatus } from "../../lib/backend/apis/updates";
import { BackendError } from "../../lib/backend/backend";
import type { DeviceView } from "../../lib/model/view";
import { outdatedAction } from "../primitives/toast-store";
import { PENDING_MS, pendingDone, runUpdate, targetVersion, updatable, updateRow } from "./updates";

const status = (extra: Partial<UpdateStatus> = {}): UpdateStatus => ({ currentVersion: "0.8.0", latestVersion: "0.9.0", updateAvailable: true, remoteApply: true, ...extra });

const view = (id: string, extra: Partial<DeviceView> = {}): DeviceView => ({
  id,
  name: id,
  device: { id, name: id, platform: "macos", capabilities: [], version: "0.8.0" },
  presence: "online",
  isCloud: false,
  canHost: true,
  ...extra,
});

describe("computers page: the update row", () => {
  test("an update button only when the computer can update itself from here", () => {
    expect(updateRow("Studio", status(), undefined)).toEqual({ kind: "apply", label: "Update to 0.9.0", note: "Halterio 0.9.0 is available." });
    expect(updateRow("Studio", status({ remoteApply: false }), undefined)).toEqual({ kind: "elsewhere", note: "Halterio 0.9.0 is available. Update Halterio on Studio from its window." });
    // Up to date, or nothing known: no row.
    expect(updateRow("Studio", status({ updateAvailable: false }), undefined)).toEqual({ kind: "none" });
    expect(updateRow("Studio", undefined, undefined)).toEqual({ kind: "none" });
  });

  test("a newer version already installed: Finish updating, even where installing is blocked", () => {
    expect(updateRow("Studio", status({ installedVersion: "v0.9.0" }), undefined)).toEqual({ kind: "finish", label: "Finish updating", note: "Halterio 0.9.0 is installed and starts when Halterio restarts." });
    expect(updateRow("Studio", status({ installedVersion: "0.9.0", remoteApplyBlocker: "Halterio runs from a read-only location" }), undefined).kind).toBe("finish");
    expect(updateRow("Studio", status({ installedVersion: "0.9.0", updateAvailable: false }), undefined).kind).toBe("finish");
    expect(targetVersion(status({ installedVersion: "0.9.1" }))).toBe("0.9.1");
  });

  test("a blocker is shown in place of the button", () => {
    expect(updateRow("Studio", status({ remoteApplyBlocker: "Halterio runs from a disk image. Move it to Applications first" }), undefined)).toEqual({
      kind: "blocked",
      note: "Halterio 0.9.0 is available. Halterio runs from a disk image. Move it to Applications first.",
    });
  });

  test("while it updates, the row says so", () => {
    expect(updateRow("Studio", status(), { from: "0.8.0", to: "0.9.0" })).toEqual({ kind: "updating", note: "Updating to 0.9.0… Studio restarts and is back in a moment." });
  });

  test("Cloud computers and phones are left out", () => {
    expect(updatable(view("mac"))).toBe(true);
    expect(updatable(view("cloud-7", { isCloud: true }))).toBe(false);
    expect(updatable(view("phone", { canHost: false }))).toBe(false);
  });
});

describe("computers page: updating", () => {
  test("idle: one call, only if idle", async () => {
    const calls: { onlyIfIdle?: boolean }[] = [];
    let asked = 0;
    const done = await runUpdate({
      apply: async (opts) => {
        calls.push(opts);
        return { version: "0.9.0" };
      },
      confirm: async () => {
        asked++;
        return true;
      },
    });
    expect(done).toEqual({ version: "0.9.0" });
    expect(calls).toEqual([{ onlyIfIdle: true }]);
    expect(asked).toBe(0);
  });

  test("busy: asks, then updates without waiting; a no leaves it", async () => {
    const run = (answer: boolean) => {
      const calls: { onlyIfIdle?: boolean }[] = [];
      const result = runUpdate({
        apply: async (opts) => {
          calls.push(opts);
          if (opts.onlyIfIdle) throw new BackendError("busy", "update Halterio on Studio", { deviceName: "Studio" });
          return { version: "0.9.0", how: "install" };
        },
        confirm: async () => answer,
      });
      return { calls, result };
    };
    const yes = run(true);
    expect(await yes.result).toEqual({ version: "0.9.0", how: "install" });
    expect(yes.calls).toEqual([{ onlyIfIdle: true }, {}]);
    const no = run(false);
    expect(await no.result).toBeUndefined();
    expect(no.calls).toEqual([{ onlyIfIdle: true }]);
  });

  test("any other failure is passed on, not asked about", async () => {
    let asked = false;
    const failure = new BackendError("scope", "update Halterio on Studio", { detail: "drive", deviceName: "Studio" });
    const error = await runUpdate({
      apply: async () => {
        throw failure;
      },
      confirm: async () => (asked = true),
    }).catch((e: unknown) => e);
    expect(error).toBe(failure);
    expect(asked).toBe(false);
  });

  test("done when the engine or its row reports another version, or after a while", () => {
    const pending = { from: "0.8.0", fromDevice: "0.8.0", to: "0.9.0" };
    expect(pendingDone(pending, status(), "0.8.0", 0)).toBe(false);
    expect(pendingDone(pending, status({ currentVersion: "0.9.0" }), "0.8.0", 0)).toBe(true);
    // Offline in between: the stream says nothing, its devices row comes back first.
    expect(pendingDone(pending, undefined, "0.9.0", 0)).toBe(true);
    expect(pendingDone(pending, status(), "v0.8.0", 0)).toBe(false);
    // Still running (a download): no deadline. Once it answered: five minutes.
    expect(pendingDone(pending, status(), "0.8.0", 10 * PENDING_MS)).toBe(false);
    expect(pendingDone({ ...pending, answeredAt: 1_000 }, status(), "0.8.0", 1_000 + PENDING_MS + 1)).toBe(true);
  });
});

describe("an error that needs an update", () => {
  test("its toast leads to the computers page", () => {
    const outdated = new BackendError("outdated", "send the message", { deviceName: "Studio", deviceVersion: "0.7.0" });
    expect(outdated.message).toBe("Couldn’t send the message. Studio runs Halterio 0.7.0, which needs an update.");
    expect(outdatedAction(outdated)?.label).toBe("See computers");
    expect(outdatedAction(new BackendError("timeout", "send the message"))).toBeUndefined();
    expect(outdatedAction(new Error("boom"))).toBeUndefined();
  });
});
