// A subagent's transcript in the right pane: the session's own transcript component over
// the subagent's doc, read-only (no composer: a subagent takes no messages).

import { ErrorBoundary } from "../../primitives";
// The pane runs the session's own transcript (README, "Import rule").
import { Transcript } from "../../transcript/Transcript";
import type { SurfaceProps } from "../types";
import type { SubagentParams } from "./logic";
import "./subagent.css";

export default function Subagent({ params }: SurfaceProps<SubagentParams>) {
  return (
    <div className="rp-panel sa" data-tr-scope="">
      <ErrorBoundary what="this subagent" resetKey={`${params.chatId}/${params.ref}`}>
        <Transcript chatId={params.chatId} subagentRef={params.ref} label={`Subagent: ${params.title}`} />
      </ErrorBoundary>
    </div>
  );
}
