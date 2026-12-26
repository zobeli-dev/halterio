import { afterEach, describe, expect, test } from "bun:test";
import { lazy } from "react";
import { createDemoBackend } from "../../lib/backend/demo";
import { S } from "../../lib/backend/demo/data";
import type { SessionView, WorkspaceSnapshot } from "../../lib/model/view";
import { contextKey } from "./context";
import { SURFACES } from "./list";
import { acceptParams, checkSurfaces, launcherEntries, surfaceById } from "./registry";
import { hostOnline } from "./rules";
import { getPane, openInPane, paneActions, resetSurfaceStore } from "./store";
import { AVAILABLE, defineSurface, HIDDEN, unavailable, type SurfaceContext, type SurfaceDescriptor } from "./types";

const component = lazy(async () => ({ default: () => null }));

// These tests are about Changes and Pull request only, so a new surface in list.ts needs no
// edit here: they look at those two, wherever the list puts them. A surface's own tests go
// in its folder.
const GIT = ["changes", "pullRequest"];
const gitEntries = (context: SurfaceContext) => launcherEntries(context).filter((e) => GIT.includes(e.surface.id));
const fake = (id: string, shortcut: string, extra: Partial<SurfaceDescriptor> = {}): SurfaceDescriptor =>
  defineSurface({ id, label: id, icon: "list", shortcut, availability: () => AVAILABLE, component, ...extra });

/** The demo's workspace, as the pane would see it. */
function demoWorkspace(): WorkspaceSnapshot {
  const backend = createDemoBackend({ speed: 0 });
  const ws = backend.workspace.get();
  backend.dispose();
  return ws;
}

function sessionContext(ws: WorkspaceSnapshot, chatId: string): SurfaceContext {
  const session = ws.byId.get(chatId) as SessionView;
  return {
    kind: "session",
    key: contextKey({ chatId }),
    chatId,
    session,
    project: session.chat.spaceId !== undefined ? ws.projects.find((p) => p.key === session.projectKey) : undefined,
    deviceId: session.deviceId,
    device: ws.deviceById.get(session.deviceId),
  };
}

describe("the list", () => {
  test("is valid: unique ids and keys, one key each", () => {
    expect(checkSurfaces(SURFACES)).toEqual([]);
  });

  test("holds Changes and then Pull request, with their keys", () => {
    const ids = SURFACES.map((s) => s.id);
    expect(ids.indexOf("changes")).toBeGreaterThanOrEqual(0);
    expect(ids.indexOf("pullRequest")).toBeGreaterThan(ids.indexOf("changes"));
    expect(GIT.map((id) => surfaceById(id)).map((s) => [s?.id, s?.label, s?.shortcut, s?.icon])).toEqual([
      ["changes", "Changes", "D", "list"],
      ["pullRequest", "Pull request", "P", "pull-request"],
    ]);
    expect(surfaceById("pullRequest")?.label).toBe("Pull request");
    expect(surfaceById("nope")).toBeUndefined();
  });

  test("the checks catch duplicate ids and keys and bad ids", () => {
    expect(checkSurfaces([fake("a", "A"), fake("a", "B")])).toEqual(['surface id "a" is listed twice']);
    expect(checkSurfaces([fake("a", "A"), fake("b", "A")])).toEqual(['surfaces "a" and "b" share the shortcut A']);
    expect(checkSurfaces([fake("Bad-id", "A")])).toEqual(['surface id "Bad-id" must be camelCase letters and digits']);
    expect(checkSurfaces([fake("a", "ab")])).toEqual(['surface "a": shortcut "ab" must be one key, A–Z or 0–9']);
  });
});

