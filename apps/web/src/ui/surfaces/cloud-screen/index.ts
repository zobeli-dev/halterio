// Cloud desktop and Cloud browser: the screen of the Cloud computer a session runs on
// (CloudScreen.tsx), or, on the Computers page, of a running Cloud computer. The desktop's
// picker rows "Cloud desktop" and "Cloud browser" (crates/ui/src/shell/cloud_screen_pane.rs).

import { lazy } from "react";
import { registerSurface } from "../registered";
import { AVAILABLE, HIDDEN, type Availability, type SurfaceContext } from "../types";

/**
 * Only for a computer that is a Cloud computer: the session's host, or the Computers
 * page's choice, at a cloud provider with a screen to watch. Hidden only once the edge's list says the computer isn't one, or has none. While that
 * isn't known (the list loading, or failed before it arrived) it counts as available, as
 * the Git surfaces do before the session's row loads: a restored tab then doesn't flash
 * "doesn’t work for this session", and the surface itself says what it finds (it reads
 * the list again, and a failure reads "Couldn’t …" with Try again).
 */
export function cloudScreenAvailability(context: SurfaceContext): Availability {
  return context.cloudComputer === null || context.cloudComputer?.screen === false ? HIDDEN : AVAILABLE;
}

/** Wide enough for a picture worth looking at: 720 × 405. */
const WIDTH = 720;

registerSurface({
  id: "cloudDesktop",
  label: "Cloud desktop",
  icon: "monitor",
  shortcut: "M",
  availability: cloudScreenAvailability,
  component: lazy(() => import("./CloudScreen").then((m) => ({ default: m.CloudDesktop }))),
  useTab: (context) => ({ description: context.cloudComputer ? `Cloud desktop of ${context.cloudComputer.name}` : "Cloud desktop" }),
  wantsWidth: WIDTH,
  keepMounted: true,
});

registerSurface({
  id: "cloudBrowser",
  label: "Cloud browser",
  icon: "globe",
  shortcut: "W",
  availability: cloudScreenAvailability,
  component: lazy(() => import("./CloudScreen").then((m) => ({ default: m.CloudBrowser }))),
  useTab: (context) => ({ description: context.cloudComputer ? `Cloud browser of ${context.cloudComputer.name}` : "Cloud browser" }),
  wantsWidth: WIDTH,
  keepMounted: true,
});
