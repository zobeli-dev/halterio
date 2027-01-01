// The right pane: a surface host (the desktop's `render_right_pane`, T3 Code's right panel).
// Open surfaces are tabs, per session (or per computer on the Computers page); no tab, or
// "+", shows the launcher. The tab strip sits in the titlebar band and leaves 44px at the
// right for the shell's pane toggle; the expand button sits just before that.
//
// The surfaces themselves are in src/ui/surfaces/<name>/, listed in src/ui/surfaces/list.ts.
//
// Not here yet: split view, dragging tabs to reorder.

import { Suspense, useCallback, useLayoutEffect, useMemo, useRef, type KeyboardEvent, type MouseEvent } from "react";
import { useBackend, useSimpleInterface } from "../../app/hooks";
import { useSurfaceContext } from "../surfaces/context";
import { availabilityOf, surfaceById } from "../surfaces/registry";
import { getPane, openInPane, paneActions, takePaneFocusRequest, usePane } from "../surfaces/store";
import type { SurfaceContext, SurfaceContextRef, SurfaceDescriptor, SurfaceParams, SurfaceParamValue } from "../surfaces/types";
import { defaultTabTitle, type SurfaceTab } from "../surfaces/tabs";
import { Button, EmptyState, ErrorBoundary, Icon, IconButton, Spinner } from "../primitives";
import { Launcher } from "./Launcher";
import "./right-pane.css";

interface Shown {
  tab: SurfaceTab;
  surface: SurfaceDescriptor;
}

