// One row of the transcript: a user bubble or an assistant message's blocks, with the
// strip that appears under it on hover (time, "Copy message").

import { memo, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import type { PendingSend } from "../../lib/backend/backend";
import type { SubagentBlock, TranscriptBlock } from "../../lib/model/transcript";
import { formatDuration, isSubagentCall } from "../../lib/model/view";
import { Icon, Wings, toastError } from "../primitives";
import { AttachmentFile, AttachmentThumb, ErrorChip, ForkMarker, GeneratedImage, HandoffCard, PageCard, QuestionChip, ResultCard, SwitchMarker } from "./Cards";
import { Markdown } from "./markdown/Markdown";
import { openSurface } from "../surfaces/open";
import { autoOpenGroupId, blockGap, formatTimestamp, rowHasText, rowMarkdown, subagentName, subagentStatus, type Row } from "./rows";
import { CopyButton, useTr } from "./shared";
import { Thought, ToolGroup } from "./Tools";
import { ProposalCard } from "../hive/ProposalCard";

const PENDING_LINE: Record<PendingSend["state"], string> = {
  sending: "Sending",
  queued: "Queued — will send automatically",
  startingCloud: "Starting a Cloud machine",
  wakingCloud: "Waking the Cloud machine",
  failed: "Not delivered — click to retry",
};

export const RowView = memo(function RowView({ row, nested = false }: { row: Row; nested?: boolean }) {
  return (
    <div className={`tr-row tr-${row.kind}`} data-row={row.id} data-gap={row.gap} data-pending={row.pending?.state} data-streaming={row.streaming || undefined}>
      {row.kind === "user" ? <UserRow row={row} /> : <AssistantRow row={row} nested={nested} />}
      {row.streaming || row.pending ? null : <Strip row={row} />}
    </div>
  );
});

/** Time and "Copy message", laid over the gap under the row so showing it moves nothing. */
function Strip({ row }: { row: Row }) {
  const duration = row.kind === "assistant" && row.entry.durationMs ? `Worked for ${formatDuration(row.entry.durationMs)}` : undefined;
  return (
    <div className="tr-row-strip" data-nocopy="">
      <time dateTime={new Date(row.entry.createdAt).toISOString()}>{formatTimestamp(row.entry.createdAt, Date.now())}</time>
      {duration ? <span>{duration}</span> : null}
      {row.entry.status === "aborted" ? <span>Stopped</span> : null}
      {rowHasText(row) ? <CopyButton text={() => rowMarkdown(row)} label="Copy message" /> : null}
    </div>
  );
}

/** Lines of a user message shown before "Show more" (transcript.rs:6670). */
const BUBBLE_LINES = 5;

function UserRow({ row }: { row: Row }) {
  const { backend, chatId, hostDeviceId } = useTr();
  const user = row.user ?? { text: "", attachments: [] };
  const body = useRef<HTMLDivElement>(null);
  const [long, setLong] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const bodyId = useId();
  // The clamp is on from the first paint; this only finds out whether it cut anything.
  useLayoutEffect(() => {
    const el = body.current;
    if (!el || expanded) return;
    setLong(el.scrollHeight > el.clientHeight + 1);
  }, [user.text, expanded]);
  const pending = row.pending;
  const handle = backend.session(chatId);
  const deviceId = hostDeviceId || row.entry.deviceId;
  return (
    <>
      {user.attachments.length > 0 ? (
        <div className="tr-thumbs">
          {user.attachments.map((a) => (
            a.image ? <AttachmentThumb key={a.path} path={a.path} name={a.name} deviceId={deviceId} /> : <AttachmentFile key={a.path} name={a.name} />
          ))}
        </div>
      ) : null}
      {user.text !== "" ? (
        <div className="tr-bubble">
          <div ref={body} id={bodyId} className="tr-bubble-text" data-clamp={expanded ? undefined : BUBBLE_LINES}>
            {user.text}
          </div>
        </div>
      ) : null}
      {long ? (
        <button type="button" className="tr-bubble-more" aria-expanded={expanded} aria-controls={bodyId} aria-label={expanded ? "Collapse message" : "Expand message"} onClick={() => setExpanded(!expanded)} data-nocopy="">
          {expanded ? "Show less" : "Show more"}
        </button>
      ) : null}
      {pending ? (
        pending.state === "failed" ? (
          <button type="button" className="tr-pending tr-pending-failed" title={pending.error?.message} onClick={() => handle.retrySend(pending.messageId).catch(toastError)} data-nocopy="">
            {PENDING_LINE.failed}
          </button>
        ) : (
          <div className="tr-pending" role="status" data-nocopy="">
            {PENDING_LINE[pending.state]}
          </div>
        )
      ) : null}
    </>
  );
}

function AssistantRow({ row, nested }: { row: Row; nested: boolean }) {
  const auto = autoOpenGroupId(row);
  const last = row.blocks.length - 1;
  return (
    <>
      {row.blocks.map((block, i) => (
        <div key={block.id || `${block.kind}-${i}`} className="tr-block" data-gap={blockGap(row.blocks[i - 1], block)}>
          <BlockView block={block} row={row} live={row.streaming && i === last} auto={auto} nested={nested} />
        </div>
      ))}
    </>
  );
}

function BlockView({ block, row, live, auto, nested }: { block: TranscriptBlock; row: Row; live: boolean; auto: string | undefined; nested: boolean }): ReactNode {
  const { hostDeviceId, chatId } = useTr();
  if (block.kind === "toolGroup") return <ToolGroup group={block} autoOpen={block.id === auto} live={row.streaming} entry={row.entry} />;
  if (block.kind === "subagent") return <Subagent block={block} nested={nested} />;
  const part = block.part;
  switch (part.kind) {
    case "text":
      return <Markdown text={part.text} streaming={live} />;
    case "reasoning":
      return <Thought text={part.text} live={live} />;
    case "input":
      return <QuestionChip part={part} />;
    case "error":
      return <ErrorChip part={part} />;
    case "result":
      return <ResultCard part={part} />;
    case "image":
      return <GeneratedImage part={part} deviceId={row.entry.deviceId || hostDeviceId} />;
    case "visual":
    case "htmlPage":
      return <PageCard part={part} />;
    case "fork":
      return <ForkMarker part={part} />;
    case "switch":
      return <SwitchMarker part={part} />;
    case "handoff":
      return <HandoffCard part={part} />;
    case "hiveProposal":
      return <ProposalCard part={part} chatId={chatId} createdAt={row.entry.createdAt} />;
    case "unknownPart":
      return null;
  }
}

/**
 * A subagent: a 30px card that never folds into a tool group. The card is a link: it opens
 * the subagent's transcript as a tab in the right pane (the desktop's spawn chip,
 * transcript.rs `subagent_chip`). A subagent of a subagent has no tab of its own.
 */
function Subagent({ block, nested }: { block: SubagentBlock; nested: boolean }) {
  const { chatId } = useTr();
  const tool = block.tool;
  const status = subagentStatus(tool);
  const name = subagentName(tool);
  const ref = tool.subagentRef;
  const canOpen = ref !== undefined && isSubagentCall(tool.call) && !nested;
  return (
    <div className="tr-subagent" data-status={status}>
      <button
        type="button"
        className="tr-subagent-card"
        disabled={!canOpen}
        aria-label={canOpen ? `Open subagent: ${name}` : undefined}
        onClick={() => {
          if (ref !== undefined) openSurface("subagent", { params: { chatId, ref, title: name } });
        }}
      >
        <Icon name="bot" size={15} />
        <span className="tr-subagent-name truncate">{name}</span>
        <span className="tr-subagent-tail truncate">{status === "running" ? tool.subagentTail : tool.output}</span>
        {status === "running" ? <Wings label="Running" /> : <span className="tr-subagent-status">{status === "done" ? "Done" : "Failed"}</span>}
        {canOpen ? (
          <span className="tr-subagent-chevron" aria-hidden="true">
            <Icon name="alt-arrow-right" size={14} />
          </span>
        ) : null}
      </button>
    </div>
  );
}
