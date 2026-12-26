// A bug's settled crew and the reports they left (H9, docs/design/hive.md §6, "Done"). The
// engine names a crew session's report after it (`reports/<title>-<key>.md`); the Overview
// finds it again by the same key. Pure, and word for word with crates/proto/src/hive_done.rs;
// hive-done.test.ts runs its test vectors.

import type { HomeFile } from "./hive";

/** The Done block shows this many settled crew sessions before "Show more". */
export const DONE_SHOWN = 5;
/** The most a row's line holds before it is cut with "…". */
const LINE_CHARS = 160;

/** The key a crew session's report carries in its name: the first eight ASCII letters and digits of its chat id. */
export function reportKey(chatId: string): string {
  return Array.from(chatId)
    .filter((c) => /^[A-Za-z0-9]$/.test(c))
    .slice(0, 8)
    .join("");
}

/** `chatId`'s report among a home's files: `reports/<anything>-<key>.md` or `reports/<key>.md`; the newest when there are several. */
export function reportFor<T extends Pick<HomeFile, "name" | "modifiedMs">>(files: readonly T[], chatId: string): T | undefined {
  const key = reportKey(chatId);
  if (key === "") return undefined;
  let best: T | undefined;
  for (const file of files) {
    if (!file.name.startsWith("reports/") || !file.name.endsWith(".md")) continue;
    const stem = file.name.slice("reports/".length, -".md".length);
    const matches = stem === key || (stem.endsWith(key) && stem.slice(0, -key.length).endsWith("-"));
    // Rust's `max_by_key`: the last of equals wins.
    if (matches && (best === undefined || file.modifiedMs >= best.modifiedMs)) best = file;
  }
  return best;
}

const trim = (text: string): string => text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");

/** A Markdown heading: a run of `#` then a space (or nothing). `#412 is merged` is a line. */
function isHeading(line: string): boolean {
  const rest = line.replace(/^#+/, "");
  return rest.length < line.length && (rest === "" || rest.startsWith(" "));
}

/** The line without its list marks (`- `, `* `, `+ `, nested ones too); `**bold**` keeps its stars. */
function stripListMark(line: string): string {
  let out = line;
  for (;;) {
    out = trim(out);
    const first = out[0];
    if (first !== "-" && first !== "*" && first !== "+") return out;
    const rest = out.slice(1);
    if (rest !== "" && !rest.startsWith(" ")) return out;
    out = rest;
  }
}

const LABELS = ["Its result:", "Its last reply:", "Branch:", "Files:", "Pull request:"];

/** What a report says, in one line: its first line that isn't blank, a heading or one of the engine's labels, without a list mark, at most 160 characters. */
export function reportLine(text: string): string | undefined {
  const line = text
    .split("\n")
    .map((l) => trim(l.replace(/\r$/, "")))
    .filter((l) => l !== "" && !isHeading(l))
    .find((l) => !LABELS.some((label) => l.startsWith(label)));
  if (line === undefined) return undefined;
  const bare = stripListMark(line);
  if (bare === "") return undefined;
  const all = Array.from(bare);
  if (all.length <= LINE_CHARS) return bare;
  return `${all
    .slice(0, LINE_CHARS - 1)
    .join("")
    .replace(/\p{White_Space}+$/u, "")}…`;
}

/** A whole `http(s)://` link: nothing a click could run or open locally. */
function isLink(url: string): boolean {
  return (
    (url.startsWith("https://") || url.startsWith("http://")) && new TextEncoder().encode(url).length <= 2048 && !/[\p{White_Space}\p{Cc}]/u.test(url)
  );
}

/**
 * The pull request a report names (`Pull request: <url>`): its URL, and its number when the
 * URL ends in one. Only a whole `http(s)://` link on a line that ends in the text counts (the
 * report is agent text, and the chip opens the link).
 */
export function reportPullRequest(text: string): { url: string; number?: number } | undefined {
  const lines = text.split(/(?<=\n)/);
  for (const raw of lines) {
    if (!raw.endsWith("\n")) continue;
    const line = trim(raw);
    if (!line.startsWith("Pull request:")) continue;
    const url = trim(line.slice("Pull request:".length));
    if (!isLink(url)) continue;
    const last = url.replace(/\/+$/, "").split("/").pop() ?? "";
    const number = /^\+?[0-9]+$/.test(last) ? Number(last) : undefined;
    return number !== undefined && Number.isSafeInteger(number) ? { url, number } : { url };
  }
  return undefined;
}
