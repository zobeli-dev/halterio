// A Cloud computer's screen in the right pane: its whole Linux desktop, or only its
// browser, live, with the person's mouse and keyboard. The desktop app's `CloudScreen`
// (crates/ui/src/cloud_screen.rs) with its states and words; the state machine is in
// ./machine.ts.
//
// The computer's host plays the screen in a page of its own (Boat: WebRTC, 1920x1080 at
// 60 fps), which this surface frames in a 16:9 stage it sizes itself, so the host's
// lighter letterbox never shows. The page's URL carries a short-lived secret: it lives in
// the controller's memory and the frame's `src`, never in params, storage, the router URL
// or a log. The frame gets no referrer, a sandbox without top navigation or popups, and
// only the permissions a stream uses.

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { resolveTheme, useBackend, useTheme } from "../../../app/hooks";
import { DEMO_STREAM_URL, type ScreenView } from "../../../lib/backend/apis/screen";
import { useStore } from "../../../lib/store";
import { Button, Icon, IconButton, Pill, Spinner, toast, type IconName } from "../../primitives";
import { href } from "../../../app/router";
import { openSurface } from "../open";
import type { SurfaceContext, SurfaceProps } from "../types";
import { LinkField, LinkProblem } from "./LinkField";
import { pendingLink, takeLink } from "./links";
import { busy, fitStage, ScreenController, type Phase, type ScreenState } from "./machine";
import "./cloud-screen.css";

/** What the stream's page may use: sound and video without a click, full screen, and the clipboard. */
export const FRAME_ALLOW = "autoplay; fullscreen; clipboard-read; clipboard-write";
/** Scripts in their own origin and the pointer lock a desktop uses; no top navigation, popups, forms or modals. */
export const FRAME_SANDBOX = "allow-scripts allow-same-origin allow-pointer-lock";

export function CloudDesktop(props: SurfaceProps) {
  return <CloudScreen {...props} view="desktop" />;
}

export function CloudBrowser(props: SurfaceProps) {
  return <CloudScreen {...props} view="browser" />;
}

/** Whether this browser tab is the one on screen. */
export function usePageVisible(): boolean {
  const [visible, setVisible] = useState(() => typeof document === "undefined" || document.visibilityState !== "hidden");
  useEffect(() => {
    const on = () => setVisible(document.visibilityState !== "hidden");
    document.addEventListener("visibilitychange", on);
    return () => document.removeEventListener("visibilitychange", on);
  }, []);
  return visible;
}

const computerName = (context: SurfaceContext): string => context.cloudComputer?.name ?? context.device?.name ?? "Cloud computer";

