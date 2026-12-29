// Links to a page on the session's Cloud computer: `http://localhost:5173/` in a reply, a
// terminal or the Servers list. This browser can't open them (its localhost is the
// person's own computer), and the Cloud browser's stream takes no paste, so they are
// handed to the Cloud browser through the edge (`ScreenApi.open`).
// docs/design/cloud-computer.md "Pages the session runs".

import { createContext } from "react";
import { createStore } from "../../../lib/store";
import type { CloudComputer } from "../../../lib/model/types";
import { openSurface } from "../open";

const LOOPBACK = /^(localhost|.+\.localhost|127(\.\d+){3}|0\.0\.0\.0|\[::1\])$/;

/** Whether `href` is a page on whichever computer opens it. */
export function isOwnLocalhost(href: string): boolean {
  try {
    const url = new URL(href);
    return (url.protocol === "http:" || url.protocol === "https:") && LOOPBACK.test(url.hostname);
  } catch {
    return false;
  }
}

/**
 * What the person typed as an address the edge takes: http(s), without a sign-in in it. A
 * bare host gets https, a bare localhost http, as the desktop's browser does. Undefined
 * when it isn't one.
 */
export function linkAddress(text: string): string | undefined {
  const typed = text.trim();
  if (typed === "" || /\s/.test(typed)) return undefined;
  const parse = (value: string): URL | undefined => {
    try {
      const url = new URL(value);
      return (url.protocol === "http:" || url.protocol === "https:") && url.username === "" && url.password === "" ? url : undefined;
    } catch {
      return undefined;
    }
  };
  if (typed.includes("://")) return parse(typed)?.href;
  // `localhost:3000` parses as a scheme: only a port may follow the colon.
  const host = typed.split(/[/?#]/)[0] ?? "";
  if (!host.startsWith("[") && host.includes(":") && !/:\d+$/.test(host)) return undefined;
  return parse(isOwnLocalhost(`http://${typed}`) ? `http://${typed}` : `https://${typed}`)?.href;
}

/** A link on its way to a computer's Cloud browser. In memory only: an address can carry a token. */
export interface PendingLink {
  deviceId: string;
  url: string;
}
const store = createStore<PendingLink | undefined>(undefined);
export const pendingLink = store;

/** The Cloud browser of `deviceId` takes the link meant for it, once. */
export function takeLink(deviceId: string): string | undefined {
  const link = store.get();
  if (link?.deviceId !== deviceId) return undefined;
  store.set(undefined);
  return link.url;
}

/** Whether the computer a session runs on has a browser to open its pages in. */
export const opensLinks = (computer: CloudComputer | null | undefined): computer is CloudComputer & { deviceId: string } =>
  !!computer && computer.screen !== false && computer.deviceId !== undefined;

/** Show the session's Cloud browser and open `url` in it. */
export function openInCloudBrowser(url: string, target: { chatId: string; deviceId: string }): boolean {
  store.set({ deviceId: target.deviceId, url });
  if (openSurface("cloudBrowser", { chatId: target.chatId })) return true;
  store.set(undefined);
  return false;
}

/** Opens localhost links of a session on a Cloud computer. Null anywhere else: they are plain links. */
export interface HostLinks {
  open(href: string): void;
}
export const HostLinkContext = createContext<HostLinks | null>(null);
