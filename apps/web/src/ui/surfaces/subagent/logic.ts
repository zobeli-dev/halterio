// The subagent surface's params: which session's transcript holds the spawn chip, the
// subagent's doc id, and the chip's title (kept so a restored tab has a name before the
// session's transcript loads).

import type { SurfaceParams } from "../types";

export interface SubagentParams extends SurfaceParams {
  chatId: string;
  ref: string;
  title: string;
}

const ID_RE = /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/;
const TITLE_MAX = 120;

/** Check a tab's params; undefined refuses them (a restored tab is dropped). */
export function parseSubagentParams(raw: SurfaceParams): SubagentParams | undefined {
  const { chatId, ref, title } = raw;
  if (typeof chatId !== "string" || !ID_RE.test(chatId)) return undefined;
  if (typeof ref !== "string" || !ID_RE.test(ref)) return undefined;
  const name = typeof title === "string" ? title.replace(/\s+/g, " ").trim().slice(0, TITLE_MAX) : "";
  return { chatId, ref, title: name !== "" ? name : "Subagent" };
}

/** Tabs of the same subagent doc are one tab. */
export const subagentKey = (params: SubagentParams): string => `${params.chatId}/${params.ref}`;
