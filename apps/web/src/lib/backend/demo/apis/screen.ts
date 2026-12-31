// The screen API on fixtures (apis/screen.ts). The demo's Cloud computer is the one
// `backend.cloud` plays: stop it on the Computers page and its Cloud desktop reads
// "stopped"; Start in the pane starts it. A page is `DEMO_STREAM_URL`, which the surface
// draws as a placeholder in its 16:9 stage (no frame: the app's CSP frames only Boat).
// Like the real one it works with no computer online (`?demoConn=none`): the list then
// comes from the fixture, and Start needs a computer, as the demo's Cloud calls do.
//
// `?demoFail=` kinds:
//   screen        every page is refused (the host couldn’t prepare the stream)
//   screenStart   Start is refused
//   screenOpen    a link isn't opened in the Cloud browser
//   browserStuck  the browser's stream never comes up (Boat's browser_not_ready after a
//                 long stop): the browser view stays `pending` until the surface gives up

import type { CloudComputer } from "../../../model/types";
import { createStore } from "../../../store";
import { DEMO_STREAM_URL, type ScreenApi, type ScreenPage } from "../../apis/screen";
import { BackendError, type Loadable } from "../../backend";
import { demoCloudComputers } from "../data";
import type { DemoApiDeps } from "./deps";

const LIST = "load your Cloud computers";
const START = "start the Cloud computer";

export function screen(deps: DemoApiDeps): ScreenApi {
  const fixture = demoCloudComputers(deps.t0).computers;
  /** The browser's first ask after a start is answered `pending`, as Boat's often is. */
  let browserWarm = false;

  const current = (): Loadable<readonly CloudComputer[]> => {
    const cloud = deps.cloud.computers.get();
    return { status: "ready", data: cloud.data?.computers ?? fixture };
  };
  const computers = createStore<Loadable<readonly CloudComputer[]>>(current(), {
    equals: (a, b) => a.status === b.status && a.data === b.data,
    onActive: (store) => {
      store.set(current());
      return deps.cloud.computers.subscribe(() => store.set(current()));
    },
  });

  /**
   * Like `deps.check`, but no computer online is fine: these calls go to the edge. Throws
   * `network` when the browser is offline, and `rejected` with `detail` when `?demoFail=`
   * lists `kind` (readable only while the demo has a computer online).
   */
  const check = (action: string, kind?: string, detail?: string) => {
    try {
      deps.check(action, kind, detail);
    } catch (error) {
      if (error instanceof BackendError && error.code === "noComputer") return;
      throw error;
    }
  };
  const failing = (kind: string): boolean => {
    try {
      deps.check("", kind);
      return false;
    } catch (error) {
      return error instanceof BackendError && error.code === "rejected";
    }
  };

  return {
    computers,
    async refresh() {
      check(LIST);
      const list = await deps.later(() => current().data ?? fixture, 120);
      computers.set(current());
      return list;
    },
    async start(computerId) {
      check(START, "screenStart", "The Cloud computer didn’t start: its host is at capacity. Try again in a minute.");
      browserWarm = false;
      await deps.cloud.startComputer(computerId);
    },
    async page(computerId, view): Promise<ScreenPage> {
      const action = `show the Cloud computer’s ${view}`;
      check(action, "screen", "The Cloud computer’s host couldn’t prepare the stream.");
      // Boat's browser_not_ready: the edge answers `pending` for as long as it lasts.
      if (view === "browser" && failing("browserStuck")) return deps.later<ScreenPage>({ kind: "pending" }, 600);
      const computer = (current().data ?? fixture).find((c) => c.id === computerId);
      if (!computer) throw new BackendError("rejected", action, { detail: "This Cloud computer isn’t on your account any more." });
      if (computer.state !== "ready") throw new BackendError("rejected", action, { detail: "Start this Cloud computer first.", raw: "HTTP 409 not_ready" });
      if (view === "browser" && !browserWarm) {
        browserWarm = true;
        return deps.later<ScreenPage>({ kind: "pending" }, 1_500);
      }
      return deps.later<ScreenPage>({ kind: "page", url: DEMO_STREAM_URL, expiresAt: deps.now() + 600_000 }, 700);
    },
    async open() {
      check("open the link in the Cloud browser", "screenOpen", "The Cloud browser isn’t running yet. Open it, then try again.");
      await deps.later(() => undefined, 400);
    },
  };
}
