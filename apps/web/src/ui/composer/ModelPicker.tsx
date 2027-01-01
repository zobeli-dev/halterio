// The agent / model / effort picker: the desktop's three-column panel (pickers/panel.rs).
//
// - a rail on the left: the favorites star, then one mark per agent; the viewed one wears
//   an accent bar on the rail's edge;
// - the search field over the viewed tab's models in the middle (⌘1…⌘9 pick a row);
// - the selected model's reasoning levels on the right, the default marked, then its other
//   settings and the access mode;
// - Standard and Fast along the bottom when the model has a fast mode, and its on/off options
//   (Ultracode, Thinking) at the bottom's right end, each drawn as a JSX tag: `ultracode` with a
//   dashed underline when off, `<ultracode/>` on an amber wash when on.
//
// The card keeps one height while it is open: switching models or agents only moves rows
// inside it. Picking a model keeps it open, so effort can be set right after.

import { useEffect, useId, useLayoutEffect, useMemo, useReducer, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { useBackend } from "../../app/hooks";
import { useCompact } from "../../app/layout";
import type { DeviceCatalog, Loadable } from "../../lib/backend/backend";
import type { ChatConfig, HarnessDescriptor, HarnessId, Model } from "../../lib/model/types";
import { agentName } from "../../lib/model/view";
import { constantStore, useStore, type ReadableStore } from "../../lib/store";
import { AgentMark, Dialog, Icon, IconButton, Popover, Spinner, Tooltip } from "../primitives";
import {
  accessModes,
  accessMode,
  ambiguousLabels,
  effortLevels,
  fastMode,
  isFavorite,
  jumpIndex,
  loadFavorites,
  modelRows,
  optionChoice,
  railAgents,
  saveFavorites,
  selectedModel,
  settingOptions,
  stepIndex,
  switchOptions,
  switchValues,
  toggleFavorite,
  upgradeUltracode,
  withAccess,
  withHarness,
  withModel,
  withOption,
  type FavoriteModel,
  type ModelRow,
} from "./logic";

const NO_MODELS: ReadableStore<Loadable<Model[]>> = constantStore({ status: "idle" });
const NO_AGENTS: ReadableStore<Loadable<HarnessDescriptor[]>> = constantStore({ status: "idle" });
const MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
const storage = (): Storage | undefined => {
  try {
    return window.localStorage;
  } catch {
    return undefined;
  }
};

export interface ModelPickerProps {
  /** The computer whose agents and models fill the picker. Undefined: none chosen yet. */
  deviceId: string | undefined;
  deviceName?: string;
  config: ChatConfig;
  onChange: (config: ChatConfig) => void;
}

export function ModelPicker({ deviceId, deviceName, config: saved, onChange }: ModelPickerProps) {
  const backend = useBackend();
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const compact = useCompact();
  const room = useRoom(anchor, open && !compact);
  const catalog = deviceId !== undefined ? backend.catalog(deviceId) : undefined;
  const agents = useStore(catalog ? catalog.agents : NO_AGENTS);
  const models = useStore(catalog ? catalog.models(saved.harness) : NO_MODELS);
  const model = selectedModel(models.data, saved);
  const config = upgradeUltracode(saved, model);
  const agentLadder = agents.data?.find((a) => a.id === config.harness)?.reasoningLevels ?? [];
  const levels = effortLevels(model, agentLadder, config);
  const effort = levels.find((l) => l.selected)?.label ?? null;
  const usable = railAgents(agents.data ?? [], config.harness);

  const title =
    model?.label ??
    (agents.status === "ready" && usable.length === 0
      ? "No agents available"
      : models.status === "loading" || models.status === "idle"
        ? config.model ?? (catalog ? "Loading models…" : agentName(config.harness))
        : (config.model ?? "Select model"));

  const name = agents.data?.find((a) => a.id === config.harness)?.name ?? agentName(config.harness);
  const summary = `${name}, ${title}${effort ? ` ${effort} effort` : ""}`;
  const close = () => setOpen(false);

  const trigger = (
    <button
      ref={anchor}
      type="button"
      className="cmp-model"
      aria-haspopup="dialog"
      aria-expanded={open}
      aria-label={`Agent and model: ${summary}`}
      disabled={!catalog}
      onClick={(event) => {
        event.currentTarget.focus({ preventScroll: true });
        setOpen(!open);
      }}
    >
      <AgentMark agent={config.harness} size={14} />
      <span className="truncate cmp-model-name">{title}</span>
      {effort ? <span className="cmp-model-effort"> {effort}</span> : null}
    </button>
  );

  const panel = catalog ? (
    <Panel catalog={catalog} agents={agents} deviceName={deviceName} config={config} onChange={onChange} height={room} onClose={close} />
  ) : null;
  return (
    <>
      {catalog ? trigger : <Tooltip label="Choose a computer first" side="top">{trigger}</Tooltip>}
      {compact ? (
        <Dialog panel open={open} onClose={close} title="Agent and model" width={552}>{panel}</Dialog>
      ) : (
        <Popover open={open} onClose={close} anchor={anchor} placement="top-end" width={552} className="mp" ariaLabel="Agent and model">
          {panel}
        </Popover>
      )}
    </>
  );
}

/** The card's height: 392px at most, capped by the larger space above or below the trigger (panel.rs `PANEL_HEIGHT`). */
function useRoom(anchor: RefObject<HTMLElement | null>, open: boolean): number {
  const measure = () => {
    const box = anchor.current?.getBoundingClientRect();
    if (!box) return PANEL_HEIGHT;
    const gap = 6 + 8;
    return Math.max(MIN_HEIGHT, Math.min(PANEL_HEIGHT, Math.max(box.top - gap, window.innerHeight - box.bottom - gap)));
  };
  const [room, setRoom] = useState(PANEL_HEIGHT);
  useLayoutEffect(() => {
    if (!open) return;
    const update = () => setRoom(measure());
    update();
    window.addEventListener("resize", update);
    return () => window.removeEventListener("resize", update);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `measure` reads the ref
  }, [open]);
  return room;
}

const PANEL_HEIGHT = 392;
const MIN_HEIGHT = 240;

/** Each agent's model list, live, for the agents in `ids`. Subscribing starts the load. */
function useModelLists(catalog: DeviceCatalog, ids: readonly HarnessId[]): Map<HarnessId, Loadable<Model[]>> {
  const key = ids.join(",");
  // eslint-disable-next-line react-hooks/exhaustive-deps -- `key` stands for `ids`
  const stores = useMemo(() => ids.map((id) => [id, catalog.models(id)] as const), [catalog, key]);
  const [, bump] = useReducer((n: number) => n + 1, 0);
  useEffect(() => {
    const stops = stores.map(([, store]) => store.subscribe(bump));
    bump();
    return () => stops.forEach((stop) => stop());
  }, [stores]);
  return new Map(stores.map(([id, store]) => [id, store.get()]));
}

// ───────────────────────────── the panel ─────────────────────────────

interface PanelProps {
  catalog: DeviceCatalog;
  agents: Loadable<HarnessDescriptor[]>;
  deviceName?: string;
  config: ChatConfig;
  onChange: (config: ChatConfig) => void;
  height: number;
  onClose: () => void;
}

function Panel({ catalog, agents, deviceName, config, onChange, height, onClose }: PanelProps) {
  const listId = useId();
  const search = useRef<HTMLInputElement>(null);
  const [favorites, setFavorites] = useState<FavoriteModel[]>(() => loadFavorites(storage()));
  // The favorites tab when stars exist (t3's initial selection), else the agent's own.
  const [view, setView] = useState<"favorites" | HarnessId>(() => (favorites.length > 0 ? "favorites" : config.harness));
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState<string | undefined>(undefined);

  const rail = useMemo(() => railAgents(agents.data ?? [], config.harness), [agents.data, config.harness]);
  const shown = useMemo(() => {
    const ids = new Set<HarnessId>([config.harness]);
    if (view === "favorites") {
      for (const f of favorites) if (rail.some((a) => a.id === f.harness)) ids.add(f.harness);
    } else ids.add(view);
    return [...ids];
  }, [config.harness, view, favorites, rail]);
  const lists = useModelLists(catalog, shown);
  const rows = useMemo(() => modelRows(query, view, rail, (h) => lists.get(h)?.data, favorites), [query, view, rail, lists, favorites]);
  const twins = useMemo(() => ambiguousLabels(rows), [rows]);

  const current = lists.get(config.harness);
  const model = selectedModel(current?.data, config);
  const isSelected = (row: ModelRow) => row.harness === config.harness && row.model.id === model?.id;
  const selectedIndex = rows.findIndex(isSelected);

  useEffect(() => {
    setActive(selectedIndex >= 0 ? selectedIndex : 0);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- restart the cursor when the list changes
  }, [view, query, rows.length]);
  useEffect(() => {
    document.getElementById(`${listId}-${active}`)?.scrollIntoView({ block: "nearest" });
  }, [active, listId]);

  const star = (row: ModelRow) => {
    // Removing a favorite removes the focused button along with it.
    if (view === "favorites") search.current?.focus({ preventScroll: true });
    const next = toggleFavorite(favorites, row.harness, row.model.id);
    setFavorites(next);
    saveFavorites(storage(), next);
  };
  const pick = (row: ModelRow) => onChange(withModel(config, row.harness, row.model));
  const viewAgent = (harness: HarnessId) => {
    setView(harness);
    onChange(withHarness(config, harness));
  };

  const tabs: ("favorites" | HarnessId)[] = ["favorites", ...rail.map((a) => a.id)];
  const moveTab = (delta: number) => {
    const next = tabs[stepIndex(Math.max(0, tabs.indexOf(view)), tabs.length, delta)];
    if (next === undefined) return;
    if (next === "favorites") setView("favorites");
    else viewAgent(next);
    document.getElementById(`${listId}-tab-${next}`)?.focus();
  };

  const onSearchKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.nativeEvent.isComposing) return;
    if (e.key === "ArrowDown") setActive(stepIndex(active, rows.length, 1));
    else if (e.key === "ArrowUp") setActive(stepIndex(active, rows.length, -1));
    else if (e.key === "Enter") {
      const row = rows[active];
      if (row) pick(row);
    } else return;
    e.preventDefault();
  };

  // ⌘1…⌘9 pick a row wherever focus is in the card.
  const onCardKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const jump = jumpIndex(e, MAC);
    const row = jump === undefined ? undefined : rows[jump];
    if (jump === undefined || !row) return;
    e.preventDefault();
    setActive(jump);
    pick(row);
  };

  const viewedList = view === "favorites" ? undefined : lists.get(view);
  const refresh = () => {
    if (view === "favorites") return;
    setRefreshing(true);
    setRefreshError(undefined);
    catalog
      .refreshModels(view)
      .catch((e: unknown) => setRefreshError(e instanceof Error ? e.message : "Couldn’t refresh the models."))
      .finally(() => setRefreshing(false));
  };
  const loading = view === "favorites" ? shown.some((h) => lists.get(h)?.status === "loading") : viewedList?.status === "loading" || viewedList?.status === "idle";
  const failure = refreshError ?? (viewedList?.status === "error" ? viewedList.error?.message : undefined);

  if (agents.status === "error") {
    return (
      <div className="mp-empty" role="alert">
        {agents.error?.message ?? "Couldn’t load the agents."}
        <button type="button" className="mp-done" onClick={onClose}>Done</button>
      </div>
    );
  }
  if (agents.status === "ready" && rail.length === 0) {
    return (
      <div className="mp-empty">
        <Icon name="terminal" size={20} />
        <span className="mp-empty-title">No agents available</span>
        <span>Enable an installed agent in Settings → Providers on {deviceName ?? "this computer"}, or install an agent CLI there.</span>
        <button type="button" className="mp-done" onClick={onClose}>Done</button>
      </div>
    );
  }

  let note: string | undefined;
  if (rows.length > 0) note = undefined;
  else if (query.trim() !== "") note = "No models found";
  else if (view === "favorites") note = "No starred models yet — hit a row’s star";
  else if (failure) note = undefined;
  else if (loading || agents.status !== "ready") note = "Loading models…";
  else note = "No models available";

  const fast = fastMode(model, config.modelOptions);
  const switches = switchOptions(model);
  return (
    <div className="mp-card" style={{ ["--mp-h" as string]: `${height}px` }} onKeyDown={onCardKey}>
      <div className="mp-body">
        <div
          className="mp-rail"
          role="tablist"
          aria-label="Agents"
          aria-orientation="vertical"
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") moveTab(1);
            else if (e.key === "ArrowUp") moveTab(-1);
            else return;
            e.preventDefault();
          }}
        >
          <RailTab id={`${listId}-tab-favorites`} label="Favorites" selected={view === "favorites"} onSelect={() => setView("favorites")}>
            <Icon name="star-bold" size={15} />
          </RailTab>
          <span className="mp-rail-rule" aria-hidden="true" />
          {rail.map((a) => (
            <RailTab key={a.id} id={`${listId}-tab-${a.id}`} label={a.name} selected={view === a.id} onSelect={() => viewAgent(a.id)}>
              <AgentMark agent={a.id} size={16} />
            </RailTab>
          ))}
        </div>

        <div className="mp-main">
          <div className="mp-search">
            <Icon name="magnifer" size={14} />
            <input
              ref={search}
              data-autofocus=""
              className="mp-search-input"
              value={query}
              placeholder="Search…"
              aria-label={view === "favorites" ? "Search starred models" : `Search ${agentName(view)} models`}
              role="combobox"
              aria-autocomplete="list"
              aria-expanded={rows.length > 0}
              aria-controls={rows.length > 0 ? listId : undefined}
              aria-activedescendant={rows[active] ? `${listId}-${active}` : undefined}
              autoComplete="off"
              spellCheck={false}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={onSearchKey}
            />
            {loading || refreshing ? <Spinner size={12} label="Loading models" /> : null}
            {query ? (
              <IconButton icon="close" label="Clear model search" size={24} onClick={() => {
                setQuery("");
                search.current?.focus({ preventScroll: true });
              }} />
            ) : view !== "favorites" ? (
              <IconButton icon="refresh" label={refreshing ? "Refreshing models" : "Refresh models"} size={24} tooltipSide="top" disabled={refreshing} onClick={refresh} />
            ) : null}
            <button type="button" className="mp-done" onClick={onClose}>Done</button>
          </div>
          {failure ? (
            <div className="mp-alert" role="alert">
              {failure}
            </div>
          ) : null}
          <div className="mp-list">
            {note ? <div className="mp-note" role="status">{note}</div> : null}
            {/* Star buttons share a row with each option, but must be independent of the listbox. */}
            {rows.length > 0 ? (
              <div id={listId} role="listbox" aria-label="Models" className="visually-hidden" aria-owns={rows.map((_, i) => `${listId}-${i}`).join(" ")} />
            ) : null}
            {rows.map((row, i) => {
              const selected = isSelected(row);
              const starred = isFavorite(favorites, row.harness, row.model.id);
              const detail = twins.has(row.model.label) ? row.model.description?.trim() : undefined;
              return (
                <div
                  key={`${row.harness}:${row.model.id}`}
                  className="mp-row"
                  data-selected={selected ? "" : undefined}
                  data-active={i === active ? "" : undefined}
                  onPointerMove={() => i !== active && setActive(i)}
                >
                  <div
                    className="mp-choice"
                    id={`${listId}-${i}`}
                    role="option"
                    aria-selected={selected}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => {
                      setActive(i);
                      pick(row);
                    }}
                  >
                    <AgentMark agent={row.harness} size={14} />
                    <span className="truncate mp-row-label">{row.model.label}</span>
                    {detail ? <span className="truncate mp-row-detail">{detail}</span> : null}
                    {selected ? <Icon name="check" size={13} className="mp-row-check" /> : null}
                  </div>
                  <button
                    type="button"
                    tabIndex={i === active ? 0 : -1}
                    className="mp-star"
                    data-on={starred ? "" : undefined}
                    aria-label={starred ? `Unstar ${row.model.label}` : `Star ${row.model.label}`}
                    aria-pressed={starred}
                    onClick={() => star(row)}
                  >
                    <Icon name={starred ? "star-bold" : "star"} size={13} />
                  </button>
                  {i < 9 ? (
                    <kbd className="mp-kbd" aria-hidden="true">
                      {MAC ? `⌘${i + 1}` : `Ctrl ${i + 1}`}
                    </kbd>
                  ) : null}
                </div>
              );
            })}
          </div>
        </div>

        <Side config={config} model={model} agent={rail.find((a) => a.id === config.harness)} onChange={onChange} />
      </div>
      {fast || switches.length > 0 ? (
        <div className="mp-footer">
          {fast ? (
          <div className="mp-speed" role="radiogroup" aria-label="Speed">
            {[false, true].map((on) => (
              <button
                key={on ? "fast" : "standard"}
                type="button"
                role="radio"
                aria-checked={fast.fast === on}
                className="mp-speed-seg"
                onClick={() => fast.fast !== on && onChange(withOption(config, model, fast.optionId, on ? fast.on : fast.off))}
              >
                {on ? <Icon name={fast.fast ? "fast-tier-bold" : "fast-tier"} size={12} className="mp-speed-icon" /> : null}
                {on ? "Fast" : "Standard"}
              </button>
            ))}
          </div>
          ) : null}
          {switches.map((option) => {
            const values = switchValues(option);
            if (!values) return null;
            const on = optionChoice(option, config.modelOptions) === values.on;
            return (
              <button
                key={option.id}
                type="button"
                role="switch"
                aria-checked={on}
                aria-label={option.label}
                className="mp-tag"
                onClick={() => onChange(withOption(config, model, option.id, on ? values.off : values.on))}
              >
                {on ? <span className="mp-tag-bracket" data-side="open">&lt;</span> : null}
                <span className="mp-tag-name">{option.label.toLowerCase().replace(/\s+/g, "")}</span>
                {on ? <span className="mp-tag-bracket" data-side="close">/&gt;</span> : null}
              </button>
            );
          })}
        </div>
      ) : null}
    </div>
  );
}

