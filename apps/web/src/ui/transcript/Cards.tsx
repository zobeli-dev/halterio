// The transcript's chips and cards: question, error, result, handoff, fork and switch
// markers, generated images, and pages that only a computer can show.

import { useId, useState, type ReactNode } from "react";
import type { ErrorPart, ForkPart, HandoffPart, HarnessId, HtmlPagePart, ImagePart, InputPart, ResultPart, SwitchPart, VisualPart } from "../../lib/model/types";
import { useWorkspace } from "../../app/hooks";
import { continuedSeam } from "../../lib/model/continuation";
import { agentName } from "../../lib/model/view";
import { shallowEqual } from "../../lib/store";
import { AgentMark, Dialog, Icon, Spinner, type IconName } from "../primitives";
import { safeHref } from "./markdown/parse";
import { errorLabel } from "./rows";
import { SessionLink } from "./SessionLink";
import { CopyButton, useAttachment } from "./shared";

/** A question the agent asked. The controls are in the composer; this marks the spot. */
export function QuestionChip({ part }: { part: InputPart }) {
  const header = part.questions[0]?.header?.trim();
  return (
    <div className="tr-chip">
      <span className="tr-chip-tile">
        <Icon name="chat-round-line" size={12} />
      </span>
      <span className="tr-chip-label">Question</span>
      <span className="tr-chip-value truncate">{part.resolved ? header || "Answered" : "Awaiting your answer…"}</span>
    </div>
  );
}

export function ErrorChip({ part }: { part: ErrorPart }) {
  return (
    <div className="tr-chip tr-chip-error" role="group" aria-label="Error">
      <div className="tr-chip-head">
        <span className="tr-chip-tile">
          <Icon name="danger-triangle" size={12} />
        </span>
        <span className="tr-chip-label">{errorLabel(part.message)}</span>
      </div>
      <div className="tr-chip-message">{part.message}</div>
    </div>
  );
}

const RESULT: Record<ResultPart["status"], { word: string; icon: IconName; tone: string }> = {
  done: { word: "Done", icon: "check", tone: "done" },
  blocked: { word: "Blocked", icon: "danger-triangle", tone: "blocked" },
  failed: { word: "Failed", icon: "close-circle", tone: "failed" },
};

function prLabel(url: string): string {
  const m = /\/pull\/(\d+)/.exec(url);
  return m ? `#${m[1]}` : "Pull request";
}

export function ResultCard({ part }: { part: ResultPart }) {
  const look = RESULT[part.status] ?? RESULT.failed;
  const a = part.artifacts;
  const pr = safeHref(a?.prUrl);
  const copy = () => [`Result · ${look.word}`, part.summary, a?.branch ? `Branch: ${a.branch}` : "", a?.files?.length ? `Files: ${a.files.join(", ")}` : "", a?.prUrl ?? "", a?.notes ?? ""].filter(Boolean).join("\n");
  return (
    <div className={`tr-result tr-result-${look.tone}`} data-copy-block="">
      <div className="tr-result-head">
        <span className="tr-chip-tile">
          <Icon name={look.icon} size={12} />
        </span>
        <span>Result · {look.word}</span>
        <CopyButton text={copy} label="Copy result" className="tr-card-copy" />
      </div>
      <div className="tr-result-summary">{part.summary}</div>
      {a?.branch ? (
        <div className="tr-result-line">
          <Icon name="git-branch" size={12} />
          <span className="mono truncate">{a.branch}</span>
        </div>
      ) : null}
      {a?.files?.length ? (
        <div className="tr-result-line">
          <Icon name="document" size={12} />
          <span className="mono">{a.files.join(", ")}</span>
        </div>
      ) : null}
      {a?.notes ? <div className="tr-result-line">{a.notes}</div> : null}
      {pr ? (
        <a className="tr-result-pr" href={pr} target="_blank" rel="noopener noreferrer">
          <Icon name="pull-request" size={11} />
          {prLabel(pr)}
        </a>
      ) : null}
    </div>
  );
}

function Provider({ name, harness }: { name: string; harness?: HarnessId }) {
  return (
    <span className="tr-provider">
      {harness ? <AgentMark agent={harness} size={14} /> : null}
      <span className="truncate">{name}</span>
    </span>
  );
}

/** `git diff --stat`'s totals line, or the stat itself. */
function diffTotals(stat: string): string {
  const lines = stat.split("\n").map((l) => l.trim());
  return [...lines].reverse().find((l) => l.includes("changed")) ?? stat.trim();
}

function briefForAgent(part: HandoffPart): string {
  const b = part.brief;
  const out = [`Handoff from ${part.from} to ${part.to}`, `Goal: ${b.goal.trim()}`];
  if (b.summary) out.push(`Summary: ${b.summary.trim()}`);
  if (b.files?.length) out.push(`Files: ${b.files.join(", ")}${b.moreFiles ? ` and ${b.moreFiles} more` : ""}`);
  if (b.diffStat) out.push(`Changes: ${diffTotals(b.diffStat)}`);
  if (b.openQuestions?.length) out.push(`Open questions:\n${b.openQuestions.map((q) => `- ${q}`).join("\n")}`);
  return out.join("\n");
}

