// The canvas's selector chips and their popovers: a chip with a plain menu, a chip with
// a searchable list (projects, branches), and the folder browser that adds a project.
// specs/theme-assets.md §3.3; crates/ui/src/pickers.rs.

import { Fragment, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useBackend, useLoadable } from "../../app/hooks";
import { Button, Dialog, Icon, MenuButton, Popover, Spinner, type IconName, type MenuItem } from "../primitives";
import { joinPath, parentPath, pathCrumbs, pickerCursor, type ComputerRow } from "./logic";

// ───────────────────────────── chip ─────────────────────────────

interface ChipFaceProps {
  icon: IconName;
  label: string;
  /** What the chip chooses, for screen readers: "Project", "Run on". */
  name: string;
  warn?: boolean;
  open: boolean;
}

function ChipFace({ icon, label }: Pick<ChipFaceProps, "icon" | "label">) {
  return (
    <>
      <Icon name={icon} size={12} className="ns-chip-icon" />
      <span className="truncate">{label}</span>
      <Icon name="alt-arrow-down" size={12} className="ns-chip-caret" />
    </>
  );
}

/** A 20px selector chip with a plain menu: 12/500, leading icon, trailing caret. */
export function MenuChip({ icon, label, name, items, width, warn, empty }: Omit<ChipFaceProps, "open"> & { items: MenuItem[]; width: number; empty?: string }) {
  return (
    <MenuButton
      items={items}
      width={width}
      empty={empty}
      ariaLabel={name}
      trigger={(props, open) => (
        <button type="button" className="ns-chip" aria-label={`${name}: ${label}`} data-open={open || undefined} data-warn={warn || undefined} {...props}>
          <ChipFace icon={icon} label={label} />
        </button>
      )}
    />
  );
}

// ───────────────────────────── searchable list ─────────────────────────────

export interface PickRow {
  id: string;
  label: string;
  icon?: IconName;
  hint?: string;
  checked?: boolean;
  /** Stays in the list whatever the search says (No project, Add a folder…). */
  pinned?: boolean;
  /** A rule above this row. */
  separated?: boolean;
  /** Rows of the same section are one labelled group, with a heading ("GitHub"). */
  section?: string;
  /** A second line under the label. */
  description?: string;
  /**
   * A note, not a choice ("Loading…", "Connect GitHub…"): shown whatever the search says,
   * disabled, skipped by the arrow keys, and never counted as a match.
   */
  note?: boolean;
  onSelect: () => void;
}

export interface SearchChipProps extends Omit<ChipFaceProps, "open"> {
  width: number;
  placeholder: string;
  rows: readonly PickRow[];
  /** Whether a row matches the search; pinned rows always show. */
  matches: (row: PickRow, query: string) => boolean;
  /** No rows at all ("No projects yet."). */
  empty: string;
  /** Rows exist but none match ("No projects match."). */
  noMatch: string;
  /** In place of the rows: loading or a failure. */
  status?: ReactNode;
  /** A line under the rows (the clone hint). */
  footer?: ReactNode;
  onOpenChange?: (open: boolean) => void;
}

