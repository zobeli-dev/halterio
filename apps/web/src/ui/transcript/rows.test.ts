import { describe, expect, test } from "bun:test";
import type { PendingSend } from "../../lib/backend/backend";
import type { MessagePart, SessionMessageEntry, ToolCall, ToolPart } from "../../lib/model/types";
import { withAttachments } from "../../lib/model/view";
import { kickoffPrompt } from "../../lib/model/hive";
import { hasBlocks, toMarkdown, type NodeLike } from "./copy";
import { lineDiff, lineMarks, markedPieces } from "./diff";
import {
  autoOpenGroupId,
  blockGap,
  buildRows,
  capLines,
  countOccurrences,
  errorLabel,
  findInRows,
  formatBytes,
  attachmentLabel,
  formatTimestamp,
  growWindow,
  trimWindow,
  WINDOW_TRIM_ABOVE,
  locateMatch,
  rowMarkdown,
  subagentName,
  subagentStatus,
  totalMatches,
  windowStart,
  WINDOW_INITIAL,
} from "./rows";

let seq = 0;
const text = (t: string): MessagePart => ({ kind: "text", id: `t${seq++}`, text: t });
const tool = (call: ToolCall, extra: Partial<ToolPart> = {}): ToolPart => ({ kind: "tool", id: `tool${seq++}`, call, isError: false, resolved: true, ...extra });
const entry = (role: SessionMessageEntry["role"], parts: MessagePart[], extra: Partial<SessionMessageEntry> = {}): SessionMessageEntry => ({
  id: `m${seq++}`,
  role,
  parts,
  createdAt: 1_700_000_000_000,
  deviceId: "dev",
  status: "complete",
  ...extra,
});
const user = (t: string) => entry("user", [text(t)]);
const assistant = (parts: MessagePart[], extra: Partial<SessionMessageEntry> = {}) => entry("assistant", parts, extra);

