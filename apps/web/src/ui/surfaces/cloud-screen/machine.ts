// What a Cloud desktop or Cloud browser tab is doing, apart from React: the desktop's
// `CloudScreen` (crates/ui/src/cloud_screen.rs) ported, with the same phases, rules and
// words. docs/design/cloud-computer.md "Watching the screen".
//
// Rules it keeps:
//   - Looking never starts a machine. A stopped computer shows Start; the stream comes up
//     by itself when something else starts it (a message to a session on it).
//   - A page is asked for only while the tab is on screen, and once per showing: the edge
//     restarts the computer's idle window per page, so an open tab never keeps a machine
//     up. Reading the computer list never touches the idle window.
//   - A hidden tab drops its stream after `HIDDEN_GRACE_MS` and asks again when shown,
//     except while it is asking for a page for another browser tab: opening that tab
//     hides this one, and the new tab waits for the page.
//   - A browser tab opened for the stream is closed whenever its ask ends without a page.
//   - The page's URL is a secret: held here, in memory, and handed to the frame only.

import type { ReadableStore } from "../../../lib/store";
import { createStore } from "../../../lib/store";
import { BackendError, userError } from "../../../lib/backend/backend";
import type { ScreenApi, ScreenTheme, ScreenView } from "../../../lib/backend/apis/screen";
import { DEMO_STREAM_URL } from "../../../lib/backend/apis/screen";
import type { CloudComputer } from "../../../lib/model/types";
import { isScreenHost } from "../../../../server/screen-hosts";

/** A hidden tab keeps its stream this long, so a glance at another tab doesn't reconnect. */
export const HIDDEN_GRACE_MS = 30_000;
/** How often a computer that is starting is read again. */
export const POLL_MS = 3_000;
/** How long a start is waited for: a resume, the installer and the engine. */
export const START_TIMEOUT_MS = 180_000;
/** The edge answers `pending` while the host prepares the stream: ask again this often… */
export const PAGE_POLL_MS = 3_000;
/**
 * …for this long. Longer than the engine's SCREEN_WAIT (45 s): after a long stop the
 * edge first repairs the browser stream on the machine (a service restart) and the host
 * then sets the stream up again, which together take about 40 s.
 */
export const PAGE_WAIT_MS = 90_000;
/** A page that hasn't loaded in this long failed to. */
export const LOAD_TIMEOUT_MS = 30_000;
/** While the stream shows, the computer's state is read this often, to notice it stopped. */
export const WATCH_LIVE_MS = 60_000;
/** While it shows stopped, this often, to notice something else started it. */
export const WATCH_STOPPED_MS = 30_000;

/** The stream's picture: Boat plays 1920x1080. */
export const STREAM_ASPECT = 16 / 9;

/**
 * The largest box of the stream's shape that fits `room`, in whole pixels. The frame fills
 * exactly that, so the host's own letterbox bars (its color, not the app's) never show.
 */
export function fitStage(width: number, height: number): { width: number; height: number } {
  if (!(width > 0) || !(height > 0)) return { width: 0, height: 0 };
  const [w, h] = width / height > STREAM_ASPECT ? [height * STREAM_ASPECT, height] : [width, width / STREAM_ASPECT];
  return { width: Math.floor(w), height: Math.floor(h) };
}

/** Only an https page at a provider's screen host is ever framed (the edge checks it too, and the CSP lists the same hosts). */
export function isStreamUrl(url: string): boolean {
  try {
    const u = new URL(url);
    return u.protocol === "https:" && isScreenHost(u.hostname) && u.username === "" && u.password === "" && u.port === "";
  } catch {
    return false;
  }
}

/** "desktop" or "browser", for sentences. */
export const noun = (view: ScreenView): string => view;

/** The tab's name. */
export const tabTitle = (view: ScreenView): string => (view === "desktop" ? "Cloud desktop" : "Cloud browser");

