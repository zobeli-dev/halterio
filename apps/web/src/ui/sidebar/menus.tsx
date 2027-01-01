// The sidebar's menus: a session's right-click menu (with Snooze and Copy pages), the
// view options, and the project filter. Strings follow the desktop (shell.rs
// `render_overlays`, sidebar_snooze.rs, spaces.rs).

import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { safeUrl } from "../../lib/url";
import type { ProjectView, SessionView, SidebarOrganize, SidebarSort, WorkspaceSnapshot } from "../../lib/model/view";
import { FacePlate } from "../hive/Face";
import { crewChoices, crewLeadOf } from "../hive/logic";
import { Icon, Menu, MenuButton, type MenuItem } from "../primitives";
import type { MenuTarget, SidebarApi } from "./api";
import { countSessions, projectInitial, snoozePresets, wakeLabel, type ViewOptions } from "./model";

// ───────────────────────────── session menu ─────────────────────────────

type Page = "main" | "snooze" | "copy" | "section" | "hive";

export interface SessionMenuProps {
  target: MenuTarget | undefined;
  ws: WorkspaceSnapshot;
  now: number;
  /** False with no computer online: only Settle, Reopen and Copy work. */
  canMutate: boolean;
  api: SidebarApi;
  onClose: () => void;
}

const next = <Icon name="alt-arrow-right" size={12} />;

export function SessionMenu({ target, ws, now, canMutate, api, onClose }: SessionMenuProps) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [page, setPage] = useState<Page>("main");
  useEffect(() => setPage("main"), [target]);

  // A page swap replaces the rows: put the keyboard cursor on the new first row.
  useEffect(() => {
    if (!target) return;
    const frame = requestAnimationFrame(() => document.querySelector<HTMLElement>('.sb-session-menu [role^="menuitem"]:not([aria-disabled="true"])')?.focus({ preventScroll: true }));
    return () => cancelAnimationFrame(frame);
  }, [page, target]);

  const sessions = useMemo(() => (target ? target.ids.flatMap((id) => ws.byId.get(id) ?? []) : []), [target, ws]);
  const items = target && sessions.length > 0 ? buildItems(sessions, page, setPage, { ws, now, canMutate, api }) : [];
  const open = target !== undefined && items.length > 0;
  useEffect(() => {
    if (target && sessions.length === 0) onClose();
  }, [target, sessions.length, onClose]);

  return (
    <>
      <span ref={anchor} className="sb-menu-anchor" style={target ? { left: target.x, top: target.y } : undefined} aria-hidden="true" />
      <Menu open={open} onClose={onClose} anchor={anchor} placement="bottom-start" offset={0} width={216} className="sb-session-menu" ariaLabel="Session actions" items={items} />
    </>
  );
}

interface MenuContext {
  ws: WorkspaceSnapshot;
  now: number;
  canMutate: boolean;
  api: SidebarApi;
}

