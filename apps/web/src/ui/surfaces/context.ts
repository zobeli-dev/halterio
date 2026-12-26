// The context a pane's surfaces get: a session, or a computer without a session.

import { useMemo } from "react";
import { useBackend, useSessionView, useWorkspace } from "../../app/hooks";
import type { CloudComputer } from "../../lib/model/types";
import { useStore } from "../../lib/store";
import type { SurfaceContext, SurfaceContextRef } from "./types";

/** The tab set's storage key: `s:<chatId>` or `c:<deviceId>`. */
export function contextKey(ref: SurfaceContextRef): string {
  return "chatId" in ref ? `s:${ref.chatId}` : `c:${ref.computer}`;
}

/** The full context for a ref, from the workspace. Stable while nothing it holds changes. */
export function useSurfaceContext(ref: SurfaceContextRef): SurfaceContext {
  const chatId = "chatId" in ref ? ref.chatId : undefined;
  const computer = "computer" in ref ? ref.computer : undefined;
  const session = useSessionView(chatId);
  const deviceId = computer ?? session?.deviceId;
  const device = useWorkspace((ws) => (deviceId !== undefined ? ws.deviceById.get(deviceId) : undefined));
  const projectKey = session?.chat.spaceId !== undefined ? session.projectKey : undefined;
  const project = useWorkspace((ws) => (projectKey !== undefined ? ws.projects.find((p) => p.key === projectKey) : undefined));
  // Whether the computer is a Cloud computer: the edge's list, which needs no computer online.
  const cloudComputer = useStore(useBackend().screen.computers, (list): CloudComputer | null | undefined => {
    if (deviceId === undefined) return null;
    if (list.data) return list.data.find((c) => c.deviceId === deviceId) ?? null;
    // Loading, or failed before any list arrived: not known (a surface that needs it says so).
    return undefined;
  }, sameComputer);
  return useMemo<SurfaceContext>(
    () =>
      chatId !== undefined
        ? { kind: "session", key: contextKey({ chatId }), chatId, session, project, deviceId, device, cloudComputer }
        : { kind: "computer", key: contextKey({ computer: computer ?? "" }), deviceId: computer ?? "", device, cloudComputer },
    [chatId, computer, session, project, deviceId, device, cloudComputer],
  );
}

/** A list read again gives new rows: the same computer in the same state is no change. */
const sameComputer = (a: CloudComputer | null | undefined, b: CloudComputer | null | undefined): boolean =>
  a === b || (!!a && !!b && a.id === b.id && a.state === b.state && a.name === b.name && a.deviceId === b.deviceId && a.error === b.error);
