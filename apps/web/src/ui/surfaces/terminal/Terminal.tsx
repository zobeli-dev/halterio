// The Terminal surface: xterm.js over a shell on the session's computer, in the session's
// checkout. The logic (open, attach, input, resize, reconnect) is in ./controller.ts; xterm's
// setup (CSP, theme, links) in ./xterm.ts. This file wires them to the pane.
//
// What the person sees, from the desktop's terminal and the transcript's states:
//   - no shell yet: it opens as soon as the computer can be reached; meanwhile the
//     transcript's words: "{computer} is offline", "This session’s Cloud computer is
//     asleep" with Wake, "Waking the Cloud computer…";
//   - a shell: its output, with a strip above it while the connection is down ("{computer}
//     is offline — showing what was loaded", "Reconnecting…"), after it exited or ended
//     (with "New terminal"), or when it could not open (with "Try again").

import { useEffect, useRef, useState, type ReactNode } from "react";
import { useBackend, useSessionView } from "../../../app/hooks";
import { constantStore, useStore } from "../../../lib/store";
import { Button, EmptyState, Icon, Spinner, toast, toastError } from "../../primitives";
import { useHostLinks } from "../cloud-screen/useHostLinks";
import type { SurfaceProps } from "../types";
import { TerminalController, type TerminalPhase } from "./controller";
import { IS_MAC } from "./links";
import { beginOpen, endOpen, setTitle, type OpenTicket } from "./live-tabs";
import { guardPaste } from "./paste";
import type { TerminalParams } from "./index";
import {
  FitAddon,
  LINK_MODIFIER,
  Terminal,
  blockSideEffects,
  fontReady,
  openUnderCsp,
  readFontFamily,
  readFontSize,
  readTheme,
  terminalOptions,
  urlLinkProvider,
  type LinkHover,
} from "./xterm";
import "./terminal.css";

const IDLE = constantStore<TerminalPhase>({ kind: "idle" });
const LEAVE_HINT = "Press Shift+Escape to leave the terminal.";
const WRITE_FAILED = "Couldn’t send what you typed to this terminal. Check that its computer is connected.";

/**
 * Whether the emulator's `onData` comes from the person (a key, a paste, a click or the
 * wheel in a program that tracks the mouse, focus moving) rather than from parsing output
 * (its answer to a query). The event being dispatched tells: parsing runs in a timer or
 * inside a socket's message event.
 */
export function fromUserEvent(): boolean {
  const e = (globalThis as { event?: Event }).event;
  if (e === undefined) return false;
  return (
    e.isTrusted &&
    (e instanceof KeyboardEvent || e instanceof InputEvent || e instanceof ClipboardEvent || e instanceof CompositionEvent || e instanceof MouseEvent || e instanceof FocusEvent)
  );
}

const binaryBytes = (data: string): Uint8Array => Uint8Array.from(data, (c) => c.charCodeAt(0) & 0xff);

export default function TerminalSurface(props: SurfaceProps<TerminalParams>) {
  if (props.context.kind !== "session") return null;
  return <SessionTerminal {...props} chatId={props.context.chatId} contextKey={props.context.key} />;
}

