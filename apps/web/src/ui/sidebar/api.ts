// What rows, trees and menus ask the sidebar to do. The object is stable for the life of
// the sidebar, so passing it down never re-renders a row.

export interface MenuTarget {
  /** The sessions the menu acts on: one, or the whole selection. */
  ids: string[];
  /** Viewport point the menu opens at. */
  x: number;
  y: number;
}

export interface SidebarApi {
  /** Open a session; a side chat opens in its session's right pane, as on the desktop. */
  open(chatId: string): void;
  /** Open a side chat as a session of its own. */
  openAsSession(chatId: string): void;
  settle(ids: readonly string[], settled: boolean): void;
  /** `null` wakes now. */
  snooze(ids: readonly string[], until: number | null): void;
  pin(chatId: string, pinned: boolean): void;
  startRename(chatId: string): void;
  /** Commit an inline rename; `undefined` cancels. */
  finishRename(chatId: string, title: string | undefined): void;
  askDelete(ids: readonly string[]): void;
  /** Have the title model write new titles. */
  regenerateTitle(ids: readonly string[]): void;
  /** Move sessions into a custom section; `null` takes them out of theirs. */
  assignSection(ids: readonly string[], sectionId: string | null): void;
  /** Ask for a name, make the section and move these sessions into it. */
  newSection(ids: readonly string[]): void;
  /** Ask for a section's new name. */
  renameSection(sectionId: string): void;
  deleteSection(sectionId: string): void;
  copy(text: string, what: string): void;
  /** Move a session into a bug's crew (H4, "Move to the Hive"). */
  moveToHive(chatId: string, bugChatId: string): void;
  /** Take a crew session out of its bug's crew, back to the Sessions list (H4). */
  releaseFromCrew(chatId: string): void;
  openMenu(target: MenuTarget): void;
  toggleSection(sectionKey: string): void;
  toggleSideChats(chatId: string): void;
  select(ids: ReadonlySet<string>): void;
  focusSearch(): void;
  /** The sessions an action on `chatId` applies to: the selection when it is part of one. */
  targets(chatId: string): string[];
}

export const EMPTY_SELECTION: ReadonlySet<string> = new Set();
