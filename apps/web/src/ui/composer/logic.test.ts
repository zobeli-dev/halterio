import { describe, expect, test } from "bun:test";
import type { ChatConfig, HarnessDescriptor, HarnessId, Model, SessionMessageEntry, TodoItem, UserInputQuestion } from "../../lib/model/types";
import {
  NEW_SESSION_PLACEHOLDER,
  accessMode,
  accessModes,
  actionButton,
  ambiguousLabels,
  effortLevels,
  fastMode,
  fastModeValues,
  isFavorite,
  jumpIndex,
  loadFavorites,
  modelRows,
  railAgents,
  saveFavorites,
  settingOptions,
  switchOptions,
  switchValues,
  toggleFavorite,
  upgradeUltracode,
  withHarness,
  applyCompletion,
  compactCount,
  completionToken,
  contextRing,
  dropIndex,
  encodeReferences,
  enterAction,
  fileLink,
  filterRank,
  attachmentName,
  attachmentProblem,
  invocationLink,
  isImageFile,
  MAX_ATTACHMENTS,
  invocationRows,
  invocationToken,
  latestTodo,
  limitCopy,
  loadDraft,
  mentionPathIsSafe,
  mentionText,
  mentionToken,
  moveItem,
  newWizard,
  optionForKey,
  pageAnswered,
  replyPlaceholder,
  popupKey,
  previewOption,
  queuePrimary,
  saveDraft,
  stepIndex,
  todoRows,
  todoSummary,
  withModel,
  wizardAnswers,
  wizardSelect,
  type DraftReference,
  type DraftStorage,
} from "./logic";
import { MAX_ATTACHMENT_BYTES } from "../../lib/model/view";

describe("keys", () => {
  test("Enter sends, Shift+Enter and Alt+Enter make a line", () => {
    expect(enterAction({ key: "Enter" })).toBe("send");
    expect(enterAction({ key: "Enter", shiftKey: true })).toBe("newline");
    expect(enterAction({ key: "Enter", altKey: true })).toBe("newline");
    expect(enterAction({ key: "Enter", metaKey: true })).toBe("send");
    expect(enterAction({ key: "a" })).toBe("none");
  });
  test("an IME's Enter is never a send", () => {
    expect(enterAction({ key: "Enter", isComposing: true })).toBe("none");
    expect(enterAction({ key: "Enter", keyCode: 229 })).toBe("none");
    expect(popupKey({ key: "Enter", isComposing: true })).toBeUndefined();
  });
  test("popup keys", () => {
    expect(popupKey({ key: "ArrowDown" })).toBe("next");
    expect(popupKey({ key: "ArrowUp" })).toBe("previous");
    expect(popupKey({ key: "Tab" })).toBe("accept");
    expect(popupKey({ key: "Tab", shiftKey: true })).toBeUndefined();
    expect(popupKey({ key: "Enter" })).toBe("accept");
    expect(popupKey({ key: "Enter", altKey: true })).toBeUndefined();
    expect(popupKey({ key: "Enter", shiftKey: true })).toBeUndefined();
    expect(popupKey({ key: "Escape" })).toBe("dismiss");
    expect(popupKey({ key: "x" })).toBeUndefined();
  });
  test("stepIndex wraps", () => {
    expect(stepIndex(0, 3, -1)).toBe(2);
    expect(stepIndex(2, 3, 1)).toBe(0);
    expect(stepIndex(0, 0, 1)).toBe(0);
  });
});

describe("mention tokens", () => {
  test("the @ must begin a token and the token runs to the next space", () => {
    expect(mentionToken("Fix @src/com", 12)).toEqual({ prefix: "@", start: 4, end: 12, query: "src/com" });
    expect(mentionToken("Fix @src/composer.rs now", 8)).toEqual({ prefix: "@", start: 4, end: 20, query: "src" });
    expect(mentionToken("mail@example.com", 16)).toBeUndefined();
    expect(mentionToken("word@file", 9)).toBeUndefined();
    expect(mentionToken("path/@file", 10)).toBeUndefined();
  });
  test("brackets open a token and their partner closes it", () => {
    expect(mentionToken("See (@lib", 9)).toMatchObject({ start: 5, end: 9, query: "lib" });
    expect(mentionToken("See (@lib) now", 9)).toMatchObject({ start: 5, end: 9 });
    expect(mentionToken("@src/(draft).rs", 15)).toMatchObject({ start: 0, end: 15 });
  });
  test("not inside code", () => {
    expect(mentionToken("`@file", 6)).toBeUndefined();
    expect(mentionToken("```\n@file", 9)).toBeUndefined();
    expect(mentionToken("`done` @file", 12)).toMatchObject({ query: "file" });
  });
  test("an empty query right after the @", () => {
    expect(mentionToken("@", 1)).toEqual({ prefix: "@", start: 0, end: 1, query: "" });
  });
});