function BriefLine({ icon, label, children }: { icon: IconName; label: string; children: ReactNode }) {
  return (
    <div className="tr-brief-line">
      <Icon name={icon} size={13} />
      <span className="tr-brief-label">{label}</span>
      <div className="tr-brief-body">{children}</div>
    </div>
  );
}

/** The muted hint after the providers while the card is folded: the goal, else the summary's first line. */
function foldedHint(part: HandoffPart): string {
  const goal = part.brief.goal.trim();
  if (goal) return goal;
  return (part.brief.summary ?? "").split("\n").map((l) => l.trim()).find(Boolean) ?? "";
}

/** What one agent handed the next (crates/ui/src/handoff_card.rs). Folded to its header line until clicked (DAN-114). */
export function HandoffCard({ part }: { part: HandoffPart }) {
  const [open, setOpen] = useState(false);
  const bodyId = useId();
  const fork = part.from === part.to && part.fromHarness === part.toHarness;
  const b = part.brief;
  const goal = b.goal.trim();
  const hint = open ? "" : foldedHint(part);
  const caveat = fork ? `${part.to} starts a new session from this brief and the messages above.` : `${part.to} starts from this brief and the earlier messages. It doesn’t share ${part.from}’s memory.`;
  return (
    <div className="tr-handoff" data-copy-block="">
      <div className="tr-handoff-head">
        <button type="button" className="tr-handoff-toggle" aria-expanded={open} aria-controls={open ? bodyId : undefined} aria-label={open ? "Collapse the brief" : "Expand the brief"} onClick={() => setOpen(!open)}>
          <span className="tr-chip-tile tr-tile-accent">
            <Icon name="arrow-right" size={12} />
          </span>
          <span className="tr-handoff-title">
            <span>{fork ? "Summary ·" : "Handoff ·"}</span>
            <Provider name={part.from} harness={part.fromHarness} />
            {fork ? null : (
              <>
                <span className="tr-handoff-arrow" aria-label="to">
                  →
                </span>
                <Provider name={part.to} harness={part.toHarness} />
              </>
            )}
          </span>
          <span className="tr-handoff-hint">{hint}</span>
          <Icon name={open ? "alt-arrow-up" : "alt-arrow-down"} size={12} />
        </button>
        <CopyButton text={() => briefForAgent(part)} label="Copy the brief" className="tr-card-copy" />
      </div>
      {open ? <HandoffBody part={part} goal={goal} caveat={caveat} id={bodyId} /> : null}
    </div>
  );
}

function HandoffBody({ part, goal, caveat, id }: { part: HandoffPart; goal: string; caveat: string; id: string }) {
  const b = part.brief;
  return (
    <div className="tr-handoff-body" id={id}>
      <div className="tr-handoff-caveat">{caveat}</div>
      {goal ? (
        <BriefLine icon="chat-round-line" label="Goal">
          {goal}
        </BriefLine>
      ) : null}
      <BriefLine icon="document" label="Summary">
        {b.summary ? <div className="tr-brief-summary">{b.summary.trim()}</div> : null}
        <div className="tr-brief-note">{b.summary ? `Summary by ${part.from}` : `${part.from} didn’t write a summary. Built from the transcript.`}</div>
      </BriefLine>
      {b.files?.length ? (
        <BriefLine icon="file-code" label="Files">
          <span className="mono">{b.files.join(", ")}</span>
          {b.moreFiles ? <span className="tr-brief-note"> and {b.moreFiles} more</span> : null}
        </BriefLine>
      ) : null}
      {b.diffStat ? (
        <BriefLine icon="git-branch" label="Changes">
          <span className="mono">{diffTotals(b.diffStat)}</span>
        </BriefLine>
      ) : null}
      {b.openQuestions?.length ? (
        <BriefLine icon="info-circle" label="Open">
          <ul className="tr-brief-list">
            {b.openQuestions.map((q, i) => (
              <li key={i}>{q}</li>
            ))}
          </ul>
        </BriefLine>
      ) : null}
    </div>
  );
}

/** A divider with a caption between two rules. */
function Seam({ caption, children, note }: { caption: string; children?: ReactNode; note?: string }) {
  return (
    <div className="tr-seam" role="separator" aria-label={caption}>
      <div className="tr-seam-rule">
        <span />
        <span className="tr-seam-caption">{caption}</span>
        <span />
      </div>
      {children ? <div className="tr-seam-body">{children}</div> : null}
      {note ? <div className="tr-seam-note">{note}</div> : null}
    </div>
  );
}

