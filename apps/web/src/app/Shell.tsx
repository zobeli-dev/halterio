// The desktop's layout in a page: a titlebar strip over three flush columns (sidebar,
// conversation, right pane). The shell owns layout, routing and chrome; everything inside
// a column belongs to a feature folder under src/ui.

import { Suspense, lazy, useEffect, useLayoutEffect, useRef, type CSSProperties } from "react";
import { connectionNotice } from "../lib/backend/backend";
import { constantStore, useStore } from "../lib/store";
import { Composer } from "../ui/composer/Composer";
import { AccountLockBanner } from "../ui/account/AccountLockBanner";
import { NewSession } from "../ui/new-session/NewSession";
import { AgentMark, EmptyState, ErrorBoundary, IconButton, PanelGlyph, Resizer, Spinner, ToastHost } from "../ui/primitives";
import { Sidebar } from "../ui/sidebar/Sidebar";
import { FacePlate } from "../ui/hive/Face";
import { HiveDialogs } from "../ui/hive/HiveDialogs";
import { bugFace } from "../ui/hive/logic";
import { contextKey } from "../ui/surfaces/context";
import { closeComputerPane } from "../ui/surfaces/open";
import { paneActions, requestPaneFocus, useActiveSurface, usePane, usePaneComputer, useWantsWidth } from "../ui/surfaces/store";
import type { SurfaceContextRef } from "../ui/surfaces/types";
import { Transcript } from "../ui/transcript/Transcript";
import { useBackend } from "./backend-context";
import { titleWithCount } from "../lib/notify/rule";
import { useSessionView, useWorkspace } from "./hooks";
import { useBrowserNotifications, useNeedsYouCount } from "./notifications";
import { RIGHT_PANE, SIDEBAR, getCompactPane, paneAcrossTiers, setCompactPane, setDrawerOpen, setLayout, useCompactPane, useDrawerOpen, useLayout, useShellLayout, widenForSurface, type LayoutState } from "./layout";
import { Link, goBack, goForward, navigate, useRoute, type Route } from "./router";
import "./shell.css";

const NO_CLOUD_LIST = constantStore<{ data?: readonly { deviceId?: string }[] }>({});

// Surfaces a person reaches after the first paint load on demand.
const RightPane = lazy(() => import("../ui/right-pane/RightPane").then((m) => ({ default: m.RightPane })));
const HivePage = lazy(() => import("../ui/hive/page/HivePage").then((m) => ({ default: m.HivePage })));
const ComputersPage = lazy(() => import("../ui/computers/ComputersPage").then((m) => ({ default: m.ComputersPage })));
const AccountSettings = lazy(() => import("../ui/settings/AccountSettings").then((m) => ({ default: m.AccountSettings })));
const AppearanceSettings = lazy(() => import("../ui/settings/AppearanceSettings").then((m) => ({ default: m.AppearanceSettings })));
const NotificationSettings = lazy(() => import("../ui/settings/NotificationSettings").then((m) => ({ default: m.NotificationSettings })));
const IntegrationsSettings = lazy(() => import("../ui/settings/IntegrationsSettings").then((m) => ({ default: m.IntegrationsSettings })));
const ScreenPage = lazy(() => import("../ui/surfaces/cloud-screen/ScreenPage"));

/** The signed-in app: the shell, or a Cloud computer's screen filling the window (no shell around it). */
export function Shell() {
  const route = useRoute();
  if (route.name === "screen") {
    return (
      <Suspense fallback={<PageLoading />}>
        <ErrorBoundary what="this page">
          <ScreenPage key={`${route.computerId}/${route.view}`} computerId={route.computerId} view={route.view} />
        </ErrorBoundary>
      </Suspense>
    );
  }
  return <AppShell />;
}