export type Phase =
  /** No stream and nothing asked: before the first show, and after a hidden tab dropped its stream. */
  | { kind: "paused" }
  /** Reading where the computer stands. */
  | { kind: "checking" }
  /** The computer isn't running. */
  | { kind: "stopped" }
  /** It is starting: asked for here, or by something else. */
  | { kind: "starting" }
  /** The page is being asked for, or is loading. */
  | { kind: "connecting" }
  /** The stream is on screen. */
  | { kind: "live" }
  /** The computer is up and the stream plays in another browser tab. */
  | { kind: "elsewhere" }
  /** `stuck`: the browser view's stream never came up (Boat's browser_not_ready); the desktop still works. */
  | { kind: "failed"; message: string; stuck?: boolean };

export const busy = (phase: Phase): boolean => phase.kind === "checking" || phase.kind === "starting" || phase.kind === "connecting";

/** What to do about a computer in the state the edge reports. */
export type Step = { kind: "show"; id: string } | { kind: "start"; id: string } | { kind: "wait" } | { kind: "stopped" } | { kind: "fail"; message: string };

export const GONE = "This Cloud computer isn’t on your account any more.";
/** A page addressed by a computer id that the account's list never had (a mistyped or someone else's link). */
export const NOT_ON_ACCOUNT = "This Cloud computer isn’t on your account.";

/** `mayStart`: the person asked for it to start. `started`: this tab already did. */
export function nextStep(computer: CloudComputer | undefined, mayStart: boolean, started: boolean): Step {
  if (!computer) return { kind: "fail", message: GONE };
  switch (computer.state) {
    case "ready":
      return { kind: "show", id: computer.id };
    case "stopped":
    case "error":
      if (mayStart && !started) return { kind: "start", id: computer.id };
      if (computer.state === "stopped") return { kind: "stopped" };
      return { kind: "fail", message: computer.error ? `${computer.name} didn’t start: ${computer.error}` : `${computer.name} didn’t start. Try again in a minute.` };
    case "stopping":
      // Going to sleep: nothing to wait for unless a start is wanted next.
      return mayStart ? { kind: "wait" } : { kind: "stopped" };
    case "deleting":
      return { kind: "fail", message: `${computer.name} is being deleted.` };
    default:
      return { kind: "wait" };
  }
}

export interface Clock {
  now(): number;
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

const systemClock: Clock = {
  now: () => Date.now(),
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  clearTimeout: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
};

/** A browser tab opened on the click (so no popup blocker stops it), pointed at the page once it arrives. */
export interface ExternalWindow {
  go(url: string): void;
  close(): void;
}

export interface ScreenState {
  phase: Phase;
  /** The page the frame plays, while connecting or live. A secret: never shown or stored. */
  url: string | undefined;
  /** Bumped per page, so the frame remounts for a new one. */
  pageSeq: number;
}

/** The Cloud browser's link (./LinkField.tsx): an address the computer is to open. */
export interface LinkState {
  /** Waits for the browser to show. */
  queued: string | undefined;
  /** The last one that opened; a new object per link. */
  sent: { url: string } | undefined;
  /** Why the last one didn't. */
  problem: string | undefined;
}
export const NO_LINK: LinkState = { queued: undefined, sent: undefined, problem: undefined };

export type ScreenControllerOptions = {
  api: Pick<ScreenApi, "refresh" | "start" | "page" | "open">;
  view: ScreenView;
  theme: () => ScreenTheme;
  clock?: Clock;
  /** Frames can't play here: a demo backend's page is drawn as a placeholder. */
  allowDemo?: boolean;
} & (
  /** The device id of the computer: the session's host, or the Computers page's choice. */
  | { deviceId: string; computerId?: undefined }
  /** The computer's own id (`cc-…`): the full-window page's address. A computer not yet paired has no device id. */
  | { computerId: string; deviceId?: undefined }
);

/**
 * One tab's stream. Drive it with `setShown`, `start`, `reconnect`, `openElsewhere`, and
 * the frame's `pageLoaded`; read `state`; `dispose` when the tab goes.
 */
export class ScreenController {
  private readonly store = createStore<ScreenState>({ phase: { kind: "paused" }, url: undefined, pageSeq: 0 });
  readonly state: ReadableStore<ScreenState> = this.store;
  private readonly linkStore = createStore<LinkState>(NO_LINK);
  readonly link: ReadableStore<LinkState> = this.linkStore;
  /** The computer's own id, once the list named it. */
  private computerId: string | undefined;
  private readonly clock: Clock;
  private shown = false;
  /** Bumped to cancel the run in flight. */
  private run = 0;
  private sleepTimer: unknown;
  private loadTimer: unknown;
  private watchTimer: unknown;
  private disposed = false;
  /** The browser tab the run in flight asks a page for; closed when that ask ends without one. */
  private external: ExternalWindow | undefined;
  /** The account's list has had the computer: one missing now is gone, not never there. */
  private found = false;

