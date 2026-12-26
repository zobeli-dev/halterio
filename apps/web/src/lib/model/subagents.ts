// A session's subagents, read from its transcript: the spawn chips are the index (there is
// no listing call). The desktop's `subagent_rows` and `subagent_tab_title`
// (crates/ui/src/shell/session_lanes.rs, crates/ui/src/transcript.rs).

import type { SessionMessageEntry, ToolPart } from "./types";
import { isSubagentCall } from "./view";

export type SubagentState = "running" | "done" | "failed";

/** One subagent, as its spawn chip in the parent's transcript describes it. */
export interface SubagentSpawn {
  /** The subagent's own doc id (`ToolPart.subagentRef`). */
  ref: string;
  title: string;
  status: SubagentState;
  /** When the message that spawned (or last steered) it was written, epoch ms. */
  spawnedAt: number;
  /** The running subagent's latest line, or the finished one's output. */
  tail?: string;
}

/** A subagent chip's name: the spawn's description, else "Subagent". */
export function subagentName(tool: ToolPart): string {
  const call = tool.call;
  const name = call.kind === "mcp" ? call.tool : call.kind === "unknown" ? call.name : "";
  if (name.startsWith("Agent: ")) return name.slice("Agent: ".length).trim() || "Subagent";
  const input = call.kind === "mcp" || call.kind === "unknown" ? call.input : undefined;
  if (typeof input === "object" && input !== null) {
    const description = (input as Record<string, unknown>).description;
    if (typeof description === "string" && description.trim() !== "") return description.trim().replace(/^Agent: /, "");
  }
  return "Subagent";
}

export function subagentStatus(tool: ToolPart): SubagentState {
  return tool.subagentStatus ?? (tool.resolved ? (tool.isError ? "failed" : "done") : "running");
}

/**
 * The subagents of a transcript, one per subagent doc: running ones first, the longest
 * running leading, then the settled ones, most recent first. Only real spawn chips with a
 * doc ref count: a stray ref on another tool must not show up as a subagent.
 */
export function subagentSpawns(entries: readonly SessionMessageEntry[]): SubagentSpawn[] {
  const byRef = new Map<string, SubagentSpawn>();
  for (const entry of entries) {
    for (const part of entry.parts) {
      if (part.kind !== "tool" || part.subagentRef === undefined || !isSubagentCall(part.call)) continue;
      const status = subagentStatus(part);
      // A later chip for the same doc (a steer) replaces the earlier one.
      byRef.set(part.subagentRef, {
        ref: part.subagentRef,
        title: subagentName(part),
        status,
        spawnedAt: entry.createdAt,
        tail: status === "running" ? part.subagentTail : part.output,
      });
    }
  }
  const all = [...byRef.values()];
  const running = all.filter((s) => s.status === "running").sort((a, b) => a.spawnedAt - b.spawnedAt);
  const settled = all.filter((s) => s.status !== "running").sort((a, b) => b.spawnedAt - a.spawnedAt);
  return [...running, ...settled];
}

/** The spawn chip of one subagent doc, if the transcript has it. */
export function findSubagent(entries: readonly SessionMessageEntry[], ref: string): SubagentSpawn | undefined {
  return subagentSpawns(entries).find((s) => s.ref === ref);
}