function buildItems(sessions: SessionView[], page: Page, setPage: (p: Page) => void, { ws, now, canMutate, api }: MenuContext): MenuItem[] {
  const ids = sessions.map((s) => s.id);
  const one = sessions.length === 1 ? sessions[0] : undefined;
  const back: MenuItem = { id: "back", label: "Back", icon: "alt-arrow-left", keepOpen: true, onSelect: () => setPage("main") };

  if (page === "snooze") {
    const date = new Date(now);
    return [
      back,
      { type: "heading", label: "Snooze until" },
      ...snoozePresets(date).map((p): MenuItem => ({ id: `snooze-${p.label}`, label: p.label, hint: wakeLabel(p.until, date), onSelect: () => api.snooze(ids, p.until) })),
    ];
  }

  if (page === "copy" && one) {
    const link = `${window.location.origin}/s/${encodeURIComponent(one.id)}`;
    const rows: MenuItem[] = [back, { type: "heading", label: "Copy" }];
    if (one.branch !== undefined) rows.push({ id: "copy-branch", label: "Branch", icon: "git-branch", onSelect: () => api.copy(one.branch as string, "branch") });
    if (one.chat.cwd !== undefined && one.chat.cwd !== "") rows.push({ id: "copy-path", label: "Path", icon: "folder", onSelect: () => api.copy(one.chat.cwd as string, "path") });
    rows.push({ id: "copy-link", label: "Halterio session link", icon: "arrow-up-right", onSelect: () => api.copy(link, "session link") });
    const pr = one.pullRequestUrl ?? one.pullRequest?.url;
    if (pr !== undefined) rows.push({ id: "copy-pr", label: "Pull request link", icon: "pull-request", onSelect: () => api.copy(pr, "pull request link") });
    return rows;
  }

  // "Move to the Hive" (crew.rs `render_hive_move_page`): each bug with its face; a pick moves the session into its crew.
  if (page === "hive" && one) {
    return [
      { id: "hive-back", label: "Move to the Hive", icon: "alt-arrow-left", keepOpen: true, onSelect: () => setPage("main") },
      { type: "separator" },
      ...crewChoices(ws, one.id).map(
        (c): MenuItem => ({ id: `hive-bug-${c.chatId}`, label: c.name, leading: <FacePlate species={c.species} hue={c.hue} side={22} pitch={2.2} />, onSelect: () => api.moveToHive(one.id, c.chatId) }),
      ),
    ];
  }

  if (page === "section") {
    const current = one ? ws.sections.find((x) => x.chatIds.includes(one.id)) : undefined;
    const rows: MenuItem[] = [back, { type: "heading", label: "Move to section" }];
    for (const x of ws.sections) rows.push({ id: `section-${x.id}`, label: x.name, icon: "folder", checked: current?.id === x.id, onSelect: () => api.assignSection(ids, x.id) });
    rows.push({ id: "section-new", label: "New section…", icon: "plus", onSelect: () => api.newSection(ids) });
    if (current || !one) rows.push({ id: "section-none", label: "Remove from section", icon: "close", onSelect: () => api.assignSection(ids, null) });
    if (current) {
      rows.push(
        { type: "separator" },
        { id: "section-rename", label: `Rename “${current.name}”…`, icon: "pen", onSelect: () => api.renameSection(current.id) },
        { id: "section-delete", label: `Delete “${current.name}”`, icon: "trash-bin-minimalistic", danger: true, onSelect: () => api.deleteSection(current.id) },
      );
    }
    return rows;
  }

  const allSettled = sessions.every((s) => s.settled);
  const settle: MenuItem = allSettled
    ? { id: "reopen", label: "Reopen", icon: "archive-up-minimalistic", onSelect: () => api.settle(ids, false) }
    : { id: "settle", label: "Settle", icon: "check", onSelect: () => api.settle(ids, true) };
  const snoozedNow = sessions.every((s) => s.snoozed);
  const snooze: MenuItem = snoozedNow
    ? { id: "wake", label: "Wake now", icon: "bell", disabled: !canMutate, onSelect: () => api.snooze(ids, null) }
    : { id: "snooze", label: "Snooze", icon: "clock-circle", hint: next, disabled: !canMutate, keepOpen: true, onSelect: () => setPage("snooze") };
  const remove: MenuItem = { id: "delete", label: "Delete…", icon: "trash-bin-minimalistic", danger: true, disabled: !canMutate, onSelect: () => api.askDelete(ids) };

  // Titles are written on each session's own computer.
  const hostsOnline = sessions.every((s) => ws.deviceById.get(s.deviceId)?.presence === "online");
  const retitle: MenuItem = { id: "retitle", label: one ? "Regenerate title" : "Regenerate titles", icon: "refresh", disabled: !canMutate || !hostsOnline, onSelect: () => api.regenerateTitle(ids) };
  const section: MenuItem = { id: "section", label: "Move to section", icon: "folder", hint: next, disabled: !canMutate, keepOpen: true, onSelect: () => setPage("section") };
  const canSection = ws.preferences.pinsReady && sessions.every((s) => s.topLevel && !s.settled);

  if (!one) {
    return [{ type: "heading", label: `${countSessions(sessions.length)} selected` }, retitle, ...(canSection ? [section] : []), ...(allSettled ? [] : [snooze]), settle, { type: "separator" }, remove];
  }

  const rename: MenuItem = { id: "rename", label: "Rename", icon: "pen", disabled: !canMutate, onSelect: () => api.startRename(one.id) };
  const copy: MenuItem = { id: "copy", label: "Copy", icon: "copy", hint: next, keepOpen: true, onSelect: () => setPage("copy") };
  const url = safeUrl(one.pullRequestUrl ?? one.pullRequest?.url);
  const openPr: MenuItem[] = url && one.pullRequest ? [{
    id: "open-pr",
    label: `Open pull request #${one.pullRequest.number}`,
    icon: "pull-request",
    onSelect: () => { window.open(url, "_blank", "noopener,noreferrer"); },
  }] : [];
  // A side chat lives under its session: it is not pinned, snoozed or settled on its own.
  if (!one.topLevel) {
    // A bug's crew session can leave the crew (crew.rs `render_release_crew_row`).
    const release: MenuItem[] = crewLeadOf(ws, one.id) !== undefined ? [{ id: "release-crew", label: "Release from crew", icon: "logout-2", disabled: !canMutate, onSelect: () => api.releaseFromCrew(one.id) }] : [];
    return [{ id: "open-session", label: "Open as session", icon: "arrow-up-right", onSelect: () => api.openAsSession(one.id) }, rename, retitle, ...release, ...openPr, copy, { type: "separator" }, remove];
  }

  const rows: MenuItem[] = [rename, retitle];
  if (ws.preferences.pinsReady && !one.settled) {
    rows.push({ id: "pin", label: one.pinned ? "Unpin" : "Pin", icon: "pin", disabled: !canMutate, onSelect: () => api.pin(one.id, !one.pinned) });
    rows.push(section);
  }
  if (!one.settled) rows.push(snooze);
  // A session of its own can join a bug's crew (crew.rs `render_hive_move_row`).
  if (crewChoices(ws, one.id).length > 0) rows.push({ id: "hive", label: "Move to the Hive", icon: "widget", hint: next, disabled: !canMutate, keepOpen: true, onSelect: () => setPage("hive") });
  rows.push(settle, ...openPr, copy, { type: "separator" }, remove);
  return rows;
}