function AppShell() {
  const backend = useBackend();
  const route = useRoute();
  const layout = useLayout();
  // The tier (layout.ts `shellLayout`): on a phone the sidebar is a drawer and the right pane
  // covers the conversation; on a tablet the sidebar is a drawer and the pane slides over the
  // conversation; on a desktop the sidebar docks, and the pane docks when both fit.
  const shape = useShellLayout();
  const compact = shape.tier === "phone";
  const drawerMode = shape.sidebar === "drawer";
  const drawerOpen = useDrawerOpen() && drawerMode;
  const drawer = useRef<HTMLElement>(null);
  const sidebarToggle = useRef<HTMLButtonElement>(null);
  /** The sidebar as a column beside the conversation (desktops only). */
  const sidebarColumn = shape.sidebarWidth > 0;
  const chatId = route.name === "session" ? route.chatId : undefined;
  const session = useSessionView(chatId);
  // H19: you talk to the bug, in its own session and in its other conversations.
  const face = useWorkspace((ws) => (chatId !== undefined ? bugFace(ws, chatId) : undefined));
  // The right pane is about the open session, or, on the Computers page, a computer that
  // `openSurface(…, { computer })` opened it for.
  const paneComputer = usePaneComputer();
  const computerKnown = useWorkspace((ws) => paneComputer !== null && ws.deviceById.has(paneComputer));
  // A Cloud computer the edge lists is a computer too, paired with a computer of yours or not.
  const cloudKnown = useStore(route.name === "computers" && paneComputer !== null ? backend.screen.computers : NO_CLOUD_LIST, (l) => l.data?.some((c) => c.deviceId === paneComputer) ?? false);
  const paneRef: SurfaceContextRef | undefined = chatId !== undefined ? { chatId } : route.name === "computers" && paneComputer !== null && (computerKnown || cloudKnown) ? { computer: paneComputer } : undefined;
  const paneKey = paneRef ? contextKey(paneRef) : undefined;
  const compactPane = useCompactPane();
  const paneOpen = paneRef !== undefined && (compact ? compactPane === paneKey : layout.rightPaneOpen);
  const paneMaximized = usePane(paneKey ?? "").maximized && paneOpen;
  // On a phone an open pane always covers the conversation; the saved choice is kept for wide windows.
  const maximized = paneOpen && (compact || paneMaximized);
  /** Open over part of the conversation (no room beside it), under a scrim that closes it. */
  const overlay = paneOpen && !maximized && shape.pane === "overlay";
  useWidenForSurface(paneOpen && !maximized ? paneKey : undefined, layout, shape.paneRoom);
  const paneFit = shape.paneFit;
  usePaneAcrossTiers(compact, paneKey);
  const anyWorking = useWorkspace((ws) => ws.sessions.some((s) => !s.settled && s.indicator === "working"));
  const notice = useStore(backend.connection, connectionNotice);

  // The drawer closes once it has done its job: on any navigation, and when the window
  // crosses a tier (a docked sidebar takes over at a desktop's width).
  const routeKey = route.name === "session" ? `session:${route.chatId}` : route.name;
  useEffect(() => setDrawerOpen(false), [routeKey, shape.tier]);
  useLayoutEffect(() => {
    const panel = drawer.current;
    if (!drawerOpen || !panel) return;
    // Enter the navigation without opening a phone's keyboard in the search field.
    panel.querySelector<HTMLElement>("nav button, nav a")?.focus({ preventScroll: true });
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented && !e.isComposing && !document.querySelector("dialog[open]")) setDrawerOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      if (panel.contains(document.activeElement) || document.activeElement === document.body) sidebarToggle.current?.focus({ preventScroll: true });
    };
  }, [drawerOpen]);
  const sidebarShown = drawerMode ? drawerOpen : layout.sidebarOpen;
  const toggleSidebar = () => (drawerMode ? setDrawerOpen(!drawerOpen) : setLayout({ sidebarOpen: !layout.sidebarOpen }));

  const hidePane = () => {
    if (paneRef === undefined) return;
    if (paneMaximized && paneKey !== undefined) paneActions.maximize(paneKey, false);
    // A computer's pane exists only while open: hiding it lets the page have the room.
    if ("computer" in paneRef) {
      closeComputerPane();
      setCompactPane(null);
    } else if (compact) setCompactPane(null);
    else setLayout({ rightPaneOpen: false });
  };
  const showPane = () => {
    // Opening moves focus into the pane's launcher, where its keys work.
    requestPaneFocus();
    if (compact) setCompactPane(paneKey ?? null);
    else setLayout({ rightPaneOpen: true });
  };

  // Opening a session, or watching it finish, clears its "Done" on every device.
  const unseen = session?.unseen ?? false;
  useEffect(() => {
    if (chatId !== undefined && unseen) backend.markSeen(chatId);
  }, [backend, chatId, unseen]);

  // WA12: notifications while the tab is hidden, and what needs you in the tab's title.
  useBrowserNotifications(backend);
  const needsYou = useNeedsYouCount();
  useEffect(() => {
    const page = route.name === "session" ? session?.title : route.name === "hive" ? "Hive" : route.name === "computers" ? "Computers" : route.name === "settings" ? "Settings" : undefined;
    document.title = titleWithCount(page ? `${page} · Halterio` : "Halterio", needsYou);
  }, [route.name, session, needsYou]);

  return (
    <div
      className="shell"
      data-compact={compact || undefined}
      data-tier={shape.tier}
      data-sidebar={sidebarColumn ? "open" : "closed"}
      data-drawer={drawerOpen ? "open" : undefined}
      data-pane={maximized ? "maximized" : overlay ? "overlay" : undefined}
      style={maximized || overlay ? ({ "--pane-left": `${shape.sidebarWidth}px` } as CSSProperties) : undefined}
    >
      {sidebarColumn ? (
        <aside id="sessions-sidebar" className="shell-sidebar" style={{ width: layout.sidebarWidth }} aria-label="Sessions">
          <Sidebar />
          <Resizer
            edge="right"
            label="Resize the sidebar"
            value={layout.sidebarWidth}
            min={SIDEBAR.min}
            max={SIDEBAR.max}
            defaultValue={SIDEBAR.default}
            onChange={(sidebarWidth) => setLayout({ sidebarWidth })}
          />
        </aside>
      ) : null}
      {drawerOpen ? (
        <>
          <div className="shell-scrim" aria-hidden="true" onClick={() => setDrawerOpen(false)} />
          <aside ref={drawer} id="sessions-sidebar" className="shell-sidebar shell-drawer" aria-label="Sessions">
            <Sidebar />
          </aside>
        </>
      ) : null}

      {/* Covered by an expanded or overlaid pane (or the drawer): kept mounted (scroll and drafts survive), out of reach. */}
      <main className="shell-main" inert={maximized || overlay || drawerOpen} aria-hidden={maximized || overlay || drawerOpen || undefined}>
        <RouteView route={route} />
        <AccountLockBanner belowNotice={!!notice} />
        {notice ? (
          <div className="shell-notice" role="status">
            <span>{notice}</span>
            <button type="button" className="shell-notice-action" onClick={() => backend.reconnect()}>
              Retry
            </button>
          </div>
        ) : null}
      </main>

      {overlay && !drawerOpen ? <div className="shell-pane-scrim" aria-hidden="true" onClick={hidePane} /> : null}
      {paneOpen && paneRef !== undefined && paneKey !== undefined ? (
        <aside
          className="shell-pane"
          style={maximized ? undefined : { width: paneFit.width }}
          data-maximized={maximized || undefined}
          inert={drawerOpen}
          aria-hidden={drawerOpen || undefined}
          aria-label="Right pane"
        >
          {maximized ? null : (
            <Resizer
              edge="left"
              label="Resize the right pane"
              value={paneFit.width}
              min={paneFit.min}
              max={paneFit.max}
              defaultValue={RIGHT_PANE.default}
              onChange={(rightPaneWidth) => setLayout({ rightPaneWidth })}
            />
          )}
          <Suspense fallback={<PageLoading />}>
            <ErrorBoundary what="this pane" resetKey={paneKey}>
              <RightPane context={paneRef} key={paneKey} />
            </ErrorBoundary>
          </Suspense>
        </aside>
      ) : null}

      <header className="titlebar">
        <div className="titlebar-cluster">
          <IconButton
            ref={sidebarToggle}
            label={sidebarShown ? "Hide sidebar" : "Show sidebar"}
            pressed={sidebarShown}
            aria-expanded={sidebarShown}
            aria-controls={sidebarShown ? "sessions-sidebar" : undefined}
            onClick={toggleSidebar}
          >
            <PanelGlyph side="left" open={sidebarShown} />
          </IconButton>
          {/* A phone has the browser's own back and forward; the room goes to the title. */}
          {compact ? null : (
            <>
              <span className="titlebar-gap" />
              <IconButton icon="arrow-left" label="Back" onClick={goBack} />
              <span className="titlebar-gap-sm" />
              <IconButton icon="arrow-right" label="Forward" onClick={goForward} />
            </>
          )}
          {route.name !== "new" ? (
            <>
              <span className="titlebar-gap" />
              <IconButton icon="plus" label="New session" onClick={() => navigate({ name: "new" })} />
            </>
          ) : null}
        </div>
        <div className="titlebar-title" hidden={maximized || overlay || drawerOpen} style={{ left: sidebarColumn ? layout.sidebarWidth + 16 : undefined }}>
          {route.name === "session" ? (
            <>
              {face ? <FacePlate species={face.species} hue={face.hue} side={22} pitch={2} /> : <AgentMark agent={session?.harness} size={14} />}
              <span className="truncate">{session?.title ?? "New session"}</span>
            </>
          ) : route.name === "hive" ? (
            <span>Hive</span>
          ) : route.name === "computers" ? (
            <span>Computers</span>
          ) : route.name === "settings" ? (
            <span>Settings</span>
          ) : null}
        </div>
        {paneRef !== undefined && !drawerOpen ? (
          <div className="titlebar-right">
            <IconButton
              label={paneOpen ? "Hide right pane" : "Show right pane"}
              pressed={paneOpen}
              onClick={paneOpen ? hidePane : showPane}
            >
              <PanelGlyph side="right" open={paneOpen} />
            </IconButton>
          </div>
        ) : null}
        {anyWorking ? <div className="activity-hairline" aria-hidden="true" /> : null}
      </header>

      <HiveDialogs />
      <ToastHost />
    </div>
  );
}