export function RightPane({ context: ref }: { context: SurfaceContextRef }) {
  const context = useSurfaceContext(ref);
  const key = context.key;
  const pane = usePane(key);
  const strip = useRef<HTMLDivElement>(null);
  const launcherRef = useRef<HTMLDivElement>(null);

  // Tabs whose surface this build does not know were dropped when the store loaded.
  const tabs = useMemo(() => pane.tabs.flatMap((tab): Shown[] => {
    const surface = surfaceById(tab.surface);
    return surface ? [{ tab, surface }] : [];
  }), [pane.tabs]);
  const active = tabs.find((t) => t.tab.key === pane.active);
  const launcherShown = active === undefined;

  // Surfaces that keep their state stay mounted once shown.
  const kept = useRef(new Set<string>());
  if (active?.surface.keepMounted) kept.current.add(active.tab.key);
  for (const k of kept.current) if (!tabs.some((t) => t.tab.key === k)) kept.current.delete(k);

  // Where keyboard focus goes once the next render is on screen: a tab, the showing tab, or the launcher.
  const pendingFocus = useRef<string | null>(null);
  useLayoutEffect(() => {
    const want = pendingFocus.current;
    if (want === null) return;
    pendingFocus.current = null;
    const el =
      want === "launcher"
        ? launcherRef.current
        : want === "selected"
          ? (strip.current?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]') ?? launcherRef.current)
          : document.getElementById(`rp-tab-${want}`);
    el?.focus();
  });

  // The titlebar toggle that opened the pane asks for focus: the launcher takes it, so its
  // one-key shortcuts work at once (the toggle sits after the pane in tab order).
  useLayoutEffect(() => {
    if (takePaneFocusRequest()) launcherRef.current?.focus();
  }, []);

  const select = useCallback((tabKey: string) => paneActions.select(key, tabKey), [key]);
  const backend = useBackend();
  // The latest context, for a close that waits on `confirmClose`.
  const closing = useRef(context);
  closing.current = context;
  const close = useCallback(
    (tabKey: string, viaKeyboard = false) => {
      const go = () => {
        // Keyboard focus follows to whatever shows next.
        if (viaKeyboard) pendingFocus.current = "selected";
        // The surface lets go of what the tab holds (a terminal's shell).
        const tab = getPane(key).tabs.find((t) => t.key === tabKey);
        try {
          if (tab) surfaceById(tab.surface)?.onClose?.({ context: closing.current, params: tab.params, tabKey, backend });
        } catch {
          // Closing the tab matters more.
        }
        paneActions.close(key, tabKey);
      };
      // A surface may hold the tab open (unsaved edits): it asks, then answers.
      const tab = getPane(key).tabs.find((t) => t.key === tabKey);
      const guard = tab ? surfaceById(tab.surface)?.confirmClose : undefined;
      if (!tab || !guard) return go();
      void Promise.resolve(guard({ context: closing.current, key: tabKey, params: tab.params, show: () => paneActions.select(key, tabKey) })).then(
        (ok) => ok && go(),
        () => undefined,
      );
    },
    [key, backend],
  );
  const openLauncher = () => {
    pendingFocus.current = "launcher";
    paneActions.launcher(key);
  };
  const openFromLauncher = (surfaceId: string) => {
    // The launcher is the "+" target: a surface that allows several tabs gets another one.
    // The new tab takes keyboard focus, as a browser's new tab does.
    pendingFocus.current = "selected";
    if (!openInPane(key, surfaceId, { newInstance: true })) pendingFocus.current = null;
  };
  const backFromLauncher = () => {
    const recent = [...pane.visits].reverse().find((k) => tabs.some((t) => t.tab.key === k));
    if (recent === undefined) return;
    pendingFocus.current = recent;
    select(recent);
  };

  // Tabs follow the ARIA pattern: one tab stop, arrows move and select, Delete closes.
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const target = e.target as HTMLElement;
    const at = tabs.findIndex((t) => `rp-tab-${t.tab.key}` === target.id);
    if (at < 0) return;
    if (e.key === "Delete" || e.key === "Backspace") {
      e.preventDefault();
      close(tabs[at]!.tab.key, true);
      return;
    }
    const next = e.key === "ArrowRight" ? at + 1 : e.key === "ArrowLeft" ? at - 1 : e.key === "Home" ? 0 : e.key === "End" ? tabs.length - 1 : -2;
    if (next === -2) return;
    e.preventDefault();
    const tab = tabs[(next + tabs.length) % tabs.length];
    if (!tab) return;
    pendingFocus.current = tab.tab.key;
    select(tab.tab.key);
  };

  // The one tab stop: the showing tab, or the most recent one while the launcher shows.
  const stop = active?.tab.key ?? [...pane.visits].reverse().find((k) => tabs.some((t) => t.tab.key === k)) ?? tabs[0]?.tab.key;

  return (
    <div
      className="rp"
      data-maximized={pane.maximized || undefined}
      onKeyDown={(e) => {
        if (e.key !== "Escape" || !e.shiftKey || e.defaultPrevented) return;
        // Shift+Escape anywhere in the pane collapses an expanded pane; in a surface that
        // keeps the keyboard (a terminal takes Tab) it is the way out, to the showing tab.
        if (pane.maximized) {
          e.preventDefault();
          paneActions.maximize(key, false);
        } else if (active && (e.target as HTMLElement).closest?.(".rp-stage")) {
          e.preventDefault();
          strip.current?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.focus();
        }
      }}
    >
      <div className="rp-head">
        {context.kind === "computer" && (context.device ?? context.cloudComputer) ? (
          <span className="rp-context truncate" title={context.device?.name ?? context.cloudComputer?.name}>
            {context.device?.name ?? context.cloudComputer?.name}
          </span>
        ) : null}
        {tabs.length > 0 ? (
          <div ref={strip} className="rp-tabs" onKeyDown={onKeyDown}>
            {/* Each chip pairs a tab with a separate Close button. Only the tabs belong in the tablist. */}
            <div className="visually-hidden" role="tablist" aria-label="Open surfaces" aria-owns={tabs.map(({ tab }) => `rp-tab-${tab.key}`).join(" ")} />
            {tabs.map(({ tab, surface }) => (
              <TabChip
                key={tab.key}
                tab={tab}
                surface={surface}
                context={context}
                selected={tab.key === active?.tab.key}
                panelShown={tab.key === active?.tab.key || kept.current.has(tab.key)}
                tabStop={tab.key === stop}
                onSelect={select}
                onClose={close}
              />
            ))}
          </div>
        ) : null}
        {tabs.length > 0 ? <IconButton icon="plus" size={24} iconSize={13} label="New tab" pressed={launcherShown} onClick={openLauncher} className="rp-add-tab" /> : null}
        <span className="rp-head-spacer" />
        <IconButton
          icon={pane.maximized ? "collapse-arrows" : "expand-arrows"}
          size={24}
          iconSize={13}
          label={pane.maximized ? "Collapse panel" : "Expand panel"}
          pressed={pane.maximized}
          aria-keyshortcuts="Shift+Escape"
          className="rp-expand"
          onClick={() => paneActions.maximize(key, !pane.maximized)}
        />
      </div>
      <div className="rp-stage">
        {launcherShown ? (
          <Launcher ref={launcherRef} context={context} onOpen={openFromLauncher} onBack={tabs.length > 0 ? backFromLauncher : undefined} />
        ) : null}
        {tabs.map(({ tab, surface }) =>
          tab.key === active?.tab.key || kept.current.has(tab.key) ? (
            <TabPanel key={tab.key} tab={tab} surface={surface} context={context} paneKey={key} active={tab.key === active?.tab.key} onClose={close} />
          ) : null,
        )}
      </div>
    </div>
  );
}