  constructor(private readonly options: ScreenControllerOptions) {
    this.clock = options.clock ?? systemClock;
  }

  get phase(): Phase {
    return this.store.get().phase;
  }

  private set(phase: Phase, url?: string): void {
    const prev = this.store.get();
    const keepUrl = phase.kind === "connecting" || phase.kind === "live";
    const nextUrl = url ?? (keepUrl ? prev.url : undefined);
    this.store.set({ phase, url: nextUrl, pageSeq: url !== undefined ? prev.pageSeq + 1 : prev.pageSeq });
    if (phase.kind !== "connecting") this.clearLoadTimer();
    this.scheduleWatch();
    this.sendLink();
  }

  /**
   * Open `url` in the computer's browser: now if it plays (here or in another tab),
   * otherwise as soon as it does. Never starts a computer.
   */
  openLink(url: string): void {
    if (this.disposed) return;
    this.linkStore.set({ ...this.linkStore.get(), queued: url, problem: undefined });
    if (this.phase.kind === "failed") this.reconnect();
    else this.sendLink();
  }

  setLinkProblem(problem: string | undefined): void {
    const link = this.linkStore.get();
    if (link.problem !== problem) this.linkStore.set({ ...link, problem });
  }

  private sendLink(): void {
    const { kind } = this.phase;
    const url = this.linkStore.get().queued;
    const id = this.computerId;
    if (url === undefined || id === undefined || this.disposed || (kind !== "live" && kind !== "elsewhere")) return;
    this.linkStore.set({ ...this.linkStore.get(), queued: undefined });
    void this.options.api.open(id, url).then(
      () => this.linkStore.set({ ...this.linkStore.get(), sent: { url } }),
      (error: unknown) => this.setLinkProblem(userError("open the link in the Cloud browser", error).message),
    );
  }

  private fail(message: string, stuck = false): void {
    this.run++;
    this.set({ kind: "failed", message, ...(stuck ? { stuck } : {}) });
  }

  private clearLoadTimer(): void {
    if (this.loadTimer !== undefined) this.clock.clearTimeout(this.loadTimer);
    this.loadTimer = undefined;
  }

  private clearSleep(): void {
    if (this.sleepTimer !== undefined) this.clock.clearTimeout(this.sleepTimer);
    this.sleepTimer = undefined;
  }

  /** Whether the tab is the one on screen (its pane's showing tab, in a visible browser tab). */
  setShown(shown: boolean): void {
    if (this.disposed || shown === this.shown) return;
    this.shown = shown;
    const kind = this.phase.kind;
    if (shown) {
      this.clearSleep();
      if (kind === "paused") this.connect({});
      else if (kind === "stopped") {
        // Something may have started it while it was hidden (a message to a session on
        // it): read the list once now, as the desktop does on showing a stopped screen.
        this.clearWatch();
        this.watchNow(this.run);
        return;
      }
    } else if (this.external === undefined && (kind === "live" || kind === "connecting" || kind === "checking" || kind === "starting")) {
      // Not while asking for another browser tab: opening it is what hid this one.
      this.sleepTimer = this.clock.setTimeout(() => {
        this.sleepTimer = undefined;
        this.pause();
      }, HIDDEN_GRACE_MS);
    }
    this.scheduleWatch();
  }

  /** The tab stayed hidden: let go of the stream until it shows again. */
  private pause(): void {
    if (this.shown || this.disposed || this.external !== undefined) return;
    this.run++;
    this.set({ kind: "paused" });
  }

  /** The person clicked Start. */
  start(): void {
    this.connect({ start: true });
  }

  /** Try again, Show it here, Reconnect. */
  reconnect(): void {
    this.connect({});
  }

  /** Open in a new tab: the stream moves there (one window plays it at a time). */
  openElsewhere(win: ExternalWindow): void {
    this.connect({ external: win });
  }

