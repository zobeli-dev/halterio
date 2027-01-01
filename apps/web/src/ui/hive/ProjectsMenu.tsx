// The bug dialog's projects menu (dialog.rs `render_bug_menu`): search, "Select multiple",
// Selected, Projects, GitHub, Done.

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { Button, Icon, Popover, TextField } from "../primitives";
import { matching, projectRows, repoRows, samePick, type BugPick, type PickRow, type PlanInput } from "./logic";

interface ProjectsMenuProps {
  open: boolean;
  anchor: RefObject<HTMLButtonElement | null>;
  input: PlanInput;
  picks: readonly BugPick[];
  multiple: boolean;
  reposLoading: boolean;
  onPick: (pick: BugPick) => void;
  onMultiple: (on: boolean) => void;
  onClose: () => void;
}

const pickKey = ({ pick }: PickRow) => pick.kind === "project" ? `p:${pick.key}` : `r:${pick.name}`;

export function ProjectsMenu({ open, anchor, input, picks, multiple, reposLoading, onPick, onMultiple, onClose }: ProjectsMenuProps) {
  const [query, setQuery] = useState("");
  const [cursor, setCursor] = useState<string>();
  const menu = useRef<HTMLDivElement>(null);
  const restore = useRef(false);
  useEffect(() => {
    if (open) {
      setQuery("");
      setCursor(undefined);
    }
  }, [open]);
  // Checking a row moves it between groups. Return keyboard focus to the new button.
  useLayoutEffect(() => {
    if (restore.current) menu.current?.querySelector<HTMLButtonElement>('button[tabindex="0"]')?.focus();
    restore.current = false;
  }, [picks]);
  const projects = useMemo(() => projectRows(input), [input]);
  const repos = useMemo(() => repoRows(input), [input]);
  const ticked = (row: PickRow) => picks.some((p) => samePick(p, row.pick));
  const shownProjects = matching(projects, query);
  const shownRepos = matching(repos, query);
  const selected = multiple ? [...projects, ...repos].filter(ticked).filter((r) => matching([r], query).length > 0) : [];
  const rest = (rows: PickRow[]) => (multiple ? rows.filter((r) => !ticked(r)) : rows);
  const groups: { label: string; rows: PickRow[] }[] = [
    ...(selected.length > 0 ? [{ label: "Selected", rows: selected }] : []),
    { label: "Projects", rows: rest(shownProjects) },
    ...(shownRepos.length > 0 ? [{ label: "GitHub", rows: rest(shownRepos) }] : []),
  ].filter((g) => g.rows.length > 0);
  const nothing = groups.length === 0;
  const keys = groups.flatMap((group) => group.rows.map(pickKey));
  const tabStop = cursor && keys.includes(cursor) ? cursor : keys[0];
  const width = Math.max(320, anchor.current?.getBoundingClientRect().width ?? 320);

  const onListKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.nativeEvent.isComposing || !["ArrowDown", "ArrowUp", "Home", "End"].includes(e.key)) return;
    const rows = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(".bug-menu-row"));
    const at = rows.indexOf(document.activeElement as HTMLElement);
    const next = e.key === "Home" ? rows[0] : e.key === "End" ? rows.at(-1)
      : rows[(at + (e.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length];
    e.preventDefault();
    next?.focus();
  };

  return (
    <Popover open={open} onClose={onClose} anchor={anchor} placement="bottom-start" width={width} ariaLabel="Projects" className="bug-menu-popover">
      <div className="bug-menu">
        <div className="bug-menu-search">
          <TextField
            size="sm"
            bare
            icon="magnifer"
            placeholder="Search projects"
            aria-label="Search projects"
            value={query}
            data-autofocus=""
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (!e.nativeEvent.isComposing && e.key === "ArrowDown") {
                e.preventDefault();
                menu.current?.querySelector<HTMLButtonElement>(".bug-menu-row")?.focus();
              }
            }}
          />
        </div>
        <button type="button" role="switch" aria-checked={multiple} className="bug-menu-toggle" onClick={() => onMultiple(!multiple)}>
          Select multiple
          <span className="bug-switch" aria-hidden="true" />
        </button>
        <div ref={menu} className="bug-menu-list" role={nothing ? "status" : "menu"} aria-label="Projects and repositories" onKeyDown={onListKey}>
          {nothing ? (
            <div className="bug-menu-empty">{query.trim() !== "" ? "No project matches" : reposLoading ? "Loading…" : "No projects yet"}</div>
          ) : (
            groups.map((g) => (
              <div key={g.label} role="group" aria-label={g.label}>
                <div className="bug-menu-heading">{g.label}</div>
                {g.rows.map((row) => {
                  const on = ticked(row);
                  return (
                    <button
                      key={pickKey(row)}
                      type="button"
                      className="bug-menu-row"
                      role={multiple ? "menuitemcheckbox" : "menuitemradio"}
                      aria-checked={on}
                      tabIndex={tabStop === pickKey(row) ? 0 : -1}
                      onFocus={() => setCursor(pickKey(row))}
                      onClick={(e) => {
                        restore.current = multiple && document.activeElement === e.currentTarget;
                        onPick(row.pick);
                      }}
                    >
                      {multiple ? (
                        <span className="bug-check" data-ticked={on || undefined} aria-hidden="true">
                          {on ? <Icon name="check" size={10} /> : null}
                        </span>
                      ) : (
                        <Icon name={row.pick.kind === "repo" ? "github-mark" : "folder"} size={14} />
                      )}
                      <span className="bug-menu-name truncate">{row.name}</span>
                      {row.note ? <span className="bug-menu-note truncate">{row.note}</span> : null}
                      {!multiple && on ? <Icon name="check" size={12} /> : null}
                    </button>
                  );
                })}
              </div>
            ))
          )}
        </div>
        {multiple ? (
          <div className="bug-menu-footer">
            <Button variant="primary" onClick={onClose}>
              Done
            </Button>
          </div>
        ) : null}
      </div>
    </Popover>
  );
}
