// Appearance choices kept per browser: density, conversation width and how the sidebar
// organizes sessions. They live in the shell's shared store (src/app/appearance.ts), which
// the sidebar reads too, so a change here shows in the sidebar at once. The theme has its
// own store in src/app/theme.ts.

import {
  SIDEBAR_ORGANIZE,
  TRANSCRIPT_WIDTH,
  clampTranscriptWidth,
  setSidebarView,
  setTranscriptWidth,
  useSidebarView,
  useTranscriptWidth,
  widthProperties,
} from "../../app/hooks";
import type { SidebarOrganize } from "../../lib/model/view";

export type Density = "comfortable" | "compact";

export interface Appearance {
  density: Density;
  /** Maximum width of messages, in px. The composer is 32px wider, as on the desktop. */
  transcriptWidth: number;
  organize: SidebarOrganize;
}

export const WIDTH = TRANSCRIPT_WIDTH;
export const ORGANIZE = SIDEBAR_ORGANIZE;
export const DEFAULT_APPEARANCE: Appearance = { density: "comfortable", transcriptWidth: WIDTH.default, organize: "attention" };
export const clampWidth = clampTranscriptWidth;
export { widthProperties };

/** Read stored JSON: unknown fields are dropped, bad values fall back one by one. */
export function parseAppearance(raw: unknown): Appearance {
  if (typeof raw !== "object" || raw === null) return DEFAULT_APPEARANCE;
  const v = raw as Record<string, unknown>;
  return {
    density: v.density === "compact" || v.density === "comfortable" ? v.density : DEFAULT_APPEARANCE.density,
    transcriptWidth: v.transcriptWidth === undefined ? WIDTH.default : clampWidth(v.transcriptWidth),
    organize: ORGANIZE.includes(v.organize as SidebarOrganize) ? (v.organize as SidebarOrganize) : DEFAULT_APPEARANCE.organize,
  };
}

export function setAppearance(patch: Partial<Appearance>): void {
  if (patch.transcriptWidth !== undefined) setTranscriptWidth(patch.transcriptWidth);
  if (patch.density !== undefined || patch.organize !== undefined) {
    setSidebarView({
      ...(patch.density !== undefined ? { compact: patch.density === "compact" } : {}),
      ...(patch.organize !== undefined ? { organize: patch.organize } : {}),
    });
  }
}

export function useAppearance(): Appearance {
  const view = useSidebarView();
  const transcriptWidth = useTranscriptWidth();
  return { density: view.compact ? "compact" : "comfortable", transcriptWidth, organize: view.organize };
}