describe("command tokens", () => {
  test("a slash at a token start", () => {
    expect(invocationToken("/rev", 4, "/")).toEqual({ prefix: "/", start: 0, end: 4, query: "rev" });
    expect(invocationToken("please /rev", 11, "/")).toMatchObject({ start: 7, query: "rev" });
    expect(invocationToken("/", 1, "/")).toMatchObject({ query: "" });
  });
  test("paths, amounts and code are not invocations", () => {
    expect(invocationToken("/usr/bin", 4, "/")).toBeUndefined();
    expect(invocationToken("/usr/bin", 8, "/")).toBeUndefined();
    expect(invocationToken("a/b", 3, "/")).toBeUndefined();
    expect(invocationToken("$5", 2, "$")).toBeUndefined();
    expect(invocationToken("`/rev", 5, "/")).toBeUndefined();
    expect(invocationToken("/re view", 8, "/")).toBeUndefined();
  });
  test("completionToken prefers a mention, then a command, then a skill", () => {
    expect(completionToken("@a", 2)?.prefix).toBe("@");
    expect(completionToken("/a", 2)?.prefix).toBe("/");
    expect(completionToken("$deploy", 7)?.prefix).toBe("$");
    expect(completionToken("plain", 5)).toBeUndefined();
  });
});

describe("completions", () => {
  test("a space follows unless one is there, and the caret lands after it", () => {
    expect(applyCompletion("Fix @src", { start: 4, end: 8 }, "@src/lib.rs")).toEqual({ text: "Fix @src/lib.rs ", cursor: 16 });
    expect(applyCompletion("Fix @src now", { start: 4, end: 8 }, "@src/lib.rs")).toEqual({ text: "Fix @src/lib.rs now", cursor: 16 });
    expect(applyCompletion("(@src)", { start: 1, end: 5 }, "@src/lib.rs")).toEqual({ text: "(@src/lib.rs)", cursor: 12 });
    expect(applyCompletion("@src\nnext", { start: 0, end: 4 }, "@src/")).toEqual({ text: "@src/\nnext", cursor: 5 });
  });
  test("mention text and safety", () => {
    expect(mentionText("src/lib.rs", false)).toBe("@src/lib.rs");
    expect(mentionText("src", true)).toBe("@src/");
    expect(mentionPathIsSafe("src/lib.rs")).toBe(true);
    expect(mentionPathIsSafe("/etc/passwd")).toBe(false);
    expect(mentionPathIsSafe("src/../x")).toBe(false);
    expect(mentionPathIsSafe("")).toBe(false);
  });
  test("filterRank: prefix, word start, anywhere, letters in order", () => {
    const names = ["review", "pr-review", "preview", "rv-extra", "status"];
    expect(filterRank("rev", names, (n) => n)).toEqual(["review", "pr-review", "preview"]);
    expect(filterRank("rw", names, (n) => n)).toEqual(["review", "pr-review", "preview"]);
    expect(filterRank("", names, (n) => n)).toEqual(names);
    expect(filterRank("zzz", names, (n) => n)).toEqual([]);
  });
  test("commands first, then enabled skills", () => {
    const rows = invocationRows(
      [{ name: "review", description: "Review the diff", inputHint: "scope" }, { name: "review" }],
      [
        { name: "deploy", path: "/s/deploy/SKILL.md", description: "Ship it", enabled: true },
        { name: "off", path: "/s/off/SKILL.md", enabled: false },
      ],
    );
    expect(rows.map((r) => r.label)).toEqual(["/review", "$deploy"]);
    expect(rows[0]?.description).toBe("Review the diff · <scope>");
  });
});

describe("references", () => {
  const file: DraftReference = { kind: "file", token: "@src/my file.rs", path: "src/my file.rs", isDir: false };
  const dir: DraftReference = { kind: "file", token: "@src/", path: "src", isDir: true };
  const command: DraftReference = { kind: "command", token: "/review", name: "review" };

  test("the desktop's canonical links", () => {
    expect(fileLink("src/lib.rs", false)).toBe("[lib.rs](halterio-file:src/lib.rs)");
    expect(fileLink("src/my file.rs", false)).toBe("[my file.rs](halterio-file:src/my%20file.rs)");
    expect(fileLink("src", true)).toBe("[src](halterio-file:src/)");
    expect(fileLink("a/[x].rs", false)).toBe("[\\[x\\].rs](halterio-file:a/%5Bx%5D.rs)");
    const hex = [...new TextEncoder().encode('{"kind":"command","name":"review"}')].map((b) => b.toString(16).padStart(2, "0")).join("");
    expect(invocationLink(command)).toBe(`[/review](halterio-invoke:${hex})`);
  });
  test("accepted completions become links; typed text is left alone", () => {
    const refs: DraftReference[] = [{ kind: "file", token: "@src/lib.rs", path: "src/lib.rs", isDir: false }, dir, command];
    expect(encodeReferences("/review @src/lib.rs and @src/, not a@src/lib.rs or @src/lib.rsx", refs, true)).toBe(
      `${invocationLink(command)} [lib.rs](halterio-file:src/lib.rs) and [src](halterio-file:src/), not a@src/lib.rs or @src/lib.rsx`,
    );
    expect(encodeReferences("`@src/lib.rs`", refs, true)).toBe("`@src/lib.rs`");
    expect(encodeReferences("no refs", [], true)).toBe("no refs");
  });
  test("a host that cannot decode references gets the plain text", () => {
    expect(encodeReferences("/review @src/my file.rs", [file, command], false)).toBe("/review @src/my file.rs");
    const skill: DraftReference = { kind: "skill", token: "$deploy", name: "deploy", path: "/s/deploy/SKILL.md" };
    expect(encodeReferences("$deploy", [skill], false)).toBe("[$deploy](/s/deploy/SKILL.md)");
    expect(encodeReferences("$deploy", [{ ...skill, path: "harness-skill:deploy" }], false)).toBe("deploy");
  });
});

