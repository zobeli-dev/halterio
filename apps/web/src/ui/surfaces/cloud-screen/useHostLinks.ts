import { useMemo } from "react";
import { useBackend } from "../../../app/hooks";
import { useStore } from "../../../lib/store";
import { openInCloudBrowser, opensLinks, type HostLinks } from "./links";

/** The localhost links of `chatId`, a session on `deviceId`: null unless that is a Cloud computer with a browser. */
export function useHostLinks(chatId: string, deviceId: string | undefined): HostLinks | null {
  const cloud = useStore(useBackend().screen.computers, (list) => deviceId !== undefined && opensLinks(list.data?.find((c) => c.deviceId === deviceId)));
  return useMemo(() => (cloud && deviceId !== undefined ? { open: (href) => void openInCloudBrowser(href, { chatId, deviceId }) } : null), [cloud, chatId, deviceId]);
}
