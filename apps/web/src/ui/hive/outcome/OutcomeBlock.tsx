// The outcome in a bug's Overview (H20, docs/design/hive.md §10): the number now, where it came
// from and where it should get to, its trend, this week's budget, when it was last measured and
// what went wrong, and what the person can do. What it asks is a "Needs you" line, first of
// them (../NeedsYou.tsx). A bug without one has a quiet way to ask it for a proposal.

import { useState } from "react";
import { useBackend, useWorkspace } from "../../../app/hooks";
import { setCompactPane } from "../../../app/layout";
import { navigate, useRoute } from "../../../app/router";
import type { Loadable } from "../../../lib/backend/backend";
import { TRACK_PREFILL, budgetLine, budgetOf, dayOf, everyWords, latestValue, outcomeValue, targetWords, turnsUsed, type HiveOutcome } from "../../../lib/model/hive-outcome";
import { formatTimeAgo, keepsOutcomes } from "../../../lib/model/view";
import { constantStore, useStore } from "../../../lib/store";
import { prefillComposer } from "../../composer/prefill";
import { Button } from "../../primitives";
import { contextKey } from "../../surfaces/context";
import { paneActions } from "../../surfaces/store";
import { changeOutcome } from "./actions";
import { openOutcomeDialog } from "./dialog";
import { TrendChart } from "./TrendChart";
import "./outcome.css";

const NOT_ASKED = constantStore<Loadable<{ outcome: HiveOutcome | null }>>({ status: "idle" });

/** The bug's outcome: its row's, else what its host answers. `shown` false: its host keeps none (an older one), so nothing of it shows. */
export function useBugOutcome(chatId: string): { shown: boolean; outcome: HiveOutcome | undefined; loading: boolean } {
  const backend = useBackend();
  const row = useWorkspace((ws) => ws.hiveOutcomes.find((o) => o.sessionId === chatId));
  const shown = useWorkspace((ws) => {
    const s = ws.byId.get(chatId);
    return s !== undefined && keepsOutcomes(ws.deviceById.get(s.deviceId));
  });
  const asked = useStore(shown && !row ? backend.hive.outcome(chatId) : NOT_ASKED);
  return { shown, outcome: row ?? asked.data?.outcome ?? undefined, loading: !row && asked.status === "loading" };
}

export function OutcomeBlock({ chatId, outcome }: { chatId: string; outcome: HiveOutcome | undefined }) {
  return outcome ? <OutcomeCard chatId={chatId} outcome={outcome} /> : <TrackNumber chatId={chatId} />;
}

function OutcomeCard({ chatId, outcome: o }: { chatId: string; outcome: HiveOutcome }) {
  const backend = useBackend();
  const now = useWorkspace((ws) => ws.now);
  const [busy, setBusy] = useState(false);
  const today = dayOf(now);
  const value = latestValue(o);
  const last = o.points[o.points.length - 1];
  const budget = budgetOf(o);
  const used = turnsUsed(o, today);
  const from = o.baseline !== undefined && o.points.length > 1 ? `from ${outcomeValue(o, o.baseline)}` : undefined;
  const aim = [from, targetWords(o)].filter((x) => x !== undefined).join(" · ");
  const measured = o.measuring ? "Measuring now…" : last ? `Measured ${formatTimeAgo(last.at, now)} ago, ${everyWords(o.every)}` : `Not measured yet, ${everyWords(o.every)}`;
  if (o.status === "proposed") {
    return (
      <section className="oc-card" aria-label={`Outcome: ${o.title}`} data-testid="hive-outcome">
        <div className="oc-title">{o.title}</div>
        {o.why !== undefined ? <p className="oc-why">{o.why}</p> : null}
        <p className="oc-note">Nothing runs until you approve how it’s measured.</p>
        <div className="oc-actions">
          <Button size="sm" variant="subtle" onClick={() => openOutcomeDialog({ kind: "approve", chatId, outcome: o })}>
            Review…
          </Button>
        </div>
      </section>
    );
  }
  return (
    <section className="oc-card" aria-label={`Outcome: ${o.title}`} data-testid="hive-outcome">
      <div className="oc-title">{o.title}</div>
      <div className="oc-now">
        {value !== undefined ? <span className="oc-value">{outcomeValue(o, value)}</span> : null}
        {aim !== "" ? <span className="oc-aim">{aim}</span> : null}
      </div>
      <TrendChart outcome={o} />
      {budget !== undefined ? (
        <div className="oc-budget">
          <div className="oc-budget-line">
            <span>Budget</span>
            <span>{budgetLine(o, today)}</span>
          </div>
          <div className="oc-bar" role="meter" aria-label="Turns used this week" aria-valuemin={0} aria-valuemax={budget} aria-valuenow={Math.min(used, budget)} aria-valuetext={budgetLine(o, today)} data-spent={used >= budget || undefined}>
            <span style={{ width: `${budget > 0 ? Math.min(100, (used / budget) * 100) : 100}%` }} />
          </div>
          <p className="oc-note">{used >= budget ? "It starts no more work this week. Messages from you still go through." : `At ${budget} it stops starting work and asks you. Messages from you still go through.`}</p>
        </div>
      ) : null}
      <p className="oc-note" role="status">
        {measured}
      </p>
      {o.failure !== undefined ? <p className="oc-problem">The last try failed: {o.failure}</p> : null}
      <div className="oc-actions">
        <Button size="sm" variant="subtle" onClick={() => openOutcomeDialog({ kind: "goal", chatId, outcome: o })}>
          {o.target === undefined ? "Set goal…" : "Edit goal…"}
        </Button>
        <Button
          size="sm"
          variant="subtle"
          disabled={busy || o.measuring}
          onClick={() => {
            setBusy(true);
            void changeOutcome(backend, chatId, o, "measure").finally(() => setBusy(false));
          }}
        >
          Measure now
        </Button>
        <Button size="sm" onClick={() => openOutcomeDialog({ kind: "end", chatId, outcome: o })}>
          End outcome…
        </Button>
      </div>
    </section>
  );
}

/** "Track a number…": asks the bug for a proposal, in its composer when that is empty, for the person to send. */
function TrackNumber({ chatId }: { chatId: string }) {
  const route = useRoute();
  return (
    <button
      type="button"
      className="ov-ask oc-track"
      data-testid="hive-outcome-track"
      onClick={() => {
        // As the Schedule's own ask (ScheduleBlock.tsx): uncover the composer, then fill it.
        if (route.name === "session") paneActions.maximize(contextKey({ chatId: route.chatId }), false);
        setCompactPane(null);
        navigate({ name: "session", chatId });
        setTimeout(() => prefillComposer(chatId, TRACK_PREFILL), 0);
      }}
    >
      Track a number…
    </button>
  );
}