describe("drafts", () => {
  const memory = (): DraftStorage & { data: Map<string, string> } => {
    const data = new Map<string, string>();
    return { data, getItem: (k) => data.get(k) ?? null, setItem: (k, v) => void data.set(k, v), removeItem: (k) => void data.delete(k) };
  };
  test("round trip per session; an empty draft is removed", () => {
    const s = memory();
    saveDraft(s, "a", { text: "hello @src/lib.rs", refs: [{ kind: "file", token: "@src/lib.rs", path: "src/lib.rs", isDir: false }, { kind: "command", token: "/gone", name: "gone" }] });
    saveDraft(s, "b", { text: "other", refs: [] });
    expect(loadDraft(s, "a")).toEqual({ text: "hello @src/lib.rs", refs: [{ kind: "file", token: "@src/lib.rs", path: "src/lib.rs", isDir: false }] });
    expect(loadDraft(s, "b").text).toBe("other");
    saveDraft(s, "a", { text: "", refs: [] });
    expect(s.data.has("halterio.draft.a")).toBe(false);
    expect(loadDraft(s, "a")).toEqual({ text: "", refs: [] });
  });
  test("a broken or throwing store never throws", () => {
    const s = memory();
    s.data.set("halterio.draft.x", "{not json");
    s.data.set("halterio.draft.y", JSON.stringify({ text: 4 }));
    s.data.set("halterio.draft.z", JSON.stringify({ text: "ok", refs: [{ kind: "file" }, 3] }));
    expect(loadDraft(s, "x").text).toBe("");
    expect(loadDraft(s, "y").text).toBe("");
    expect(loadDraft(s, "z")).toEqual({ text: "ok", refs: [] });
    const broken: DraftStorage = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("full");
      },
      removeItem: () => {
        throw new Error("blocked");
      },
    };
    expect(loadDraft(broken, "a").text).toBe("");
    expect(() => saveDraft(broken, "a", { text: "x", refs: [] })).not.toThrow();
    expect(() => saveDraft(undefined, "a", { text: "x", refs: [] })).not.toThrow();
    expect(loadDraft(undefined, "a").text).toBe("");
  });
});

describe("attachments", () => {
  test("any type of file goes, up to the engine's 32 MiB", () => {
    expect(attachmentProblem({ size: 10, name: "a.png" })).toBeUndefined();
    expect(attachmentProblem({ size: 10, name: "a.HEIC" })).toBeUndefined();
    expect(attachmentProblem({ size: 10, name: "notes.pdf" })).toBeUndefined();
    expect(attachmentProblem({ size: 10, name: "build.log" })).toBeUndefined();
    expect(attachmentProblem({ size: MAX_ATTACHMENT_BYTES - 2, name: "fits.zip" })).toBeUndefined();
    // The engine rounds up to whole base64 groups: two bytes under the cap is refused there.
    expect(attachmentProblem({ size: MAX_ATTACHMENT_BYTES - 1, name: "big.zip" })).toBe("Couldn’t attach big.zip because it’s larger than 32 MB.");
    expect(attachmentProblem({ size: MAX_ATTACHMENT_BYTES + 1, name: "big.png" })).toBe("Couldn’t attach big.png because it’s larger than 32 MB.");
    expect(attachmentProblem({ size: 0, name: "a.txt" })).toBe("Couldn’t attach a.txt because it’s empty.");
    expect(attachmentProblem({ size: 0 })).toBe("Couldn’t attach that file because it’s empty.");
  });
  test("images tell themselves apart by type or name", () => {
    expect(isImageFile({ type: "image/png", name: "x" })).toBe(true);
    expect(isImageFile({ type: "", name: "a.HEIC" })).toBe(true);
    expect(isImageFile({ type: "application/pdf", name: "a.pdf" })).toBe(false);
    expect(isImageFile({ type: "", name: "Makefile" })).toBe(false);
  });
  test("a pasted image gets a name with an extension", () => {
    expect(attachmentName({ type: "image/png", name: "" }, 0)).toBe("pasted-image.png");
    expect(attachmentName({ type: "image/jpeg" }, 1)).toBe("pasted-image-2.jpg");
    expect(attachmentName({ type: "image/png", name: "shot.png" }, 0)).toBe("shot.png");
    expect(attachmentName({ type: "image/webp", name: "shot" }, 0)).toBe("shot.webp");
  });
  test("any other file keeps its name; a nameless one is pasted-file", () => {
    expect(attachmentName({ type: "application/pdf", name: "spec.pdf" }, 0)).toBe("spec.pdf");
    expect(attachmentName({ type: "", name: "Makefile" }, 0)).toBe("Makefile");
    expect(attachmentName({ type: "text/plain;charset=utf-8", name: "" }, 0)).toBe("pasted-file.txt");
    expect(attachmentName({ type: "application/json" }, 2)).toBe("pasted-file-3.json");
    expect(attachmentName({ type: "application/x-unknown" }, 0)).toBe("pasted-file");
  });
  test("a message carries at most twelve", () => {
    expect(MAX_ATTACHMENTS).toBe(12);
  });
});

