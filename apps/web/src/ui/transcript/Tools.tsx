// Tool calls: a group that folds to one summary line, its rows on a tree rail, and the
// card a row opens into (invocation, output, diff, todo list). specs/theme-assets.md §3.5.

import { memo, useId, useMemo, useState, type ReactNode } from "react";
import type { ToolGroupBlock } from "../../lib/model/transcript";
import type { SessionMessageEntry, TodoItem, ToolDiff, ToolPart } from "../../lib/model/types";
import { matchSessionRuns, sandboxRunInput } from "../../lib/model/cloud-sandbox";
import { SandboxCard } from "./SandboxCard";
import { cloudSetupStep, toolChipContent, toolIconName } from "../../lib/model/view";
import { Icon, Spinner, isIconName } from "../primitives";
import { lineDiff, lineMarks, markedPieces, type DiffLine } from "./diff";
import type { Ranges } from "../../lib/word-diff";
import { Markdown } from "./markdown/Markdown";
import { safeHref } from "./markdown/parse";
import { capLines, formatBytes } from "./rows";
import { useTr } from "./shared";
import { useWorkspace } from "../../app/hooks";
import { openFile } from "../surfaces/open";
import { linkPath } from "../surfaces/files/paths";

/** Lines of output shown before "Show full output", and of a diff before "Show full diff" (transcript.rs:809-821). */
const OUTPUT_LINES = 24;
const DIFF_LINES = 600;

export const ToolGroup = memo(function ToolGroup({ group, autoOpen, live, entry }: { group: ToolGroupBlock; autoOpen: boolean; live: boolean; entry?: Pick<SessionMessageEntry, "createdAt" | "parts"> }) {
  // Until the reader chooses, a group is open only while it is the running tail.
  const [choice, setChoice] = useState<boolean | null>(null);
  const open = choice ?? autoOpen;
  const running = group.running && live;
  const listId = useId();
  // `sandbox_run` calls take their outcome from the session's sandbox record (cloud-sandbox.ts §10.6),
  // each from the runs of the sandbox it names.
  const { chatId } = useTr();
  const hasSandboxRun = group.tools.some((t) => sandboxRunInput(t.call) !== undefined);
  const record = useWorkspace((ws) => (hasSandboxRun ? ws.byId.get(chatId)?.sandbox : undefined));
  const matches = useMemo(() => (hasSandboxRun && entry && record ? matchSessionRuns(entry, record) : undefined), [hasSandboxRun, entry, record]);
  return (
    <div className="tr-tools" data-open={open || undefined}>
      <button type="button" className="tr-fold-head" aria-expanded={open} aria-controls={open ? listId : undefined} onClick={() => setChoice(!open)}>
        <span className="tr-fold-chevron" data-nocopy="">
          <Icon name="alt-arrow-down" size={14} />
        </span>
        <span className={running ? "tr-shimmer" : undefined}>{group.summary}</span>
      </button>
      {open ? (
        <ul className="tr-tools-rows" id={listId}>
          {group.tools.map((tool) =>
            sandboxRunInput(tool.call) !== undefined ? <SandboxCard key={tool.id} tool={tool} run={matches?.get(tool.id)} hasRecord={record !== undefined} /> : <ToolRow key={tool.id} tool={tool} />,
          )}
        </ul>
      ) : null}
    </div>
  );
});

function diffTotals(tool: ToolPart, diff: ToolDiff | undefined): { additions: number; deletions: number } | undefined {
  if (tool.diffStats && tool.diffStats.length > 0) {
    return tool.diffStats.reduce((sum, s) => ({ additions: sum.additions + s.additions, deletions: sum.deletions + s.deletions }), { additions: 0, deletions: 0 });
  }
  if (!diff) return undefined;
  const d = lineDiff(diff.oldText, diff.newText);
  return { additions: d.additions, deletions: d.deletions };
}

/** The diff a call carries, or the one its own arguments describe. */
function ownDiff(tool: ToolPart): ToolDiff | undefined {
  if (tool.diff) return tool.diff;
  const call = tool.call;
  if (call.kind === "editFile" && (call.old_string !== undefined || call.new_string !== undefined)) {
    return { path: call.path, oldText: call.old_string ?? "", newText: call.new_string ?? "" };
  }
  if (call.kind === "writeFile" && call.content !== undefined) return { path: call.path, newText: call.content };
  return undefined;
}

