// "Conversations" in a bug's Overview (H13; threads.rs `render_overview_conversations`): the
// bug's other conversations, the oldest first, each opening as its own session. Nothing while
// it has none.

import { crewWord } from "../../../lib/model/hive";
import { Icon } from "../../primitives";
import type { ThreadRow } from "../../hive/logic";

const STATUS_CLASS: Record<ThreadRow["status"], string> = { working: "running", awaitingInput: "needs-you", errored: "failed", completed: "done", idle: "idle" };

export function ConversationsBlock({ rows, onOpen, onMenu }: { rows: readonly ThreadRow[]; onOpen: (chatId: string) => void; onMenu: (row: ThreadRow, x: number, y: number) => void }) {
  if (rows.length === 0) return null;
  return (
    <>
      <h3 className="ov-heading">
        Conversations
        <span className="ov-count">{rows.length}</span>
      </h3>
      {rows.map((row) => {
        const word = crewWord(row.status);
        return (
          <div key={row.chatId} className={`ov-crew-row sb-status-${STATUS_CLASS[row.status]}`} data-testid={`hive-overview-thread-${row.chatId}`}>
            <button
              type="button"
              className="ov-crew"
              onClick={() => onOpen(row.chatId)}
              onContextMenu={(e) => {
                e.preventDefault();
                onMenu(row, e.clientX, e.clientY);
              }}
            >
              <Icon name="chat-round-line" size={12} className="ov-thread-glyph" />
              <span className="ov-crew-title truncate">{row.title}</span>
              {word !== undefined ? <span className="ov-crew-word">{word}</span> : <span className="ov-crew-age">{row.age}</span>}
            </button>
            <button
              type="button"
              className="ov-crew-more"
              aria-label={`Actions for ${row.title}`}
              title="Actions"
              aria-haspopup="menu"
              onClick={(e) => {
                const r = e.currentTarget.getBoundingClientRect();
                onMenu(row, r.left, r.bottom + 4);
              }}
            >
              <Icon name="more-horizontal" size={14} />
            </button>
          </div>
        );
      })}
    </>
  );
}