function SessionTerminal({ chatId, contextKey, params, tab, setParams }: SurfaceProps<TerminalParams> & { chatId: string; contextKey: string }) {
  const backend = useBackend();
  const view = useSessionView(chatId);
  const presence = view?.devicePresence ?? "unknown";
  const hostName = view?.deviceName ?? "That computer";
  const waking = useStore(backend.session(chatId).transcript, (t) => t.hostWaking);

  const hostRef = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const [controller, setController] = useState<TerminalController | null>(null);
  const [hover, setHover] = useState<LinkHover | null>(null);
  /** Bumped to start this tab over with a fresh emulator and controller. */
  const [generation, setGeneration] = useState(0);
  const phase = useStore(controller?.phase ?? IDLE);

  const focusWanted = useRef(false);
  const links = useHostLinks(chatId, view?.deviceId);
  const live = useRef({ params, setParams, active: tab.active, hostName, links });
  live.current = { params, setParams, active: tab.active, hostName, links };

  // xterm and the controller: made once per tab, torn down when the tab unmounts (the
  // shell keeps running; only closing the tab ends it, in index.ts `onClose`).
  useEffect(() => {
    const el = hostRef.current;
    if (!el) return;
    let disposed = false;
    let teardown: (() => void) | undefined;
    const ticket: OpenTicket = beginOpen(contextKey, tab.key);
    void (async () => {
      const family = readFontFamily(el);
      await fontReady(family, readFontSize(el));
      if (disposed) return;
      const term = new Terminal(terminalOptions(el, setHover, () => live.current.links));
      blockSideEffects(term);
      const undoCsp = openUnderCsp(term, el);
      // Every paste (⌘V, Ctrl+Shift+V, middle-click, the context menu) is cleaned first.
      const unguardPaste = guardPaste(el, term);
      const fit = new FitAddon();
      term.loadAddon(fit);
      const refit = () => {
        // Hidden (another tab shows): keep the size it had.
        if (el.clientWidth === 0 || el.clientHeight === 0) return;
        try {
          fit.fit();
        } catch {
          // Measured before the font settled: the next resize fits.
        }
      };
      // The desktop's row rhythm: 18px rows at 13px (crates/ui/src/terminal/view.rs).
      const fontSize = term.options.fontSize ?? 13;
      const glyph = el.querySelector(".xterm-char-measure-element")?.getBoundingClientRect().height ?? 0;
      if (glyph > 0) term.options.lineHeight = Math.min(2, Math.max(1, (fontSize * 18) / 13 / glyph));
      refit();
      // xterm measures the glyphs again once the font settles; fit to what it measured.
      const frame = requestAnimationFrame(refit);
      const fonts = (document as Document & { fonts?: FontFaceSet }).fonts;
      fonts?.addEventListener("loadingdone", refit);
      void fonts?.ready.then(() => !disposed && refit());
      const links = term.registerLinkProvider(urlLinkProvider(term, setHover, () => live.current.links));
      term.attachCustomKeyEventHandler((e) => keyFilter(term, e));
      term.textarea?.setAttribute("aria-label", `Terminal on ${live.current.hostName}`);
      // Tab goes to the shell; this is the way out (RightPane moves focus to the tab).
      term.textarea?.setAttribute("aria-description", LEAVE_HINT);

      let shownId: string | null = null;
      const c = new TerminalController({
        api: backend.terminal,
        chatId,
        emulator: term,
        isClosed: () => ticket.closed,
        onTerminalId: (id) => {
          if (shownId !== null && shownId !== id) setTitle(shownId, undefined);
          shownId = id;
          live.current.setParams({ terminalId: id ?? undefined });
          // A new shell in the showing tab takes the keyboard once it is on screen (the
          // cover hides it until then), unless the person is typing somewhere else.
          if (id !== null) focusWanted.current = true;
        },
        onWriteFailed: () => toast(WRITE_FAILED, { tone: "danger" }),
      });
      const subs = [
        term.onData((data) => c.input(data, fromUserEvent())),
        term.onBinary((data) => c.input(binaryBytes(data), fromUserEvent())),
        term.onResize(() => c.resized()),
        term.onTitleChange((title) => {
          if (c.id !== null) setTitle(c.id, title);
        }),
      ];
      const resizes = new ResizeObserver(refit);
      resizes.observe(el);
      // Halterio Dark and Light: the tokens change with `data-theme` on the root.
      const theme = new MutationObserver(() => {
        term.options.theme = readTheme(el);
      });
      theme.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "data-shell", "style"] });

      termRef.current = term;
      setController(c);
      const id = live.current.params.terminalId;
      if (id !== undefined) {
        shownId = id;
        c.attachTo(id);
      }
      teardown = () => {
        cancelAnimationFrame(frame);
        fonts?.removeEventListener("loadingdone", refit);
        theme.disconnect();
        resizes.disconnect();
        for (const s of subs) s.dispose();
        links.dispose();
        c.dispose();
        unguardPaste();
        term.dispose();
        undoCsp();
        termRef.current = null;
      };
    })();
    return () => {
      disposed = true;
      endOpen(contextKey, tab.key, ticket);
      teardown?.();
      setController(null);
    };
  }, [backend, chatId, contextKey, tab.key, generation]);

  // The tab lost its shell id without this controller letting go of it: the key now names
  // another tab (one closed and one opened in the same update). Start over, so the new tab
  // opens its own shell instead of showing the old one.
  useEffect(() => {
    if (controller !== null && controller.id !== null && params.terminalId === undefined) setGeneration((g) => g + 1);
  }, [controller, params.terminalId]);

  // The label a screen reader speaks for the terminal's input.
  useEffect(() => {
    termRef.current?.textarea?.setAttribute("aria-label", `Terminal on ${hostName}`);
  }, [hostName, controller]);

  // No shell yet: open one once the computer can be reached.
  const reachable = presence === "online" && !waking;
  useEffect(() => {
    if (!controller || params.terminalId !== undefined || phase.kind !== "idle" || !reachable) return;
    void controller.open();
  }, [controller, params.terminalId, phase.kind, reachable]);

  useEffect(() => {
    if (!focusWanted.current || params.terminalId === undefined || !tab.active) return;
    focusWanted.current = false;
    const focused = document.activeElement;
    // The composer (or any field outside the pane) keeps its focus.
    if (!focused || focused === document.body || focused.closest(".rp")) termRef.current?.focus();
  }, [params.terminalId, tab.active]);

  // The computer is back: do not wait for the stream's next retry.
  useEffect(() => {
    if (presence === "online" && phase.kind === "down") controller?.retryNow();
  }, [presence, phase.kind, controller]);

  const wake = () => backend.session(chatId).wakeHost().catch(toastError);
  const restart = () => {
    void controller?.restart();
    termRef.current?.focus();
  };

  const hasShell = params.terminalId !== undefined || phase.kind === "exited" || phase.kind === "ended" || phase.kind === "failed";
  const strip = hasShell ? stripFor(phase, presence, waking, hostName, wake, restart) : null;
  const cover = hasShell ? null : coverFor(phase, presence, waking, hostName, wake);

  return (
    <div className="rp-panel term" data-presence={presence} data-phase={phase.kind}>
      {strip}
      <div className="term-body" data-covered={cover !== null || undefined}>
        <div ref={hostRef} className="term-host" />
        {cover !== null ? <div className="term-cover">{cover}</div> : null}
        {hover ? (
          <div className="term-link-hint" role="status">
            <span className="truncate">{hover.url}</span>
            <span className="term-link-key">{LINK_MODIFIER}-click to open</span>
          </div>
        ) : null}
      </div>
    </div>
  );
}