export function CloudScreen({ context, tab, view }: SurfaceProps & { view: ScreenView }) {
  const backend = useBackend();
  const theme = resolveTheme(useTheme());
  const themeRef = useRef(theme);
  themeRef.current = theme;
  const deviceId = context.deviceId;
  const visible = usePageVisible();

  // One controller per tab and computer; made in an effect so a StrictMode remount gets a fresh one.
  const [controller, setController] = useState<ScreenController | undefined>(undefined);
  useEffect(() => {
    if (deviceId === undefined) return;
    const c = new ScreenController({ api: backend.screen, deviceId, view, theme: () => themeRef.current, allowDemo: backend.kind === "demo" });
    setController(c);
    return () => {
      c.dispose();
      setController(undefined);
    };
  }, [backend, deviceId, view]);

  const shown = tab.active && visible;
  useEffect(() => {
    controller?.setShown(shown);
  }, [controller, shown]);

  // A localhost link clicked in the session (./links.ts): the showing tab takes it.
  const link = useStore(pendingLink);
  useEffect(() => {
    if (view !== "browser" || !tab.active || !controller || deviceId === undefined || link?.deviceId !== deviceId) return;
    const url = takeLink(deviceId);
    if (url !== undefined) controller.openLink(url);
  }, [link, controller, deviceId, tab.active, view]);

  const state = useStore(controller?.state ?? IDLE);
  const phase = state.phase;
  const name = computerName(context);

  const openNewTab = () => {
    if (!controller) return;
    // Opened on the click, so no popup blocker stops it; pointed at the page once it arrives.
    const win = window.open("", "_blank");
    if (!win) {
      toast("Couldn’t open a new tab. Your browser blocked it.", { tone: "danger" });
      return;
    }
    try {
      win.opener = null;
    } catch {
      // A browser that won't let go of it: the page is on another origin anyway.
    }
    const computerId = context.cloudComputer?.id;
    if (computerId) {
      // A Halterio address that asks for its own stream, so it survives a reload.
      win.location.replace(href({ name: "screen", computerId, view }));
      controller.stepAside();
      return;
    }
    controller.openElsewhere({ go: (url) => win.location.replace(url), close: () => win.close() });
  };

  const openDesktop = () => {
    openSurface("cloudDesktop", context.kind === "computer" ? { computer: context.deviceId } : { chatId: context.chatId });
  };

  const canReconnect = controller !== undefined && !busy(phase) && phase.kind !== "stopped";
  const canOpen = phase.kind === "live" || phase.kind === "elsewhere";

  return (
    <div className="rp-panel cs" data-phase={phase.kind}>
      <div className="rp-toolbar cs-toolbar">
        <Icon name={view === "desktop" ? "monitor" : "globe"} size={14} className="cs-toolbar-icon" />
        <div className="cs-heading">
          <span className="cs-heading-what">{view === "desktop" ? "Desktop" : "Browser"}</span>
          <span className="cs-heading-name truncate">{name}</span>
        </div>
        {view === "browser" ? <LinkField controller={controller} /> : null}
        <StatusPill phase={phase} />
        <IconButton icon="refresh" size={24} iconSize={13} label="Reconnect" disabled={!canReconnect} onClick={() => controller?.reconnect()} />
        <IconButton icon="arrow-up-right" size={24} iconSize={13} label="Open in a new tab" disabled={!canOpen} onClick={openNewTab} />
      </div>
      {view === "browser" ? <LinkProblem controller={controller} /> : null}
      <Stage
        phase={phase}
        url={state.url}
        pageSeq={state.pageSeq}
        view={view}
        name={name}
        onLoad={(seq) => controller?.pageLoaded(seq)}
        onStart={() => controller?.start()}
        onRetry={() => controller?.reconnect()}
        onOpenDesktop={openDesktop}
      />
    </div>
  );
}

/** Before the controller exists: one snapshot, so React's store reads stay stable. */
const IDLE_STATE: ScreenState = { phase: { kind: "paused" }, url: undefined, pageSeq: 0 };
const IDLE = { get: () => IDLE_STATE, subscribe: () => () => {} };

export function StatusPill({ phase }: { phase: Phase }) {
  switch (phase.kind) {
    case "live":
      return (
        <Pill tone="success" dot>
          Live
        </Pill>
      );
    case "starting":
      return <Pill>Starting…</Pill>;
    case "checking":
    case "connecting":
      return <Pill>Connecting…</Pill>;
    case "stopped":
      return <Pill>Stopped</Pill>;
    default:
      return null;
  }
}

export interface StageProps {
  phase: Phase;
  url: string | undefined;
  pageSeq: number;
  view: ScreenView;
  name: string;
  onLoad(seq: number): void;
  onStart(): void;
  onRetry(): void;
  onOpenDesktop(): void;
}