describe("the action button", () => {
  const idle = { busy: false, stopping: false, canQueue: true };
  const busy = { busy: true, stopping: false, canQueue: true };
  test("Send when idle", () => {
    expect(actionButton(idle, { hasContent: true, submitting: false })).toMatchObject({ mode: "send", disabled: false, tooltip: "Send message" });
    expect(actionButton(idle, { hasContent: false, submitting: false })).toMatchObject({ mode: "send", disabled: true });
    expect(actionButton(idle, { hasContent: true, submitting: true })).toMatchObject({ disabled: true });
  });
  test("Stop while working with an empty draft; Queue with text", () => {
    expect(actionButton(busy, { hasContent: false, submitting: false })).toMatchObject({ mode: "stop", disabled: false, tooltip: "Stop" });
    expect(actionButton({ ...busy, stopping: true }, { hasContent: false, submitting: false })).toMatchObject({ mode: "stop", disabled: true, busy: true, tooltip: "Stopping…" });
    expect(actionButton(busy, { hasContent: true, submitting: false })).toMatchObject({ mode: "queue", disabled: false, tooltip: "Queue message" });
  });
  test("blocked sends say why and keep the button off", () => {
    const why = "None of your computers is online. Messages can be sent when one is.";
    expect(actionButton({ ...idle, sendBlocked: why }, { hasContent: true, submitting: false })).toMatchObject({ mode: "send", disabled: true, tooltip: why, reason: why });
    const update = "Update Halterio on the session’s computer to queue messages during a response.";
    expect(actionButton({ ...busy, canQueue: false, queueBlocked: update }, { hasContent: true, submitting: false })).toMatchObject({ mode: "queue", disabled: true, reason: update });
    expect(actionButton(idle, { hasContent: true, submitting: false, blocked: "Mara’s MacBook is offline." })).toMatchObject({ disabled: true, reason: "Mara’s MacBook is offline." });
  });
});

describe("picker", () => {
  test("picking a model keeps the effort the new ladder has and drops foreign options", () => {
    const config = { harness: "claude-code" as const, model: "a", reasoning: "max" as const, modelOptions: { context: "1m", tier: "fast" }, sandbox: "workspace-write" as const };
    const model = { id: "b", label: "B", reasoningLevels: ["low" as const, "medium" as const, "high" as const], options: [{ id: "context", label: "Context window", defaultChoice: "200k", choices: [{ id: "200k", label: "200k" }, { id: "1m", label: "1M" }] }] };
    expect(withModel(config, "claude-code", model)).toEqual({ ...config, model: "b", reasoning: "high", modelOptions: { context: "1m" } });
    expect(withModel(config, "codex", model)).toMatchObject({ harness: "codex", model: "b", modelOptions: {} });
  });
});