function RouteView({ route }: { route: Route }) {
  switch (route.name) {
    case "new":
      return <NewSession />;
    case "session":
      return <Conversation chatId={route.chatId} key={route.chatId} />;
    case "hive":
      return (
        <Suspense fallback={<PageLoading />}>
          <ErrorBoundary what="this page">
            <HivePage />
          </ErrorBoundary>
        </Suspense>
      );
    case "computers":
      return (
        <Suspense fallback={<PageLoading />}>
          <ErrorBoundary what="this page">
            <ComputersPage />
          </ErrorBoundary>
        </Suspense>
      );
    case "settings":
      return (
        <Suspense fallback={<PageLoading />}>
          <ErrorBoundary what="this page">
            {route.section === "account" ? (
              <AccountSettings />
            ) : route.section === "notifications" ? (
              <NotificationSettings />
            ) : route.section === "integrations" ? (
              <IntegrationsSettings />
            ) : (
              <AppearanceSettings />
            )}
          </ErrorBoundary>
        </Suspense>
      );
    case "screen":
      // Shell shows it instead of the shell.
      return null;
    case "notFound":
      return (
        <EmptyState
          title="This page doesn’t exist"
          description="The link may be old, or the address was mistyped."
          action={
            <Link to={{ name: "new" }} className="btn btn-primary btn-md">
              New session
            </Link>
          }
        />
      );
  }
}