  /**
   * The stream moved to a page that asks for its own (the full-window route): drop this
   * one without asking for a page, and say where it went.
   */
  stepAside(): void {
    if (this.disposed) return;
    this.run++;
    this.clearSleep();
    this.clearLoadTimer();
    this.closeExternal();
    this.set({ kind: "elsewhere" });
  }

  /** The frame's page loaded. */
  pageLoaded(seq: number): void {
    const s = this.store.get();
    if (s.pageSeq !== seq || s.phase.kind !== "connecting") return;
    this.set({ kind: "live" });
  }

  /** The tab closed: end the stream and everything in flight. */
  dispose(): void {
    this.disposed = true;
    this.run++;
    this.clearSleep();
    this.clearLoadTimer();
    this.clearWatch();
    this.closeExternal();
    this.store.set({ phase: { kind: "paused" }, url: undefined, pageSeq: this.store.get().pageSeq });
  }

  /** Close the browser tab an ask was for: it ended (or was replaced) without a page. */
  private closeExternal(): void {
    const win = this.external;
    this.external = undefined;
    win?.close();
  }

  private clearWatch(): void {
    if (this.watchTimer !== undefined) this.clock.clearTimeout(this.watchTimer);
    this.watchTimer = undefined;
  }

  private wait(ms: number): Promise<void> {
    return new Promise((resolve) => this.clock.setTimeout(resolve, ms));
  }

  private async find(): Promise<CloudComputer | undefined> {
    const list = await this.options.api.refresh();
    const { computerId, deviceId } = this.options;
    const computer = list.find((c) => (computerId !== undefined ? c.id === computerId : c.deviceId === deviceId));
    if (computer) {
      this.found = true;
      this.computerId = computer.id;
    }
    return computer;
  }

  /** Bring the stream up: find the computer, wait for (or, when asked, start) it, ask for the page. */
  private connect(ask: { start?: boolean; external?: ExternalWindow }): void {
    if (this.disposed) {
      ask.external?.close();
      return;
    }
    // A new ask ends the one in flight, and with it any tab that one opened.
    this.closeExternal();
    this.external = ask.external;
    const mine = ++this.run;
    const live = () => mine === this.run && !this.disposed;
    const { view } = this.options;
    const action = `show the Cloud computer’s ${noun(view)}`;
    this.set({ kind: ask.start ? "starting" : "checking" });
    void (async () => {
      const deadline = this.clock.now() + START_TIMEOUT_MS;
      let started = false;
      let id: string;
      for (;;) {
        let computer: CloudComputer | undefined;
        try {
          computer = await this.find();
        } catch (error) {
          if (!live()) return;
          this.closeExternal();
          this.fail(userError(action, error).message);
          return;
        }
        if (!live()) return;
        const name = computer?.name ?? "The Cloud computer";
        const step = nextStep(computer, ask.start === true, started);
        if (step.kind === "show") {
          id = step.id;
          break;
        }
        if (step.kind === "start") {
          started = true;
          this.set({ kind: "starting" });
          try {
            await this.options.api.start(step.id);
          } catch (error) {
            if (!live()) return;
            this.closeExternal();
            this.fail(userError("start the Cloud computer", error).message);
            return;
          }
          if (!live()) return;
        } else if (step.kind === "wait") {
          this.set({ kind: "starting" });
        } else if (step.kind === "stopped") {
          this.closeExternal();
          this.set({ kind: "stopped" });
          return;
        } else {
          this.closeExternal();
          this.fail(computer === undefined && !this.found && this.options.computerId !== undefined ? NOT_ON_ACCOUNT : step.message);
          return;
        }
        if (this.clock.now() >= deadline) {
          this.closeExternal();
          this.fail(`${name} didn’t start in time. Try again in a minute.`);
          return;
        }
        await this.wait(POLL_MS);
        if (!live()) return;
      }
      // Hidden since the ask: no page for a tab nobody sees.
      if (!ask.external && !this.shown) {
        this.run++;
        this.set({ kind: "paused" });
        return;
      }
      this.set({ kind: "connecting" });
      const pageDeadline = this.clock.now() + PAGE_WAIT_MS;
      let url: string;
      for (;;) {
        let page;
        try {
          page = await this.options.api.page(id, view, this.options.theme());
        } catch (error) {
          if (!live()) return;
          this.closeExternal();
          // Stopped under us (the edge's 409 not_ready): say so, as a stopped computer.
          if (error instanceof BackendError && error.raw?.includes("not_ready")) {
            this.recheck(mine);
            return;
          }
          this.fail(userError(action, error).message);
          return;
        }
        if (!live()) return;
        if (page.kind === "page") {
          url = page.url;
          break;
        }
        if (this.clock.now() + PAGE_POLL_MS > pageDeadline) {
          this.closeExternal();
          this.fail(
            view === "browser"
              ? "Couldn’t show the Cloud computer’s browser: its stream didn’t start. This happens after the computer was stopped for a while. The desktop still works and has the same Chrome."
              : "Couldn’t show the Cloud computer’s desktop: its stream didn’t start in time. Try again in a minute.",
            view === "browser",
          );
          return;
        }
        await this.wait(PAGE_POLL_MS);
        if (!live()) return;
      }
      const playable = isStreamUrl(url) || (this.options.allowDemo === true && url === DEMO_STREAM_URL);
      if (!playable) {
        this.closeExternal();
        this.fail(`Couldn’t ${action}: its page isn’t on the Cloud computer’s host.`);
        return;
      }
      if (ask.external) {
        this.external = undefined;
        if (url !== DEMO_STREAM_URL) ask.external.go(url);
        else ask.external.close();
        this.run++;
        this.set({ kind: "elsewhere" });
        return;
      }
      this.set({ kind: "connecting" }, url);
      this.clearLoadTimer();
      const seq = this.store.get().pageSeq;
      this.loadTimer = this.clock.setTimeout(() => {
        this.loadTimer = undefined;
        const s = this.store.get();
        if (s.pageSeq === seq && s.phase.kind === "connecting" && live()) this.fail(`Couldn’t ${action}: its page didn’t load. Try again.`);
      }, LOAD_TIMEOUT_MS);
    })();
  }

