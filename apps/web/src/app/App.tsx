import { useEffect, useState } from "react";
import type { Backend } from "../lib/backend/backend";
import { APP_HEADER } from "../lib/protocol/token";
import { useStore } from "../lib/store";
import { BackendProvider } from "./backend-context";
import { GateLoading, SignedOut } from "./SignedOut";

// The shell (sidebar, transcript, composer) is its own chunk: a signed-out visitor only
// downloads the sign-in page. Not React.lazy: a Suspense fallback, once shown, holds the
// content back for React's fallback throttle (about 300 ms), and the chunk usually arrives
// sooner than that, since a signed-in visit starts it beside the backend (`chooseBackend`).
type ShellModule = typeof import("./Shell");
let shellModule: ShellModule | undefined;
let shellLoading: Promise<ShellModule> | undefined;
function loadShell(): Promise<ShellModule> {
  if (!shellLoading) {
    const started = import("./Shell").then((m) => (shellModule = m));
    shellLoading = started;
    // A failed load (offline) may be retried by the next mount.
    started.catch(() => {
      if (shellLoading === started) shellLoading = undefined;
    });
  }
  return shellLoading;
}

/**
 * `?demo=1` selects the DemoBackend; `?demoSpeed=` scales its clock (0 freezes it),
 * `?demoConn=` and `?demoFail=` start it in a connection or failure state.
 * Each backend is its own chunk, so a signed-in visit never downloads the demo's data.
 */
export async function chooseBackend(): Promise<Backend> {
  const search = window.location.search;
  if (new URLSearchParams(search).get("demo") === "1") {
    // The demo is signed in from the start: fetch the shell's code beside its backend.
    void loadShell();
    const demo = await import("../lib/backend/demo");
    return demo.createDemoBackend(demo.demoOptionsFromQuery(search));
  }
  // Ask for the session while the backend's chunk downloads (index.html modulepreloads it),
  // not after: the first paint waits for both.
  const session = fetchSession();
  // A failure is the backend's to report when it reads the answer; this only keeps it from
  // surfacing as unhandled if the backend's chunk itself fails to load.
  session.catch(() => {});
  return (await import("../lib/backend/live")).createLiveBackend({ session });
}

/** `GET /api/session`; signed in, it also starts the shell's code, so that loads beside the backend. */
function fetchSession(): Promise<Response> {
  return fetch("/api/session", { headers: APP_HEADER, credentials: "same-origin", cache: "no-store" }).then((response) => {
    if (response.ok) {
      response
        .clone()
        .json()
        .then((body: { signedIn?: boolean; org?: unknown }) => {
          if (body?.signedIn === true && body.org) void loadShell();
        })
        .catch(() => {
          // The backend reads the same answer and reports what is wrong.
        });
    }
    return response;
  });
}

/** One backend per page load. (StrictMode mounts effects twice in dev; backends tolerate start → dispose → start.) */
export function App({ backend }: { backend: Backend }) {
  return (
    <BackendProvider backend={backend}>
      <Gate backend={backend} />
    </BackendProvider>
  );
}

function Gate({ backend }: { backend: Backend }) {
  const auth = useStore(backend.auth);
  if (auth.status === "signedIn") return <SignedIn />;
  return <SignedOut auth={auth} />;
}

/** The shell once its chunk is here (at once when it already is), the loading page until then. */
function SignedIn() {
  const [loaded, setLoaded] = useState<{ module?: ShellModule; error?: unknown }>(() => ({ module: shellModule }));
  useEffect(() => {
    if (loaded.module || loaded.error !== undefined) return;
    let on = true;
    loadShell().then(
      (module) => on && setLoaded({ module }),
      (error: unknown) => on && setLoaded({ error }),
    );
    return () => {
      on = false;
    };
  }, [loaded]);
  // As React.lazy did: a chunk that can't load is the nearest error boundary's.
  if (loaded.error !== undefined) throw loaded.error;
  if (!loaded.module) return <GateLoading />;
  const { Shell } = loaded.module;
  return <Shell />;
}