describe("model picker panel", () => {
  const agent = (id: HarnessId, extra: Partial<HarnessDescriptor> = {}): HarnessDescriptor => ({ id, name: id, supportsSteering: true, steeringMode: "step-boundary", reasoningLevels: [], ...extra });
  const m = (id: string, extra: Partial<Model> = {}): Model => ({ id, label: id.toUpperCase(), reasoningLevels: [], options: [], ...extra });
  const config: ChatConfig = { harness: "claude-code", model: "a", reasoning: null, modelOptions: {}, sandbox: "workspace-write" };

  test("the rail offers enabled, installed agents and always the config's own", () => {
    const agents = [agent("claude-code", { installed: false }), agent("codex"), agent("grok", { enabled: false }), agent("mock")];
    expect(railAgents(agents, "codex").map((a) => a.id)).toEqual(["codex"]);
    expect(railAgents(agents, "mock").map((a) => a.id)).toEqual(["codex", "mock"]);
    expect(railAgents(agents, "claude-code").map((a) => a.id)).toEqual(["claude-code", "codex"]);
  });

  test("switching agents drops the other agent's model and settings", () => {
    expect(withHarness(config, "claude-code")).toBe(config);
    expect(withHarness({ ...config, reasoning: "high", modelOptions: { x: "y" } }, "codex")).toEqual({ ...config, harness: "codex", model: null, reasoning: null, modelOptions: {} });
  });

  test("favorites toggle, persist and survive bad storage", () => {
    const store = new Map<string, string>();
    const storage = { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => void store.set(k, v) };
    let favs = toggleFavorite([], "codex", "b");
    expect(isFavorite(favs, "codex", "b")).toBe(true);
    saveFavorites(storage, favs);
    expect(loadFavorites(storage)).toEqual([{ harness: "codex", model: "b" }]);
    favs = toggleFavorite(favs, "codex", "b");
    expect(favs).toEqual([]);
    store.set("halterio.model.favorites", "{nope");
    expect(loadFavorites(storage)).toEqual([]);
    store.set("halterio.model.favorites", JSON.stringify([{ harness: 1 }, { harness: "codex", model: "c" }]));
    expect(loadFavorites(storage)).toEqual([{ harness: "codex", model: "c" }]);
  });

  test("rows: an agent's tab lists stars first, the favorites tab only stars, a query stays in the tab", () => {
    const agents = [agent("claude-code"), agent("codex")];
    const lists: Record<string, Model[]> = { "claude-code": [m("a"), m("b"), m("c")], codex: [m("d"), m("bb")] };
    const favs = [{ harness: "claude-code" as const, model: "c" }, { harness: "codex" as const, model: "d" }];
    const ids = (rows: { harness: string; model: { id: string } }[]) => rows.map((r) => `${r.harness}:${r.model.id}`);
    expect(ids(modelRows("", "claude-code", agents, (h) => lists[h], favs))).toEqual(["claude-code:c", "claude-code:a", "claude-code:b"]);
    expect(ids(modelRows("", "favorites", agents, (h) => lists[h], favs))).toEqual(["claude-code:c", "codex:d"]);
    expect(ids(modelRows("b", "codex", agents, (h) => lists[h], favs))).toEqual(["codex:bb"]);
    expect(ids(modelRows("zzz", "favorites", agents, (h) => lists[h], favs))).toEqual([]);
  });

  test("repeated labels are ambiguous", () => {
    const rows = [{ harness: "opencode" as const, model: m("x", { label: "GLM" }) }, { harness: "opencode" as const, model: m("y", { label: "GLM" }) }, { harness: "opencode" as const, model: m("z") }];
    expect([...ambiguousLabels(rows)]).toEqual(["GLM"]);
  });

  test("⌘N on macOS, Ctrl+N elsewhere", () => {
    expect(jumpIndex({ key: "1", metaKey: true }, true)).toBe(0);
    expect(jumpIndex({ key: "9", ctrlKey: true }, false)).toBe(8);
    expect(jumpIndex({ key: "1", ctrlKey: true }, true)).toBeUndefined();
    expect(jumpIndex({ key: "0", metaKey: true }, true)).toBeUndefined();
    expect(jumpIndex({ key: "2", metaKey: true, shiftKey: true }, true)).toBeUndefined();
  });

  test("fast mode in each of its shapes", () => {
    const opt = (id: string, choices: string[], defaultChoice: string) => ({ id, label: id, defaultChoice, choices: choices.map((c) => ({ id: c, label: c })) });
    expect(fastModeValues(opt("fastMode", ["off", "on"], "off"))).toEqual({ on: "on", off: "off" });
    expect(fastModeValues(opt("fast", ["false", "true"], "false"))).toEqual({ on: "true", off: "false" });
    expect(fastModeValues(opt("tier", ["standard", "fast"], "fast"))).toEqual({ on: "fast", off: "standard" });
    expect(fastModeValues(opt("context", ["200k", "1m"], "200k"))).toBeUndefined();
    const model = m("a", { options: [opt("tier", ["standard", "fast"], "standard"), opt("context", ["200k", "1m"], "200k")] });
    expect(fastMode(model, { tier: "fast" })).toEqual({ optionId: "tier", on: "fast", off: "standard", fast: true });
    expect(fastMode(model, {})?.fast).toBe(false);
    expect(settingOptions(model, false).map((o) => o.id)).toEqual(["context"]);
  });

  test("on/off options are switches; ultracode saved as a level opens as X-High with the switch on", () => {
    const opt = (id: string, choices: string[], defaultChoice: string) => ({ id, label: id, defaultChoice, choices: choices.map((c) => ({ id: c, label: c })) });
    expect(switchValues(opt("ultracode", ["off", "on"], "off"))).toEqual({ on: "on", off: "off" });
    expect(switchValues(opt("thinking", ["true", "false"], "false"))).toEqual({ on: "true", off: "false" });
    expect(switchValues(opt("contextWindow", ["200k", "1m"], "200k"))).toBeUndefined();
    const claude = m("claude-opus-5-5", { reasoningLevels: ["low", "medium", "high", "xhigh", "max", "ultrathink"], options: [opt("ultracode", ["off", "on"], "off")] });
    const withContext = m("b", { options: [opt("contextWindow", ["200k", "1m"], "200k"), opt("ultracode", ["off", "on"], "off"), opt("fastMode", ["off", "on"], "off")] });
    expect(settingOptions(withContext, false).map((o) => o.id)).toEqual(["contextWindow"]);
    expect(switchOptions(withContext).map((o) => o.id)).toEqual(["ultracode"]);
    const legacy: ChatConfig = { ...config, reasoning: "ultracode", modelOptions: {} };
    expect(upgradeUltracode(legacy, claude)).toEqual({ ...legacy, reasoning: "xhigh", modelOptions: { ultracode: "on" } });
    // A model without the switch: what it ran as, nothing more.
    expect(upgradeUltracode(legacy, m("gpt"))).toEqual({ ...legacy, reasoning: "xhigh" });
    // An explicit choice stays, and other levels pass through untouched.
    expect(upgradeUltracode({ ...legacy, modelOptions: { ultracode: "off" } }, claude).modelOptions).toEqual({ ultracode: "off" });
    const high: ChatConfig = { ...config, reasoning: "high" };
    expect(upgradeUltracode(high, claude)).toBe(high);
  });

  test("Codex's persistent effort is the last level, not a switch", () => {
    const persistent = { id: "persistent", label: "Persistent", defaultChoice: "off", choices: [{ id: "off", label: "Off" }, { id: "on", label: "On" }] };
    const astra = m("gpt-6.3-astra", { reasoningLevels: ["high", "ultra"], options: [persistent] });
    expect(switchOptions(astra)).toEqual([]);
    expect(settingOptions(astra, false)).toEqual([]);
    const picked = (c: ChatConfig) => effortLevels(astra, [], c).filter((l) => l.selected).map((l) => l.label);
    const pick = (c: ChatConfig, label: string) => effortLevels(astra, [], c).find((l) => l.label === label)!.pick(c);
    const high: ChatConfig = { ...config, reasoning: "high", modelOptions: {} };
    expect(effortLevels(astra, [], high).map((l) => l.label)).toEqual(["High", "Ultra", "Persistent"]);
    expect(picked(high)).toEqual(["High"]);
    const on = pick(high, "Persistent");
    expect(on).toMatchObject({ reasoning: "high", modelOptions: { persistent: "on" } });
    expect(picked(on)).toEqual(["Persistent"]);
    // Any level turns it off, the one kept underneath too.
    expect(pick(on, "High")).toMatchObject({ reasoning: "high", modelOptions: { persistent: "off" } });
    expect(picked(pick(on, "Ultra"))).toEqual(["Ultra"]);
    // A model without it never shows it.
    expect(effortLevels(m("b", { reasoningLevels: ["high"] }), [], on).map((l) => [l.label, l.selected])).toEqual([["High", true]]);
  });

  test("effort: the model's ladder, else the agent's, else an effort option", () => {
    const levels = effortLevels(m("a", { reasoningLevels: ["low", "medium", "high", "max"] }), [], { ...config, reasoning: "max" });
    expect(levels.map((l) => [l.label, l.selected, l.isDefault])).toEqual([
      ["Low", false, false],
      ["Medium", false, false],
      ["High", false, true],
      ["Max", true, false],
    ]);
    expect(levels[0]?.pick(config)).toMatchObject({ model: "a", reasoning: "low" });
    expect(effortLevels(m("a"), ["low", "medium"], config).map((l) => l.label)).toEqual(["Low", "Medium"]);
    expect(effortLevels(undefined, ["low"], config)).toEqual([]);
    const effortOption = { id: "effort", label: "Effort", defaultChoice: "m", choices: [{ id: "l", label: "Light" }, { id: "m", label: "Moderate" }] };
    const viaOption = effortLevels(m("a", { options: [effortOption] }), [], config);
    expect(viaOption.map((l) => [l.label, l.selected, l.isDefault])).toEqual([
      ["Light", false, false],
      ["Moderate", true, true],
    ]);
    expect(viaOption[0]?.pick(config).modelOptions).toEqual({ effort: "l" });
    expect(settingOptions(m("a", { options: [effortOption] }), true)).toEqual([]);
  });
});

