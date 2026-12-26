// Overview: a bug's own surface (docs/design/hive.md §6; Overview.tsx). Who it is, what
// needs you, its crew and its files. Only a bug has one; it opens with a new bug, the first
// time a bug is opened in this browser, and from "Overview" in the bug's menu.

import { lazy } from "react";
import { registerSurface } from "../registered";
import { AVAILABLE, HIDDEN, type SurfaceContext } from "../types";

export type OverviewParams = {
  /** A file of the bug's home shown whole (`RULES.md`, `reports/<name>.md`); none = the Overview. */
  file?: string;
};

/** Only a bug's session. Until the row has loaded it counts as one, so a restored tab doesn't vanish on reload. */
export function overviewAvailability(context: SurfaceContext) {
  if (context.kind !== "session") return HIDDEN;
  if (!context.session) return AVAILABLE;
  return context.session.bug ? AVAILABLE : HIDDEN;
}

registerSurface<OverviewParams>({
  id: "hiveOverview",
  label: "Overview",
  icon: "widget",
  shortcut: "O",
  availability: overviewAvailability,
  parseParams: (raw) => (raw.file === undefined || raw.file === null ? {} : typeof raw.file === "string" ? { file: raw.file } : undefined),
  component: lazy(() => import("./Overview")),
});