function RailTab({ id, label, selected, onSelect, children }: { id: string; label: string; selected: boolean; onSelect: () => void; children: ReactNode }) {
  return (
    <Tooltip label={label} side="top">
      <button id={id} type="button" role="tab" aria-selected={selected} aria-label={label} tabIndex={selected ? 0 : -1} className="mp-tab" onClick={onSelect}>
        {children}
      </button>
    </Tooltip>
  );
}

// ───────────────────────────── the right column ─────────────────────────────

interface SideProps {
  config: ChatConfig;
  model: Model | undefined;
  agent: HarnessDescriptor | undefined;
  onChange: (config: ChatConfig) => void;
}

function Side({ config, model, agent, onChange }: SideProps) {
  const agentLadder = agent?.reasoningLevels ?? [];
  const [expanded, setExpanded] = useState<string | null>(null);
  const levels = effortLevels(model, agentLadder, config);
  const fromOption = levels.length > 0 && (model?.reasoningLevels.length ?? 0) === 0 && agentLadder.length === 0;
  const options = settingOptions(model, fromOption);
  const access = accessMode(config);
  const modes = accessModes(agent, access);
  return (
    <div className="mp-side">
      <div className="mp-side-head">
        <span className="mp-side-title">{levels.length > 0 ? "Reasoning" : "Settings"}</span>
        {model ? <span className="truncate mp-side-model">{model.label}</span> : null}
      </div>
      <div className="mp-side-scroll">
        {levels.length > 0 ? (
          <div role="radiogroup" aria-label="Reasoning effort" className="mp-levels">
            {levels.map((level) => (
              <button key={level.label} type="button" role="radio" aria-checked={level.selected} className="mp-level" onClick={() => !level.selected && onChange(level.pick(config))}>
                <span className="truncate mp-level-label">{level.label}</span>
                {level.isDefault ? <span className="mp-default">Default</span> : null}
                <span className="mp-level-check">{level.selected ? <Icon name="check" size={14} /> : null}</span>
              </button>
            ))}
          </div>
        ) : null}
        <div className="mp-settings" data-ruled={levels.length > 0 ? "" : undefined}>
          {options.map((option) => {
            const chosen = optionChoice(option, config.modelOptions);
            return (
              <OptionRow
                key={option.id}
                label={option.label}
                value={option.choices.find((c) => c.id === chosen)?.label ?? chosen}
                open={expanded === option.id}
                onToggle={() => setExpanded(expanded === option.id ? null : option.id)}
                choices={option.choices.map((c) => ({ id: c.id, label: c.label, isDefault: c.id === option.defaultChoice }))}
                chosen={chosen}
                onChoose={(id) => {
                  onChange(withOption(config, model, option.id, id));
                  setExpanded(null);
                }}
              />
            );
          })}
          <OptionRow
            label="Access"
            value={access.label}
            open={expanded === "access"}
            onToggle={() => setExpanded(expanded === "access" ? null : "access")}
            choices={modes.map((m) => ({ id: m.id, label: m.label, description: m.description }))}
            chosen={access.id}
            onChoose={(id) => {
              const next = modes.find((m) => m.id === id);
              if (next) onChange(withAccess(config, next));
              setExpanded(null);
            }}
          />
        </div>
      </div>
    </div>
  );
}

