// The side chat surface's rules, pure. Ported from the desktop:
//   - a new side chat copies its parent (crates/ui/src/shell/side_chats.rs
//     `create_child_chat`, state.rs `unsaved_side_chat_create`): the same computer, project,
//     folder, branch and agent settings, with `parentChatId` set;
//   - the list is the lanes card's (shell/session_lanes.rs `child_chat_rows`): live side
//     chats, the ones that need you first, then the most recent;
//   - a title is the chat's title, else its last message, else "New side chat";
//   - the surface picker's "Side chat" forks the session (side_chats.rs `create_side_chat`);
//     the list's New side chat starts an empty one, and its Fork session forks.

import { BackendError, type NewSessionTarget } from "../../../lib/backend/backend";
import type { Chat, ChatConfig, ChatIndicator } from "../../../lib/model/types";
import type { SessionView, WorkspaceSnapshot } from "../../../lib/model/view";
import { sideChatsOf } from "../../../lib/model/view";
import type { SurfaceParams } from "../types";

export const NEW_SIDE_CHAT = "New side chat";
/** The list tab's title (the desktop's lanes card heading). */
export const SIDE_CHATS = "Side chats";

/**
 * A side chat tab's params, one of:
 *   { chatId }   that side chat;
 *   { fork }     forking the session into a side chat with this id (minted up front, so a
 *                reload mid-fork asks again for the same one and gets it);
 *   { list }     the session's side chats and subagents, and New side chat;
 *   {}           just opened (the launcher): it forks the session, as the desktop's
 *                surface picker does.
 */
export type SideChatParams = { readonly chatId?: string; readonly fork?: string; readonly list?: boolean };

const ID_RE = /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/;

const idOrNone = (raw: SurfaceParams[string] | undefined): string | null | undefined => {
  if (raw === undefined || raw === null) return null;
  return typeof raw === "string" && ID_RE.test(raw) ? raw : undefined;
};

/** Keep well-formed ids and nothing else; refuse a malformed one. */
export function parseSideChatParams(raw: SurfaceParams): SideChatParams | undefined {
  const chatId = idOrNone(raw.chatId);
  const fork = idOrNone(raw.fork);
  if (chatId === undefined || fork === undefined) return undefined;
  if (chatId !== null) return { chatId };
  if (fork !== null) return { fork };
  return raw.list === true ? { list: true } : {};
}

/** Tabs with the same key are the same: one per side chat (or fork), and one list. */
export function sideChatInstanceKey(params: SideChatParams): string | undefined {
  return params.chatId ?? params.fork ?? (params.list === true ? "list" : undefined);
}

/**
 * Where a side chat of `parent` runs: the parent's computer and folder. In a project it
 * reuses the parent's checkout (the folder it runs in, a worktree or the project folder,
 * and its branch); with no project, the parent's scratch folder.
 */
export function sideChatTarget(parent: Pick<Chat, "deviceId" | "spaceId" | "cwd" | "branch">): NewSessionTarget {
  const branch = parent.branch !== undefined && parent.branch.trim() !== "" ? parent.branch : undefined;
  if (parent.spaceId !== undefined) {
    if (parent.cwd !== undefined && parent.cwd !== "") return { kind: "project", spaceId: parent.spaceId, checkout: { kind: "existingWorktree", path: parent.cwd, branch: branch ?? "" } };
    return { kind: "project", spaceId: parent.spaceId, checkout: { kind: "current", branch } };
  }
  return parent.cwd !== undefined && parent.cwd !== "" ? { kind: "none", deviceId: parent.deviceId, cwd: parent.cwd } : { kind: "none", deviceId: parent.deviceId };
}

/** The agent, model and effort a new side chat starts with: its parent's, else `fallback`. */
export function sideChatConfig(parent: Pick<Chat, "config"> | undefined, fallback: ChatConfig): ChatConfig {
  const config = parent?.config;
  if (!config) return fallback;
  return { ...config, modelOptions: config.modelOptions ?? {}, sandbox: config.sandbox ?? fallback.sandbox };
}

