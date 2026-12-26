// Where surface folders put their descriptor (./list.ts imports them in order).

import { defineSurface, type SurfaceDescriptor, type SurfaceParams } from "./types";

const list: SurfaceDescriptor[] = [];

/** Put a surface in the launcher. Call it once, at the top level of the surface folder's index.ts. */
export function registerSurface<P extends SurfaceParams>(descriptor: SurfaceDescriptor<P>): SurfaceDescriptor {
  const surface = defineSurface(descriptor);
  list.push(surface);
  return surface;
}

/** Every registered surface, in registration order. */
export function registered(): readonly SurfaceDescriptor[] {
  return [...list];
}