interface OptionRowProps {
  label: string;
  value: string;
  open: boolean;
  onToggle: () => void;
  choices: { id: string; label: string; description?: string; isDefault?: boolean }[];
  chosen: string;
  onChoose: (id: string) => void;
}

function OptionRow({ label, value, open, onToggle, choices, chosen, onChoose }: OptionRowProps) {
  const listId = useId();
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const rows = Array.from(e.currentTarget.querySelectorAll<HTMLElement>('[role="radio"]'));
    const at = rows.indexOf(document.activeElement as HTMLElement);
    rows[stepIndex(at < 0 ? 0 : at, rows.length, e.key === "ArrowDown" ? 1 : -1)]?.focus();
    e.preventDefault();
  };
  return (
    <>
      <button type="button" className="cmp-picker-row" aria-expanded={open} aria-controls={open ? listId : undefined} onClick={onToggle}>
        <span className="truncate">{label}</span>
        <span className="cmp-picker-row-value truncate">{value}</span>
        <Icon name="alt-arrow-down" size={12} className="cmp-picker-row-caret" />
      </button>
      {open ? (
        <div id={listId} role="radiogroup" aria-label={label} className="cmp-picker-choices" onKeyDown={onKeyDown}>
          {choices.map((c) => (
            <button key={c.id} type="button" role="radio" aria-checked={c.id === chosen} className="cmp-picker-choice" onClick={() => onChoose(c.id)}>
              <span className="cmp-picker-choice-text">
                <span>{c.label}</span>
                {c.description ? <span className="cmp-picker-choice-desc">{c.description}</span> : null}
              </span>
              {c.isDefault ? <span className="mp-default">Default</span> : null}
              {c.id === chosen ? <Icon name="check" size={12} /> : null}
            </button>
          ))}
        </div>
      ) : null}
    </>
  );
}