/** A chip whose popover is a search field over a list; arrow keys move, Enter picks, Escape closes. */
export function SearchChip({ icon, label, name, warn, width, placeholder, rows, matches, empty, noMatch, status, footer, onOpenChange }: SearchChipProps) {
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpenState] = useState(false);
  const [query, setQuery] = useState("");
  const search = useRef<HTMLInputElement>(null);
  const [highlighted, highlight] = useState<string>();
  const updateQuery = (text: string) => {
    highlight(undefined);
    setQuery(text);
  };
  const listId = useId();
  const setOpen = (next: boolean) => {
    setOpenState(next);
    onOpenChange?.(next);
    if (!next) updateQuery("");
  };
  const shown = useMemo(() => rows.filter((r) => r.pinned || (!status && (r.note || matches(r, query)))), [rows, matches, query, status]);
  /** What the arrow keys move over: no notes. */
  const choices = useMemo(() => shown.filter((r) => !r.note), [shown]);
  const active = pickerCursor(choices, query, highlighted);
  const anyMatch = choices.some((r) => !r.pinned);
  const total = rows.filter((r) => !r.pinned && !r.note).length;
  // Consecutive rows of one section form a group.
  const blocks = useMemo(() => {
    const out: { section?: string; rows: PickRow[] }[] = [];
    for (const row of shown) {
      const last = out[out.length - 1];
      if (last && row.section !== undefined && last.section === row.section) last.rows.push(row);
      else out.push({ section: row.section, rows: [row] });
    }
    return out;
  }, [shown]);
  useEffect(() => {
    if (open) document.getElementById(`${listId}-${active}`)?.scrollIntoView({ block: "nearest" });
  }, [open, active, listId]);

  const pick = (row: PickRow | undefined) => {
    if (!row || row.note) return;
    setOpen(false);
    anchor.current?.focus();
    row.onSelect();
  };
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.nativeEvent.isComposing) return;
    const n = choices.length;
    if (e.key === "ArrowDown" && n > 0) highlight(choices[(active + 1) % n]!.id);
    else if (e.key === "ArrowUp" && n > 0) highlight(choices[active <= 0 ? n - 1 : active - 1]!.id);
    else if (e.key === "Home" && n > 0) highlight(choices[0]!.id);
    else if (e.key === "End" && n > 0) highlight(choices[n - 1]!.id);
    else if (e.key === "Enter") pick(choices[active]);
    else return;
    e.preventDefault();
  };

  return (
    <>
      <button
        ref={anchor}
        type="button"
        className="ns-chip"
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={`${name}: ${label}`}
        data-open={open || undefined}
        data-warn={warn || undefined}
        onClick={() => setOpen(!open)}
      >
        <ChipFace icon={icon} label={label} />
      </button>
      <Popover open={open} onClose={() => setOpen(false)} anchor={anchor} width={width} className="ns-picker" ariaLabel={name}>
        <div className="ns-picker-search">
          <Icon name="magnifer" size={14} />
          <input
            ref={search}
            data-autofocus=""
            className="ns-picker-input"
            value={query}
            placeholder={placeholder}
            aria-label={placeholder.replace("…", "")}
            role="combobox"
            aria-expanded="true"
            aria-controls={listId}
            aria-activedescendant={active >= 0 ? `${listId}-${active}` : undefined}
            autoComplete="off"
            spellCheck={false}
            onChange={(e) => updateQuery(e.target.value)}
            onKeyDown={onKeyDown}
          />
          {query && (
            <button type="button" className="ns-picker-clear" aria-label="Clear search" onClick={() => {
              updateQuery("");
              search.current?.focus();
            }}>
              <Icon name="close" size={14} />
            </button>
          )}
        </div>
        {status || !anyMatch ? <div role="status" className="ns-picker-note">{status || (total === 0 ? empty : noMatch)}</div> : null}
        <div id={listId} role="listbox" aria-label={name} className="ns-picker-list">
          {blocks.map((block, b) => {
            const items = block.rows.map((row) => {
              const i = choices.indexOf(row);
              return (
                <div
                  key={row.id}
                  id={i >= 0 ? `${listId}-${i}` : undefined}
                  role="option"
                  aria-selected={row.checked ?? false}
                  aria-disabled={row.note ? true : undefined}
                  className="ns-picker-row"
                  data-active={i >= 0 && i === active ? "" : undefined}
                  data-separated={row.separated ? "" : undefined}
                  data-note={row.note || row.description !== undefined ? "" : undefined}
                  onPointerMove={() => i >= 0 && i !== active && highlight(row.id)}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => pick(row)}
                >
                  {row.icon ? <Icon name={row.icon} size={14} className="ns-picker-icon" /> : null}
                  {row.description !== undefined ? (
                    <span className="ns-picker-text">
                      <span className="ns-picker-label truncate">{row.label}</span>
                      <span className="ns-picker-desc">{row.description}</span>
                    </span>
                  ) : (
                    <span className="ns-picker-label truncate">{row.label}</span>
                  )}
                  {row.hint ? <span className="ns-picker-hint truncate">{row.hint}</span> : null}
                  {row.checked ? <Icon name="check" size={12} className="ns-picker-check" /> : null}
                </div>
              );
            });
            if (block.section === undefined) return <Fragment key={`b${b}`}>{items}</Fragment>;
            const headingId = `${listId}-g${b}`;
            return (
              <div key={`b${b}`} role="group" aria-labelledby={headingId}>
                <div id={headingId} className="ns-picker-heading">
                  {block.section}
                </div>
                {items}
              </div>
            );
          })}
        </div>
        {footer ? <div className="ns-picker-footer">{footer}</div> : null}
      </Popover>
    </>
  );
}