describe("buildRows", () => {
  test("a bug's kickoff is never a row: Halterio sent it, nobody typed it", () => {
    const kickoff = user(kickoffPrompt("Checkout"));
    expect(buildRows([kickoff])).toEqual([]);
    const typed = user("You own the checkout flow.");
    const rows = buildRows([kickoff, typed]);
    expect(rows.map((r) => r.id)).toEqual([typed.id]);
    expect(rows[0]?.gap).toBe(0);
  });

  test("gaps: none first, 16 at a turn start, 12 between entries of one turn", () => {
    const rows = buildRows([user("hi"), assistant([text("one")]), assistant([text("two")]), user("next"), assistant([text("three")])]);
    expect(rows.map((r) => r.kind)).toEqual(["user", "assistant", "assistant", "user", "assistant"]);
    expect(rows.map((r) => r.gap)).toEqual([0, 16, 12, 16, 16]);
  });

  test("assistant entries with nothing to draw are left out", () => {
    const empty = assistant([text("")]);
    const unknown = assistant([{ kind: "unknownPart", id: "u", wireKind: "hologram" }]);
    const rows = buildRows([user("hi"), empty, unknown, assistant([text("answer")])]);
    expect(rows.length).toBe(2);
    expect(rows[1]?.gap).toBe(16);
  });

  test("a user row carries its text, trailer attachments and image parts", () => {
    const body = withAttachments("Look at this", ["/tmp/a.png", "/tmp/dir/b.jpg"]);
    const row = buildRows([entry("user", [text(body), { kind: "image", id: "i", path: "/tmp/c.png", name: "shot.png", mimeType: "image/png" }, { kind: "image", id: "j", path: "/tmp/a.png", name: "a.png", mimeType: "image/png" }])])[0];
    expect(row?.user?.text).toBe("Look at this");
    expect(row?.user?.attachments).toEqual([
      { path: "/tmp/a.png", name: "a.png", image: true },
      { path: "/tmp/dir/b.jpg", name: "b.jpg", image: true },
      { path: "/tmp/c.png", name: "shot.png", image: true },
    ]);
  });

  test("an attached file that is not an image is a chip with the name the person gave it", () => {
    const body = withAttachments("Read this", ["/home/u/.halterio/uploads/1a2b3c4d-notes.md", "/home/u/.halterio/uploads/5e6f7a8b-shot.png", "/tmp/12345678-build.log"]);
    const row = buildRows([entry("user", [text(body)])])[0];
    expect(row?.user?.attachments).toEqual([
      { path: "/home/u/.halterio/uploads/1a2b3c4d-notes.md", name: "notes.md", image: false },
      { path: "/home/u/.halterio/uploads/5e6f7a8b-shot.png", name: "shot.png", image: true },
      // Outside an uploads folder the name is left whole.
      { path: "/tmp/12345678-build.log", name: "12345678-build.log", image: false },
    ]);
    expect(attachmentLabel("C:\\Users\\u\\uploads\\1a2b3c4d-spec.pdf")).toBe("spec.pdf");
    expect(attachmentLabel("/x/uploads/short-a.txt")).toBe("short-a.txt");
  });

  test("only the last entry, while it streams, is the tail", () => {
    const first = assistant([text("a")], { status: "streaming" });
    const last = assistant([text("b")], { status: "streaming" });
    const rows = buildRows([user("q"), first, last]);
    expect(rows.map((r) => r.tail)).toEqual([false, false, true]);
    expect(rows.map((r) => r.streaming)).toEqual([false, true, true]);
    expect(buildRows([user("q"), { ...last, status: "complete" }])[1]?.tail).toBe(false);
  });

  test("a row keeps its identity until something about it changes", () => {
    const u = user("q");
    const a = assistant([text("a")], { status: "streaming" });
    const before = buildRows([u, a]);
    const grown = { ...a, parts: [{ ...(a.parts[0] as MessagePart), text: "ab" } as MessagePart] };
    const after = buildRows([u, grown]);
    expect(after[0]).toBe(before[0] as (typeof before)[number]);
    expect(after[1]).not.toBe(before[1] as (typeof before)[number]);
    // An entry appended below does not disturb the rows above, apart from the old tail.
    const more = buildRows([u, grown, user("again")]);
    expect(more[0]).toBe(after[0] as (typeof after)[number]);
    expect(more[1]?.tail).toBe(false);
  });

  test("pending sends attach to their optimistic entry", () => {
    const u = user("sending");
    const send: PendingSend = { messageId: u.id, state: "queued" };
    const rows = buildRows([u], [send]);
    expect(rows[0]?.pending).toBe(send);
    expect(buildRows([u], [])[0]?.pending).toBeUndefined();
  });

  test("tool calls fold into one group; a subagent stands alone", () => {
    const row = buildRows([
      assistant([
        text("Looking."),
        tool({ kind: "exec", command: "ls" }),
        tool({ kind: "readFile", path: "a.rs" }),
        tool({ kind: "unknown", name: "Agent: map the tests" }, { subagentRef: "sub-1", subagentStatus: "running" }),
        tool({ kind: "editFile", path: "a.rs" }),
        text("Done."),
      ]),
    ])[0];
    expect(row?.blocks.map((b) => b.kind)).toEqual(["part", "toolGroup", "subagent", "toolGroup", "part"]);
    const group = row?.blocks[1];
    expect(group?.kind === "toolGroup" && group.summary).toBe("Ran 1 command · read 1 file");
  });

  test("block gaps: 12 beside text or a tool group, 8 between cards", () => {
    const row = buildRows([
      assistant([
        text("a"),
        tool({ kind: "exec", command: "ls" }),
        { kind: "error", id: "e", message: "boom" },
        { kind: "result", id: "r", status: "failed", summary: "no" },
      ]),
    ])[0];
    const blocks = row?.blocks ?? [];
    expect(blocks.map((b, i) => blockGap(blocks[i - 1], b))).toEqual([0, 12, 12, 8]);
  });

  test("the running group at the end of the streaming tail opens by itself, and nothing else does", () => {
    const running = tool({ kind: "exec", command: "cargo test" }, { resolved: false });
    const tail = assistant([text("a"), tool({ kind: "exec", command: "ls" }), text("b"), running], { status: "streaming" });
    const rows = buildRows([user("q"), tail]);
    expect(autoOpenGroupId(rows[1] as (typeof rows)[number])).toBe(running.id);
    // Not the tail any more.
    expect(autoOpenGroupId(buildRows([user("q"), tail, user("more")])[1] as (typeof rows)[number])).toBeUndefined();
    // Streaming text after the tools: the group has folded.
    const moved = assistant([running, text("now writing")], { status: "streaming" });
    expect(autoOpenGroupId(buildRows([moved])[0] as (typeof rows)[number])).toBeUndefined();
    // Finished.
    const done = assistant([tool({ kind: "exec", command: "ls" })], { status: "streaming" });
    expect(autoOpenGroupId(buildRows([done])[0] as (typeof rows)[number])).toBeUndefined();
  });

  test("Copy message takes the message's own markdown", () => {
    const rows = buildRows([user("**hi**"), assistant([text("# Title\n\nBody\n"), tool({ kind: "exec", command: "ls" }), text("After.")])]);
    expect(rowMarkdown(rows[0] as (typeof rows)[number])).toBe("**hi**");
    expect(rowMarkdown(rows[1] as (typeof rows)[number])).toBe("# Title\n\nBody\n\nAfter.");
  });

  test("2,000 entries build fast, and a delta rebuilds one row", () => {
    const entries: SessionMessageEntry[] = [];
    for (let i = 0; i < 1000; i++) {
      entries.push(user(`question ${i}`));
      entries.push(assistant([text(`answer ${i}`), tool({ kind: "exec", command: "ls" }), text("more")]));
    }
    const t0 = performance.now();
    const first = buildRows(entries);
    const cold = performance.now() - t0;
    const last = entries[entries.length - 1] as SessionMessageEntry;
    const next = [...entries.slice(0, -1), { ...last, parts: [...last.parts] }];
    const t1 = performance.now();
    const second = buildRows(next);
    const warm = performance.now() - t1;
    expect(first.length).toBe(2000);
    expect(second.filter((row, i) => row !== first[i]).length).toBe(1);
    expect(cold).toBeLessThan(250);
    expect(warm).toBeLessThan(25);
  });
});