/**
 * Keys the terminal leaves to the page: Shift+Escape (the way out: it collapses an expanded
 * pane, else moves focus to the showing tab; RightPane), and on Linux
 * and Windows Ctrl+Shift+C / Ctrl+Shift+V (copy and paste, as the desktop's terminal does;
 * plain Ctrl+C stays the interrupt). On a Mac ⌘C and ⌘V reach the browser untouched.
 */
function keyFilter(term: Terminal, e: KeyboardEvent): boolean {
  if (e.key === "Escape" && e.shiftKey) return false;
  if (IS_MAC || !e.ctrlKey || !e.shiftKey) return true;
  const key = e.key.toLowerCase();
  if (key === "c") {
    if (e.type === "keydown" && term.hasSelection()) {
      e.preventDefault();
      navigator.clipboard?.writeText(term.getSelection()).catch(() => {});
    }
    return !term.hasSelection();
  }
  if (key === "v") return false;
  return true;
}

function Strip({ tone = "warning", children }: { tone?: "warning" | "neutral"; children: ReactNode }) {
  return (
    <div className="rp-strip term-strip" data-tone={tone} role="status">
      {children}
    </div>
  );
}

function stripFor(phase: TerminalPhase, presence: string, waking: boolean, hostName: string, wake: () => void, restart: () => void): ReactNode {
  switch (phase.kind) {
    case "exited":
      return (
        <Strip tone="neutral">
          <span className="rp-strip-text">The shell exited.</span>
          <button type="button" className="rp-strip-action" onClick={restart}>
            New terminal
          </button>
        </Strip>
      );
    case "ended":
      return (
        <Strip tone="neutral">
          <span className="rp-strip-text">This terminal is no longer running.</span>
          <button type="button" className="rp-strip-action" onClick={restart}>
            New terminal
          </button>
        </Strip>
      );
    case "failed":
      return (
        <Strip>
          <span className="rp-strip-text">{phase.error.message}</span>
          <button type="button" className="rp-strip-action" onClick={restart}>
            Try again
          </button>
        </Strip>
      );
    case "down":
      if (waking)
        return (
          <Strip tone="neutral">
            <Spinner size={12} label="Waking" />
            <span className="rp-strip-text">Waking the Cloud computer…</span>
          </Strip>
        );
      if (presence === "asleep")
        return (
          <Strip tone="neutral">
            <Icon name="cloud" size={14} />
            <span className="rp-strip-text">This session’s Cloud computer is asleep — showing what was loaded</span>
            <button type="button" className="rp-strip-action" onClick={wake}>
              Wake
            </button>
          </Strip>
        );
      if (presence === "offline")
        return (
          <Strip>
            <Icon name="wifi-off" size={14} />
            <span className="rp-strip-text">{hostName} is offline — showing what was loaded</span>
          </Strip>
        );
      return (
        <Strip tone="neutral">
          <Spinner size={12} label="Reconnecting" />
          <span className="rp-strip-text">Reconnecting…</span>
        </Strip>
      );
    default:
      return null;
  }
}

function coverFor(phase: TerminalPhase, presence: string, waking: boolean, hostName: string, wake: () => void): ReactNode {
  if (waking)
    return (
      <div className="rp-center" role="status">
        <Spinner label="Waking the Cloud computer" />
        <span className="rp-center-label">Waking the Cloud computer…</span>
      </div>
    );
  if (presence === "asleep")
    return (
      <EmptyState
        compact
        title="This session’s Cloud computer is asleep"
        description="Wake it to open a terminal."
        action={
          <Button size="sm" variant="subtle" onClick={wake}>
            Wake the Cloud computer
          </Button>
        }
      />
    );
  if (presence === "offline") return <EmptyState compact title={`${hostName} is offline`} description="The terminal opens when that computer is back online." />;
  return (
    <div className="rp-center" role="status">
      <Spinner label={phase.kind === "opening" ? "Opening a terminal" : "Loading"} />
    </div>
  );
}
