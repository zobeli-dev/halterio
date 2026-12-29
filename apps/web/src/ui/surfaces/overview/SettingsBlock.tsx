// The bug's switches in its Overview (H18): pull request news (H4), tidying its notes (H14) and
// pause (H11), and "Edit…". The same calls as its menu (../../hive/HiveSection.tsx); none is
// optimistic there, so a switch shows what was asked until the bug's row says it, or the call
// fails.

import { useState } from "react";
import { useBackend } from "../../../app/hooks";
import { pullRequestNewsOn, type HiveBug } from "../../../lib/model/hive";
import { toastError } from "../../primitives";
import { openBugDialog } from "../../hive/store";

type SwitchId = "news" | "tidy" | "pause";

export function SettingsBlock({ chatId, bug }: { chatId: string; bug: HiveBug }) {
  const backend = useBackend();
  const [asked, setAsked] = useState<Partial<Record<SwitchId, boolean>>>({});
  const rows: { id: SwitchId; label: string; note: string; on: boolean; set: (on: boolean) => Promise<void> }[] = [
    { id: "news", label: "Pull request news", note: "Reviews, checks and merges of its crew’s pull requests wake it.", on: pullRequestNewsOn(bug), set: (on) => backend.hive.setPullRequestNews(chatId, on) },
    { id: "tidy", label: "Tidy its notes at night", note: "Some nights it rewrites NOTES.md shorter. The old text is kept.", on: bug.tidyNotes === true, set: (on) => backend.hive.setTidyNotes(chatId, on) },
    { id: "pause", label: "Paused", note: "It starts nothing by itself until you resume it.", on: bug.paused === true, set: (on) => backend.hive.setPaused(chatId, on) },
  ];
  const flip = (row: (typeof rows)[number]) => {
    if (asked[row.id] !== undefined) return;
    setAsked((a) => ({ ...a, [row.id]: !row.on }));
    row
      .set(!row.on)
      .catch(toastError)
      .finally(() => setAsked(({ [row.id]: _done, ...rest }) => rest));
  };
  return (
    <>
      <h3 className="ov-heading">Settings</h3>
      {rows.map((row) => {
        const on = asked[row.id] ?? row.on;
        return (
          <button key={row.id} type="button" role="switch" aria-checked={on} aria-busy={asked[row.id] !== undefined || undefined} aria-describedby={`ov-set-${row.id}`} aria-label={row.label} className="ov-setting" data-testid={`hive-switch-${row.id}`} onClick={() => flip(row)}>
            <span className="ov-timer-text">
              <span className="ov-timer-name">{row.label}</span>
              <span className="ov-timer-when" id={`ov-set-${row.id}`}>
                {row.note}
              </span>
            </span>
            <span className="ov-timer-switch" aria-hidden="true">
              <span className="bug-switch" />
            </span>
          </button>
        );
      })}
      <button type="button" className="ov-ask" onClick={() => openBugDialog({ kind: "edit", chatId })}>
        Edit…
      </button>
    </>
  );
}
