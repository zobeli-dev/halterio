// What the transcript's pieces share: the session context, clipboard, images.

import { createContext, useContext, useEffect, useRef, useState } from "react";
import type { Backend } from "../../lib/backend/backend";
import { IconButton, toast } from "../primitives";

export interface TranscriptContext {
  backend: Backend;
  chatId: string;
  /** The session's computer: where its files and uploads live. */
  hostDeviceId: string;
  hostName: string;
}

export const TrContext = createContext<TranscriptContext | null>(null);

export function useTr(): TranscriptContext {
  const value = useContext(TrContext);
  if (!value) throw new Error("transcript context missing");
  return value;
}

export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    // No clipboard permission (an insecure origin, or the tab lost focus): the old way.
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    let ok = false;
    try {
      ok = document.execCommand("copy");
    } catch {
      ok = false;
    }
    area.remove();
    if (!ok) toast("Couldn’t copy. Your browser blocked the clipboard.", { tone: "danger" });
    return ok;
  }
}

/** A 22px copy button that shows a check for a moment after it copies. */
export function CopyButton({ text, label, size = 22, className }: { text: string | (() => string); label: string; size?: 22 | 24; className?: string }) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  return (
    <IconButton
      icon={copied ? "check" : "copy"}
      label={copied ? "Copied" : label}
      size={size}
      iconSize={13}
      tooltipSide="top"
      className={className}
      onClick={() => {
        void copyText(typeof text === "function" ? text() : text).then((ok) => {
          if (!ok) return;
          setCopied(true);
          clearTimeout(timer.current);
          timer.current = setTimeout(() => setCopied(false), 1600);
        });
      }}
    />
  );
}

// ───────────────────────────── images ─────────────────────────────

const blobs = new Map<string, Promise<Blob>>();
const BLOB_CACHE = 48;

function fetchAttachment(backend: Backend, deviceId: string, path: string): Promise<Blob> {
  const key = `${deviceId}\n${path}`;
  let hit = blobs.get(key);
  if (!hit) {
    hit = backend.readAttachment(deviceId, path);
    blobs.set(key, hit);
    hit.catch(() => blobs.delete(key));
    if (blobs.size > BLOB_CACHE) blobs.delete(blobs.keys().next().value as string);
  }
  return hit;
}

export type ImageState = { status: "loading" } | { status: "ready"; url: string } | { status: "error" };

/** An image on a computer, as an object URL for as long as the component is mounted. */
export function useAttachment(deviceId: string, path: string): ImageState {
  const { backend } = useTr();
  const [state, setState] = useState<ImageState>({ status: "loading" });
  useEffect(() => {
    let live = true;
    let url: string | undefined;
    setState({ status: "loading" });
    fetchAttachment(backend, deviceId, path).then(
      (blob) => {
        if (!live) return;
        // Only image bytes are ever handed to an <img>; SVG is an image there too and cannot run script.
        url = URL.createObjectURL(blob);
        setState({ status: "ready", url });
      },
      () => live && setState({ status: "error" }),
    );
    return () => {
      live = false;
      if (url) URL.revokeObjectURL(url);
    };
  }, [backend, deviceId, path]);
  return state;
}