describe("context ring", () => {
  test("amber at 75%, red at 90%", () => {
    expect(contextRing(100, 1000)).toMatchObject({ percent: 10, tone: "normal" });
    expect(contextRing(749, 1000)?.tone).toBe("normal");
    expect(contextRing(750, 1000)?.tone).toBe("warning");
    expect(contextRing(900, 1000)?.tone).toBe("danger");
    expect(contextRing(2000, 1000)).toMatchObject({ percent: 100, fraction: 1 });
    expect(contextRing(null, 1000)).toBeUndefined();
    expect(contextRing(10, null)).toBeUndefined();
  });
  test("compact counts", () => {
    expect(compactCount(950)).toBe("950");
    expect(compactCount(1500)).toBe("1.5k");
    expect(compactCount(184_200)).toBe("184k");
    expect(compactCount(1_000_000)).toBe("1M");
  });
});

describe("todo tray", () => {
  const item = (text: string, state: "d" | "p" | "i"): TodoItem => ({ text, done: state === "d", ...(state === "i" ? { status: "inProgress" as const } : {}) });
  const list = (states: string): TodoItem[] => [...states].map((s, i) => item(`t${i}`, s as "d" | "p" | "i"));
  const shape = (states: string, open?: { earlier: boolean; later: boolean }) =>
    todoRows(list(states), open).map((r) => (r.kind === "item" ? r.index : `${r.kind}:${r.count}`));

  test("summary", () => {
    expect(todoSummary(list("ddipp"))).toMatchObject({ done: 2, total: 5, current: 2, label: "Todo · 2/5", allDone: false });
    expect(todoSummary(list("ddppp")).current).toBe(2);
    expect(todoSummary(list("ddd"))).toMatchObject({ allDone: true, current: undefined, label: "Todo · 3/3" });
  });
  test("six or fewer show whole", () => {
    expect(shape("ddippp")).toEqual([0, 1, 2, 3, 4, 5]);
  });
  test("longer lists window three around the current item", () => {
    expect(shape("dddippppp")).toEqual(["earlier:2", 2, 3, 4, "later:4"]);
    expect(shape("ippppppp")).toEqual([0, 1, 2, "later:5"]);
    expect(shape("dddddddi")).toEqual(["earlier:5", 5, 6, 7]);
    expect(shape("dddddddd")).toEqual(["earlier:5", 5, 6, 7]);
  });
  test("the fold rows reveal hidden items in place", () => {
    expect(shape("dddippppp", { earlier: true, later: false })).toEqual(["earlier:2", 0, 1, 2, 3, 4, "later:4"]);
    expect(shape("dddippppp", { earlier: false, later: true })).toEqual(["earlier:2", 2, 3, 4, 5, 6, 7, 8, "later:4"]);
  });
  test("latestTodo walks back to the newest list and treats an empty one as none", () => {
    const entry = (id: string, items: TodoItem[] | undefined): SessionMessageEntry => ({
      id,
      role: "assistant",
      createdAt: 0,
      deviceId: "d",
      parts: items ? [{ kind: "tool", id: `${id}-t`, call: { kind: "todo", items }, isError: false, resolved: true }] : [{ kind: "text", id: `${id}-x`, text: "hi" }],
    });
    expect(latestTodo([entry("a", list("pp")), entry("b", undefined), entry("c", list("dp")), entry("d", undefined)])).toEqual(list("dp"));
    expect(latestTodo([entry("a", list("pp")), entry("b", [])])).toBeUndefined();
    expect(latestTodo([])).toBeUndefined();
  });
});

