// The Cloud desktop and Cloud browser surfaces' calls (src/ui/surfaces/cloud-screen):
// a Cloud computer's screen, played by its host in a page of its own
// (docs/design/cloud-computer.md "Watching the screen", docs/design/web-app.md §3.4).
//
// Every call goes to the edge through the app server's allowlisted proxy (/api/edge/*),
// not through an engine: the screen works with none of the person's computers online.
// The desktop app asks its engine (`CloudComputerScreen`), which asks the same edge route.

import type { ReadableStore } from "../../store";
import type { Loadable } from "../backend";
import type { CloudComputer } from "../../model/types";

export type ScreenView = "desktop" | "browser";
export type ScreenTheme = "dark" | "light";

/**
 * One answer to `page`. `pending`: the computer's host is still preparing the stream (the
 * first one after a start can take a while); ask again in a few seconds.
 *
 * `url` carries a short-lived secret: it must be opened within 10 minutes, and a reload
 * needs a new one. Keep it in memory only: never in storage, the router URL, a log or
 * anything shown.
 */
export type ScreenPage = { kind: "page"; url: string; expiresAt: number } | { kind: "pending" };

export interface ScreenApi {
  /**
   * The account's Cloud computers, as the edge lists them: works with no computer
   * online. Read when first subscribed, then every 3 s while one is starting, stopping or
   * otherwise between states; otherwise only on `refresh` (listing makes the edge ask the
   * machines' host, so nothing polls an idle list).
   * HTTP: `GET /cloud/{org}/computers` (proxy).
   */
  readonly computers: ReadableStore<Loadable<readonly CloudComputer[]>>;
  /** Read the list now. Rejects with a `BackendError`; the store keeps the last list. */
  refresh(): Promise<readonly CloudComputer[]>;
  /**
   * Start a stopped Cloud computer. Only ever on a click: looking never starts a machine.
   * Resolves once the edge took it (`starting`); follow `computers` until it is `ready`.
   * HTTP: `POST /cloud/{org}/computers/{id}/start` (proxy).
   */
  start(computerId: string): Promise<void>;
  /**
   * Ask once for a page that plays a running computer's `view`. Never starts a machine;
   * a stopped one is refused. Each page restarts the computer's idle window once, so a
   * page left open never keeps it up: ask again only when the person asks to see it.
   * HTTP: `POST /cloud/{org}/computers/{id}/screen {view, theme}` (proxy).
   */
  page(computerId: string, view: ScreenView, theme: ScreenTheme): Promise<ScreenPage>;
  /**
   * Open an http(s) address in the browser that the `browser` view plays. Its stream takes
   * no paste, so this is how a link gets there. The computer opens it: `localhost` is its
   * own. Refused while that browser isn't running.
   * HTTP: `POST /cloud/{org}/computers/{id}/open {url}` (proxy).
   */
  open(computerId: string, url: string): Promise<void>;
}

/** What a demo backend's page plays instead of a stream: no frame, a placeholder. */
export const DEMO_STREAM_URL = "demo:cloud-screen";
