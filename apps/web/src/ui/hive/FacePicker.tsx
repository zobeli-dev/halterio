// Who a bug is, in its dialog: its face, its name, the nine species and the nine colours (H18).
// A colour the species already has is no choice of the person's: it stays the species' own.

import type { KeyboardEvent, ReactNode } from "react";
import { FACE_HUES, HUE_LABEL, SPECIES, SPECIES_HUE, faceHue, speciesLabel, type Species } from "../../lib/model/hive";
import { FacePlate } from "./Face";

/** One of a row of radios: arrows move the choice and the focus. */
function moveTo<T>(e: KeyboardEvent<HTMLElement>, all: readonly T[], now: T, pick: (next: T) => void): void {
  const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
  if (step === 0) return;
  e.preventDefault();
  const at = (all.indexOf(now) + step + all.length) % all.length;
  pick(all[at] as T);
  (e.currentTarget.parentElement?.children[at] as HTMLElement | undefined)?.focus();
}

export interface FacePickerProps {
  species: Species;
  /** Undefined: the species' own. */
  hue: number | undefined;
  onSpecies: (species: Species) => void;
  onHue: (hue: number | undefined) => void;
  /** The name's field, between the face and its choices. */
  children: ReactNode;
}

export function FacePicker({ species, hue, onSpecies, onHue, children }: FacePickerProps) {
  const now = faceHue(species, hue);
  // A hue another app picked is none of the nine: the first dot takes the keyboard.
  const tabbed = (FACE_HUES as readonly number[]).includes(now) ? now : FACE_HUES[0];
  return (
    <div className="bug-dialog-who">
      <div className="bug-dialog-hero">
        <FacePlate species={species} hue={hue} side={104} pitch={9} label={`${speciesLabel(species)}, ${HUE_LABEL[now as keyof typeof HUE_LABEL]?.toLowerCase() ?? "its own colour"}`} />
      </div>
      {children}
      <div className="bug-dialog-faces" role="radiogroup" aria-label="Face">
        {SPECIES.map((s) => (
          <button key={s} type="button" role="radio" aria-checked={s === species} aria-label={speciesLabel(s)} title={speciesLabel(s)} className="bug-dialog-face" tabIndex={s === species ? 0 : -1} onClick={() => onSpecies(s)} onKeyDown={(e) => moveTo(e, SPECIES, s, onSpecies)}>
            <FacePlate species={s} hue={hue} side={32} pitch={3} ring={s === species} />
          </button>
        ))}
      </div>
      <div className="bug-dialog-hues" role="radiogroup" aria-label="Colour">
        {FACE_HUES.map((h) => {
          const pick = (next: number) => onHue(next === SPECIES_HUE[species] ? undefined : next);
          const label = h === SPECIES_HUE[species] ? `${HUE_LABEL[h]}, the ${speciesLabel(species).toLowerCase()}’s own` : HUE_LABEL[h];
          return (
            <button key={h} type="button" role="radio" aria-checked={h === now} aria-label={label} title={label} className="bug-dialog-hue" style={{ "--bug-h": h } as React.CSSProperties} tabIndex={h === tabbed ? 0 : -1} onClick={() => pick(h)} onKeyDown={(e) => moveTo<number>(e, FACE_HUES, h, pick)}>
              <span />
            </button>
          );
        })}
      </div>
    </div>
  );
}