describe("availability", () => {
  const ws = demoWorkspace();

  test("Changes and Pull request are offered for a session in a Git project", () => {
    const entries = gitEntries(sessionContext(ws, S.relay));
    expect(entries.map((e) => [e.surface.id, e.availability.state])).toEqual([
      ["changes", "available"],
      ["pullRequest", "available"],
    ]);
  });

  test("a session without a project says why", () => {
    const entries = gitEntries(sessionContext(ws, S.sqlite));
    expect(entries.map((e) => e.availability)).toEqual([unavailable("This session has no project folder."), unavailable("This session has no project folder.")]);
  });

  test("a project folder that is not a Git repository says why", () => {
    const ctx = sessionContext(ws, S.relay);
    if (ctx.kind !== "session" || !ctx.project) throw new Error("fixture");
    const project = { ...ctx.project, spaces: ctx.project.spaces.map((s) => ({ ...s, gitDetected: false })) };
    const entries = gitEntries({ ...ctx, project });
    expect(entries[0]?.availability).toEqual(unavailable("This project’s folder isn’t a Git repository."));
  });

  test("a session with a pull request can always show it", () => {
    const ctx = sessionContext(ws, S.audit);
    if (ctx.kind !== "session" || !ctx.session) throw new Error("fixture");
    expect(ctx.session.pullRequest).toBeDefined();
    const noProject = { ...ctx, session: { ...ctx.session, chat: { ...ctx.session.chat, spaceId: undefined } } };
    expect(surfaceById("pullRequest")?.availability(noProject)).toEqual(AVAILABLE);
    expect(surfaceById("changes")?.availability(noProject).state).toBe("unavailable");
  });

  test("before the session's row loads, a restored tab counts as available", () => {
    const ctx: SurfaceContext = { kind: "session", key: "s:x", chatId: "x", session: undefined, project: undefined, deviceId: undefined, device: undefined };
    expect(gitEntries(ctx).map((e) => e.availability)).toEqual([AVAILABLE, AVAILABLE]);
  });

  test("the session surfaces are hidden for a computer", () => {
    const device = ws.devices[0];
    const ctx: SurfaceContext = { kind: "computer", key: contextKey({ computer: device!.id }), deviceId: device!.id, device };
    expect(gitEntries(ctx)).toEqual([]);
    expect(surfaceById("changes")?.availability(ctx)).toEqual(HIDDEN);
    expect(surfaceById("pullRequest")?.availability(ctx)).toEqual(HIDDEN);
  });

  test("hostOnline: offline and asleep computers say why, unknown ones are let through", () => {
    const ctx = sessionContext(ws, S.relay);
    if (!ctx.device) throw new Error("fixture");
    const at = (presence: "online" | "offline" | "asleep" | "unknown") => hostOnline({ ...ctx, device: { ...ctx.device!, presence } });
    expect(at("online")).toEqual(AVAILABLE);
    expect(at("unknown")).toEqual(AVAILABLE);
    expect(at("offline")).toEqual(unavailable(`${ctx.device.name} is offline.`));
    expect(at("asleep")).toEqual(unavailable("This Cloud computer is asleep. It wakes when you send a message."));
  });

  test("a descriptor that throws reads as unavailable instead of breaking the launcher", () => {
    const broken = fake("broken", "X", {
      availability: () => {
        throw new Error("boom");
      },
    });
    expect(launcherEntries(sessionContext(ws, S.relay), [broken])[0]?.availability).toEqual(unavailable("broken couldn’t check whether it works here."));
  });
});

describe("the store", () => {
  afterEach(() => resetSurfaceStore());

  test("opening by id adds or focuses; unknown surfaces are refused", () => {
    const key = contextKey({ chatId: "c1" });
    expect(openInPane(key, "changes")).toBe(true);
    expect(openInPane(key, "pullRequest")).toBe(true);
    expect(openInPane(key, "changes")).toBe(true);
    expect(openInPane(key, "nope")).toBe(false);
    const pane = getPane(key);
    expect(pane.tabs.map((t) => t.key)).toEqual(["changes", "pullRequest"]);
    expect(pane.active).toBe("changes");
  });

  test("each session and each computer has its own tabs", () => {
    openInPane(contextKey({ chatId: "c1" }), "changes");
    openInPane(contextKey({ chatId: "c2" }), "pullRequest");
    expect(getPane("s:c1").tabs.map((t) => t.surface)).toEqual(["changes"]);
    expect(getPane("s:c2").tabs.map((t) => t.surface)).toEqual(["pullRequest"]);
    expect(getPane("c:mac").tabs).toEqual([]);
  });

  test("close, launcher and maximize act on one pane", () => {
    const key = contextKey({ chatId: "c1" });
    openInPane(key, "changes");
    openInPane(key, "pullRequest");
    paneActions.launcher(key);
    expect(getPane(key).active).toBeNull();
    paneActions.select(key, "changes");
    paneActions.close(key, "changes");
    expect(getPane(key).active).toBe("pullRequest");
    paneActions.maximize(key, true);
    expect(getPane(key).maximized).toBe(true);
    expect(getPane("s:c2").maximized).toBe(false);
  });

  test("params a surface refuses are not opened", () => {
    expect(acceptParams("nope", {})).toBeUndefined();
    expect(acceptParams("changes", { a: 1 })).toEqual({ a: 1 });
  });
});