describe("queue", () => {
  test("moveItem", () => {
    expect(moveItem(["a", "b", "c"], 0, 2)).toEqual(["b", "c", "a"]);
    expect(moveItem(["a", "b", "c"], 2, 0)).toEqual(["c", "a", "b"]);
    expect(moveItem(["a", "b", "c"], 1, 9)).toEqual(["a", "c", "b"]);
    const same = ["a", "b"];
    expect(moveItem(same, 1, 1)).toBe(same);
  });
  test("dropIndex", () => {
    const tops = [0, 36, 72];
    expect(dropIndex(5, tops, 32)).toBe(0);
    expect(dropIndex(40, tops, 32)).toBe(1);
    expect(dropIndex(60, tops, 32)).toBe(2);
    expect(dropIndex(500, tops, 32)).toBe(2);
  });
  test("the primary action of a queued row", () => {
    expect(queuePrimary({ hasAttachments: false, canSteer: true, gated: false })?.label).toBe("Steer");
    expect(queuePrimary({ hasAttachments: false, canSteer: false, gated: false })?.label).toBe("Send next");
    expect(queuePrimary({ hasAttachments: true, canSteer: true, gated: false })?.label).toBe("Send now");
    expect(queuePrimary({ hasAttachments: false, canSteer: true, gated: true })).toBeUndefined();
  });
});

describe("limit strip", () => {
  const now = new Date(2026, 10, 2, 13, 0).getTime();
  test("copy follows the desktop", () => {
    expect(limitCopy({ state: "waiting", resetsAt: new Date(2026, 10, 2, 14, 5).getTime() }, now)).toEqual({ headline: "Usage limit reached", detail: "Resumes at 2:05 PM", dismiss: "Cancel" });
    expect(limitCopy({ state: "waiting", resetsAt: new Date(2026, 10, 5, 14, 5).getTime() }, now).detail).toBe("Resumes Thu at 2:05 PM");
    expect(limitCopy({ state: "waiting", resetsAt: now - 1000 }, now).detail).toBe("Resuming…");
    expect(limitCopy({ state: "waiting" }, now)).toMatchObject({ detail: "This provider gave no reset time", dismiss: "Dismiss" });
    expect(limitCopy({ state: "gaveUp" }, now).headline).toBe("Still limited");
    expect(limitCopy({ state: "failed" }, now).headline).toBe("Couldn’t resume");
    expect(limitCopy({ state: "someday" }, now).headline).toBe("Usage limit reached");
  });
});

