import { createContext, useContext, useEffect, type ReactNode } from "react";
import type { Backend } from "../lib/backend/backend";

const BackendContext = createContext<Backend | null>(null);

/** Provides the backend and runs its lifecycle: `start` on mount, `dispose` on unmount. */
export function BackendProvider({ backend, children }: { backend: Backend; children: ReactNode }) {
  useEffect(() => {
    backend.start();
    return () => backend.dispose();
  }, [backend]);
  return <BackendContext.Provider value={backend}>{children}</BackendContext.Provider>;
}

/** The backend. The only way UI code reaches data. */
export function useBackend(): Backend {
  const backend = useContext(BackendContext);
  if (!backend) throw new Error("useBackend needs a BackendProvider above it");
  return backend;
}