/** Whether opening the row shows more than the row already says. */
function hasDetail(tool: ToolPart, diff: ToolDiff | undefined, shown: string): boolean {
  // A Cloud setup step is a line of progress: there is nothing behind it.
  if (cloudSetupStep(tool.call) !== undefined) return false;
  if (diff !== undefined || tool.diffRef !== undefined || tool.outputRef !== undefined) return true;
  if (tool.output !== undefined && tool.output !== "") return true;
  switch (tool.call.kind) {
    case "readFile":
    case "writeFile":
    case "editFile":
    case "applyPatch":
    case "glob":
    case "webSearch":
      // The row carries the whole call unless it is long enough to be cut.
      return shown.length > 60;
    default:
      return true;
  }
}

const ToolRow = memo(function ToolRow({ tool }: { tool: ToolPart }) {
  const [label, detail] = toolChipContent(tool.call);
  const icon = toolIconName(tool.call);
  const [open, setOpen] = useState(false);
  const diff = useMemo(() => ownDiff(tool), [tool]);
  const totals = useMemo(() => diffTotals(tool, diff), [tool, diff]);
  const expandable = hasDetail(tool, diff, detail);
  const bodyId = useId();
  const { chatId } = useTr();
  // Only the folder: a row re-renders when it changes, not on every update to the session.
  const cwd = useWorkspace((ws) => ws.byId.get(chatId)?.chat.cwd);
  const filePath = toolFilePath(tool, cwd);
  const content = (
    <>
      <Icon name={isIconName(icon) ? icon : "widget"} size={16} className="tr-tool-icon" />
      <span className="tr-tool-label">{label}</span>
      <span className="tr-tool-detail truncate">{detail}</span>
      {totals && totals.additions + totals.deletions > 0 ? (
        <span className="tr-tool-stats">
          <span className="tr-add">+{totals.additions}</span> <span className="tr-del">−{totals.deletions}</span>
        </span>
      ) : null}
      {!tool.resolved ? <Spinner size={11} label="Running" /> : tool.isError ? <span className="tr-tool-failed">Failed</span> : null}
    </>
  );
  return (
    <li className="tr-tool" data-error={tool.isError || undefined} data-open={(open && expandable) || undefined} data-file={filePath !== undefined || undefined}>
      <div className="tr-tool-card">
        {expandable ? (
          <button type="button" className="tr-tool-row" aria-expanded={open} aria-controls={open ? bodyId : undefined} onClick={() => setOpen(!open)}>
            {content}
          </button>
        ) : (
          <div className="tr-tool-row" data-static="">
            {content}
          </div>
        )}
        {filePath !== undefined ? <OpenInFiles path={filePath} chatId={chatId} cwd={cwd} /> : null}
        {open && expandable ? (
          <div className="tr-tool-body" id={bodyId}>
            <ToolDetail tool={tool} diff={diff} />
          </div>
        ) : null}
      </div>
    </li>
  );
});

/** The file a read, write or edit names, when it is one file the Files surface can open. */
function toolFilePath(tool: ToolPart, cwd: string | undefined): string | undefined {
  const call = tool.call;
  if (call.kind !== "readFile" && call.kind !== "writeFile" && call.kind !== "editFile") return undefined;
  return typeof call.path === "string" && linkPath(call.path, cwd) !== undefined ? call.path : undefined;
}

/** "Open in Files": the file in the session's Files surface (absolute paths inside the session's folder become relative). */
function OpenInFiles({ path, chatId, cwd }: { path: string; chatId: string; cwd: string | undefined }) {
  return (
    <button type="button" className="tr-tool-open" aria-label={`Open ${path} in Files`} title="Open in Files" data-nocopy="" onClick={() => openFile(path, { chatId, cwd })}>
      <Icon name="folder-tree" size={13} />
    </button>
  );
}