  /** The stream may have ended with its computer: read where it stands, and say so if it no longer runs. */
  private recheck(mine: number): void {
    void this.find().then(
      (computer) => {
        if (mine !== this.run || this.disposed) return;
        const step = nextStep(computer, false, false);
        if (step.kind === "stopped") {
          this.run++;
          this.set({ kind: "stopped" });
        } else if (step.kind === "fail") this.fail(step.message);
        else if (step.kind === "wait") {
          this.run++;
          this.set({ kind: "stopped" });
        } else this.fail(`Couldn’t show the Cloud computer’s ${noun(this.options.view)}. Try again.`);
      },
      () => {
        if (mine === this.run && !this.disposed) this.fail(`Couldn’t show the Cloud computer’s ${noun(this.options.view)}. Try again.`);
      },
    );
  }

  /**
   * While the tab shows a stream or a stopped computer, read the computer's state now and
   * then: a stopped computer's stream is over; a computer something else started comes up.
   * Reading never restarts the idle window.
   */
  private scheduleWatch(): void {
    this.clearWatch();
    if (this.disposed || !this.shown) return;
    const kind = this.phase.kind;
    if (kind !== "live" && kind !== "stopped") return;
    const mine = this.run;
    this.watchTimer = this.clock.setTimeout(
      () => {
        this.watchTimer = undefined;
        this.watchNow(mine);
      },
      kind === "live" ? WATCH_LIVE_MS : WATCH_STOPPED_MS,
    );
  }

  /** One read of the computer's state for the watch; then the next is scheduled. */
  private watchNow(mine: number): void {
    void this.find().then(
      (computer) => {
        if (mine !== this.run || this.disposed) return;
        const step = nextStep(computer, false, false);
        const now = this.phase.kind;
        if (now === "stopped" && step.kind === "show" && this.shown) this.connect({});
        else if (now === "live" && step.kind === "stopped") {
          this.run++;
          this.set({ kind: "stopped" });
        } else if (now === "live" && step.kind === "fail") this.fail(step.message);
        else this.scheduleWatch();
      },
      () => {
        if (mine === this.run && !this.disposed) this.scheduleWatch();
      },
    );
  }
}
