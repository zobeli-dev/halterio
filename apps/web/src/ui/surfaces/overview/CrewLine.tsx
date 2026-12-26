// One crew session in the Overview (overview.rs `render_overview_crew`): its status, its title,
// what it is doing or how long ago it last did something, and "…" with its actions
// (crewMenu.ts), shown while the pointer is on the row and always on touch. Right-click opens
// the same menu.

import { crewWord, inConversation } from "../../../lib/model/hive";
import { Icon } from "../../primitives";
import type { CrewRow } from "../../hive/logic";

const STATUS_CLASS: Record<CrewRow["status"], string> = { working: "running", awaitingInput: "needs-you", errored: "failed", completed: "done", idle: "idle" };

export function CrewLine({ row, onOpen, onMenu, conversation }: { row: CrewRow; onOpen: () => void; onMenu: (x: number, y: number) => void; conversation?: string | undefined }) {
  const word = crewWord(row.status);
  return (
    <div className={`ov-crew-row sb-status-${STATUS_CLASS[row.status]}`} data-testid={`hive-overview-crew-${row.chatId}`}>
      <button
        type="button"
        className="ov-crew"
        onClick={onOpen}
        onContextMenu={(e) => {
          e.preventDefault();
          onMenu(e.clientX, e.clientY);
        }}
        onKeyDown={(e) => {
          if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
            e.preventDefault();
            const r = e.currentTarget.getBoundingClientRect();
            onMenu(r.left + 24, r.bottom);
          }
        }}
      >
        <span className="ov-dot" aria-hidden="true" />
        <span className="ov-crew-title truncate">{row.title}</span>
        {conversation !== undefined ? <span className="ov-in-conversation truncate">{inConversation(conversation)}</span> : null}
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
          onMenu(r.left, r.bottom + 4);
        }}
      >
        <Icon name="more-horizontal" size={14} />
      </button>
    </div>
  );
}