describe("questions", () => {
  const q = (id: string, over: Partial<UserInputQuestion> = {}): UserInputQuestion => ({ id, header: id, question: `${id}?`, options: ["A", "B", "C"], multiSelect: false, multiline: false, ...over });
  const questions = [q("one"), q("two", { multiSelect: true }), q("three", { optionDetails: [{ description: "a" }, { preview: "code" }, {}] })];

  test("single-select replaces and advances; multi-select toggles and stays", () => {
    let w = newWizard(questions);
    const first = wizardSelect(w, questions, 1);
    expect(first.advance).toBe(true);
    expect(first.state.picked[0]).toEqual([1]);
    expect(wizardSelect(first.state, questions, 2).state.picked[0]).toEqual([2]);
    w = { ...first.state, page: 1 };
    const a = wizardSelect(w, questions, 0);
    const b = wizardSelect(a.state, questions, 2);
    expect(a.advance || b.advance).toBe(false);
    expect(b.state.picked[1]).toEqual([0, 2]);
    expect(wizardSelect(b.state, questions, 0).state.picked[1]).toEqual([2]);
    expect(wizardSelect(w, questions, 9).state).toBe(w);
  });
  test("a page with previews waits for Next, and shows the latest pick's preview", () => {
    const w = { ...newWizard(questions), page: 2 };
    expect(previewOption(w, questions[2] as UserInputQuestion)).toBe(1);
    const picked = wizardSelect(w, questions, 0);
    expect(picked.advance).toBe(false);
    expect(previewOption(picked.state, questions[2] as UserInputQuestion)).toBe(1);
    expect(previewOption(newWizard(questions), questions[0] as UserInputQuestion)).toBeUndefined();
  });
  test("the last page never auto-advances", () => {
    const one = [q("only")];
    expect(wizardSelect(newWizard(one), one, 0).advance).toBe(false);
  });
  test("a pick waits for confirmation when text would be sent instead", () => {
    const w = { ...newWizard(questions), typed: ["  custom  ", "", ""] };
    const picked = wizardSelect(w, questions, 1);
    expect(picked.advance).toBe(false);
    expect(wizardAnswers(picked.state, questions)[0]?.labels).toEqual(["custom"]);
    const cleared = { ...picked.state, typed: ["  ", "", ""] };
    expect(wizardAnswers(cleared, questions)[0]?.labels).toEqual(["B"]);
    expect(wizardSelect(cleared, questions, 0).advance).toBe(true);
  });
  test("an empty editor is a document, while an empty override leaves the picks intact", () => {
    const qs = [q("with choices", { multiline: true }), q("editor", { multiline: true, options: [] })];
    const w = newWizard(qs);
    expect(pageAnswered(w, qs, 0)).toBe(false);
    expect(pageAnswered(w, qs, 1)).toBe(true);
    const picked = wizardSelect(w, qs, 2).state;
    expect(wizardAnswers(picked, qs)).toEqual([
      { questionId: "with choices", labels: ["C"] },
      { questionId: "editor", labels: [""] },
    ]);
    const typed = { ...picked, typed: [" \n", ""] };
    expect(wizardSelect(typed, qs, 1).advance).toBe(false);
    expect(wizardAnswers(typed, qs)[0]?.labels).toEqual([" \n"]);
  });
  test("a typed answer wins over picks; multiline answers are kept as typed", () => {
    const qs = [q("one"), q("two", { multiSelect: true }), q("notes", { options: [], multiline: true })];
    const w = { page: 0, picked: [[1], [0, 2], []], typed: ["  ", " my own ", " line 1\nline 2 "] };
    expect(wizardAnswers(w, qs)).toEqual([
      { questionId: "one", labels: ["B"] },
      { questionId: "two", labels: ["my own"] },
      { questionId: "notes", labels: [" line 1\nline 2 "] },
    ]);
    expect(pageAnswered(w, qs, 0)).toBe(true);
    expect(pageAnswered({ ...w, picked: [[], [], []] }, qs, 0)).toBe(false);
  });
  test("prefill seeds the typed answer", () => {
    expect(newWizard([q("x", { prefill: "main" })]).typed).toEqual(["main"]);
  });
  test("1–9 pick an option", () => {
    expect(optionForKey({ key: "1" }, 3)).toBe(0);
    expect(optionForKey({ key: "3" }, 3)).toBe(2);
    expect(optionForKey({ key: "4" }, 3)).toBeUndefined();
    expect(optionForKey({ key: "1", metaKey: true }, 3)).toBeUndefined();
    expect(optionForKey({ key: "a" }, 3)).toBeUndefined();
  });
});

describe("placeholder", () => {
  test("a new session asks for a task", () => {
    expect(NEW_SESSION_PLACEHOLDER).toBe("Describe a task for your agent…");
  });
  test("a bug's session names the bug (H19)", () => {
    expect(replyPlaceholder("claude-code", "Checkout")).toBe("Message Checkout…");
    expect(replyPlaceholder(undefined, " Docs keeper ")).toBe("Message Docs keeper…");
    expect(replyPlaceholder("claude-code", " ")).toBe("Reply to Claude Code…");
  });
  test("a session names its agent, or says “your agent”", () => {
    expect(replyPlaceholder("claude-code")).toBe("Reply to Claude Code…");
    expect(replyPlaceholder("codex")).toBe("Reply to Codex…");
    expect(replyPlaceholder(undefined)).toBe("Reply to your agent…");
    expect(replyPlaceholder(null)).toBe("Reply to your agent…");
    expect(replyPlaceholder("")).toBe("Reply to your agent…");
    expect(replyPlaceholder("some-new-agent")).toBe("Reply to your agent…");
  });
});

describe("access modes", () => {
  const claude = { enforcesSandbox: true } as Pick<HarnessDescriptor, "enforcesSandbox">;
  const cursor = { enforcesSandbox: false } as Pick<HarnessDescriptor, "enforcesSandbox">;

  test("Read only is offered only where the agent holds it", () => {
    expect(accessModes(claude).map((m) => m.id)).toEqual(["read-only", "accept-edits", "full"]);
    expect(accessModes(cursor).map((m) => m.id)).toEqual(["accept-edits", "full"]);
    // An engine predating the field held it nowhere.
    expect(accessModes(undefined).map((m) => m.id)).toEqual(["accept-edits", "full"]);
  });

  test("a config already on Read only keeps it listed, so the picker never widens access itself", () => {
    const current = accessMode({ sandbox: "read-only", autoApprove: false });
    expect(accessModes(cursor, current).map((m) => m.id)).toContain("read-only");
  });

  test("Ask before edits is gone; its wire value reads as Accept edits", () => {
    expect(accessMode({ sandbox: "workspace-write", autoApprove: false }).id).toBe("accept-edits");
    expect(accessMode({ sandbox: "workspace-write", autoApprove: true }).id).toBe("accept-edits");
    expect(accessMode({ sandbox: "danger-full-access", autoApprove: true }).id).toBe("full");
    expect(accessModes(claude).some((m) => m.label === "Ask before edits")).toBe(false);
  });
});