describe("the window", () => {
  const rows = buildRows(Array.from({ length: 300 }, (_, i) => user(`m${i}`)));

  test("opens on the last rows", () => {
    expect(windowStart(rows, null)).toBe(300 - WINDOW_INITIAL);
    expect(windowStart(rows.slice(0, 10), null)).toBe(0);
  });

  test("is anchored on a row, so rows added at either end do not move it", () => {
    const anchor = rows[260]?.id ?? "";
    expect(windowStart(rows, anchor)).toBe(260);
    expect(windowStart([...rows, ...buildRows([user("new")])], anchor)).toBe(260);
    const earlier = buildRows(Array.from({ length: 50 }, (_, i) => user(`old${i}`)));
    expect(windowStart([...earlier, ...rows], anchor)).toBe(310);
  });

  test("a vanished anchor falls back to the last rows", () => {
    expect(windowStart(rows, "gone")).toBe(300 - WINDOW_INITIAL);
  });

  test("grows upward in steps and stops at the first row", () => {
    expect(growWindow(rows, 260, 40)).toBe(rows[220]?.id ?? null);
    expect(growWindow(rows, 10, 40)).toBe(rows[0]?.id ?? null);
    expect(growWindow([], 0)).toBeNull();
  });

  test("a reader back at the end gets the opening window once many rows are mounted", () => {
    expect(trimWindow(rows, 260)).toBeUndefined();
    expect(trimWindow(rows, 300 - WINDOW_TRIM_ABOVE)).toBeUndefined();
    expect(trimWindow(rows, 0) ?? null).toBe(rows[300 - WINDOW_INITIAL]?.id ?? null);
    expect(windowStart(rows, trimWindow(rows, 0) ?? null)).toBe(300 - WINDOW_INITIAL);
  });
});

