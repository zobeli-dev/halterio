// The Overview's first card (overview.rs; host_line.rs; paused.rs `render_overview_paused`):
// the face, the name, what it is for (H6), "{Species} · leads N in its crew", where it lives
// and where its crew run, and, while it is paused (H11), what that means and Resume.

import { useState } from "react";
import { useBackend } from "../../../app/hooks";
import { pausedLine, speciesLabel, type HiveBug } from "../../../lib/model/hive";
import { Button, toastError } from "../../primitives";
import { FacePlate } from "../../hive/Face";

export function Who({ name, bug, crewCount, host }: { name: string; bug: HiveBug; crewCount: number; host: string }) {
  return (
    <div className="ov-who">
      <FacePlate species={bug.species} hue={bug.hue} side={56} pitch={5} />
      <div className="ov-who-text">
        <div className="ov-name">{name}</div>
        {bug.purpose !== undefined ? (
          <div className="ov-purpose" data-testid="hive-overview-purpose">
            {bug.purpose}
          </div>
        ) : null}
        <div className="ov-sub">
          {speciesLabel(bug.species)} · leads {crewCount} in its crew
        </div>
        <div className="ov-host truncate" data-testid="hive-overview-host" title={host}>
          {host}
        </div>
      </div>
    </div>
  );
}

/** The card while the bug is paused: its line, what that means, and Resume. */
export function PausedCard({ chatId, held }: { chatId: string; held: number }) {
  const backend = useBackend();
  const [busy, setBusy] = useState(false);
  return (
    <div className="ov-paused" data-testid="hive-overview-paused">
      <div className="ov-paused-text">
        <div className="ov-paused-line">{pausedLine(held)}</div>
        <div className="ov-paused-note">Its crew keep working. What they report, and news about their pull requests, waits until you resume it. Its timers skip their runs until then.</div>
      </div>
      <Button
        variant="primary"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          backend.hive
            .setPaused(chatId, false)
            .catch(toastError)
            .finally(() => setBusy(false));
        }}
      >
        Resume
      </Button>
    </div>
  );
}
