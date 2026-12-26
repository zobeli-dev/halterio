// The explorer's name search (the engine's `SearchWorkspaceFiles`, the desktop's "Search
// files") and its quick open: Enter opens the best match for what is in the field now,
// never a match left over from what was typed before. While the matches for the current
// text are on their way, Enter waits for them.

import { useEffect, useState } from "react";
import { userError } from "../../../lib/backend/backend";
import { FILES_ACTION, type FileMatch, type FilesApi, type FilesTarget } from "../../../lib/backend/apis/files";

export const SEARCH_DEBOUNCE_MS = 150;
/** The engine's cap (workspace_files.rs MAX_SEARCH_RESULTS). */
export const SEARCH_LIMIT = 200;

/** What a search asks: the trimmed text and whether ignored files count. Results answer one key. */
export const searchKey = (query: string, showAll: boolean): string => `${showAll ? "all" : "tracked"}\n${query.trim()}`;

/** The last search that came back, and the key it answers. */
export interface SearchResult {
  key: string;
  status: "ready" | "error";
  matches: readonly FileMatch[];
  error?: string;
}

export interface SearchState {
  /** The latest answer; it may be for an earlier key while `loading`. */
  result: SearchResult | undefined;
  /** A search for the current key is on its way. */
  loading: boolean;
}

/**
 * Enter in the search field, for the text there now (`key`): open the best match, wait for
 * the matches of this text, or do nothing (no match, the search failed, nothing typed).
 */
export function quickOpen(result: SearchResult | undefined, key: string): { action: "open"; match: FileMatch } | { action: "wait" } | { action: "none" } {
  if (key.endsWith("\n")) return { action: "none" };
  if (result?.key !== key) return { action: "wait" };
  const best = result.status === "ready" ? result.matches[0] : undefined;
  return best ? { action: "open", match: best } : { action: "none" };
}

/** Search as the person types, a short pause after the last key. */
export function useFileSearch(api: FilesApi, target: FilesTarget, query: string, showAll: boolean): SearchState {
  const key = searchKey(query, showAll);
  const [result, setResult] = useState<SearchResult | undefined>(undefined);
  useEffect(() => {
    const text = query.trim();
    if (text === "") return;
    let live = true;
    const timer = setTimeout(() => {
      api.search(target, text, { includeIgnored: showAll, limit: SEARCH_LIMIT }).then(
        (matches) => live && setResult({ key, status: "ready", matches }),
        (error: unknown) => live && setResult({ key, status: "error", matches: [], error: userError(FILES_ACTION.search, error).message }),
      );
    }, SEARCH_DEBOUNCE_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
    // `key` is `query` and `showAll` together.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, target, key]);
  return { result, loading: query.trim() !== "" && result?.key !== key };
}
