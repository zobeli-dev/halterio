// Lookups over the ordered list in ./list.ts, and the checks every list must pass.

import { SURFACES } from "./list";
import type { Availability, SurfaceContext, SurfaceDescriptor, SurfaceParams } from "./types";

const ID_RE = /^[a-z][A-Za-z0-9]{0,31}$/;
const SHORTCUT_RE = /^[A-Z0-9]$/;

/** Problems with a surface list: duplicate ids or keys, bad ids. Empty = fine. */
export function checkSurfaces(list: readonly SurfaceDescriptor[]): string[] {
  const problems: string[] = [];
  const ids = new Set<string>();
  const keys = new Map<string, string>();
  for (const s of list) {
    if (!ID_RE.test(s.id)) problems.push(`surface id "${s.id}" must be camelCase letters and digits`);
    if (ids.has(s.id)) problems.push(`surface id "${s.id}" is listed twice`);
    ids.add(s.id);
    if (s.shortcut === undefined) {
      if (s.launcher !== false) problems.push(`surface "${s.id}" is in the launcher and needs a shortcut`);
    } else {
      if (!SHORTCUT_RE.test(s.shortcut)) problems.push(`surface "${s.id}": shortcut "${s.shortcut}" must be one key, A–Z or 0–9`);
      const taken = keys.get(s.shortcut);
      if (taken !== undefined) problems.push(`surfaces "${taken}" and "${s.id}" share the shortcut ${s.shortcut}`);
      keys.set(s.shortcut, s.id);
    }
    if (s.label.trim() === "") problems.push(`surface "${s.id}" has no label`);
  }
  return problems;
}

// Read on first lookup, not when this module loads: a surface folder's index.ts may import
// ../open (and so ../store and this file) while ./list.ts is still importing the folders,
// and a top-level read of SURFACES there would throw "Cannot access 'SURFACES' before
// initialization". Every lookup runs after the app's modules have loaded.
let table: { list: readonly SurfaceDescriptor[]; byId: ReadonlyMap<string, SurfaceDescriptor> } | undefined;

function lookup(): NonNullable<typeof table> {
  if (table) return table;
  const problems = checkSurfaces(SURFACES);
  if (problems.length > 0) throw new Error(`src/ui/surfaces/list.ts: ${problems.join("; ")}`);
  table = { list: SURFACES, byId: new Map(SURFACES.map((s) => [s.id, s])) };
  return table;
}

export function surfaces(): readonly SurfaceDescriptor[] {
  return lookup().list;
}

export function surfaceById(id: string): SurfaceDescriptor | undefined {
  return lookup().byId.get(id);
}

/** A descriptor's availability; a descriptor that throws reads as unavailable rather than breaking the pane. */
export function availabilityOf(surface: SurfaceDescriptor, context: SurfaceContext): Availability {
  try {
    return surface.availability(context);
  } catch {
    return { state: "unavailable", reason: `${surface.label} couldn’t check whether it works here.` };
  }
}

/** What the launcher lists for a context, in list order: every launcher surface that is not hidden. */
export function launcherEntries(context: SurfaceContext, list: readonly SurfaceDescriptor[] = SURFACES): { surface: SurfaceDescriptor; availability: Availability }[] {
  return list
    .filter((surface) => surface.launcher !== false)
    .map((surface) => ({ surface, availability: availabilityOf(surface, context) }))
    .filter((e) => e.availability.state !== "hidden");
}

/** Params a surface accepts: its `parseParams`, or the record as it is. Undefined = refused. */
export function acceptParams(surfaceId: string, params: SurfaceParams): SurfaceParams | undefined {
  const surface = surfaceById(surfaceId);
  if (!surface) return undefined;
  if (!surface.parseParams) return params;
  try {
    return surface.parseParams(params);
  } catch {
    return undefined;
  }
}

/** Whether a tab holds something on a computer (the descriptor's `holds`). A descriptor that throws: yes. */
export function tabHolds(surfaceId: string, params: SurfaceParams): boolean {
  const surface = surfaceById(surfaceId);
  if (!surface?.holds) return false;
  try {
    return surface.holds(params);
  } catch {
    return true;
  }
}

/** The instance key of a tab of a `multiple` surface. */
export function instanceKeyOf(surfaceId: string, params: SurfaceParams): string | undefined {
  const surface = surfaceById(surfaceId);
  try {
    return surface?.instanceKey?.(params);
  } catch {
    return undefined;
  }
}