// ───────────────────────────── folder browser ─────────────────────────────

export interface FolderBrowserProps {
  open: boolean;
  onClose: () => void;
  /** Computers a folder can be added on: online ones that can run agents. */
  computers: readonly ComputerRow[];
  initialDeviceId?: string;
  /** Called with the new project's space id once it exists. */
  onAdded: (spaceId: string) => void;
}

/** Add a project: browse a computer's folders and choose one. */
export function FolderBrowser({ open, onClose, computers, initialDeviceId, onAdded }: FolderBrowserProps) {
  if (!open) return null;
  return <FolderBrowserDialog onClose={onClose} computers={computers} initialDeviceId={initialDeviceId} onAdded={onAdded} />;
}

function FolderBrowserDialog({ onClose, computers, initialDeviceId, onAdded }: Omit<FolderBrowserProps, "open">) {
  const backend = useBackend();
  const usable = computers.filter((c) => c.device && !c.isCloud && c.device.presence !== "offline");
  const [deviceId, setDeviceId] = useState<string | undefined>(() => usable.find((c) => c.id === initialDeviceId)?.id ?? usable[0]?.id);
  const [path, setPath] = useState<string | undefined>(undefined);
  const [typed, setTyped] = useState("");
  const [adding, setAdding] = useState(false);
  const [failure, setFailure] = useState<string | undefined>(undefined);
  const list = useRef<HTMLDivElement>(null);
  const computer = usable.find((c) => c.id === deviceId);

  const listing = useLoadable("open the folder", deviceId !== undefined ? () => backend.catalog(deviceId).listFolders(path) : null, [backend, deviceId, path]);
  const repos = useLoadable("list repositories", deviceId !== undefined ? () => backend.catalog(deviceId).listRepos() : null, [backend, deviceId]);
  const current = listing.data?.path;
  useEffect(() => {
    if (current !== undefined) setTyped(current);
  }, [current]);

  const folders = (listing.data?.entries ?? []).filter((e) => e.isDir);
  const atRepo = current !== undefined && (repos.data ?? []).some((r) => r.path === current);
  const up = current !== undefined ? parentPath(current) : undefined;
  const go = (next: string | undefined) => {
    setFailure(undefined);
    setPath(next);
  };
  const add = () => {
    if (deviceId === undefined || current === undefined || adding) return;
    setAdding(true);
    setFailure(undefined);
    backend
      .createProject({ deviceId, path: current, gitDetected: atRepo || undefined })
      .then(
        ({ spaceId }) => {
          onAdded(spaceId);
          onClose();
        },
        (e: unknown) => setFailure(e instanceof Error ? e.message : "Couldn’t add the project."),
      )
      .finally(() => setAdding(false));
  };
  const onListKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const rows = Array.from(list.current?.querySelectorAll<HTMLElement>("button") ?? []);
    const at = rows.indexOf(document.activeElement as HTMLElement);
    if (e.key === "ArrowDown") rows[Math.min(rows.length - 1, at + 1)]?.focus();
    else if (e.key === "ArrowUp") rows[Math.max(0, at - 1)]?.focus();
    else if (e.key === "Backspace" && up !== undefined) go(up);
    else return;
    e.preventDefault();
  };

  const computerItems: MenuItem[] = usable.map((c) => ({
    id: c.id,
    label: c.name,
    icon: "laptop",
    checked: c.id === deviceId,
    onSelect: () => {
      setDeviceId(c.id);
      go(undefined);
    },
  }));

  return (
    <Dialog
      open
      onClose={onClose}
      width={520}
      title="Add a project"
      actions={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={current === undefined || adding || listing.status === "loading"} onClick={add}>
            {adding ? "Adding…" : "Add this folder"}
          </Button>
        </>
      }
    >
      {usable.length === 0 ? (
        <p className="ns-folders-note">None of your computers is online. Open Halterio on a computer, then add a project.</p>
      ) : (
        <div className="ns-folders">
          <div className="ns-folders-bar">
            <span className="ns-folders-on">On</span>
            {usable.length > 1 ? (
              <MenuChip icon="laptop" label={computer?.name ?? "Choose a computer"} name="Computer" items={computerItems} width={240} />
            ) : (
              <span className="ns-folders-device">
                <Icon name="laptop" size={12} />
                {computer?.name}
              </span>
            )}
            <span className="ns-folders-spacer" />
            {listing.status === "loading" ? <Spinner size={12} label="Loading folders" /> : null}
          </div>
          <form
            className="ns-folders-path"
            onSubmit={(e) => {
              e.preventDefault();
              if (typed.trim() !== "") go(typed.trim());
            }}
          >
            <button type="button" className="ns-folders-up" aria-label="Up one folder" disabled={up === undefined} onClick={() => go(up)}>
              <Icon name="alt-arrow-up" size={14} />
            </button>
            <input className="ns-folders-input mono" value={typed} aria-label="Folder path" spellCheck={false} autoComplete="off" onChange={(e) => setTyped(e.target.value)} />
          </form>
          {current !== undefined ? (
            <nav className="ns-folders-crumbs" aria-label="Path">
              {pathCrumbs(current).map((crumb, i, all) => (
                <span key={crumb.path} className="ns-folders-crumb">
                  {i > 0 && all[i - 1]?.label !== "/" ? <span aria-hidden="true">/</span> : null}
                  <button type="button" aria-current={i === all.length - 1 ? "location" : undefined} onClick={() => go(crumb.path)}>
                    {crumb.label}
                  </button>
                </span>
              ))}
            </nav>
          ) : null}
          <div ref={list} className="ns-folders-list" role="group" aria-label="Folders" onKeyDown={onListKey}>
            {listing.status === "error" ? (
              <div className="ns-folders-note" role="alert">
                {listing.error?.message}
              </div>
            ) : folders.length === 0 && listing.status === "ready" ? (
              <div className="ns-folders-note">No folders here.</div>
            ) : (
              folders.map((entry) => (
                <button key={entry.name} type="button" className="ns-folders-row" onClick={() => current !== undefined && go(joinPath(current, entry.name))}>
                  <Icon name={entry.isRepo ? "git-branch" : "folder"} size={14} />
                  <span className="truncate">{entry.name}</span>
                  {entry.isRepo ? <span className="ns-folders-tag">Git repository</span> : null}
                  <Icon name="alt-arrow-right" size={12} className="ns-folders-enter" />
                </button>
              ))
            )}
            {listing.data?.truncated ? <div className="ns-folders-note">Showing the first folders only. Type a path above to go further.</div> : null}
          </div>
          <p className="ns-folders-hint">
            The project is the folder shown above{atRepo ? ", a Git repository" : ""}. To work on a repository that isn’t on {computer?.name ?? "the computer"} yet, clone it there first, then choose its folder here.
          </p>
          {failure ? (
            <p className="ns-folders-failure" role="alert">
              {failure}
            </p>
          ) : null}
        </div>
      )}
    </Dialog>
  );
}