// ───────────────────────────── view options ─────────────────────────────

const ORGANIZE: { value: SidebarOrganize; label: string }[] = [
  { value: "attention", label: "By attention" },
  { value: "device", label: "By device" },
  { value: "project", label: "By project" },
  { value: "list", label: "None" },
];
const SORT: { value: SidebarSort; label: string }[] = [
  { value: "updated", label: "Last updated" },
  { value: "created", label: "Created" },
];

export function ViewMenu({ view, onChange }: { view: ViewOptions; onChange: (next: ViewOptions) => void }) {
  return (
    <MenuButton
      placement="bottom-end"
      width={208}
      ariaLabel="View options"
      items={[
        { type: "heading", label: "Organize" },
        ...ORGANIZE.map((o): MenuItem => ({ id: `organize-${o.value}`, label: o.label, checked: o.value === view.organize, onSelect: () => onChange({ ...view, organize: o.value }) })),
        { type: "heading", label: "Sort" },
        ...SORT.map((o): MenuItem => ({ id: `sort-${o.value}`, label: o.label, checked: o.value === view.sort, onSelect: () => onChange({ ...view, sort: o.value }) })),
        { type: "heading", label: "Show" },
        { id: "branch", label: "Branch", checked: view.showBranch, keepOpen: true, onSelect: () => onChange({ ...view, showBranch: !view.showBranch }) },
        { id: "compact", label: "Compact", checked: view.compact, keepOpen: true, onSelect: () => onChange({ ...view, compact: !view.compact }) },
      ]}
      trigger={(props) => (
        <button type="button" aria-label="View options" title="View options" className="sb-search-action" {...props}>
          <Icon name="tuning" size={14} />
        </button>
      )}
    />
  );
}

// ───────────────────────────── project filter ─────────────────────────────

export interface ProjectFilterProps {
  projects: readonly ProjectView[];
  /** `ProjectView.key`, or undefined for every project. */
  value: string | undefined;
  onChange: (key: string | undefined) => void;
}

export function ProjectFilter({ projects, value, onChange }: ProjectFilterProps) {
  const [query, setQuery] = useState("");
  const current = projects.find((p) => p.key === value);
  const needle = query.trim().toLowerCase();
  const shown = needle === "" ? projects : projects.filter((p) => p.name.toLowerCase().includes(needle));

  const items: MenuItem[] = [
    ...(needle === "" ? [{ id: "all", label: "All projects", icon: "folder", checked: current === undefined, onSelect: () => onChange(undefined) } satisfies MenuItem] : []),
    ...shown.map(
      (p): MenuItem => ({
        id: p.key,
        label: p.name,
        leading: <ProjectGlyph name={p.name} />,
        hint: p.sessionCount > 0 ? String(p.sessionCount) : undefined,
        checked: p.key === current?.key,
        onSelect: () => onChange(p.key),
      }),
    ),
  ];

  const onSearchKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.nativeEvent.isComposing) return;
    const rows = () => Array.from(e.currentTarget.closest("[data-popover]")?.querySelectorAll<HTMLElement>('[role^="menuitem"]') ?? []);
    if (e.key === "ArrowDown") {
      e.preventDefault();
      rows()[0]?.focus();
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      rows().at(-1)?.focus();
    } else if (e.key === "Enter") {
      e.preventDefault();
      rows()[0]?.click();
    }
  };

  return (
    <MenuButton
      placement="bottom-start"
      width={240}
      ariaLabel="Projects"
      onOpenChange={(open) => !open && setQuery("")}
      items={items}
      empty={needle === "" ? "No projects yet." : "No projects match."}
      header={
        projects.length > 6 ? (
          <div className="sb-filter-search">
            <Icon name="magnifer" size={14} />
            <input type="search" data-autofocus="" aria-label="Search projects" placeholder="Search projects…" value={query} autoComplete="off" spellCheck={false} onChange={(e) => setQuery(e.target.value)} onKeyDown={onSearchKey} />
          </div>
        ) : undefined
      }
      trigger={(props) => (
        <button type="button" className="sb-nav-row sb-filter" data-filtered={current !== undefined || undefined} {...props} aria-label={current ? `Project: ${current.name}` : "Project: all projects"}>
          {current ? <ProjectGlyph name={current.name} size={16} /> : <Icon name="folder" size={16} />}
          <span className="truncate">{current ? current.name : "All projects"}</span>
          <span className="sb-spacer" />
          <Icon name="alt-arrow-down" size={12} className="sb-filter-chevron" />
        </button>
      )}
    />
  );
}

function ProjectGlyph({ name, size = 14 }: { name: string; size?: number }) {
  const initial = projectInitial(name);
  if (initial === undefined) return <Icon name="folder" size={size} />;
  return <span className="sb-tile" style={{ width: size, height: size }} data-initial={initial} aria-hidden="true" />;
}
