// Availability rules more than one surface uses. Pure: tested in surfaces.test.ts.

import { AVAILABLE, HIDDEN, unavailable, type Availability, type SurfaceContext } from "./types";

/**
 * The Git surfaces (Changes, Pull request): a session whose project folder is a Git
 * repository. The desktop's `git_surfaces_available` (shell/canvas_panels.rs): an open
 * chat in a space with `gitDetected`. Hidden on a computer.
 *
 * Until the session's row has loaded the surface counts as available, so a restored tab
 * does not flash a reason on reload.
 */
export function gitSurface(context: SurfaceContext): Availability {
  if (context.kind !== "session") return HIDDEN;
  const session = context.session;
  if (!session) return AVAILABLE;
  const spaceId = session.chat.spaceId;
  if (spaceId === undefined) return unavailable("This session has no project folder.");
  const space = context.project?.spaces.find((s) => s.id === spaceId);
  if (space && !space.gitDetected) return unavailable("This project’s folder isn’t a Git repository.");
  return AVAILABLE;
}

/** Surfaces that need the session's own computer online (terminal, files): its reason when it is not. */
export function hostOnline(context: SurfaceContext): Availability {
  const device = context.device;
  if (device?.presence === "asleep") return unavailable("This Cloud computer is asleep. It wakes when you send a message.");
  if (device?.presence === "offline") return unavailable(`${device.name} is offline.`);
  return AVAILABLE;
}