function TabChip({
  tab,
  surface,
  context,
  selected,
  panelShown,
  tabStop,
  onSelect,
  onClose,
}: {
  tab: SurfaceTab;
  surface: SurfaceDescriptor;
  context: SurfaceContext;
  selected: boolean;
  /** Its panel is in the page (showing, or kept mounted): only then may aria-controls point at it. */
  panelShown: boolean;
  tabStop: boolean;
  onSelect: (key: string) => void;
  /** `keepFocus`: focus was in what goes away, so it moves to what shows next. */
  onClose: (key: string, keepFocus?: boolean) => void;
}) {
  // The descriptor is fixed for a tab key, so the hook order is too.
  const info = surface.useTab ? surface.useTab(context, tab.params) : {};
  const title = info.title ?? defaultTabTitle(surface.label, tab);
  // The simpler interface has no header under the tabs to say "Needs you": the chip does.
  const simple = useSimpleInterface();
  const onAuxClick = (e: MouseEvent) => {
    // Middle-click closes, like every tab strip.
    if (e.button === 1) {
      e.preventDefault();
      onClose(tab.key);
    }
  };
  return (
    <div className="rp-tab" data-selected={selected || undefined} onAuxClick={onAuxClick}>
      <button
        id={`rp-tab-${tab.key}`}
        type="button"
        role="tab"
        aria-keyshortcuts="Delete Backspace"
        aria-selected={selected}
        aria-controls={panelShown ? `rp-panel-${tab.key}` : undefined}
        aria-description={info.description}
        title={info.description}
        tabIndex={tabStop ? 0 : -1}
        className="rp-tab-button"
        onClick={() => onSelect(tab.key)}
      >
        <span className="rp-tab-icon">{info.busy ? <Spinner size={11} /> : <Icon name={surface.icon} size={13} />}</span>
        <span className="truncate">{title}</span>
        {info.hint ? <span className="rp-tab-hint">{info.hint}</span> : null}
        {simple && info.attention ? <span className="rp-tab-attention" aria-hidden="true" /> : null}
      </button>
      <button type="button" className="rp-tab-close" tabIndex={-1} aria-label={`Close ${title}`} onClick={() => onClose(tab.key, focusWithinTab(tab.key))}>
        <Icon name="close" size={10} />
      </button>
    </div>
  );
}

function TabPanel({
  tab,
  surface,
  context,
  paneKey,
  active,
  onClose,
}: {
  tab: SurfaceTab;
  surface: SurfaceDescriptor;
  context: SurfaceContext;
  paneKey: string;
  active: boolean;
  onClose: (key: string, keepFocus?: boolean) => void;
}) {
  const availability = availabilityOf(surface, context);
  const Component = surface.component;
  const setParams = useCallback((patch: Partial<SurfaceParams>) => paneActions.setParams(paneKey, tab.key, patch as Record<string, SurfaceParamValue | undefined>), [paneKey, tab.key]);
  // From "Close tab" or the surface itself: focus in the panel moves to what shows next.
  const close = useCallback(() => onClose(tab.key, focusWithinTab(tab.key)), [onClose, tab.key]);
  const tabInfo = useMemo(() => ({ key: tab.key, active }), [tab.key, active]);

  let body;
  if (availability.state !== "available") {
    const reason = availability.state === "unavailable" ? availability.reason : `${surface.label} doesn’t work for this ${context.kind}.`;
    body = (
      <div className="rp-center">
        <Icon name={surface.icon} size={20} className="rp-unavailable-icon" />
        <EmptyState title={`${surface.label} isn’t available here`} description={reason} action={<Button size="sm" variant="subtle" onClick={close}>Close tab</Button>} />
      </div>
    );
  } else {
    body = (
      <ErrorBoundary what={`the ${surface.label.toLowerCase()} tab`} resetKey={`${context.key}/${tab.key}`}>
        <Suspense fallback={<PanelLoading />}>
          <Component context={context} params={tab.params} tab={tabInfo} setParams={setParams} close={close} />
        </Suspense>
      </ErrorBoundary>
    );
  }
  return (
    <div className="rp-slot" role="tabpanel" id={`rp-panel-${tab.key}`} aria-labelledby={`rp-tab-${tab.key}`} hidden={!active}>
      {body}
    </div>
  );
}

/** Whether keyboard focus is in a tab's chip (its button or ✕) or in its panel. */
function focusWithinTab(tabKey: string): boolean {
  const focused = document.activeElement;
  if (!focused) return false;
  const chip = document.getElementById(`rp-tab-${tabKey}`)?.parentElement;
  const panel = document.getElementById(`rp-panel-${tabKey}`);
  return (chip?.contains(focused) ?? false) || (panel?.contains(focused) ?? false);
}

/** While a surface's code loads (its first tab only): a spinner after a short delay. */
function PanelLoading() {
  return (
    <div className="rp-center rp-loading">
      <Spinner size={16} label="Loading" />
    </div>
  );
}