function pretty(value: unknown): string {
  if (value === undefined || value === null) return "";
  if (typeof value === "string") return value;
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

function ToolDetail({ tool, diff }: { tool: ToolPart; diff: ToolDiff | undefined }) {
  const call = tool.call;
  let invocation: ReactNode = null;
  switch (call.kind) {
    case "exec":
      invocation = (
        <Invocation>
          <span className="tr-inv-prompt" data-nocopy="">
            ${" "}
          </span>
          {call.command}
        </Invocation>
      );
      break;
    case "readFile":
    case "writeFile":
    case "editFile":
    case "applyPatch":
      // A diff says which file it is in the row above it; the path alone is worth a line only when the row cut it.
      invocation = call.path && !(diff !== undefined || tool.diffRef !== undefined) ? <Invocation>{call.path}</Invocation> : null;
      break;
    case "search":
      invocation = <Invocation>{call.path !== undefined ? `${call.pattern}\nin ${call.path}` : call.pattern}</Invocation>;
      break;
    case "glob":
      invocation = <Invocation>{call.pattern}</Invocation>;
      break;
    case "webFetch": {
      const href = safeHref(call.url);
      invocation = (
        <Invocation>
          {href ? (
            <a href={href} target="_blank" rel="noopener noreferrer">
              {call.url}
            </a>
          ) : (
            call.url
          )}
          {call.prompt ? `\n${call.prompt}` : null}
        </Invocation>
      );
      break;
    }
    case "webSearch":
      invocation = <Invocation>{call.query}</Invocation>;
      break;
    case "todo":
      invocation = <TodoList items={call.items} />;
      break;
    case "mcp": {
      const input = pretty(call.input);
      invocation = (
        <Invocation>
          {`${call.server} · ${call.tool}`}
          {input ? `\n${capLines(input, OUTPUT_LINES).shown}` : null}
        </Invocation>
      );
      break;
    }
    case "unknown": {
      const input = pretty(call.input);
      invocation = input ? <Invocation>{capLines(input, OUTPUT_LINES).shown}</Invocation> : <Invocation>{call.name}</Invocation>;
      break;
    }
  }
  const hasDiff = diff !== undefined || tool.diffRef !== undefined;
  const hasOutput = (tool.output !== undefined && tool.output !== "") || tool.outputRef !== undefined;
  return (
    <>
      {invocation}
      {hasDiff ? <DiffBlock tool={tool} diff={diff} /> : null}
      {hasOutput ? <OutputBlock tool={tool} /> : null}
      {!hasDiff && !hasOutput && !tool.resolved ? <div className="tr-tool-note">Running…</div> : null}
    </>
  );
}

function Invocation({ children }: { children: ReactNode }) {
  return <pre className="tr-inv">{children}</pre>;
}

function TodoList({ items }: { items: readonly TodoItem[] }) {
  if (items.length === 0) return <div className="tr-tool-note">No items</div>;
  return (
    <ul className="tr-todos">
      {items.map((item, i) => {
        const status = item.status ?? (item.done ? "completed" : "pending");
        return (
          <li key={i} data-status={status}>
            <span className="tr-todo-mark" role="img" aria-label={status === "completed" ? "Done" : status === "inProgress" ? "In progress" : "To do"}>
              {status === "completed" ? <Icon name="check" size={11} /> : null}
            </span>
            <span>{item.text}</span>
          </li>
        );
      })}
    </ul>
  );
}

type Fetch = { status: "idle" } | { status: "loading" } | { status: "error" } | { status: "ready"; text: string };

/** The lazy-load row under a capped block: 24px, 12px faint text. */
function MoreRow({ what, fetch, bytes, onClick }: { what: "output" | "diff"; fetch: Fetch; bytes?: number; onClick: () => void }) {
  const label =
    fetch.status === "loading"
      ? `Loading full ${what}…`
      : fetch.status === "error"
        ? `Couldn’t load full ${what} — click to retry`
        : bytes !== undefined
          ? `Show full ${what} (${formatBytes(bytes)})`
          : `Show full ${what}`;
  return (
    <button type="button" className="tr-more" disabled={fetch.status === "loading"} onClick={onClick} data-nocopy="">
      {label}
    </button>
  );
}

function useBlob(blobRef: string | undefined): [Fetch, () => void] {
  const { backend } = useTr();
  const [fetch, setFetch] = useState<Fetch>({ status: "idle" });
  const load = () => {
    if (blobRef === undefined || fetch.status === "loading") return;
    setFetch({ status: "loading" });
    backend.readToolBlob(blobRef).then(
      (text) => setFetch({ status: "ready", text }),
      () => setFetch({ status: "error" }),
    );
  };
  return [fetch, load];
}

function OutputBlock({ tool }: { tool: ToolPart }) {
  const [fetch, load] = useBlob(tool.outputRef);
  const [all, setAll] = useState(false);
  const text = fetch.status === "ready" ? fetch.text : (tool.output ?? "");
  const capped = useMemo(() => capLines(text, OUTPUT_LINES), [text]);
  const needsFetch = tool.outputRef !== undefined && fetch.status !== "ready";
  const more = needsFetch || (capped.hidden > 0 && !all);
  return (
    <div className="tr-output" data-error={tool.isError || undefined}>
      {text !== "" ? <pre>{all ? text : capped.shown}</pre> : null}
      {more ? (
        <MoreRow
          what="output"
          fetch={fetch}
          bytes={needsFetch ? tool.outputBytes : undefined}
          onClick={() => {
            setAll(true);
            if (needsFetch) load();
          }}
        />
      ) : null}
    </div>
  );
}

function parseDiff(json: string): ToolDiff | undefined {
  try {
    const value = JSON.parse(json) as Partial<ToolDiff> | null;
    if (value && typeof value.newText === "string") {
      return { path: typeof value.path === "string" ? value.path : "", oldText: typeof value.oldText === "string" ? value.oldText : undefined, newText: value.newText };
    }
  } catch {
    // Not a diff: treated as a failed load.
  }
  return undefined;
}

function DiffBlock({ tool, diff }: { tool: ToolPart; diff: ToolDiff | undefined }) {
  const [fetch, load] = useBlob(tool.diffRef);
  const [all, setAll] = useState(false);
  const fetched = useMemo(() => (fetch.status === "ready" ? parseDiff(fetch.text) : undefined), [fetch]);
  const shown = fetched ?? diff;
  const lines = useMemo(() => (shown ? lineDiff(shown.oldText, shown.newText).lines : []), [shown]);
  const needsFetch = tool.diffRef !== undefined && fetched === undefined;
  const state: Fetch = fetch.status === "ready" && fetched === undefined ? { status: "error" } : fetch;
  const visible = all ? lines : lines.slice(0, DIFF_LINES);
  const marks = useMemo(() => lineMarks(lines, visible.length), [lines, visible.length]);
  return (
    <div className="tr-diff">
      {visible.length > 0 ? (
        <div className="tr-diff-lines" role="table" aria-label={`Changes to ${shown?.path || "the file"}`}>
          {visible.map((line, i) => (
            <DiffRow key={i} line={line} marks={marks.get(i)} />
          ))}
        </div>
      ) : shown && !needsFetch ? (
        <div className="tr-tool-note">No changes</div>
      ) : null}
      {needsFetch || lines.length > visible.length ? (
        <MoreRow
          what="diff"
          fetch={state}
          onClick={() => {
            setAll(true);
            if (needsFetch) load();
          }}
        />
      ) : null}
    </div>
  );
}

const MARK: Record<DiffLine["kind"], string> = { add: "+", del: "−", ctx: "", gap: "" };

function DiffRow({ line, marks }: { line: DiffLine; marks?: Ranges }) {
  if (line.kind === "gap") {
    return (
      <div className="tr-diff-gap" role="row" data-nocopy="">
        <span role="cell">{line.text}</span>
      </div>
    );
  }
  return (
    <div className="tr-diff-line" data-kind={line.kind} role="row">
      <span className="tr-diff-no" role="cell" data-nocopy="">
        {line.kind === "del" ? line.oldNo : line.newNo}
      </span>
      <span className="tr-diff-mark" role="cell" data-nocopy="" aria-label={line.kind === "add" ? "Added" : line.kind === "del" ? "Removed" : undefined}>
        {MARK[line.kind]}
      </span>
      <span className="tr-diff-text" role="cell">
        {line.text === ""
          ? "\n"
          : marks
            ? markedPieces(line.text, marks).map((p, k) =>
                p.mark ? (
                  <mark key={k} className="tr-diff-word">
                    {p.text}
                  </mark>
                ) : (
                  p.text
                ),
              )
            : line.text}
      </span>
    </div>
  );
}

/** A reasoning part: one folded line, "Thought process". */
export const Thought = memo(function Thought({ text, live }: { text: string; live: boolean }) {
  const [open, setOpen] = useState(false);
  const bodyId = useId();
  return (
    <div className="tr-thought" data-open={open || undefined}>
      <button type="button" className="tr-fold-head" aria-expanded={open} aria-controls={open ? bodyId : undefined} onClick={() => setOpen(!open)}>
        <span className="tr-fold-chevron" data-nocopy="">
          <Icon name="alt-arrow-down" size={14} />
        </span>
        <span className={live ? "tr-shimmer" : undefined}>{live ? "Thinking" : "Thought process"}</span>
      </button>
      {open ? (
        <div className="tr-thought-body" id={bodyId}>
          <Markdown text={text} streaming={live} className="md-quiet" />
        </div>
      ) : null}
    </div>
  );
});
