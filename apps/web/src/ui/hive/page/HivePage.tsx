// The Hive page (H21): "Hive" in the sidebar. What needs the person across all the bugs,
// answered in place (../NeedsYou.tsx), then a card a bug. Nothing here that isn't in a bug's
// Overview; a card opens its bug.

import { useMemo, useRef, useState } from "react";
import { useBackend, useLocalStorageState, useWorkspace } from "../../../app/hooks";
import { usePaneDocks } from "../../../app/layout";
import { navigate } from "../../../app/router";
import { crewWord } from "../../../lib/model/hive";
import { Button, EmptyState, Icon, Menu, ScrollArea, SegmentedControl, toastError, type MenuItem } from "../../primitives";
import { FacePlate } from "../Face";
import { bugMenuItems, openBug } from "../HiveSection";
import { NeedsYou } from "../NeedsYou";
import { openBeside } from "../crewMenu";
import { openBugDialog } from "../store";
import { hivePage, isPageOrder, type BugCard, type PageOrder } from "./page";
import "./hive-page.css";

const ORDER_KEY = "halterio.hive.pageOrder";

export function HivePage() {
  const ws = useWorkspace();
  const [order, setOrder] = useLocalStorageState<PageOrder>(ORDER_KEY, "needs", isPageOrder);
  const page = useMemo(() => hivePage(ws, order), [ws, order]);
  if (!ws.loaded) return null;
  if (page.cards.length === 0) {
    return (
      <EmptyState
        title="No bugs yet"
        description="A bug is an agent that stays: it takes care of one thing, leads a crew of sessions and tells you what needs you."
        action={
          <Button variant="primary" onClick={() => openBugDialog({ kind: "new" })}>
            New bug
          </Button>
        }
      />
    );
  }
  return (
    <ScrollArea className="page">
      <div className="page-column hp">
        <div className="hp-top">
          <h1 className="page-title">Hive</h1>
          <SegmentedControl
            label="Order of the bugs"
            value={order}
            onChange={setOrder}
            options={[
              { value: "needs", label: "Needs you first" },
              { value: "sidebar", label: "Oldest first" },
            ]}
          />
          <Button variant="primary" onClick={() => openBugDialog({ kind: "new" })}>
            New bug
          </Button>
        </div>
        <section className="hp-needs" aria-labelledby="hp-needs">
          <h2 className="page-section-title" id="hp-needs">
            Needs you {page.count > 0 ? <span className="ov-count">{page.count}</span> : null}
          </h2>
          <div className="card hp-list">
            <NeedsYou bugs={page.needs} named onOpenCrew={(bugId, crewId) => void openBeside(bugId, crewId)} onOpenThread={(chatId) => navigate({ name: "session", chatId })} />
          </div>
        </section>
        <section className="page-section" aria-labelledby="hp-bugs">
          <h2 className="page-section-title" id="hp-bugs">
            Bugs <span className="ov-count">{page.cards.length}</span>
          </h2>
          <ul className="hp-grid" role="list">
            {page.cards.map((card) => (
              <Card key={card.row.chatId} card={card} />
            ))}
          </ul>
        </section>
      </div>
    </ScrollArea>
  );
}

const STATUS_CLASS = { working: "running", awaitingInput: "needs-you", errored: "failed", completed: "done", idle: "idle" } as const;

function Card({ card }: { card: BugCard }) {
  const backend = useBackend();
  const paneDocks = usePaneDocks();
  const more = useRef<HTMLButtonElement>(null);
  const [menu, setMenu] = useState<MenuItem[] | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const { row, crew, outcome } = card;
  const { attention, quiet } = row.line;
  return (
    <li className="card hp-card" data-testid={`hive-card-${row.chatId}`}>
      <div className="hp-head">
        <FacePlate species={row.species} hue={row.hue} side={36} pitch={3} status={row.status} />
        <div className="hp-who">
          <button type="button" className="hp-name" onClick={() => openBug(row.chatId, paneDocks)}>
            {row.name}
          </button>
          <div className="hp-line" title={row.tooltip}>
            {attention !== undefined ? <span className="hive-attention">{attention}</span> : null}
            {attention !== undefined && quiet !== undefined ? <span aria-hidden="true">·</span> : null}
            {quiet !== undefined ? <span className="truncate">{quiet}</span> : null}
          </div>
        </div>
        {card.paused ? (
          <Button
            size="sm"
            variant="subtle"
            className="hp-over"
            disabled={busy}
            aria-label={`Resume ${row.name}`}
            onClick={() => {
              setBusy(true);
              backend.hive
                .setPaused(row.chatId, false)
                .catch(toastError)
                .finally(() => setBusy(false));
            }}
          >
            Resume
          </Button>
        ) : null}
        <button ref={more} type="button" className="ov-crew-more hp-over hp-more" aria-label={`More actions for ${row.name}`} aria-haspopup="menu" aria-expanded={menu !== undefined} onClick={() => setMenu(bugMenuItems(row.chatId, backend, backend.workspace.get().hive.find((b) => b.sessionId === row.chatId)))}>
          <Icon name="more-horizontal" size={14} />
        </button>
      </div>
      {crew.length > 0 ? (
        <ul className="hp-crew" role="list" aria-label="Crew">
          {crew.map((c) => {
            const word = crewWord(c.status);
            return (
              <li key={c.chatId}>
                <button type="button" className={`hp-crew-row hp-over sb-status-${STATUS_CLASS[c.status]}`} onClick={() => void openBeside(row.chatId, c.chatId)}>
                  <span className="ov-dot" aria-hidden="true" />
                  <span className="hp-crew-title truncate">{c.title}</span>
                  <span className="hp-crew-word">{word ?? c.age}</span>
                </button>
              </li>
            );
          })}
        </ul>
      ) : null}
      {card.more > 0 ? <div className="hp-rest">{card.more} more</div> : null}
      {outcome ? (
        <div className="hp-outcome">
          <div className="hp-outcome-title truncate" title={outcome.title}>
            {outcome.title}
          </div>
          <div className="hp-outcome-line">{outcome.line ?? "Not measured yet"}</div>
          {outcome.budget ? (
            <>
              <div className="oc-bar" aria-hidden="true" data-spent={outcome.budget.spent || undefined}>
                <span style={{ width: `${outcome.budget.share * 100}%` }} />
              </div>
              <div className="hp-outcome-title">{outcome.budget.line}</div>
            </>
          ) : null}
        </div>
      ) : null}
      <Menu open={menu !== undefined} onClose={() => setMenu(undefined)} anchor={more} placement="bottom-end" width={216} ariaLabel="Bug actions" items={menu ?? []} />
    </li>
  );
}