/** Where this session was forked from another (crates/ui/src/fork_marker.rs). */
export function ForkMarker({ part }: { part: ForkPart }) {
  const seam = part.seam;
  if (seam?.kind === "continued") return <ContinuedMarker part={part} />;
  const source = part.sourceTitle || "another session";
  const caption = seam?.kind === "edited" ? "Edited" : seam?.kind === "kept" ? "Kept before an edit" : seam?.kind === "moved" ? "Handed off" : "Forked from";
  const title = seam?.kind === "edited" ? `The earlier version continues in “${source}”` : source;
  const agent = seam?.harness && seam.harness !== "mock" ? agentName(seam.harness) : "This agent";
  const summary =
    seam?.kind === "moved"
      ? `${agent} went on there with a summary of everything above.`
      : `${agent} can’t resume a conversation mid-history, so this started a new session with a summary of everything above.`;
  const note = seam?.resume === "summary" ? summary : undefined;
  return (
    <Seam caption={caption} note={note}>
      <Icon name="fork" size={13} />
      <span className="truncate">{title}</span>
    </Seam>
  );
}

/** Where a session from another computer goes on (DAN-130): its original is a link while it is in this app. */
function ContinuedMarker({ part }: { part: ForkPart }) {
  const copy = useWorkspace((ws) => continuedSeam(ws, part), shallowEqual);
  return (
    <Seam caption={`Continued from ${copy.computer}`} note={copy.note}>
      <Icon name="fork" size={13} />
      <span className="truncate">
        <SessionLink chatId={part.sourceChatId} known={copy.known}>
          {copy.title}
        </SessionLink>
      </span>
    </Seam>
  );
}

export function SwitchMarker({ part }: { part: SwitchPart }) {
  return (
    <Seam caption="Switched provider">
      <Provider name={part.from} harness={part.fromHarness} />
      <Icon name="arrow-right" size={13} />
      <Provider name={part.to} harness={part.toHarness} />
    </Seam>
  );
}

/** An image the agent made, read from its computer. The frame is fixed so nothing moves when it loads. */
export function GeneratedImage({ part, deviceId }: { part: ImagePart; deviceId: string }) {
  const image = useAttachment(deviceId, part.path);
  const [preview, setPreview] = useState(false);
  const name = part.name || "Image";
  return (
    <div className="tr-image" data-status={image.status}>
      {image.status === "ready" ? (
        <>
          <button type="button" className="tr-image-open" aria-label={`Preview ${name}`} onClick={() => setPreview(true)}>
            <img src={image.url} alt={name} draggable={false} />
          </button>
          <Dialog open={preview} onClose={() => setPreview(false)} title={name} width={920}>
            <img className="tr-image-full" src={image.url} alt={name} />
          </Dialog>
        </>
      ) : image.status === "loading" ? (
        <span className="tr-image-note">
          <Spinner size={12} label="Loading image" />
          Loading image…
        </span>
      ) : (
        <span className="tr-image-note">
          <Icon name="gallery" size={14} />
          Image unavailable
        </span>
      )}
    </div>
  );
}

/** A user attachment: a 112 × 80 thumb that opens larger. */
export function AttachmentThumb({ path, name, deviceId }: { path: string; name: string; deviceId: string }) {
  const image = useAttachment(deviceId, path);
  const [preview, setPreview] = useState(false);
  if (image.status !== "ready") {
    return (
      <span className="tr-thumb" data-status={image.status} title={name}>
        {image.status === "loading" ? <Spinner size={12} label={`Loading ${name}`} /> : <Icon name="gallery" size={16} label={`${name} unavailable`} />}
        <span className="tr-thumb-name truncate">{name}</span>
      </span>
    );
  }
  return (
    <>
      <button type="button" className="tr-thumb" data-status="ready" aria-label={`Preview ${name}`} onClick={() => setPreview(true)}>
        <img src={image.url} alt={name} draggable={false} />
      </button>
      <Dialog open={preview} onClose={() => setPreview(false)} title={name} width={920}>
        <img className="tr-image-full" src={image.url} alt={name} />
      </Dialog>
    </>
  );
}

/** An attached file that is not an image: its name only. Its bytes are never fetched or rendered here. */
export function AttachmentFile({ name }: { name: string }) {
  return (
    <span className="tr-thumb tr-thumb-file" data-status="file" title={name}>
      <Icon name="document" size={16} />
      <span className="tr-thumb-name truncate">{name}</span>
    </span>
  );
}

/** A visual or an HTML page: these run inside Halterio on a computer, not in a browser tab. */
export function PageCard({ part }: { part: VisualPart | HtmlPagePart }) {
  const what = part.kind === "visual" ? "visual" : "page";
  return (
    <div className="tr-page" data-copy-block="">
      <span className="tr-chip-tile">
        <Icon name={part.kind === "visual" ? "widget" : "globe"} size={12} />
      </span>
      <div className="tr-page-text">
        <div className="tr-page-title truncate">{part.title || (part.kind === "visual" ? "Visual" : "Page")}</div>
        <div className="tr-page-hint">
          Open this session in Halterio on a computer to see this {what}.
        </div>
      </div>
      <Icon name="laptop" size={15} className="tr-page-glyph" />
    </div>
  );
}