describe("find", () => {
  const rows = buildRows([
    user("Fix the relay test"),
    assistant([text("The relay binds a port. Relay tests share it."), tool({ kind: "exec", command: "relay relay relay" })]),
    assistant([{ kind: "error", id: "e", message: "relay crashed" }]),
    user("thanks"),
  ]);

  test("counts matches per row, ignoring case, in text the reader can see", () => {
    const hits = findInRows(rows, "Relay");
    expect(hits.map((h) => [h.index, h.count])).toEqual([
      [0, 1],
      [1, 2],
      [2, 1],
    ]);
    expect(totalMatches(hits)).toBe(4);
    expect(findInRows(rows, "  ")).toEqual([]);
    expect(findInRows(rows, "absent")).toEqual([]);
  });

  test("locates the nth match", () => {
    const hits = findInRows(rows, "relay");
    expect(locateMatch(hits, 0)).toEqual({ hit: hits[0] as (typeof hits)[number], within: 0 });
    expect(locateMatch(hits, 2)).toEqual({ hit: hits[1] as (typeof hits)[number], within: 1 });
    expect(locateMatch(hits, 3)).toEqual({ hit: hits[2] as (typeof hits)[number], within: 0 });
    expect(locateMatch(hits, 4)).toBeUndefined();
  });

  test("occurrences do not overlap", () => {
    expect(countOccurrences("aaaa", "aa")).toBe(2);
    expect(countOccurrences("abc", "")).toBe(0);
  });
});

describe("chips and cards", () => {
  test("error label", () => {
    expect(errorLabel("Not logged in · Please run /login")).toBe("Signed out");
    expect(errorLabel("Claude Code isn’t signed in on this Cloud machine.")).toBe("Signed out");
    expect(errorLabel("You’ve hit your usage limit. Resets at 5pm.")).toBe("Limit reached");
    expect(errorLabel("HTTP 429 Too Many Requests")).toBe("Limit reached");
    expect(errorLabel("Your cloud provider needs you to sign in again.")).toBe("Error");
    expect(errorLabel("the agent process exited with status 1")).toBe("Error");
  });

  test("subagent name and status", () => {
    expect(subagentName(tool({ kind: "unknown", name: "Agent: Map the tests" }))).toBe("Map the tests");
    expect(subagentName(tool({ kind: "unknown", name: "Agent" }))).toBe("Subagent");
    expect(subagentName(tool({ kind: "unknown", name: "Task", input: { description: "Audit the auth flow" } }))).toBe("Audit the auth flow");
    expect(subagentStatus(tool({ kind: "unknown", name: "Agent" }, { resolved: false }))).toBe("running");
    expect(subagentStatus(tool({ kind: "unknown", name: "Agent" }, { isError: true }))).toBe("failed");
    expect(subagentStatus(tool({ kind: "unknown", name: "Agent" }, { resolved: false, subagentStatus: "done" }))).toBe("done");
  });

  test("output is capped by lines", () => {
    const lines = Array.from({ length: 30 }, (_, i) => `line ${i + 1}`).join("\n");
    const capped = capLines(lines, 24);
    expect(capped.shown.split("\n").length).toBe(24);
    expect(capped.hidden).toBe(6);
    expect(capLines("a\nb\n", 2)).toEqual({ shown: "a\nb\n", hidden: 0 });
    expect(capLines("a\nb\nc\n", 2)).toEqual({ shown: "a\nb", hidden: 1 });
    expect(capLines("short", 24)).toEqual({ shown: "short", hidden: 0 });
  });

  test("sizes and times", () => {
    expect(formatBytes(900)).toBe("900 B");
    expect(formatBytes(12_300)).toBe("12 KB");
    expect(formatBytes(1_500_000)).toBe("1.4 MB");
    const now = new Date(2026, 10, 11, 15, 0).getTime();
    expect(formatTimestamp(new Date(2026, 10, 11, 9, 5).getTime(), now, "en-US")).toBe("9:05 AM");
    expect(formatTimestamp(new Date(2026, 10, 10, 9, 5).getTime(), now, "en-US")).toBe("Nov 10, 9:05 AM");
    expect(formatTimestamp(new Date(2025, 10, 10, 9, 5).getTime(), now, "en-US")).toBe("Nov 10, 2025, 9:05 AM");
  });
});

