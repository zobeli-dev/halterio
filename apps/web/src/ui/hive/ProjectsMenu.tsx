// The bug dialog's projects menu (dialog.rs `render_bug_menu`): search, "Select multiple",
// Selected, Projects, GitHub, Done.

import { useEffect, useMemo, useState, type KeyboardEvent, type RefObject } from "react";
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

export function ProjectsMenu({ open, anchor, input, picks, multiple, reposLoading, onPick, onMultiple, onClose }: ProjectsMenuProps) {
  const [query, setQuery] = useState("");
  useEffect(() => {
    if (open) setQuery("");
  }, [open]);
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
  const width = Math.max(320, anchor.current?.getBoundingClientRect().width ?? 320);

  const onListKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const rows = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(".bug-menu-row"));
    const at = rows.indexOf(document.activeElement as HTMLElement);
    const next = rows[Math.min(rows.length - 1, Math.max(0, at + (e.key === "ArrowDown" ? 1 : -1)))];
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
              if (e.key === "ArrowDown") {
                e.preventDefault();
                (e.currentTarget.closest(".bug-menu")?.querySelector(".bug-menu-row") as HTMLElement | null)?.focus();
              }
            }}
          />
        </div>
        <button type="button" role="switch" aria-checked={multiple} className="bug-menu-toggle" onClick={() => onMultiple(!multiple)}>
          Select multiple
          <span className="bug-switch" aria-hidden="true" />
        </button>
        <div className="bug-menu-list" onKeyDown={onListKey}>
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
                      key={row.pick.kind === "project" ? `p:${row.pick.key}` : `r:${row.pick.name}`}
                      type="button"
                      className="bug-menu-row"
                      role={multiple ? "menuitemcheckbox" : "menuitemradio"}
                      aria-checked={on}
                      onClick={() => onPick(row.pick)}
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
