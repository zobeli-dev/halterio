// "Done" in a bug's Overview (H9; crates/ui/src/shell/hive/done.rs): its settled crew, the
// newest first, each with the first line of the report it left in the bug's `reports/` and its
// pull request. Five show, then "Show N more". A row opens the session beside the bug; the
// chip opens the pull request. Nothing at all while nothing is settled.

import { useState } from "react";
import { DONE_SHOWN } from "../../../lib/model/hive-done";
import { safeUrl } from "../../../lib/url";
import { Icon } from "../../primitives";
import type { DoneRow } from "../../hive/logic";

export function DoneBlock({ rows, onOpen }: { rows: readonly DoneRow[]; onOpen: (chatId: string) => void }) {
  const [open, setOpen] = useState(false);
  if (rows.length === 0) return null;
  const shown = open ? rows : rows.slice(0, DONE_SHOWN);
  return (
    <>
      <h3 className="ov-heading">
        Done
        <span className="ov-count">{rows.length}</span>
      </h3>
      {shown.map((row) => (
        <div
          key={row.chatId}
          className="ov-done"
          role="button"
          tabIndex={0}
          aria-label={`Open ${row.title}`}
          data-testid={`hive-overview-done-${row.chatId}`}
          onClick={() => onOpen(row.chatId)}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              onOpen(row.chatId);
            }
          }}
        >
          <span className="ov-done-check" aria-hidden="true">
            <Icon name="check" size={12} />
          </span>
          <span className="ov-done-text">
            <span className="ov-done-title truncate">{row.title}</span>
            {row.line !== undefined ? <span className="ov-done-line truncate">{row.line}</span> : <span className="ov-done-line ov-done-none truncate">No report kept</span>}
          </span>
          <span className="ov-done-side">
            {row.pullRequest && safeUrl(row.pullRequest.url) ? (
              <a className="ov-done-pr" href={safeUrl(row.pullRequest.url)} target="_blank" rel="noopener noreferrer" onClick={(e) => e.stopPropagation()} onKeyDown={(e) => e.stopPropagation()} data-testid={`hive-overview-done-pr-${row.chatId}`}>
                {row.pullRequest.label}
              </a>
            ) : null}
            <span className="ov-done-age">{row.age}</span>
          </span>
        </div>
      ))}
      {rows.length > DONE_SHOWN ? (
        <button type="button" className="ov-done-more" onClick={() => setOpen(!open)} data-testid="hive-overview-done-more">
          {open ? "Show fewer" : `Show ${rows.length - DONE_SHOWN} more`}
        </button>
      ) : null}
    </>
  );
}
