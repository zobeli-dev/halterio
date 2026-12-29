// A bug's face (docs/design/hive.md §3): a 9 × 9 dot matrix seen from above, mirrored
// about its centre line, in the species' own colour, on a tile in that colour. It is still:
// it paints straight from its row.
//
// A port of crates/ui/src/shell/hive/face.rs. The SVG's units are device pixels
// (`faceDotMetrics` at the screen's pixel ratio), so every dot starts and ends on a whole
// device pixel with at least one pixel of gap, as the desktop snaps them. The tones on dark
// and on light are in hive.css, from the species' hue.

import { memo, useSyncExternalStore, type CSSProperties, type ReactNode } from "react";
import { FACE_CELLS, faceDotMetrics, faceDots, faceHue, speciesLabel, type Dot, type Species } from "../../lib/model/hive";

const TONE: Record<Exclude<Dot, ".">, string> = { X: "body", x: "deep", o: "limb", G: "glow" };

// The pixel ratio, kept current when a window moves to another screen or zooms.
function subscribeRatio(onChange: () => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return () => {};
  let query: MediaQueryList | undefined;
  const listen = () => {
    query?.removeEventListener("change", changed);
    query = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    query.addEventListener("change", changed);
  };
  const changed = () => {
    listen();
    onChange();
  };
  listen();
  return () => query?.removeEventListener("change", changed);
}
const ratio = () => (typeof window === "undefined" ? 1 : window.devicePixelRatio || 1);

export function useDevicePixelRatio(): number {
  return useSyncExternalStore(subscribeRatio, ratio, () => 1);
}

export interface FaceProps {
  species: Species;
  /** CSS px a cell: the face is a square of nine. */
  pitch: number;
}

/** The dots alone, `pitch × 9` CSS px square. */
export const Face = memo(function Face({ species, pitch }: FaceProps) {
  const scale = useDevicePixelRatio();
  const side = pitch * FACE_CELLS;
  const [step, dot] = faceDotMetrics(pitch, scale);
  const box = Math.round(side * scale);
  const span = step * (FACE_CELLS - 1) + dot;
  const start = Math.round((box - span) / 2);
  const dots: ReactNode[] = [];
  faceDots(species).forEach((row, r) =>
    row.forEach((cell, c) => {
      if (cell === ".") return;
      dots.push(<rect key={`${r}-${c}`} className={`bug-dot bug-${TONE[cell]}`} x={start + c * step} y={start + r * step} width={dot} height={dot} rx={dot / 2} />);
    }),
  );
  return (
    <svg className="bug-face" width={box / scale} height={box / scale} viewBox={`0 0 ${box} ${box}`} shapeRendering="geometricPrecision" focusable="false" aria-hidden="true">
      {dots}
    </svg>
  );
});

export interface FacePlateProps extends FaceProps {
  /** The colour the person picked for it (H18); without one it is the species' own. */
  hue?: number | undefined;
  /** The tile's side, CSS px; its corners are a quarter of it. */
  side: number;
  /** A status dot on the corner, in the status colour (idle wears none). */
  status?: "working" | "awaitingInput" | "errored" | "completed" | "idle";
  /** The picked one in the dialog: a ring in the accent. */
  ring?: boolean;
  /** Read out instead of being decoration ("Bee"). */
  label?: string;
  className?: string;
}

const STATUS_CLASS = { working: "running", awaitingInput: "needs-you", errored: "failed", completed: "done" } as const;

/** The face on its tile, in its colour. */
export function FacePlate({ species, hue, pitch, side, status, ring, label, className }: FacePlateProps) {
  const style = { "--bug-h": faceHue(species, hue), width: side, height: side, borderRadius: Math.round(side * 0.25) } as CSSProperties;
  return (
    <span
      className={`bug-plate${ring ? " bug-plate-ring" : ""}${className ? ` ${className}` : ""}`}
      style={style}
      data-species={species}
      role={label !== undefined ? "img" : undefined}
      aria-label={label}
      aria-hidden={label === undefined ? true : undefined}
      title={label !== undefined ? label : undefined}
    >
      <Face species={species} pitch={pitch} />
      {status !== undefined && status !== "idle" ? <span className={`bug-status sb-status-${STATUS_CLASS[status]}`} /> : null}
    </span>
  );
}

export { speciesLabel };
