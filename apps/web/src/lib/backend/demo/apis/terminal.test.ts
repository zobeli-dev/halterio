import { describe, expect, test } from "bun:test";
import type { TerminalEvent } from "../../apis/terminal";
import { createDemoBackend } from "../index";
import { S } from "../data";
import { settle } from "../test-helpers";

const enc = new TextEncoder();
const dec = new TextDecoder();

function follow(events: TerminalEvent[]) {
  return {
    text: () => events.map((e) => (e.type === "data" ? dec.decode(e.data) : `[exit ${e.exitCode}]`)).join(""),
  };
}

describe("the demo's terminals", () => {
  test("a scripted shell in the session's checkout: prompt, echo, pwd, an alternate screen, exit", async () => {
    const b = createDemoBackend({ speed: 0 });
    const info = await b.terminal.open(S.relay, { cols: 80, rows: 24 });
    expect(info.cwd).toContain("quiet-otter");
    const events: TerminalEvent[] = [];
    const att = b.terminal.attach(S.relay, info.id, () => 0, { onEvent: (e) => events.push(e) });
    await settle();
    const out = follow(events);
    expect(out.text()).toContain("❯");
    await b.terminal.write(S.relay, info.id, enc.encode("pwd\r"));
    await settle();
    expect(out.text()).toContain(`${info.cwd}\r\n`);
    await b.terminal.write(S.relay, info.id, enc.encode("echo hi there\r"));
    await settle();
    expect(out.text()).toContain("hi there\r\n");
    await b.terminal.write(S.relay, info.id, enc.encode("top\r"));
    await settle();
    expect(out.text()).toContain("\x1b[?1049h");
    await b.terminal.write(S.relay, info.id, enc.encode("q"));
    await settle();
    expect(out.text()).toContain("\x1b[?1049l");
    await b.terminal.write(S.relay, info.id, enc.encode("exit\r"));
    await settle();
    expect(events.at(-1)).toMatchObject({ type: "exit", exitCode: 0 });
    // Seqs count up by one.
    expect(events.map((e) => e.seq)).toEqual(events.map((_, i) => i + 1));
    att.stop();
    b.dispose();
  });

  test("reattaching replays the backlog after a seq", async () => {
    const b = createDemoBackend({ speed: 0 });
    const info = await b.terminal.open(S.relay, { cols: 80, rows: 24 });
    await b.terminal.write(S.relay, info.id, enc.encode("echo one\r"));
    await settle();
    const all: TerminalEvent[] = [];
    const first = b.terminal.attach(S.relay, info.id, () => 0, { onEvent: (e) => all.push(e) });
    await settle();
    first.stop();
    expect(follow(all).text()).toContain("one");
    const later: TerminalEvent[] = [];
    const last = all.at(-1)?.seq ?? 0;
    const second = b.terminal.attach(S.relay, info.id, () => last, { onEvent: (e) => later.push(e) });
    await b.terminal.write(S.relay, info.id, enc.encode("echo two\r"));
    await settle();
    expect(follow(later).text()).not.toContain("one");
    expect(follow(later).text()).toContain("two");
    expect(all.at(-1)?.seq).toBe(last);
    second.stop();
    b.dispose();
  });

  test("?demoFail=terminal and ?demoConn=none reach it; a closed terminal is gone", async () => {
    const failing = createDemoBackend({ speed: 0, fail: ["terminal"] });
    await expect(failing.terminal.open(S.relay, { cols: 80, rows: 24 })).rejects.toMatchObject({ code: "rejected" });
    failing.dispose();
    const none = createDemoBackend({ speed: 0, conn: "none" });
    await expect(none.terminal.open(S.relay, { cols: 80, rows: 24 })).rejects.toMatchObject({ code: "noComputer" });
    none.dispose();
    const b = createDemoBackend({ speed: 0 });
    const info = await b.terminal.open(S.relay, { cols: 80, rows: 24 });
    await b.terminal.close(S.relay, info.id);
    const downs: string[] = [];
    b.terminal.attach(S.relay, info.id, () => 0, { onEvent: () => {}, onDown: (e, retry) => downs.push(`${e.code}:${retry}`) });
    await settle();
    expect(downs).toEqual(["notFound:false"]);
    b.dispose();
  });
});
