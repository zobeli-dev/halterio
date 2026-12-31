// A Cloud computer's desktop or browser filling the window: /computers/:id/desktop and
// /computers/:id/browser (app/router.tsx). Where the desktop app's "Open in your browser"
// goes, so the address bar shows a Halterio address and not the host's stream page, and a
// reload or a bookmark works (each load asks the edge for a fresh page).
//
// The same stream as the pane's tab (CloudScreen.tsx, ./machine.ts), addressed by the
// computer's own id (`cc-…`), so a computer that isn't paired yet plays too. No shell
// around it: a slim bar, then the 16:9 stage. The page's URL is the frame's `src` only,
// never this page's address, storage or a log.

import { useEffect, useRef, useState } from "react";
import { resolveTheme, useBackend, useTheme } from "../../../app/hooks";
import { Link, navigate } from "../../../app/router";
import type { ScreenView } from "../../../lib/backend/apis/screen";
import { useStore } from "../../../lib/store";
import { Icon, IconButton, ToastHost } from "../../primitives";
import { Stage, StatusPill, usePageVisible } from "./CloudScreen";
import { LinkField, LinkProblem } from "./LinkField";
import { busy, ScreenController, tabTitle, type ScreenState } from "./machine";
import "./cloud-screen.css";

/** Before the controller exists: one snapshot, so React's store reads stay stable. */
const IDLE_STATE: ScreenState = { phase: { kind: "paused" }, url: undefined, pageSeq: 0 };
const IDLE = { get: () => IDLE_STATE, subscribe: () => () => {} };

export default function ScreenPage({ computerId, view }: { computerId: string; view: ScreenView }) {
  const backend = useBackend();
  const theme = resolveTheme(useTheme());
  const themeRef = useRef(theme);
  themeRef.current = theme;
  // The page is the one place playing the stream: it connects while the browser tab shows.
  const visible = usePageVisible();
  const name = useStore(backend.screen.computers, (l) => l.data?.find((c) => c.id === computerId)?.name) ?? "Cloud computer";

  const [controller, setController] = useState<ScreenController | undefined>(undefined);
  useEffect(() => {
    const c = new ScreenController({ api: backend.screen, computerId, view, theme: () => themeRef.current, allowDemo: backend.kind === "demo" });
    setController(c);
    return () => {
      c.dispose();
      setController(undefined);
    };
  }, [backend, computerId, view]);
  useEffect(() => {
    controller?.setShown(visible);
  }, [controller, visible]);

  const state = useStore(controller?.state ?? IDLE);
  const phase = state.phase;

  useEffect(() => {
    document.title = `${tabTitle(view)} · ${name}`;
  }, [view, name]);

  const canReconnect = controller !== undefined && !busy(phase) && phase.kind !== "stopped";

  return (
    <div className="csp cs" data-phase={phase.kind}>
      <header className="csp-bar">
        <Icon name="halterio-logo" className="csp-logo" style={{ width: 18.4, height: 16 }} />
        <Icon name={view === "desktop" ? "monitor" : "globe"} size={14} className="cs-toolbar-icon" />
        <div className="cs-heading">
          <span className="cs-heading-what">{view === "desktop" ? "Desktop" : "Browser"}</span>
          <span className="cs-heading-name truncate">{name}</span>
        </div>
        {view === "browser" ? <LinkField controller={controller} /> : null}
        <StatusPill phase={phase} />
        <IconButton icon="refresh" size={24} iconSize={13} label="Reconnect" disabled={!canReconnect} onClick={() => controller?.reconnect()} />
        <Link to={{ name: "computers" }} className="btn btn-ghost btn-sm csp-open">
          Open Halterio
        </Link>
      </header>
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
        onOpenDesktop={() => navigate({ name: "screen", computerId, view: "desktop" })}
      />
      <ToastHost />
    </div>
  );
}