/** The room under the toolbar: the stream in its 16:9 stage, or what shows while there is none. */
export function Stage({ phase, url, pageSeq, view, name, onLoad, onStart, onRetry, onOpenDesktop }: StageProps) {
  const room = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  useLayoutEffect(() => {
    const el = room.current;
    if (!el) return;
    const measure = () => setSize((prev) => {
      const next = fitStage(el.clientWidth, el.clientHeight);
      return prev.width === next.width && prev.height === next.height ? prev : next;
    });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const live = phase.kind === "live";
  const what = view;
  return (
    <div ref={room} className="cs-room">
      {url !== undefined ? (
        <div className="cs-stage" data-live={live || undefined} style={{ width: size.width, height: size.height }}>
          {url === DEMO_STREAM_URL ? (
            <DemoStream view={view} onReady={() => onLoad(pageSeq)} />
          ) : (
            <iframe
              key={pageSeq}
              className="cs-frame"
              src={url}
              title={`${view === "desktop" ? "Cloud desktop" : "Cloud browser"} of ${name}`}
              allow={FRAME_ALLOW}
              sandbox={FRAME_SANDBOX}
              referrerPolicy="no-referrer"
              onLoad={() => onLoad(pageSeq)}
            />
          )}
        </div>
      ) : null}
      {live ? null : <StateCard phase={phase} what={what} name={name} view={view} onStart={onStart} onRetry={onRetry} onOpenDesktop={onOpenDesktop} />}
    </div>
  );
}

/** What shows while there is no stream: one mark, one line, what to do (the desktop's `render_state`). */
function StateCard({ phase, what, name, view, onStart, onRetry, onOpenDesktop }: { phase: Phase; what: string; name: string; view: ScreenView; onStart(): void; onRetry(): void; onOpenDesktop(): void }) {
  let mark: IconName | "spinner" = "spinner";
  let title: string;
  let note: string | undefined;
  let action: { label: string; run(): void } | undefined;
  switch (phase.kind) {
    case "paused":
    case "checking":
      title = `Connecting to ${name}…`;
      break;
    case "connecting":
    case "live":
      title = `Opening the ${what}…`;
      note = "The first time after a start, this can take a minute.";
      break;
    case "starting":
      title = `Starting ${name}…`;
      note = "This takes a few seconds.";
      break;
    case "stopped":
      mark = "moon";
      title = `${name} is stopped`;
      note = `Start it to see its ${what}. It also starts when you send a message to a session on it.`;
      action = { label: "Start", run: onStart };
      break;
    case "elsewhere":
      mark = "arrow-up-right";
      title = `The ${what} is open in another tab`;
      note = "Only one window can play it at a time.";
      action = { label: "Show it here", run: onRetry };
      break;
    case "failed":
      mark = "cloud";
      title = `The ${what} isn’t showing`;
      note = phase.message;
      action = { label: "Try again", run: onRetry };
      break;
  }
  // The desktop has a browser too, when the browser's own stream fails.
  const fallback = phase.kind === "failed" && view === "browser";
  return (
    <div className="cs-state" role={phase.kind === "failed" ? "alert" : "status"}>
      {mark === "spinner" ? (
        <Spinner size={20} label={title} />
      ) : (
        <span className="cs-mark" aria-hidden="true">
          <Icon name={mark} size={18} />
        </span>
      )}
      <div className="cs-state-title">{title}</div>
      {note ? <div className="cs-state-note">{note}</div> : null}
      {action ? (
        <Button variant="primary" size="sm" className="cs-state-action" onClick={action.run}>
          {action.label}
        </Button>
      ) : null}
      {fallback ? (
        <Button variant="ghost" size="sm" onClick={onOpenDesktop}>
          Open the desktop instead
        </Button>
      ) : null}
    </div>
  );
}

/** The demo backend's stream: it has no machine to show, so the stage says so. */
function DemoStream({ view, onReady }: { view: ScreenView; onReady(): void }) {
  useEffect(() => {
    onReady();
    // Once per page.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return (
    <div className="cs-demo" role="img" aria-label={`Demo: where the Cloud computer’s ${view} plays`}>
      <Icon name={view === "desktop" ? "monitor" : "globe"} size={28} />
      <div className="cs-demo-title">The Cloud computer’s {view} plays here</div>
      <div className="cs-demo-note">Demo mode has no Cloud computer to show. Signed in, this is its live screen, with your mouse and keyboard.</div>
    </div>
  );
}
