// Another surface asks a session's composer to take an example and the keyboard (the Hive's
// Schedule: "Ask Checkout to set one up…", schedule.rs `ASK_PREFILL`). The composer fills it
// in only while its draft is empty, so nothing the person typed is lost.

import { createStore } from "../../lib/store";

export interface PrefillRequest {
  /** The composer's draft key: the session's id. */
  key: string;
  text: string;
  nonce: number;
}

export const prefillRequests = createStore<PrefillRequest | null>(null);
let nonce = 0;

export function prefillComposer(key: string, text: string): void {
  prefillRequests.set({ key, text, nonce: ++nonce });
}

/** What the draft becomes: the example only in an empty one. */
export const withPrefill = (draft: string, text: string): string => (draft.trim() === "" ? text : draft);
