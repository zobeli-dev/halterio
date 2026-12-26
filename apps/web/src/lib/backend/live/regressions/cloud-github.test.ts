// Cloud sessions on GitHub repositories and on Cloud computers that are not up yet
// (the engine's `createChat {cloud, githubRepo, cloudComputerId}`, `ListGithubRepos`,
// `ListCloudBranches`), and Cloud computers that registered as plain Linux devices.

import { describe, expect, test } from "bun:test";
import { boot, device, keepAlive, MOCK, oneDesktop, rejection, T0 } from "./helpers";

const CC = { id: "cc-1", name: "Cloud computer", machine: "default", createdAt: T0 };

describe("LiveBackend: Cloud from GitHub, before the computer is up", () => {
  async function ready(prepare: (edge: ReturnType<typeof oneDesktop>) => void = () => {}) {
    const edge = oneDesktop();
    prepare(edge);
    const mac = edge.engine("mac");
    mac.on("Mutate", (c) => c.ok({ ok: true }));
    mac.on("QueueCommand", (c) => c.ok({ commandId: "cmd-1" }));
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);
    return { edge, mac, backend };
  }

  test("a GitHub repository on a Cloud computer not paired yet: createChat names both, and the steps follow", async () => {
    const { mac, backend } = await ready();
    mac.on("Mutate", (c) => c.ok({ ok: true, deviceId: "cloud-new", cwd: "/home/halterio/heron", spaceId: "sp-heron", worktree: { repoPath: "/home/halterio/heron", base: "main", spaceId: "sp-heron" } }));
    mac.on("CloudComputers", (c) => c.ok({ computers: [{ ...CC, state: "ready", deviceId: "cloud-new" }], limit: 1, machines: [], available: true }));
    const steps: string[] = [];
    const result = await backend.createSession({
      prompt: "Fix the flaky test",
      config: MOCK,
      target: { kind: "cloud", githubRepo: "fennel/heron", branch: "main", cloudComputerId: "cc-1" },
      onProgress: (e) => steps.push(`${e.step}${e.done ? " done" : ""}`),
    });
    expect(result.deviceId).toBe("cloud-new");
    expect(mac.last("Mutate").params).toEqual({ op: "createChat", chatId: result.chatId, config: MOCK, githubRepo: "fennel/heron", branch: "main", cloudComputerId: "cc-1", cloud: true });
    // Each step starts, then finishes, once.
    expect(steps).toEqual(["computer", "computer done", "clone", "clone done", "agent", "agent done"]);
    // The placed device is a Cloud computer at once.
    expect(backend.workspace.get().byId.get(result.chatId)?.onCloud).toBe(true);
    expect(mac.last("QueueCommand").params).toMatchObject({ targetDeviceId: "cloud-new", command: { request: { cwd: "/home/halterio/heron" } } });
    backend.dispose();
  });

  test("a home computer that won't connect one for this browser: how to allow Cloud, or where to connect it", async () => {
    const { mac, backend } = await ready();
    mac.on("Mutate", (c) => c.err(c.params.op === "createChat" ? "Mutate with cloudComputerId is not available to paired devices" : "no such chat"));
    mac.on("CloudComputerConnect", (c) => c.err("CloudComputerConnect is not available to paired devices"));
    const send = () => rejection(backend.createSession({ prompt: "x", config: MOCK, target: { kind: "cloud", cloudComputerId: "cc-1" } }));

    mac.on("CloudComputers", (c) => c.err("CloudComputers needs the cloud scope"));
    const allow = "because this browser isn’t allowed to use Cloud on Studio. To allow it, open Settings → Remote access on that computer and turn on Cloud in this browser’s row.";
    expect((await send()).message).toBe(`Couldn’t start the session ${allow}`);
    expect((await rejection(backend.cloud.connectComputer("cc-1"))).message).toBe(`Couldn’t connect to the Cloud computer ${allow}`);

    mac.on("CloudComputers", (c) => c.ok({ computers: [{ ...CC, state: "ready" }], limit: 1, machines: [], available: true }));
    expect((await send()).message).toBe("Couldn’t start the session. Connect the Cloud computer in Halterio on Studio first, in Settings → Cloud.");
    expect((await rejection(backend.cloud.connectComputer("cc-1"))).message).toBe("Couldn’t connect to the Cloud computer. Connect the Cloud computer in Halterio on Studio first, in Settings → Cloud.");
    backend.dispose();
  });

  test("a project's space wins over a repository; an online computer skips the computer step", async () => {
    const { mac, backend } = await ready((edge) => {
      edge.engine("mac").devices.push({ id: "hc11", name: "Cloud computer", platform: "linux", capabilities: ["direct-link-host"], lastSeenAt: new Date(T0).toISOString() });
    });
    expect(backend.workspace.get().deviceById.get("hc11")?.presence).toBe("online");
    mac.on("Mutate", (c) => c.ok({ ok: true, deviceId: "hc11", cwd: "/home/halterio/app", spaceId: "sp-cloud" }));
    const steps: string[] = [];
    await backend.createSession({ prompt: "x", config: MOCK, target: { kind: "cloud", spaceId: "sp1", githubRepo: "fennel/app", computerDeviceId: "hc11" }, onProgress: (e) => steps.push(`${e.step}${e.done ? " done" : ""}`) });
    expect(mac.last("Mutate").params).toMatchObject({ op: "createChat", spaceId: "sp1", deviceId: "hc11", cloud: true });
    expect((mac.last("Mutate").params as Record<string, unknown>).githubRepo).toBeUndefined();
    expect(steps).toEqual(["clone", "clone done", "agent", "agent done"]);
    backend.dispose();
  });

  test("an engine that doesn't know githubRepo yet: the session is removed on the computer it landed on, and the home computer needs an update", async () => {
    const { edge, mac, backend } = await ready();
    // An older engine ignores the field and places a session with no project.
    mac.on("Mutate", (c) => c.ok({ ok: true, deviceId: "cloud-7", cwd: "/home/halterio/scratch" }));
    const error = await rejection(backend.createSession({ prompt: "x", config: MOCK, target: { kind: "cloud", githubRepo: "fennel/heron" }, chatId: "old-engine" }));
    expect(error.code).toBe("outdated");
    expect(error.message).toBe("Couldn’t start the session. Halterio on Studio, the computer this browser works through, needs an update to open GitHub repositories on a Cloud computer.");
    await edge.run(10);
    // Addressed to the Cloud computer that has it, and asked once more a little later.
    expect(mac.last("Mutate").params).toEqual({ op: "deleteChat", chatId: "old-engine", targetDeviceId: "cloud-7" });
    const deletes = () => mac.of("Mutate").filter((c) => (c.params as { op?: string }).op === "deleteChat").length;
    expect(deletes()).toBe(1);
    await edge.run(10_000);
    expect(deletes()).toBe(2);
    expect(mac.of("QueueCommand").length).toBe(0);
    expect(backend.workspace.get().byId.has("old-engine")).toBe(false);
    backend.dispose();
  });

  test("an engine that doesn't know cloudComputerId: a session placed on another Cloud computer is removed", async () => {
    const { edge, mac, backend } = await ready();
    mac.on("CloudComputers", (c) => c.ok({ computers: [{ ...CC, id: "cc-1", state: "ready", deviceId: "cloud-1" }, { ...CC, id: "cc-2", state: "ready", deviceId: "cloud-2" }], limit: 2, machines: [], available: true }));
    mac.on("Mutate", (c) => c.ok({ ok: true, deviceId: "cloud-1", cwd: "/home/halterio/heron", spaceId: "sp-heron" }));
    const error = await rejection(backend.createSession({ prompt: "x", config: MOCK, target: { kind: "cloud", githubRepo: "fennel/heron", cloudComputerId: "cc-2" }, chatId: "wrong-computer" }));
    expect(error.code).toBe("outdated");
    expect(error.message).toBe("Couldn’t start the session. Halterio on Studio, the computer this browser works through, needs an update to start a session on a Cloud computer that isn’t connected yet.");
    await edge.run(10);
    expect(mac.last("Mutate").params).toEqual({ op: "deleteChat", chatId: "wrong-computer", targetDeviceId: "cloud-1" });
    expect(mac.of("QueueCommand").length).toBe(0);

    // The computer it asked for: fine. One the list can't place yet: not refused.
    mac.on("Mutate", (c) => c.ok({ ok: true, deviceId: "cloud-2", cwd: "/home/halterio/heron", spaceId: "sp-heron" }));
    mac.on("QueueCommand", (c) => c.ok({ commandId: "cmd-2" }));
    expect((await backend.createSession({ prompt: "x", config: MOCK, target: { kind: "cloud", githubRepo: "fennel/heron", cloudComputerId: "cc-2" } })).deviceId).toBe("cloud-2");
    mac.on("CloudComputers", (c) => c.ok({ computers: [{ ...CC, id: "cc-3", state: "provisioning" }], limit: 2, machines: [], available: true }));
    mac.on("Mutate", (c) => c.ok({ ok: true, deviceId: "cloud-3", cwd: "/home/halterio/heron", spaceId: "sp-heron" }));
    expect((await backend.createSession({ prompt: "x", config: MOCK, target: { kind: "cloud", githubRepo: "fennel/heron", cloudComputerId: "cc-3" } })).deviceId).toBe("cloud-3");
    backend.dispose();
  });

  test("while a send waits for a Cloud computer, the Cloud list is read at the busy rate, and once more after", async () => {
    const { edge, mac, backend } = await ready();
    mac.on("CloudComputers", (c) => c.ok({ computers: [{ ...CC, state: "ready" }], limit: 1, machines: [], available: true }));
    keepAlive(backend.cloud.computers);
    await edge.run(100);
    const reads = () => mac.of("CloudComputers").length;
    // Idle: a ready computer that isn't paired is read every 30 s.
    let before = reads();
    await edge.run(10_000);
    expect(reads()).toBe(before);
    let placement: { ok(value: unknown): void } | undefined;
    mac.on("Mutate", (c) => {
      placement = c;
    });
    const made = backend.createSession({ prompt: "x", config: MOCK, target: { kind: "cloud", cloudComputerId: "cc-1" } });
    await edge.run(10);
    before = reads();
    await edge.run(9_100);
    expect(reads()).toBeGreaterThanOrEqual(before + 3);
    placement?.ok({ ok: true, deviceId: "cloud-1", cwd: "/home/halterio" });
    await made;
    const after = reads();
    // Back to the idle rate.
    await edge.run(10_000);
    expect(reads()).toBe(after);
    backend.dispose();
  });

  test("a Cloud refusal written for people reaches the person, colons and all", async () => {
    const { mac, backend } = await ready();
    const cases = [
      "Couldn’t open acme/app: GitHub isn’t connected for this device — connect it in Settings → Cloud",
      "Couldn’t open acme/app: the Halterio GitHub App can’t reach it.",
      "Couldn’t start Cloud computer: Boat is at capacity.",
      "Couldn’t start the chat: that Cloud computer is no longer on your account.",
      "Can’t reach the Cloud computer: it may still be starting: try again in a minute.",
    ];
    for (const raw of cases) {
      mac.on("Mutate", (c) => c.err(raw));
      const error = await rejection(backend.createSession({ prompt: "x", config: MOCK, target: { kind: "cloud", githubRepo: "acme/app" } }));
      expect(error.code).toBe("rejected");
      expect(error.message).toBe(raw.endsWith(".") ? raw : `${raw}.`);
    }
    // Technical text still never is.
    mac.on("Mutate", (c) => c.err("Couldn’t place the chat: called `Option::unwrap()` on a `None` value"));
    expect((await rejection(backend.createSession({ prompt: "x", config: MOCK, target: { kind: "cloud" } }))).message).toBe("Couldn’t start the session. Try again.");
    backend.dispose();
  });

  test("GitHub repositories: newest push first; not connected is a result with the readable text", async () => {
    const { mac, backend } = await ready();
    mac.on("ListGithubRepos", (c) =>
      c.ok({
        repos: [
          { fullName: "fennel/old", cloneUrl: "https://github.com/fennel/old.git", defaultBranch: "main", private: false, pushedAt: 1 },
          { fullName: "fennel/new", cloneUrl: "https://github.com/fennel/new.git", defaultBranch: "trunk", private: true, description: "New", pushedAt: 9 },
          { cloneUrl: "nameless" },
        ],
      }),
    );
    expect(await backend.cloud.githubRepos(" fen ")).toEqual({
      status: "ok",
      repos: [
        { fullName: "fennel/new", cloneUrl: "https://github.com/fennel/new.git", defaultBranch: "trunk", private: true, description: "New", pushedAt: 9 },
        { fullName: "fennel/old", cloneUrl: "https://github.com/fennel/old.git", defaultBranch: "main", private: false, pushedAt: 1 },
      ],
    });
    expect(mac.last("ListGithubRepos").params).toEqual({ query: "fen" });

    mac.on("ListGithubRepos", (c) => c.err("github_not_connected: GitHub isn't connected for this device — connect it in Settings → Cloud"));
    expect(await backend.cloud.githubRepos()).toEqual({ status: "notConnected", message: "GitHub isn’t connected for this device — connect it in Settings → Cloud" });

    mac.on("ListGithubRepos", (c) => c.err("transport: no reply from device mac for ListGithubRepos within 60s"));
    expect((await rejection(backend.cloud.githubRepos())).code).toBe("timeout");

    mac.on("ListCloudBranches", (c) => c.ok([{ name: "trunk", current: true }, { name: "dev", current: false }, { bogus: 1 }]));
    expect(await backend.cloud.cloudBranches("fennel/new", "trunk")).toEqual([
      { name: "trunk", current: true },
      { name: "dev", current: false },
    ]);
    expect(mac.last("ListCloudBranches").params).toEqual({ repo: "fennel/new", defaultBranch: "trunk" });
    backend.dispose();
  });

  test("a device the Cloud list names is a Cloud computer in the workspace, though it registered as Linux: read once at start", async () => {
    const edge = oneDesktop();
    edge.rows.push(device("hc11", "Cloud computer", { platform: "linux" }));
    const mac = edge.engine("mac");
    mac.on("CloudComputers", (c) => c.ok({ computers: [{ ...CC, state: "stopped", deviceId: "hc11" }], limit: 1, machines: [], available: true }));
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);
    // Nobody opened the canvas or the Computers page: the start-up read is enough.
    expect(backend.workspace.get().deviceById.get("hc11")).toMatchObject({ isCloud: true, presence: "asleep" });
    expect(mac.of("CloudComputers").length).toBe(1);
    // Once, not polled without a listener.
    await edge.run(120_000);
    expect(mac.of("CloudComputers").length).toBe(1);
    backend.dispose();
  });
});
