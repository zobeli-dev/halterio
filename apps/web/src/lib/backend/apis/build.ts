// Builds the surface APIs (backend.ts `SurfaceApis`) from a module of factories: each
// export of live/apis/index.ts or demo/apis/index.ts is `(deps) => api`, and its name is
// the API's name on the backend.

export type Factories<D> = Readonly<Record<string, (deps: D) => unknown>>;
export type Built<F> = { readonly [K in keyof F]: F[K] extends (deps: never) => infer A ? A : never };

export function buildApis<D, F extends Factories<D>>(factories: F, deps: D): Built<F> {
  const out: Record<string, unknown> = {};
  for (const [name, make] of Object.entries(factories)) out[name] = make(deps);
  return out as Built<F>;
}
