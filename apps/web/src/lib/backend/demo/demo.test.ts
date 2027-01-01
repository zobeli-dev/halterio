import { describe, expect, test } from "bun:test";
import { buildSidebar, cloudComputerCanUpdate, cloudComputerUse, splitAttachmentTrailer } from "../../model/view";
import { doneOf, hiveRows } from "../../../ui/hive/logic";
import { createDemoBackend, demoOptionsFromQuery } from "./index";
import { S } from "./data";
import { O } from "./fixtures/hive-outcomes";
import { settle } from "./test-helpers";
import { demoTranscripts } from "./transcripts";

describe("DemoBackend", () => {
  test("sessions cover every state", () => {
    const b = createDemoBackend({ speed: 0 });
    const ws = b.workspace.get();
    const top = ws.sessions.filter((s) => s.topLevel);
    // 16 sessions, nine bugs (the Hive, five of them for the states of an outcome) and
    // Checkout's second conversation (H13).
    expect(top.length).toBe(26);
    expect(ws.projects.map((p) => p.name)).toEqual(["kestrel", "tidepool-app", "Docs site"]);
    expect(ws.devices.filter((d) => d.canHost).map((d) => d.presence).sort()).toEqual(["offline", "online", "online"]);
    const label = (id: string) => ws.byId.get(id)?.statusLabel;
    expect(label(S.relay)).toBe("Running");
    expect(label(S.rateLimit)).toBe("Needs you");
    expect(label(S.figment)).toBe("Failed");
    expect(label(S.audit)).toBe("Done");
    expect(label(S.backoff)).toBeUndefined();
    expect(ws.byId.get(S.tokio)?.snoozed).toBe(true);
    expect(ws.byId.get(S.v1routes)?.settled).toBe(true);
    expect(ws.byId.get(S.relay)?.sideChats).toMatchObject({ total: 2, needsYou: 1 });
    expect(ws.byId.get(S.bench)?.onCloud).toBe(true);
    expect(ws.byId.get(S.audit)?.pullRequest?.number).toBe(212);
    const side = buildSidebar(ws);
    expect(side.pinned.map((s) => s.id)).toEqual([S.quickstart]);
    expect(side.snoozed).toHaveLength(1);
    expect(side.settled).toHaveLength(2);
    b.dispose();
  });

  test("the Hive: nine bugs, the oldest first, out of the session list", () => {
    const b = createDemoBackend({ speed: 0 });
    const ws = b.workspace.get();
    const outcomes = [O.flaky, O.pageLoad, O.bundle, O.queries, O.triage];
    expect(ws.hive.map((h) => h.sessionId)).toEqual([S.keeper, S.nightly, S.lead, ...outcomes, S.fresh]);
    expect(ws.byId.get(S.lead)?.sideChats).toMatchObject({ total: 5, needsYou: 1, running: 2 });
    const listed = buildSidebar(ws).groups.flatMap((g) => g.sessions.map((s) => s.id));
    for (const id of [S.keeper, S.nightly, S.lead, S.fresh, ...outcomes]) expect(listed).not.toContain(id);
    expect(listed).toContain(S.relay);
    b.dispose();
  });

  test("the Hive's fixtures: a digest with answers, a purpose, a paused bug, an away one, settled crew with reports", async () => {
    const b = createDemoBackend({ speed: 0 });
    const ws = b.workspace.get();
    const rows = hiveRows(ws);
    const line = (id: string) => rows.find((r) => r.chatId === id)?.line;
    // The VAT line stands for the crew session that waits; the other two lines add one each.
    // Running: two of its crew, and the crew session its Morning check conversation started (H13).
    expect(line(S.lead)).toEqual({ attention: "3 need you", quiet: "3 running" });
    expect(rows.find((r) => r.chatId === S.lead)?.threads.map((t) => t.title)).toEqual(["Morning check"]);
    // A conversation leaves the Sessions list with its bug.
    expect(buildSidebar(ws).groups.flatMap((g) => g.sessions.map((s) => s.id))).not.toContain(S.leadThread);
    expect(line(S.keeper)).toEqual({ quiet: "Paused · 3 waiting" });
    expect(line(S.nightly)).toEqual({ quiet: "Build-box is offline" });
    expect(ws.hive.find((h) => h.sessionId === S.lead)?.purpose).toContain("checkout");
    const files = b.hive.files(S.lead);
    const stop = files.subscribe(() => {});
    await settle();
    const done = doneOf(ws, S.lead, files.get().data?.files);
    expect(done.map((d) => [d.title, d.line, d.pullRequest?.label])).toEqual([
      ["Coupon codes at checkout", "Codes apply before tax; an expired code says so under the field.", "#409 · merged"],
      ["Spinner on slow payments", "The pay button shows a spinner after 300 ms and can’t be pressed twice.", undefined],
    ]);
    stop();
    b.dispose();
  });

  test("the Hive's switches and crews in the demo: pause, news, adopt, release", async () => {
    const b = createDemoBackend({ speed: 0 });
    const bug = () => b.workspace.get().hive.find((h) => h.sessionId === S.lead);
    await b.hive.setPaused(S.lead, true);
    expect(bug()?.paused).toBe(true);
    await b.hive.setPullRequestNews(S.lead, false);
    expect(bug()?.pullRequestNews).toBe(false);
    await b.hive.pauseAll([S.lead, S.keeper], false);
    expect(b.workspace.get().hive.filter((h) => h.paused === true)).toEqual([]);
    await b.hive.adopt(S.backoff, S.lead);
    expect(b.workspace.get().byId.get(S.backoff)?.chat.parentChatId).toBe(S.lead);
    await b.hive.release(S.backoff);
    expect(b.workspace.get().byId.get(S.backoff)?.chat.parentChatId).toBeUndefined();
    await expect(b.hive.release(S.backoff)).rejects.toThrow("That session isn’t in a crew.");
    b.dispose();
  });

  test("fixtures exercise every part kind and tool kind", () => {
    const parts = new Set<string>();
    const tools = new Set<string>();
    for (const entries of Object.values(demoTranscripts(Date.now()).entries)) {
      for (const entry of entries) {
        for (const part of entry.parts) {
          parts.add(part.kind);
          if (part.kind === "tool") tools.add(part.call.kind);
        }
      }
    }
    expect([...parts].sort()).toEqual(
      ["error", "fork", "handoff", "hiveProposal", "htmlPage", "image", "input", "reasoning", "result", "switch", "text", "tool", "visual"].sort(),
    );
    expect([...tools].sort()).toEqual(
      ["applyPatch", "editFile", "exec", "glob", "mcp", "readFile", "search", "todo", "unknown", "webFetch", "webSearch", "writeFile"].sort(),
    );
  });

  test("a send is echoed, answered and marked done; the queue drains after", async () => {
    const b = createDemoBackend({ speed: 0 });
    const h = b.session(S.backoff);
    const before = h.transcript.get().entries.length;
    await h.queueMessage({ text: "And then the changelog." });
    await settle();
    // Idle session: the queued message is sent at once.
    expect(h.queue.get().items).toHaveLength(0);
    await h.send({ text: "Now add a test for it." });
    await settle();
    const t = h.transcript.get();
    expect(t.entries.length).toBe(before + 4);
    expect(t.pendingSends).toHaveLength(0);
    const last = t.entries[t.entries.length - 1];
    expect(last?.role).toBe("assistant");
    expect(last?.status).toBe("complete");
    expect(b.workspace.get().byId.get(S.backoff)?.indicator).toBe("completed");
    b.markSeen(S.backoff);
    expect(b.workspace.get().byId.get(S.backoff)?.indicator).toBe("idle");
    b.dispose();
  });

  test("a failed answer makes the same question available to retry", async () => {
    const b = createDemoBackend({ speed: 0, fail: ["answer"] });
    const q = b.session(S.rateLimit);
    const unsub = q.question.subscribe(() => {});
    const pending = q.respond("req-rate-1", [{ questionId: "q1", labels: ["Token bucket per API key"] }]);
    expect(q.question.get()?.answering).toBe(true);
    await expect(pending).rejects.toThrow("The computer disconnected");
    expect(q.question.get()).toMatchObject({ requestId: "req-rate-1", answering: false });
    unsub();
    b.dispose();
  });

  test("answering a question resolves it; stop interrupts; an offline host queues", async () => {
    const b = createDemoBackend({ speed: 0 });
    const q = b.session(S.rateLimit);
    const unsub = q.question.subscribe(() => {});
    expect(q.question.get()?.part.questions).toHaveLength(3);
    await q.respond("req-rate-1", [{ questionId: "q1", labels: ["Token bucket per API key"] }]);
    await settle();
    expect(q.question.get()).toBeNull();
    unsub();

    const bench = b.session(S.bench);
    expect(bench.activity.get().busy).toBe(true);
    await bench.stop();
    expect(b.workspace.get().byId.get(S.bench)?.indicator).toBe("idle");

    const cold = b.session(S.coldStart);
    expect(cold.transcript.get().hostOffline).toBe(true);
    await cold.send({ text: "Try again when you’re back." });
    await settle();
    expect(cold.transcript.get().pendingSends[0]?.state).toBe("queued");
    expect(b.workspace.get().byId.get(S.coldStart)?.statusLabel).toBe("Queued");
    await expect(cold.getDiff()).rejects.toThrow("Couldn’t load the changes because build-box is offline.");
    b.dispose();
  });

  test("create a session, read its diff and pull request", async () => {
    const b = createDemoBackend({ speed: 0 });
    const made = await b.createSession({
      prompt: "Add a healthcheck route",
      config: { harness: "claude-code", model: "claude-opus-4-5", reasoning: "high", modelOptions: {}, sandbox: "workspace-write" },
      target: { kind: "project", spaceId: "sp-kestrel-mac", checkout: { kind: "newWorktree", base: "main" } },
    });
    await settle();
    const view = b.workspace.get().byId.get(made.chatId);
    expect(view?.title).toBe("Add a healthcheck route");
    expect(view?.branch?.startsWith("halterio/")).toBe(true);
    expect(b.session(made.chatId).transcript.get().entries).toHaveLength(2);

    const diff = await b.session(S.audit).getDiff();
    expect(diff.files).toHaveLength(5);
    expect(diff.patch.match(/^diff --git /gm)).toHaveLength(5);
    const file = await b.session(S.audit).getFileDiffText({ path: "src/pagination.rs", diff });
    expect(file.oldText).toBeUndefined();
    expect(file.newText?.startsWith("//! Cursor pagination")).toBe(true);
    const pr = await b.getPullRequest("mac", diff.cwd && "https://github.com/fennel-labs-halterio-demo/kestrel/pull/212");
    expect(pr.author.login.endsWith("-halterio-demo")).toBe(true);
    b.dispose();
  });

  test("a GitHub repository on a Cloud computer not set up yet: it starts, pairs, clones, and the repository becomes a project", async () => {
    const b = createDemoBackend({ speed: 0, cloud: "new" });
    expect(b.workspace.get().deviceById.has("cloud-cc-5e2f8a10")).toBe(false);
    const listing = await b.cloud.githubRepos();
    expect(listing.status === "ok" && listing.repos.map((r) => r.fullName.split("/")[1])).toContain("heron-api");
    const steps: string[] = [];
    const made = await b.createSession({
      prompt: "Add rate limits",
      config: { harness: "claude-code", model: "claude-opus-4-5", reasoning: "high", modelOptions: {}, sandbox: "workspace-write" },
      target: { kind: "cloud", githubRepo: "fennel-labs-halterio-demo/heron-api", branch: "main", cloudComputerId: "cc-5e2f8a10" },
      onProgress: (e) => steps.push(`${e.step}${e.done ? " done" : ""}`),
    });
    expect(steps).toEqual(["computer", "computer done", "clone", "clone done", "agent", "agent done"]);
    expect(made.deviceId).toBe("cloud-cc-5e2f8a10");
    const ws = b.workspace.get();
    expect(ws.deviceById.get("cloud-cc-5e2f8a10")).toMatchObject({ isCloud: true });
    expect(ws.projects.find((p) => p.githubRepo === "fennel-labs-halterio-demo/heron-api")?.spaces.map((s) => s.deviceId)).toEqual(["cloud-cc-5e2f8a10"]);
    expect(ws.byId.get(made.chatId)?.onCloud).toBe(true);
    b.dispose();
  });

  test("GitHub not connected, and a clone that fails", async () => {
    const b = createDemoBackend({ speed: 0, fail: ["github", "clone"] });
    expect(await b.cloud.githubRepos()).toEqual({ status: "notConnected", message: "GitHub isn’t connected for Cloud." });
    const config = { harness: "claude-code" as const, model: null, reasoning: null, modelOptions: {}, sandbox: "workspace-write" as const };
    await expect(b.createSession({ prompt: "x", config, target: { kind: "cloud", githubRepo: "fennel-labs-halterio-demo/heron-api", computerDeviceId: "cloud-cc-5e2f8a10" } })).rejects.toThrow("Couldn’t clone the repository");
    b.dispose();
  });

  test("survives start → dispose → start (StrictMode) and still runs a turn", async () => {
    const b = createDemoBackend({ speed: 400 });
    b.start();
    b.dispose();
    b.start();
    const handle = b.session(S.backoff);
    const before = handle.transcript.get().entries.length;
    await handle.send({ text: "Summarise that in two lines." });
    const deadline = Date.now() + 4000;
    const done = () => {
      const entries = handle.transcript.get().entries;
      const last = entries[entries.length - 1];
      return entries.length === before + 2 && last?.role === "assistant" && last.status === "complete";
    };
    while (!done() && Date.now() < deadline) await new Promise((r) => setTimeout(r, 10));
    expect(done()).toBe(true);
    expect(b.workspace.get().byId.get(S.backoff)?.nativeIndicator).not.toBe("working");
    b.dispose();
  });
  test("an asleep Cloud computer: the transcript says so, wakeHost and a send wake it", async () => {
    const b = createDemoBackend({ speed: 0 });
    const bench = b.session(S.bench);
    expect(bench.transcript.get()).toMatchObject({ hostOffline: false, hostPresence: "online", hostWaking: false });
    await b.cloud.stopComputer("cc-5e2f8a10");
    expect(bench.transcript.get()).toMatchObject({ hostOffline: true, hostPresence: "asleep" });
    expect(b.workspace.get().byId.get(S.bench)?.devicePresence).toBe("asleep");
    // A session row that stopped beating is not shown as running.
    await expect(bench.getDiff()).rejects.toThrow("Cloud computer is offline");
    await bench.wakeHost();
    expect(bench.transcript.get()).toMatchObject({ hostOffline: false, hostPresence: "online", hostWaking: false });
    expect(b.cloud.computers.get().data?.computers[0]?.state).toBe("ready");

    await b.cloud.stopComputer("cc-5e2f8a10");
    await bench.stop().catch(() => {});
    const sent = bench.send({ text: "Carry on." });
    expect(bench.transcript.get().pendingSends[0]?.state).toBe("wakingCloud");
    await sent;
    await settle();
    expect(bench.transcript.get().hostPresence).toBe("online");
    expect(bench.transcript.get().pendingSends).toHaveLength(0);
    // Only a Cloud computer can be woken.
    await expect(b.session(S.coldStart).wakeHost()).rejects.toThrow("Couldn’t wake the Cloud computer");
    expect(b.session(S.coldStart).transcript.get().hostPresence).toBe("offline");
    b.dispose();
  });

  test("secret cards, a turn waiting on a plan limit, and images sent with a message", async () => {
    const b = createDemoBackend({ speed: 0 });
    expect(b.session(S.bench).secretRequests.get().map((r) => r.label)).toEqual(["Benchmark bucket access key"]);
    expect(b.session(S.audit).secretRequests.get()).toEqual([]);

    const limit = () => b.workspace.get().byId.get(S.clap)?.session?.lastTurnOutcome?.limit;
    expect(limit()?.state).toBe("waiting");
    await b.session(S.clap).limitResume("cancel");
    expect(limit()).toBeUndefined();

    const h = b.session(S.backoff);
    const before = h.transcript.get().entries.length;
    await h.send({ text: "What is in this screenshot?", images: [{ file: new Blob(["png"], { type: "image/png" }), name: "shot.png" }] });
    await settle();
    const echoed = h.transcript.get().entries[before];
    const text = echoed?.parts[0]?.kind === "text" ? echoed.parts[0].text : "";
    const split = splitAttachmentTrailer(text);
    expect(split.text).toBe("What is in this screenshot?");
    expect(split.paths).toHaveLength(1);
    expect(split.paths[0]?.endsWith("-shot.png")).toBe(true);
    const blob = await b.readAttachment("mac-4c1d9e7a", split.paths[0] ?? "");
    expect(await blob.text()).toBe("png");
    b.dispose();
  });

  test("computers: update and connect a Cloud computer, rename and forget a computer", async () => {
    const b = createDemoBackend({ speed: 0 });
    const cloud = () => b.cloud.computers.get().data;
    const first = () => cloud()?.computers[0];
    expect(cloudComputerCanUpdate(first()!, cloud()?.latestVersion)).toBe(true);
    expect(cloudComputerUse(b.workspace.get(), first()!)).toBe("ready");
    await b.cloud.updateComputer("cc-5e2f8a10");
    expect(first()?.version).toBe("0.5.0");
    expect(cloudComputerCanUpdate(first()!, cloud()?.latestVersion)).toBe(false);

    await b.cloud.removeComputer("cc-5e2f8a10");
    await b.cloud.addComputer("default");
    const added = cloud()?.computers[0];
    expect(added?.state).toBe("ready");
    expect(cloudComputerUse(b.workspace.get(), added!)).toBe("notConnected");
    await b.cloud.connectComputer(added!.id);
    expect(cloudComputerUse(b.workspace.get(), added!)).toBe("ready");
    expect(b.workspace.get().deviceById.get(added!.deviceId ?? "")?.presence).toBe("online");
    // As many as the person adds.
    for (let i = 0; i < 4; i++) await b.cloud.addComputer();
    expect(cloud()?.computers).toHaveLength(5);

    await b.renameComputer("linux-b07a31f2", "build-box-2");
    expect(b.workspace.get().deviceById.get("linux-b07a31f2")?.name).toBe("build-box-2");
    await b.forgetComputer("linux-b07a31f2");
    expect(b.workspace.get().deviceById.has("linux-b07a31f2")).toBe(false);
    await expect(b.forgetComputer("mac-4c1d9e7a")).rejects.toThrow("Couldn’t remove the computer");
    await b.renameProject("sp-docs-mac", null);
    expect(b.workspace.get().projects.find((p) => p.space.id === "sp-docs-mac")?.name).toBe("docs-site");
    b.dispose();
  });

  test("?demoFail= keeps the demo's kinds and a surface API's own, and drops junk", () => {
    expect(demoOptionsFromQuery("?demo=1&demoFail=send,terminal,<x>,files,a").fail).toEqual(["send", "terminal", "files"]);
    expect(demoOptionsFromQuery("?demo=1&demoSpeed=0").speed).toBe(0);
  });

  test("?demoWorkspace starts with no workspace chosen; creating one signs in", async () => {
    expect(demoOptionsFromQuery("?demo=1&demoWorkspace=none").workspace).toBe("none");
    expect(demoOptionsFromQuery("?demo=1&demoWorkspace=bogus").workspace).toBeUndefined();
    const none = createDemoBackend({ speed: 0, workspace: "none" });
    const auth = none.auth.get();
    expect(auth.status === "needsWorkspace" && auth.orgs.length).toBe(0);
    const several = createDemoBackend({ speed: 0, workspace: "several" }).auth.get();
    expect(several.status === "needsWorkspace" && several.orgs.length).toBe(2);
    await none.createWorkspace("  My team ");
    const after = none.auth.get();
    expect(after.status === "signedIn" && after.org.name).toBe("My team");
  });
});
