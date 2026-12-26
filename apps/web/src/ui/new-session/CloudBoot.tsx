// The card a send to a Cloud computer that is not up yet shows while it starts: a
// dot-matrix cloud that shimmers, and one line. Pure rules in cloud-boot.ts.

import { useEffect, useState } from "react";
import { bootLine, FRAME_MS, glyphRows, type GlyphMode } from "./cloud-boot";

const reducedMotion = (): boolean => typeof window !== "undefined" && "matchMedia" in window && window.matchMedia("(prefers-reduced-motion: reduce)").matches;

function useReducedMotion(): boolean {
  const [reduced, setReduced] = useState(reducedMotion);
  useEffect(() => {
    if (typeof window === "undefined" || !("matchMedia" in window)) return;
    const query = window.matchMedia("(prefers-reduced-motion: reduce)");
    const update = () => setReduced(query.matches);
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);
  return reduced;
}

/** The 5×13 cloud, one `●` per dot, each cell one character wide. */
export function CloudGlyph({ mode }: { mode: GlyphMode }) {
  const [frame, setFrame] = useState(0);
  useEffect(() => {
    if (mode !== "running") return;
    const timer = setInterval(() => setFrame((f) => f + 1), FRAME_MS);
    return () => clearInterval(timer);
  }, [mode]);
  return (
    <span className="ns-boot-glyph" aria-hidden="true">
      {glyphRows(frame, mode).map((row, r) => (
        <span key={r} className="ns-boot-glyph-row">
          {row.map((cell, c) => (
            <span key={c} className="ns-boot-dot" data-lit={cell.lit || undefined}>
              {cell.dot ? "●" : " "}
            </span>
          ))}
        </span>
      ))}
    </span>
  );
}

export function CloudBoot({ boot }: { boot: "start" | "wake" }) {
  const reduced = useReducedMotion();
  return (
    <div className="ns-boot">
      <CloudGlyph mode={reduced ? "still" : "running"} />
      {/* The canvas announces the line from a status region that is always there (NewSession.tsx). */}
      <span className="ns-boot-line" aria-hidden="true">
        {bootLine(boot)}
      </span>
    </div>
  );
}