/** A session: the transcript with the composer under it. Both are keyed by the session. */
function Conversation({ chatId }: { chatId: string }) {
  const loaded = useWorkspace((ws) => ws.loaded);
  const exists = useWorkspace((ws) => ws.byId.has(chatId));
  if (loaded && !exists) {
    return (
      <EmptyState
        title="This session isn’t here"
        description="It may have been deleted, or it belongs to another workspace."
        action={
          <Link to={{ name: "new" }} className="btn btn-primary btn-md">
            New session
          </Link>
        }
      />
    );
  }
  return (
    <div className="conversation">
      <ErrorBoundary what="this session" resetKey={chatId}>
        <Transcript chatId={chatId} />
      </ErrorBoundary>
      <ErrorBoundary what="the composer" resetKey={chatId} compact>
        <Composer chatId={chatId} />
      </ErrorBoundary>
    </div>
  );
}

/**
 * The first time a surface that sets `wantsWidth` shows, in this browser, raise the saved
 * pane width to it (`widenForSurface`, which remembers the surface in the layout). After
 * that the pane keeps the saved width, so narrowing it with the resizer sticks: across a
 * second terminal, other sessions and reloads.
 */
function useWidenForSurface(paneKey: string | undefined, layout: LayoutState, room: number): void {
  const wants = useWantsWidth(paneKey);
  const surface = useActiveSurface(paneKey);
  useLayoutEffect(() => {
    if (paneKey === undefined || surface === undefined || wants === undefined) return;
    const patch = widenForSurface(layout, surface, wants, room);
    if (patch) setLayout(patch);
  }, [paneKey, surface, wants, layout, room]);
}

/**
 * Crossing into or out of the phone tier keeps the pane as it was (`paneAcrossTiers`): a
 * phone keeps its pane per session, a wider window in the saved layout.
 */
function usePaneAcrossTiers(phone: boolean, paneKey: string | undefined): void {
  const was = useRef(phone);
  const layout = useLayout();
  useLayoutEffect(() => {
    if (was.current === phone) return;
    const change = paneAcrossTiers(was.current, phone, paneKey, { rightPaneOpen: layout.rightPaneOpen, compactPane: getCompactPane() });
    was.current = phone;
    if (change === null) return;
    if ("compactPane" in change) setCompactPane(change.compactPane);
    else setLayout(change);
  }, [phone, paneKey, layout.rightPaneOpen]);
}

/** While a page's code loads (the first visit only): a spinner after a short delay, so a fast load shows nothing. */
function PageLoading() {
  return (
    <div className="page-loading">
      <Spinner size={16} label="Loading" />
    </div>
  );
}