describe("word marks in an edit diff", () => {
  test("an edited line marks its changed word on both sides, and nothing else", () => {
    const diff = lineDiff("keep\nlet limit = 100;\nkeep too\n", "keep\nlet limit = 50;\nkeep too\n");
    const marks = lineMarks(diff.lines);
    const del = diff.lines.findIndex((l) => l.kind === "del");
    const add = diff.lines.findIndex((l) => l.kind === "add");
    expect([...marks.keys()].sort()).toEqual([del, add].sort());
    expect(markedPieces("let limit = 100;", marks.get(del))).toEqual([
      { text: "let limit = ", mark: false },
      { text: "100", mark: true },
      { text: ";", mark: false },
    ]);
    expect(markedPieces("plain", undefined)).toEqual([{ text: "plain", mark: false }]);
  });

  test("rows past the limit are not looked at", () => {
    const diff = lineDiff("a = 1\n", "a = 2\n");
    expect(lineMarks(diff.lines, 0).size).toBe(0);
    expect(lineMarks(diff.lines, 1).size).toBe(1);
  });
});

describe("lineDiff", () => {
  test("an edit in the middle keeps three lines of context and folds the rest", () => {
    const before = Array.from({ length: 20 }, (_, i) => `line ${i + 1}`);
    const after = [...before];
    after[9] = "line ten";
    const diff = lineDiff(before.join("\n"), after.join("\n"));
    expect(diff.additions).toBe(1);
    expect(diff.deletions).toBe(1);
    expect(diff.lines.map((l) => l.kind)).toEqual(["ctx", "ctx", "ctx", "del", "add", "ctx", "ctx", "ctx"]);
    expect(diff.lines[3]).toEqual({ kind: "del", text: "line 10", oldNo: 10 });
    expect(diff.lines[4]).toEqual({ kind: "add", text: "line ten", newNo: 10 });
    expect(diff.lines[0]).toEqual({ kind: "ctx", text: "line 7", oldNo: 7, newNo: 7 });
  });

  test("two far-apart edits get a gap row between them", () => {
    const before = Array.from({ length: 30 }, (_, i) => `l${i}`);
    const after = [...before];
    after[2] = "x";
    after[25] = "y";
    const kinds = lineDiff(before.join("\n"), after.join("\n")).lines.map((l) => l.kind);
    expect(kinds.filter((k) => k === "gap").length).toBe(1);
    expect(lineDiff(before.join("\n"), after.join("\n")).lines.find((l) => l.kind === "gap")?.text).toBe("16 unchanged lines");
  });

  test("a new file is all additions; identical texts are empty", () => {
    const created = lineDiff(undefined, "a\nb\n");
    expect(created.lines).toEqual([
      { kind: "add", text: "a", newNo: 1 },
      { kind: "add", text: "b", newNo: 2 },
    ]);
    expect(created.additions).toBe(2);
    expect(lineDiff("same\n", "same\n")).toEqual({ lines: [], additions: 0, deletions: 0 });
  });

  test("insertions and deletions align on what stayed", () => {
    const diff = lineDiff("a\nb\nc\nd", "a\nc\nd\ne");
    expect(diff.lines.map((l) => `${l.kind}:${l.text}`)).toEqual(["ctx:a", "del:b", "ctx:c", "ctx:d", "add:e"]);
  });

  test("a huge rewrite does not hang", () => {
    const a = Array.from({ length: 3000 }, (_, i) => `a${i}`).join("\n");
    const b = Array.from({ length: 3000 }, (_, i) => `b${i}`).join("\n");
    const t0 = performance.now();
    const diff = lineDiff(a, b);
    expect(performance.now() - t0).toBeLessThan(500);
    expect(diff.additions).toBe(3000);
    expect(diff.deletions).toBe(3000);
  });
});

