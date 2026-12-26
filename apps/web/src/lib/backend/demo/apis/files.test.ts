import { describe, expect, test } from "bun:test";
import { BackendError } from "../../backend";
import { createDemoBackend } from "../index";
import { S } from "../data";
import { demoSubagentTranscript, demoTranscripts } from "../transcripts";
import { fuzzyScore } from "./files";

const target = { chatId: S.relay, deviceId: "" };

function demo(fail: string[] = []) {
  const b = createDemoBackend({ speed: 0, fail });
  const chat = b.workspace.get().byId.get(S.relay);
  return { b, t: { ...target, deviceId: chat?.deviceId ?? "" } };
}

describe("the demo's Files fixtures", () => {
  test("a small tree with code, an image, a large and a binary file; ignored files only on request", async () => {
    const { b, t } = demo();
    const root = await b.files.list(t, "");
    const names = root.entries.map((e) => e.name);
    expect(names).toEqual(expect.arrayContaining(["src", "docs", "fixtures", "Cargo.toml", "README.md"]));
    expect(names).not.toContain("target");
    expect((await b.files.list(t, "", { includeIgnored: true })).entries.find((e) => e.name === "target")?.ignored).toBe(true);
    const code = await b.files.read(t, "src/relay/mod.rs");
    expect(code.text).toContain("RelayState");
    expect(code.readOnlyReason).toBeUndefined();
    const large = await b.files.read(t, "fixtures/ingest-sample.log");
    expect(large.size).toBeGreaterThan(1024 * 1024);
    expect(large.readOnlyReason).toBe("tooLarge");
    expect(large.text).toBeDefined();
    const huge = await b.files.read(t, "fixtures/trace-2026-11-10.json");
    expect(huge.text).toBeUndefined();
    expect(huge.readOnlyReason).toBe("tooLarge");
    expect((await b.files.read(t, "fixtures/snapshot.bin")).readOnlyReason).toBe("binary");
    const png = await b.files.read(t, "docs/relay.png");
    const blob = await b.files.readImage(t, "docs/relay.png", png.checkoutId);
    expect(blob.type).toBe("image/png");
    expect(Array.from(new Uint8Array(await blob.arrayBuffer())).slice(0, 4)).toEqual([0x89, 0x50, 0x4e, 0x47]);
    const git = b.files.gitStatus(t).get();
    expect(git.status === "ready" && git.files.map((f) => f.path)).toContain("tests/relay_reconnect.rs");
    // Every file the working session's tool rows name opens (Open in Files in the demo).
    const entries = [...(demoTranscripts(0).entries[S.relay] ?? []), ...demoSubagentTranscript(0)];
    const named = entries.flatMap((e) => e.parts).flatMap((p) => (p.kind === "tool" && (p.call.kind === "readFile" || p.call.kind === "editFile" || p.call.kind === "writeFile") ? [p.call.path] : []));
    expect(named.length).toBeGreaterThan(0);
    for (const path of named) expect((await b.files.read(t, path)).path).toBe(path);
    const missing = await b.files.read(t, "nope.rs").catch((e: unknown) => e);
    expect(missing instanceof BackendError && missing.code).toBe("notFound");
    b.dispose();
  });

  test("search by name, best first", async () => {
    const { b, t } = demo();
    const matches = await b.files.search(t, "recon");
    expect(matches[0]?.path).toMatch(/reconnect\.rs$/);
    expect(await b.files.search(t, "")).toEqual([]);
    expect(fuzzyScore("src/a.ts", "zz")).toBeNull();
    b.dispose();
  });

  test("a save writes, marks the file in Git and reports a change; a stale one is a conflict", async () => {
    const { b, t } = demo();
    const file = await b.files.read(t, "Cargo.toml");
    const changes = b.files.changes(t);
    const out = await b.files.write(t, { path: "Cargo.toml", text: `${file.text}# edited\n`, expectedCheckoutId: file.checkoutId, expectedContentHash: file.contentHash as string, encoding: "utf8", lineEnding: "lf" });
    expect(out.status).toBe("written");
    expect((await b.files.read(t, "Cargo.toml")).text).toContain("# edited");
    expect(changes.get().changes).toEqual([{ kind: "modified", path: "Cargo.toml" }]);
    const git = b.files.gitStatus(t).get();
    expect(git.status === "ready" && git.files.some((f) => f.path === "Cargo.toml")).toBe(true);
    const stale = await b.files.write(t, { path: "Cargo.toml", text: "x\n", expectedCheckoutId: file.checkoutId, expectedContentHash: file.contentHash as string, encoding: "utf8", lineEnding: "lf" });
    expect(stale.status).toBe("conflict");
    b.dispose();
  });

  test("demoFail: fileConflict changes the file on the computer first; fileWrite and files fail", async () => {
    const { b, t } = demo(["fileConflict"]);
    const file = await b.files.read(t, "src/main.rs");
    const req = { path: "src/main.rs", text: "fn main() {}\n", expectedCheckoutId: file.checkoutId, expectedContentHash: file.contentHash as string, encoding: "utf8" as const, lineEnding: "lf" as const };
    expect(await b.files.write(t, req)).toMatchObject({ status: "conflict", reason: "changed" });
    expect((await b.files.read(t, "src/main.rs")).text).toContain("Edited on the computer");
    b.dispose();

    const w = demo(["fileWrite"]);
    const f2 = await w.b.files.read(w.t, "src/main.rs");
    const failed = await w.b.files.write(w.t, { ...req, expectedContentHash: f2.contentHash as string }).catch((e: unknown) => e);
    expect(failed).toBeInstanceOf(BackendError);
    expect((failed as BackendError).message).toBe("Couldn’t save the file because Halterio doesn’t have permission.");
    w.b.dispose();

    const f = demo(["files"]);
    const listed = await f.b.files.list(f.t, "").catch((e: unknown) => e);
    expect((listed as BackendError).message.startsWith("Couldn’t list the folder")).toBe(true);
    f.b.dispose();
  });
});
