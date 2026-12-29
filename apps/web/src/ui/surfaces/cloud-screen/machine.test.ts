import { describe, expect, test } from "bun:test";
import type { ScreenPage, ScreenTheme, ScreenView } from "../../../lib/backend/apis/screen";
import { DEMO_STREAM_URL } from "../../../lib/backend/apis/screen";
import { BackendError } from "../../../lib/backend/backend";
import type { CloudComputer } from "../../../lib/model/types";
import { fitStage, HIDDEN_GRACE_MS, isStreamUrl, LOAD_TIMEOUT_MS, nextStep, PAGE_POLL_MS, PAGE_WAIT_MS, ScreenController, tabTitle, WATCH_LIVE_MS, WATCH_STOPPED_MS, type Clock } from "./machine";

const DEVICE = "f765fdc3-a04e-406d-980f-a84ade9f1d3a";
const URL_DESKTOP = "https://sb1-desktop.on.boat.dev/stream.html?theme=dark&overlay=0#token=t";

const computer = (state: string, extra: Partial<CloudComputer> = {}): CloudComputer => ({
  id: "cc-1",
  name: "Cloud computer",
  state,
  machine: "default",
  createdAt: 0,
  deviceId: DEVICE,
  ...extra,
});

/** Timers run only when the test advances time. */
class FakeClock implements Clock {
  t = 0;
  private timers = new Map<number, { at: number; fn: () => void }>();
  private seq = 0;
  now = () => this.t;
  setTimeout = (fn: () => void, ms: number) => {
    const id = ++this.seq;
    this.timers.set(id, { at: this.t + ms, fn });
    return id;
  };
  clearTimeout = (h: unknown) => void this.timers.delete(h as number);
  async advance(ms: number) {
    const end = this.t + ms;
    for (;;) {
      await settle();
      const next = [...this.timers.entries()].filter(([, t]) => t.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
      if (!next) break;
      this.timers.delete(next[0]);
      this.t = next[1].at;
      next[1].fn();
    }
    this.t = end;
    await settle();
  }
  pending() {
    return this.timers.size;
  }
}

const settle = async () => {
  for (let i = 0; i < 20; i++) await Promise.resolve();
};

/** A fake edge: a list, a start, and pages. Counts what was asked. */
function fakeApi(initial: CloudComputer[]) {
  const calls = { refresh: 0, start: 0, page: 0, themes: [] as ScreenTheme[], opened: [] as [string, string][] };
  let refusal: Error | undefined;
  let list = initial;
  let pages: (ScreenPage | Error)[] = [];
  const api = {
    calls,
    set list(next: CloudComputer[]) {
      list = next;
    },
    /** Answers for the next page asks, in order; then a desktop page. */
    pages(next: (ScreenPage | Error)[]) {
      pages = next;
    },
    async refresh() {
      calls.refresh++;
      return list;
    },
    async start(id: string) {
      calls.start++;
      list = list.map((c) => (c.id === id ? { ...c, state: "starting" } : c));
    },
    async page(_id: string, _view: ScreenView, theme: ScreenTheme): Promise<ScreenPage> {
      calls.page++;
      calls.themes.push(theme);
      const next = pages.shift();
      if (next instanceof Error) throw next;
      return next ?? { kind: "page", url: URL_DESKTOP, expiresAt: 1 };
    },
    refuseLinks(error: Error) {
      refusal = error;
    },
    async open(id: string, url: string) {
      if (refusal) throw refusal;
      calls.opened.push([id, url]);
    },
  };
  return api;
}

const make = (api: ReturnType<typeof fakeApi>, view: ScreenView = "desktop", extra: { allowDemo?: boolean } = {}) => {
  const clock = new FakeClock();
  const c = new ScreenController({ api, deviceId: DEVICE, view, theme: () => "dark", clock, ...extra });
  return { c, clock };
};

describe("nextStep (the desktop's next_step)", () => {
  test("looking never starts a computer", () => {
    expect(nextStep(computer("stopped"), false, false)).toEqual({ kind: "stopped" });
    expect(nextStep(computer("stopping"), false, false)).toEqual({ kind: "stopped" });
    expect(nextStep(computer("ready"), false, false)).toEqual({ kind: "show", id: "cc-1" });
    for (const state of ["provisioning", "starting", "updating"]) expect(nextStep(computer(state), false, false)).toEqual({ kind: "wait" });
  });

  test("a click starts it once and then waits", () => {
    expect(nextStep(computer("stopped"), true, false)).toEqual({ kind: "start", id: "cc-1" });
    expect(nextStep(computer("starting"), true, true)).toEqual({ kind: "wait" });
    expect(nextStep(computer("stopping"), true, false)).toEqual({ kind: "wait" });
    expect(nextStep(computer("stopped"), true, true)).toEqual({ kind: "stopped" });
    expect(nextStep(computer("ready"), true, true)).toEqual({ kind: "show", id: "cc-1" });
  });

  test("a computer that cannot show says why", () => {
    expect(nextStep(undefined, true, false)).toEqual({ kind: "fail", message: "This Cloud computer isn’t on your account any more." });
    expect(nextStep(computer("error"), true, false)).toEqual({ kind: "start", id: "cc-1" });
    expect(nextStep(computer("error", { error: "Boat refused the start" }), true, true)).toEqual({ kind: "fail", message: "Cloud computer didn’t start: Boat refused the start" });
    expect(nextStep(computer("error"), false, false)).toEqual({ kind: "fail", message: "Cloud computer didn’t start. Try again in a minute." });
    expect(nextStep(computer("deleting"), false, false)).toEqual({ kind: "fail", message: "Cloud computer is being deleted." });
  });
});

describe("fitStage", () => {
  test("keeps the stream's shape inside the pane, in whole pixels", () => {
    expect(fitStage(640, 900)).toEqual({ width: 640, height: 360 });
    expect(fitStage(1920, 540)).toEqual({ width: 960, height: 540 });
    expect(fitStage(1600, 900)).toEqual({ width: 1600, height: 900 });
    expect(fitStage(799, 900)).toEqual({ width: 799, height: 449 });
    expect(fitStage(0, 900)).toEqual({ width: 0, height: 0 });
    expect(fitStage(Number.NaN, 900)).toEqual({ width: 0, height: 0 });
  });
});

test("only Boat's https pages are framed", () => {
  expect(isStreamUrl(URL_DESKTOP)).toBe(true);
  expect(isStreamUrl("https://abc-8190.on.boat.dev/stream.html?_token=x&overlay=0#token=y")).toBe(true);
  for (const bad of ["http://a.on.boat.dev/s", "https://on.boat.dev.evil.example/s", "https://evil.example/a.on.boat.dev", "https://a.on.boat.dev:444/s", "https://u:p@a.on.boat.dev/s", "javascript:alert(1)", DEMO_STREAM_URL, "", "https://boat.dev/s"]) {
    expect(isStreamUrl(bad)).toBe(false);
  }
});

test("tabs are named for what they show", () => {
  expect(tabTitle("desktop")).toBe("Cloud desktop");
  expect(tabTitle("browser")).toBe("Cloud browser");
});

describe("ScreenController", () => {
  test("nothing is asked until the tab shows; then one page, and the frame's load makes it live", async () => {
    const api = fakeApi([computer("ready")]);
    const { c, clock } = make(api);
    await clock.advance(10_000);
    expect(c.phase).toEqual({ kind: "paused" });
    expect(api.calls).toMatchObject({ refresh: 0, page: 0 });

    c.setShown(true);
    expect(c.phase.kind).toBe("checking");
    await clock.advance(0);
    expect(c.phase.kind).toBe("connecting");
    const s = c.state.get();
    expect(s.url).toBe(URL_DESKTOP);
    c.pageLoaded(s.pageSeq);
    expect(c.phase.kind).toBe("live");
    expect(api.calls.page).toBe(1);
    expect(api.calls.themes).toEqual(["dark"]);
  });

  test("an open stream never asks for another page: it is no keep-alive", async () => {
    const api = fakeApi([computer("ready")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    c.pageLoaded(c.state.get().pageSeq);
    await clock.advance(2 * 60 * 60_000);
    expect(api.calls.page).toBe(1);
    expect(api.calls.start).toBe(0);
    // It reads the list now and then (which never touches the idle window), no more often than once a minute.
    expect(api.calls.refresh).toBeLessThanOrEqual(1 + (2 * 60 * 60_000) / WATCH_LIVE_MS);
    expect(c.phase.kind).toBe("live");
  });

  test("a stopped computer shows Start; looking never starts it", async () => {
    const api = fakeApi([computer("stopped")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(5 * 60_000);
    expect(c.phase).toEqual({ kind: "stopped" });
    expect(api.calls.start).toBe(0);
    expect(api.calls.page).toBe(0);
  });

  test("Start starts it once, follows it up and then shows it", async () => {
    const api = fakeApi([computer("stopped")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    c.start();
    await clock.advance(0);
    expect(c.phase.kind).toBe("starting");
    expect(api.calls.start).toBe(1);
    await clock.advance(9_000);
    expect(c.phase.kind).toBe("starting");
    api.list = [computer("ready")];
    await clock.advance(3_000);
    expect(c.phase.kind).toBe("connecting");
    expect(api.calls.start).toBe(1);
  });

  test("a computer something else started comes up by itself", async () => {
    const api = fakeApi([computer("stopped")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    expect(c.phase.kind).toBe("stopped");
    api.list = [computer("ready")];
    await clock.advance(WATCH_STOPPED_MS);
    expect(c.phase.kind).toBe("connecting");
    expect(api.calls.start).toBe(0);
  });

  test("a stream whose computer stopped says it is stopped", async () => {
    const api = fakeApi([computer("ready")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    c.pageLoaded(c.state.get().pageSeq);
    api.list = [computer("stopped")];
    await clock.advance(WATCH_LIVE_MS);
    expect(c.phase.kind).toBe("stopped");
    expect(c.state.get().url).toBeUndefined();
  });

  test("a hidden tab keeps its stream for the grace period, then drops it and asks again when shown", async () => {
    const api = fakeApi([computer("ready")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    c.pageLoaded(c.state.get().pageSeq);
    c.setShown(false);
    await clock.advance(HIDDEN_GRACE_MS - 1_000);
    expect(c.phase.kind).toBe("live");
    c.setShown(true);
    await clock.advance(HIDDEN_GRACE_MS * 2);
    expect(c.phase.kind).toBe("live");
    expect(api.calls.page).toBe(1);

    c.setShown(false);
    await clock.advance(HIDDEN_GRACE_MS);
    expect(c.phase).toEqual({ kind: "paused" });
    expect(c.state.get().url).toBeUndefined();
    c.setShown(true);
    await clock.advance(0);
    expect(c.phase.kind).toBe("connecting");
    expect(api.calls.page).toBe(2);
  });

  test("hidden while it was being asked: no page for a tab nobody sees", async () => {
    const api = fakeApi([computer("starting")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    c.setShown(false);
    api.list = [computer("ready")];
    await clock.advance(3_000);
    expect(c.phase.kind).toBe("paused");
    expect(api.calls.page).toBe(0);
  });

  test("pending is asked again, up to the wait; the browser's stuck stream says the desktop still works", async () => {
    const api = fakeApi([computer("ready")]);
    api.pages(Array.from({ length: 40 }, () => ({ kind: "pending" }) as ScreenPage));
    const { c, clock } = make(api, "browser");
    c.setShown(true);
    await clock.advance(PAGE_WAIT_MS + 5_000);
    const phase = c.phase;
    expect(phase.kind).toBe("failed");
    if (phase.kind !== "failed") throw new Error("unreachable");
    expect(phase.stuck).toBe(true);
    expect(phase.message).toStartWith("Couldn’t show the Cloud computer’s browser");
    expect(phase.message).toContain("The desktop still works");
    // One ask every PAGE_POLL_MS for PAGE_WAIT_MS, and no more.
    const asks = PAGE_WAIT_MS / PAGE_POLL_MS;
    expect(api.calls.page).toBeGreaterThanOrEqual(asks - 5);
    expect(api.calls.page).toBeLessThanOrEqual(asks + 1);
  });

  test("a pending page that then arrives plays", async () => {
    const api = fakeApi([computer("ready")]);
    api.pages([{ kind: "pending" }, { kind: "pending" }]);
    const { c, clock } = make(api, "browser");
    c.setShown(true);
    await clock.advance(6_000);
    expect(c.state.get().url).toBe(URL_DESKTOP);
    expect(c.phase.kind).toBe("connecting");
  });

  test("a refused page is a clear failure; Try again asks once more", async () => {
    const api = fakeApi([computer("ready")]);
    api.pages([new BackendError("rejected", "show the Cloud computer’s desktop", { detail: "Boat couldn’t prepare the stream.", raw: "HTTP 502 screen_failed" })]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    expect(c.phase).toEqual({ kind: "failed", message: "Couldn’t show the Cloud computer’s desktop. Boat couldn’t prepare the stream." });
    c.reconnect();
    await clock.advance(0);
    expect(c.phase.kind).toBe("connecting");
    expect(api.calls.page).toBe(2);
  });

  test("a page refused because the computer stopped reads as stopped", async () => {
    const api = fakeApi([computer("ready")]);
    const page = api.page;
    // It stops between the list and the page: the edge answers 409 not_ready.
    api.page = async (...args) => {
      api.list = [computer("stopped")];
      api.page = page;
      throw new BackendError("rejected", "show the Cloud computer’s desktop", { detail: "Start this Cloud computer first.", raw: "HTTP 409 not_ready" });
    };
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    expect(c.phase).toEqual({ kind: "stopped" });
    expect(api.calls.start).toBe(0);
  });

  test("a page that never loads fails", async () => {
    const api = fakeApi([computer("ready")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(LOAD_TIMEOUT_MS);
    expect(c.phase).toEqual({ kind: "failed", message: "Couldn’t show the Cloud computer’s desktop: its page didn’t load. Try again." });
    expect(c.state.get().url).toBeUndefined();
  });

  test("a page that isn't Boat's is never framed", async () => {
    const api = fakeApi([computer("ready")]);
    api.pages([{ kind: "page", url: "https://evil.example/stream.html", expiresAt: 1 }]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    expect(c.phase.kind).toBe("failed");
    expect(c.state.get().url).toBeUndefined();
  });

  test("the demo's page plays only where the demo is allowed", async () => {
    const api = fakeApi([computer("ready")]);
    api.pages([{ kind: "page", url: DEMO_STREAM_URL, expiresAt: 1 }, { kind: "page", url: DEMO_STREAM_URL, expiresAt: 1 }]);
    const live = make(api);
    live.c.setShown(true);
    await live.clock.advance(0);
    expect(live.c.phase.kind).toBe("failed");
    const demo = make(api, "desktop", { allowDemo: true });
    demo.c.setShown(true);
    await demo.clock.advance(0);
    expect(demo.c.state.get().url).toBe(DEMO_STREAM_URL);
  });

  test("Open in a new tab moves the stream there", async () => {
    const api = fakeApi([computer("ready")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    c.pageLoaded(c.state.get().pageSeq);
    const opened: string[] = [];
    let closed = 0;
    c.openElsewhere({ go: (u) => opened.push(u), close: () => closed++ });
    await clock.advance(0);
    expect(opened).toEqual([URL_DESKTOP]);
    expect(closed).toBe(0);
    expect(c.phase).toEqual({ kind: "elsewhere" });
    expect(c.state.get().url).toBeUndefined();
    expect(api.calls.page).toBe(2);
  });

  test("stepping aside for the full-window page drops the stream without asking for one", async () => {
    const api = fakeApi([computer("ready")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    c.pageLoaded(c.state.get().pageSeq);
    expect(api.calls.page).toBe(1);
    c.stepAside();
    expect(c.phase).toEqual({ kind: "elsewhere" });
    expect(c.state.get().url).toBeUndefined();
    c.setShown(false);
    await clock.advance(10 * 60_000);
    expect(api.calls.page).toBe(1);
    // Show it here asks again.
    c.setShown(true);
    c.reconnect();
    await clock.advance(0);
    expect(api.calls.page).toBe(2);
  });

  test("Open in a new tab closes the new tab when there is nothing to show", async () => {
    const api = fakeApi([computer("stopped")]);
    const { c, clock } = make(api);
    let closed = 0;
    c.openElsewhere({ go: () => undefined, close: () => closed++ });
    await clock.advance(0);
    expect(closed).toBe(1);
    expect(c.phase.kind).toBe("stopped");
  });

  test("Open in a new tab waits for a slow page though opening the tab hid this one", async () => {
    const api = fakeApi([computer("ready")]);
    const { c, clock } = make(api, "browser");
    c.setShown(true);
    await clock.advance(0);
    c.pageLoaded(c.state.get().pageSeq);
    // The browser view is still being prepared: pending for longer than the hidden grace.
    api.pages(Array.from({ length: 12 }, () => ({ kind: "pending" }) as ScreenPage));
    const opened: string[] = [];
    let closed = 0;
    c.openElsewhere({ go: (u) => opened.push(u), close: () => closed++ });
    // window.open put the new tab in front: this document is hidden now.
    c.setShown(false);
    await clock.advance(HIDDEN_GRACE_MS + 10_000);
    expect(opened).toEqual([URL_DESKTOP]);
    expect(closed).toBe(0);
    expect(c.phase).toEqual({ kind: "elsewhere" });
    // Elsewhere holds no stream here: nothing more is asked while hidden.
    await clock.advance(10 * 60_000);
    expect(api.calls.page).toBe(14);
  });

  test("a new tab whose ask is cancelled is closed, never left blank", async () => {
    const pending = () => Array.from({ length: 12 }, () => ({ kind: "pending" }) as ScreenPage);
    const tab = () => {
      const t = { opened: 0, closed: 0, win: { go: () => void t.opened++, close: () => void t.closed++ } };
      return t;
    };
    const api = fakeApi([computer("ready")]);
    const { c, clock } = make(api, "browser");
    c.setShown(true);
    await clock.advance(0);
    c.pageLoaded(c.state.get().pageSeq);

    // Reconnect (or Try again) while the new tab waits.
    api.pages(pending());
    const first = tab();
    c.openElsewhere(first.win);
    await clock.advance(3_000);
    c.reconnect();
    expect(first).toMatchObject({ opened: 0, closed: 1 });

    // Open in a new tab again: the earlier tab goes.
    api.pages(pending());
    const second = tab();
    const third = tab();
    c.openElsewhere(second.win);
    await clock.advance(3_000);
    c.openElsewhere(third.win);
    expect(second).toMatchObject({ opened: 0, closed: 1 });

    // The surface's tab closes.
    await clock.advance(3_000);
    c.dispose();
    expect(third).toMatchObject({ opened: 0, closed: 1 });
    await clock.advance(60_000);
    expect(third).toMatchObject({ opened: 0, closed: 1 });
    expect(second).toMatchObject({ opened: 0, closed: 1 });
  });

  test("a stopped tab shown again reads the list at once and comes up if something started it", async () => {
    const api = fakeApi([computer("stopped")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    expect(c.phase.kind).toBe("stopped");
    c.setShown(false);
    // A hidden tab reads nothing.
    const reads = api.calls.refresh;
    await clock.advance(10 * 60_000);
    expect(api.calls.refresh).toBe(reads);
    // A message to a session on it started it meanwhile.
    api.list = [computer("ready")];
    c.setShown(true);
    await clock.advance(0);
    expect(c.phase.kind).toBe("connecting");
    expect(api.calls.refresh).toBe(reads + 2);
    expect(api.calls.start).toBe(0);
  });

  test("a stopped tab shown again that is still stopped keeps watching", async () => {
    const api = fakeApi([computer("stopped")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    c.setShown(false);
    c.setShown(true);
    await clock.advance(0);
    expect(c.phase.kind).toBe("stopped");
    expect(clock.pending()).toBe(1);
    api.list = [computer("ready")];
    await clock.advance(WATCH_STOPPED_MS);
    expect(c.phase.kind).toBe("connecting");
    expect(api.calls.start).toBe(0);
  });

  test("a computer that left the account says so", async () => {
    const api = fakeApi([]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    expect(c.phase).toEqual({ kind: "failed", message: "This Cloud computer isn’t on your account any more." });
  });

  test("by its own id (the full-window page): plays a computer that has no device yet", async () => {
    const api = fakeApi([computer("ready", { id: "cc-2", deviceId: undefined }), computer("ready")]);
    const clock = new FakeClock();
    const c = new ScreenController({ api, computerId: "cc-2", view: "browser", theme: () => "dark", clock });
    c.setShown(true);
    await clock.advance(0);
    expect(c.phase.kind).toBe("connecting");
    expect(api.calls.page).toBe(1);
  });

  test("by its own id: an id the account never had says it isn't on the account", async () => {
    const api = fakeApi([computer("ready")]);
    const clock = new FakeClock();
    const c = new ScreenController({ api, computerId: "cc-nope", view: "desktop", theme: () => "dark", clock });
    c.setShown(true);
    await clock.advance(0);
    expect(c.phase).toEqual({ kind: "failed", message: "This Cloud computer isn’t on your account." });
    expect(api.calls.page).toBe(0);
  });

  test("by its own id: one that was there and left says so", async () => {
    const api = fakeApi([computer("ready")]);
    const clock = new FakeClock();
    const c = new ScreenController({ api, computerId: "cc-1", view: "desktop", theme: () => "dark", clock });
    c.setShown(true);
    await clock.advance(0);
    api.list = [];
    c.reconnect();
    await clock.advance(0);
    expect(c.phase).toEqual({ kind: "failed", message: "This Cloud computer isn’t on your account any more." });
  });

  test("dispose ends the stream and anything in flight", async () => {
    const api = fakeApi([computer("starting")]);
    const { c, clock } = make(api);
    c.setShown(true);
    await clock.advance(0);
    c.dispose();
    api.list = [computer("ready")];
    await clock.advance(60_000);
    expect(c.phase.kind).toBe("paused");
    expect(api.calls.page).toBe(0);
    expect(clock.pending()).toBe(0);
  });
});

describe("a link for the Cloud browser", () => {
  const URL_BROWSER = "https://sb1-browser.on.boat.dev/stream.html?overlay=0#token=t";

  test("waits until the browser shows, then goes once", async () => {
    const api = fakeApi([computer("ready")]);
    api.pages([{ kind: "page", url: URL_BROWSER, expiresAt: 1 }]);
    const { c } = make(api, "browser");
    c.openLink("http://localhost:5173/");
    c.setShown(true);
    await settle();
    expect(c.phase.kind).toBe("connecting");
    expect(api.calls.opened).toEqual([]);
    expect(c.link.get().queued).toBe("http://localhost:5173/");
    c.pageLoaded(c.state.get().pageSeq);
    await settle();
    expect(api.calls.opened).toEqual([["cc-1", "http://localhost:5173/"]]);
    expect(c.link.get()).toEqual({ queued: undefined, sent: { url: "http://localhost:5173/" }, problem: undefined });
    // On screen, the next goes at once.
    c.openLink("http://localhost:3000/");
    await settle();
    expect(api.calls.opened).toHaveLength(2);
    c.dispose();
  });

  test("never starts a stopped computer; it opens once the person did", async () => {
    const api = fakeApi([computer("stopped")]);
    const { c } = make(api, "browser");
    c.setShown(true);
    await settle();
    c.openLink("http://localhost:5173/");
    await settle();
    expect(c.phase.kind).toBe("stopped");
    expect(api.calls.start).toBe(0);
    expect(c.link.get().queued).toBe("http://localhost:5173/");
    c.dispose();
  });

  test("one that didn't open says why", async () => {
    const api = fakeApi([computer("ready")]);
    api.refuseLinks(new BackendError("rejected", "open the link in the Cloud browser", { detail: "The Cloud browser isn’t running yet. Open it, then try again." }));
    const { c } = make(api, "browser");
    c.setShown(true);
    await settle();
    c.pageLoaded(c.state.get().pageSeq);
    c.openLink("http://localhost:5173/");
    await settle();
    expect(c.link.get().problem).toBe("Couldn’t open the link in the Cloud browser. The Cloud browser isn’t running yet. Open it, then try again.");
    c.dispose();
  });
});