describe("copy as markdown", () => {
  const t = (value: string): NodeLike => ({ nodeType: 3, nodeName: "#text", childNodes: [], textContent: value });
  const textOf = (nodes: NodeLike[]): string => nodes.map((n) => n.textContent ?? "").join("");
  const h = (tag: string, attrs: Record<string, string> = {}, ...kids: (NodeLike | string)[]): NodeLike => {
    const childNodes = kids.map((k) => (typeof k === "string" ? t(k) : k));
    return { nodeType: 1, nodeName: tag.toUpperCase(), childNodes, textContent: textOf(childNodes), getAttribute: (name) => attrs[name] ?? null };
  };
  const frag = (...kids: NodeLike[]): NodeLike => ({ nodeType: 11, nodeName: "#document-fragment", childNodes: kids, textContent: textOf(kids) });

  test("a rendered reply reads back as the markdown that draws it", () => {
    const fragment = frag(
      h(
        "div",
        { class: "md" },
        h("div", { role: "heading", "data-md-h": "2" }, "Plan"),
        h("p", {}, "A ", h("strong", {}, "bold"), " and ", h("em", {}, "soft"), " word with ", h("code", {}, "code"), " and a ", h("a", { href: "https://example.com/docs" }, "link"), "."),
        h("ul", {}, h("li", {}, "one"), h("li", {}, "two ", h("code", {}, "x"), h("ul", {}, h("li", {}, "inner")))),
        h("ol", { start: "3" }, h("li", {}, "three"), h("li", {}, "four")),
        h(
          "div",
          { class: "md-code", "data-lang": "rust" },
          h("div", { "data-nocopy": "" }, "rust", h("button", {}, "Copy")),
          h("pre", {}, h("code", {}, h("span", { class: "hljs-keyword" }, "fn"), " main() {}\n")),
        ),
        h("blockquote", {}, h("p", {}, "quoted")),
        h("hr"),
      ),
    );
    expect(toMarkdown(fragment)).toBe(
      [
        "## Plan",
        "",
        "A **bold** and *soft* word with `code` and a [link](https://example.com/docs).",
        "",
        "- one",
        "- two `x`",
        "  - inner",
        "",
        "3. three",
        "4. four",
        "",
        "```rust",
        "fn main() {}",
        "```",
        "",
        "> quoted",
        "",
        "---",
      ].join("\n"),
    );
  });

  test("tables, task lists and bare links", () => {
    const fragment = frag(
      h(
        "div",
        { class: "md-table-wrap" },
        h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "name"), h("th", {}, "n"))), h("tbody", {}, h("tr", {}, h("td", {}, "a|b"), h("td", {}, "1")), h("tr", {}, h("td", {}, "c", h("br"), "d"), h("td", {}, "2")))),
      ),
      h("ul", {}, h("li", {}, h("span", { "data-md-task": "x" }), "done"), h("li", {}, h("span", { "data-md-task": " " }), "open")),
      h("p", {}, h("a", { href: "https://example.com/" }, "https://example.com")),
    );
    expect(toMarkdown(fragment)).toBe(["| name | n |", "| --- | --- |", "| a\\|b | 1 |", "| c<br>d | 2 |", "", "- [x] done", "- [ ] open", "", "https://example.com/"].join("\n"));
  });

  test("controls and labels marked data-nocopy never reach the clipboard", () => {
    const fragment = frag(h("div", {}, h("p", {}, "First."), h("div", { "data-nocopy": "" }, "14:32", h("button", {}, "Copy message")), h("p", {}, "Second.")));
    expect(toMarkdown(fragment)).toBe("First.\n\nSecond.");
  });

  test("list items copied without their list still read as a list", () => {
    expect(toMarkdown(frag(h("li", {}, "two"), h("li", {}, "three")))).toBe("- two\n- three");
  });

  test("code spans with backticks, and code with fences inside", () => {
    expect(toMarkdown(frag(h("p", {}, h("code", {}, "a`b"))))).toBe("``a`b``");
    expect(toMarkdown(frag(h("pre", {}, "```\ninner\n```\n")))).toBe("````\n```\ninner\n```\n````");
  });

  test("a selection inside one line is not taken over", () => {
    expect(hasBlocks(frag(t("just "), h("strong", {}, "words")))).toBe(false);
    expect(hasBlocks(frag(h("p", {}, "a"), h("p", {}, "b")))).toBe(true);
  });
});