/** A side chat titles itself on its first turn; until then its last message, else a placeholder. */
export function sideChatTitle(view: Pick<SessionView, "chat" | "untitled" | "title"> | undefined): string {
  if (!view) return NEW_SIDE_CHAT;
  if (!view.untitled) return view.title;
  const preview = view.chat.lastMessagePreview?.trim();
  return preview !== undefined && preview !== "" ? preview : NEW_SIDE_CHAT;
}

/** The status pill of a side chat row: every state but idle (which shows the time instead). */
export function statusPill(indicator: ChatIndicator): string | undefined {
  switch (indicator) {
    case "working":
      return "Running";
    case "awaitingInput":
      return "Needs you";
    case "errored":
      return "Failed";
    case "completed":
      return "Done";
    case "idle":
      return undefined;
  }
}

const urgency = (i: ChatIndicator): number => (i === "awaitingInput" ? 0 : i === "errored" ? 1 : 2);

/** A row of the side chat list. */
export interface SideChatRow {
  view: SessionView;
  title: string;
  /** Its own branch, shown when it is not the parent's. */
  branch?: string;
  /** `lastMessageAt ?? createdAt`. */
  activity: number;
}

/** The live side chats of `parentId`: the ones that need you, then failed, then by recency. */
export function sideChatRows(ws: WorkspaceSnapshot, parentId: string): SideChatRow[] {
  const parentBranch = ws.byId.get(parentId)?.branch;
  return sideChatsOf(ws, parentId)
    .filter((v) => !v.settled)
    .map((view) => ({
      view,
      title: sideChatTitle(view),
      branch: view.branch !== undefined && view.branch !== parentBranch ? view.branch : undefined,
      activity: view.sortAt,
    }))
    .sort((a, b) => urgency(a.view.indicator) - urgency(b.view.indicator) || b.activity - a.activity || (a.view.id < b.view.id ? -1 : 1));
}

export { runningSideChats } from "../../../lib/model/side-chats";

/** What went wrong starting a side chat, as one sentence that ends with a stop. */
export function startFailure(error: unknown): string {
  const said = error instanceof Error && error.message !== "" ? error.message : "Couldn’t start the side chat.";
  const sentence = said.replace(/^Couldn’t start the session/, "Couldn’t start the side chat");
  return /[.!?…]$/.test(sentence) ? sentence : `${sentence}.`;
}

/**
 * Whether a fork that failed may have been made anyway, so the tab keeps its id and offers
 * Try again. A call cut off on the way (the connection dropped, or the 60 s deadline passed
 * while the engine copied a long conversation) may have reached the engine; asking again
 * with the same id gets that side chat back (`ForkSideChat` is idempotent on `chatId`),
 * where a new id would make a second one. Only a definite answer (no completed response
 * yet, the session is gone, the computer refused) drops the id.
 */
export function forkMayHaveLanded(error: unknown): boolean {
  if (!(error instanceof BackendError)) return true;
  return error.retryable || error.code === "unknown";
}

/**
 * Why a side chat cannot start right now, as a sentence; undefined when it can. A Cloud
 * computer that is asleep can: the first message wakes it.
 */
export function startBlocked(parent: SessionView | undefined, loaded: boolean): string | undefined {
  if (!parent) return loaded ? "This session isn’t here any more." : "Loading the session…";
  if (parent.devicePresence === "offline") return `${parent.deviceName} is offline. Side chats run on the session’s computer.`;
  return undefined;
}

/** Where a new side chat runs, for the line under the composer. */
export function placeLine(parent: SessionView | undefined): string | undefined {
  if (!parent) return undefined;
  const where = parent.branch ?? (parent.chat.spaceId !== undefined ? parent.projectName : undefined);
  return where !== undefined ? `On ${parent.deviceName}, in ${where}` : `On ${parent.deviceName}`;
}
