import { describe, expect, test } from "bun:test";
import { createDemoBackend } from "../index";
import { S } from "../data";
import { BackendError } from "../../errors";

describe("demo commit API", () => {
  test("a commit cleans the working tree, opens a pull request and lands in History", async () => {
    const b = createDemoBackend({ speed: 0 });
    const tree = await b.session(S.clap).getDiff();
    expect(tree.files).toHaveLength(1);
    expect(b.session(S.clap).diffStat.get()?.files).toBe(1);
    const draft = await b.commit.draftMessage({ chatId: S.clap, checkoutId: tree.checkoutId });
    expect(draft.message).toContain("clap 5");
    const out = await b.commit.commit({ chatId: S.clap, checkoutId: tree.checkoutId, expectedChecksum: tree.checksum, message: draft.message, then: "pullRequest" });
    expect(out.pushed).toBe(true);
    expect(out.pullRequestExisted).toBe(false);
    expect(out.pullRequestUrl).toMatch(/^https:\/\/github\.com\//);
    expect(b.workspace.get().byId.get(S.clap)?.pullRequest?.url).toBe(out.pullRequestUrl as string);
    expect((await b.session(S.clap).getDiff()).files).toHaveLength(0);
    expect(b.session(S.clap).diffStat.get()).toBeNull();
    const history = await b.commit.history(S.clap);
    expect(history.commits[0]?.sha).toBe(out.sha);
    const shown = await b.session(S.clap).getDiff({ mode: "commit", commitSha: out.sha });
    expect(shown.files.map((f) => f.path)).toEqual(["src/cli.rs"]);
    b.dispose();
  });

  test("the host's rules: a moved tree, an agent at work, the default branch", async () => {
    const b = createDemoBackend({ speed: 0 });
    const audit = await b.session(S.audit).getDiff();
    await expect(b.commit.commit({ chatId: S.audit, checkoutId: audit.checkoutId, expectedChecksum: "stale", message: "x", then: "commit" })).rejects.toThrow("The changes moved");
    const relay = await b.session(S.relay).getDiff();
    await expect(b.commit.commit({ chatId: S.relay, checkoutId: relay.checkoutId, expectedChecksum: relay.checksum, message: "x", then: "commit" })).rejects.toThrow("An agent is working");
    await expect(b.commit.discard({ chatId: S.relay, checkoutId: relay.checkoutId, expectedChecksum: relay.checksum })).rejects.toThrow("An agent is working");
    await expect(b.commit.commit({ chatId: S.audit, checkoutId: audit.checkoutId, expectedChecksum: audit.checksum, message: "  ", then: "commit" })).rejects.toThrow("Write a commit message first.");
    await b.commit.discard({ chatId: S.audit, checkoutId: audit.checkoutId, expectedChecksum: audit.checksum });
    expect((await b.session(S.audit).getDiff()).files).toHaveLength(0);
    b.dispose();
  });

  test("?demoFail= reaches every step", async () => {
    const b = createDemoBackend({ speed: 0, fail: ["push", "commitDraft", "history"] });
    const tree = await b.session(S.clap).getDiff();
    await expect(b.commit.draftMessage({ chatId: S.clap, checkoutId: tree.checkoutId })).rejects.toThrow("Couldn’t write a commit message. The agent didn’t return one. Write it yourself, or try again.");
    await expect(b.commit.history(S.clap)).rejects.toThrow("Couldn’t load the history");
    const out = await b.commit.commit({ chatId: S.clap, checkoutId: tree.checkoutId, expectedChecksum: tree.checksum, message: "refactor: x", then: "push" });
    expect(out.pushed).toBe(false);
    expect(out.error).toContain("Couldn’t push the branch");
    b.dispose();
    const none = createDemoBackend({ speed: 0, conn: "none" });
    await expect(none.commit.history(S.clap)).rejects.toThrow("none of your computers is online");
    none.dispose();
  });

  test("a commit whose reply is lost fails as a dropped link after it landed", async () => {
    const b = createDemoBackend({ speed: 0, fail: ["commitLost"] });
    const tree = await b.session(S.clap).getDiff();
    const error = await b.commit.commit({ chatId: S.clap, checkoutId: tree.checkoutId, expectedChecksum: tree.checksum, message: "refactor: x", then: "commit" }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(BackendError);
    expect([(error as BackendError).code, (error as BackendError).notSent]).toEqual(["connection", false]);
    // It landed: History has it and a retry is refused because the tree moved.
    expect((await b.commit.history(S.clap)).commits[0]?.subject).toBe("refactor: x");
    await expect(b.commit.commit({ chatId: S.clap, checkoutId: tree.checkoutId, expectedChecksum: tree.checksum, message: "refactor: x", then: "commit" })).rejects.toThrow("The changes moved");
    b.dispose();
  });
});
