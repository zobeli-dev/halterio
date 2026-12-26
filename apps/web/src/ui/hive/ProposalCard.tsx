// A bug's proposal of another bug, drawn in its transcript (hive_proposal.rs
// `render_hive_proposal`): who proposes, the face, the name, what it is for, where it would
// work, and one button. "Review and create…" opens the New bug dialog filled in; once a bug of
// that name has joined the Hive since, the button opens it instead. Agent text throughout:
// plain text, never a link or a command.

import { useBackend, useWorkspace } from "../../app/hooks";
import { navigate } from "../../app/router";
import { parseSpecies } from "../../lib/model/hive";
import type { HiveProposalPart } from "../../lib/model/types";
import { useStore } from "../../lib/store";
import { Button } from "../primitives";
import { FacePlate } from "./Face";
import { madeBug, placeNames, proposalPrefill, proposer, titleLine, worksIn } from "./proposal";
import { openBugDialog } from "./store";
import "./hive.css";

export function ProposalCard({ part, chatId, createdAt }: { part: HiveProposalPart; chatId: string; createdAt: number }) {
  const backend = useBackend();
  const ws = useWorkspace();
  const cloud = useStore(backend.cloud.computers, (c) => (c.data?.computers.length ?? 0) > 0);
  const made = madeBug(ws, part.name, createdAt);
  const species = parseSpecies(part.species);
  return (
    <div className="hive-proposal" data-testid={`hive-proposal-${part.id}`}>
      <div className="hive-proposal-title">{titleLine(proposer(ws, chatId))}</div>
      <div className="hive-proposal-body">
        <FacePlate species={species} side={44} pitch={4} />
        <div className="hive-proposal-text">
          <div className="hive-proposal-name">{part.name}</div>
          {part.purpose ? <div className="hive-proposal-purpose">{part.purpose}</div> : null}
          <div className="hive-proposal-places">{worksIn(placeNames(ws, part))}</div>
        </div>
      </div>
      <div className="hive-proposal-actions">
        <Button
          size="sm"
          variant={made ? "ghost" : "primary"}
          data-testid={`hive-proposal-create-${part.id}`}
          onClick={() => (made ? navigate({ name: "session", chatId: made }) : openBugDialog({ kind: "new", prefill: proposalPrefill(ws, part, cloud) }))}
        >
          {made ? `Open ${part.name}` : "Review and create…"}
        </Button>
      </div>
    </div>
  );
}
