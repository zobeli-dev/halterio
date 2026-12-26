import { describe, expect, test } from "bun:test";
import { createDemoBackend } from "../../../lib/backend/demo";
import { S } from "../../../lib/backend/demo/data";
import { parsePatch } from "./diff";
import type { SessionView } from "../../../lib/model/view";
import { contextKey } from "../context";
import { SURFACES } from "../list";
import { acceptParams, surfaceById } from "../registry";
import { AVAILABLE, HIDDEN, type SurfaceContext } from "../types";

describe("the History surface", () => {
  const backend = createDemoBackend({ speed: 0 });
  const ws = backend.workspace.get();
  backend.dispose();
  const session = (chatId: string): SurfaceContext => {
    const view = ws.byId.get(chatId) as SessionView;
    return { kind: "session", key: contextKey({ chatId }), chatId, session: view, project: ws.projects.find((p) => p.key === view.projectKey), deviceId: view.deviceId, device: ws.deviceById.get(view.deviceId) };
  };

  test("comes after Changes, with H", () => {
    const ids = SURFACES.map((s) => s.id);
    expect(ids.indexOf("history")).toBe(ids.indexOf("changes") + 1);
    const history = surfaceById("history");
    expect([history?.label, history?.shortcut, history?.icon]).toEqual(["History", "H", "git-branch"]);
  });

  test("is a Git surface: available in a Git session, unavailable without a project, hidden on a computer", () => {
    const history = surfaceById("history");
    expect(history?.availability(session(S.audit))).toEqual(AVAILABLE);
    expect(history?.availability(session(S.sqlite)).state).toBe("unavailable");
    const device = ws.devices[0];
    expect(history?.availability({ kind: "computer", key: contextKey({ computer: device!.id }), deviceId: device!.id, device })).toEqual(HIDDEN);
  });

  test("keeps only a commit sha it can trust", () => {
    expect(acceptParams("history", { sha: "3f2a9c1e0b7d", subject: "Fix" })).toEqual({ sha: "3f2a9c1e0b7d", subject: "Fix" });
    expect(acceptParams("history", { sha: "--upload-pack=x", subject: "x" })).toEqual({ sha: null, subject: "x" });
    expect(acceptParams("history", {})).toEqual({ sha: null, subject: null });
  });

  test("History's fixture commits each show their own whole diff", async () => {
    const b = createDemoBackend({ speed: 0 });
    const history = await b.commit.history(S.audit);
    const paths = new Set<string>();
    for (const c of history.commits) {
      const diff = await b.session(S.audit).getDiff({ mode: "commit", commitSha: c.sha });
      const files = parsePatch(diff.patch, diff.files);
      expect(files.filter((f) => f.truncated)).toEqual([]);
      for (const f of files) {
        expect([f.additions, f.deletions]).toEqual([diff.additions, diff.deletions]);
        paths.add(f.path);
      }
      if (c.subject.startsWith("Merge ")) expect(files).toEqual([]);
    }
    expect(paths.size).toBe(history.commits.length - 1);
    b.dispose();
  });
});
