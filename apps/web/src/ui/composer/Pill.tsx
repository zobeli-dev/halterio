// The pill: the growing text area, the attachment strip, the "/" and "@" popups, attach,
// the agent/model/effort picker and the one button that is Send, Queue or Stop.
// specs/theme-assets.md §3.4; behaviour from crates/ui/src/composer.rs.

import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ClipboardEvent, type DragEvent, type KeyboardEvent } from "react";
import { useBackend } from "../../app/hooks";
import type { CatalogScope, ImageUpload, SessionActivity } from "../../lib/backend/backend";
import type { ChatConfig, FileSearchMatch } from "../../lib/model/types";
import { Icon, IconButton, Spinner, Tooltip } from "../primitives";
import { formatBytes } from "../transcript/rows";
import { ModelPicker } from "./ModelPicker";
import { prefillRequests, withPrefill } from "./prefill";
import { bugRows, type BugMentionRow } from "../hive/handoff";
import { FacePlate } from "../hive/Face";
import {
  NEW_SESSION_PLACEHOLDER,
  actionButton,
  applyCompletion,
  completionToken,
  encodeReferences,
  enterAction,
  filterRank,
  attachmentName,
  attachmentProblem,
  invocationRows,
  liveReferences,
  isImageFile,
  loadDraft,
  MAX_ATTACHMENTS,
  mentionPathIsSafe,
  mentionText,
  popupKey,
  saveDraft,
  sessionDraftStorage,
  stepIndex,
  type CompletionToken,
  type Draft,
  type DraftReference,
  type InvocationRow,
} from "./logic";

/** Files attached to a draft that is not on screen, by draft key. */
const heldImages = new Map<string, Attached[]>();

export interface PillSubmit {
  /** The prompt, with accepted completions encoded for the host. */
  text: string;
  images: ImageUpload[];
  mode: "send" | "queue";
}

export interface PillProps {
  /** The key the draft is kept under for the visit. */
  draftKey: string;
  deviceId: string | undefined;
  deviceName?: string;
  config: ChatConfig;
  onConfigChange: (config: ChatConfig) => void;
  /** Where "/" and "@" look things up. */
  scope?: CatalogScope;
  activity: Pick<SessionActivity, "busy" | "stopping" | "sendBlocked" | "canQueue" | "queueBlocked">;
  /** Why sending is not possible right now (the caller's own reason). */
  blocked?: string;
  /** The host decodes canonical references (`composer-references-v1`). */
  referencesSupported: boolean;
  /** Resolve to clear the draft; reject to keep it (the caller reports the error). */
  onSubmit: (input: PillSubmit) => Promise<void>;
  onStop?: () => void;
  placeholder?: string;
  autoFocus?: boolean;
  /** Text to put back into the draft (a discarded send); a new `nonce` applies it. */
  restore?: { text: string; nonce: number };
  /**
   * H16: "@" also lists the Hive's bugs, a message with one goes to it (src/ui/hive/handoff.ts).
   * `own` is the session this composer belongs to, left out with the bug it is a conversation of.
   */
  bugMentions?: { own?: string };
}

interface Attached extends ImageUpload {
  id: string;
  size: number;
  /** An object URL for the thumbnail; only images get one. Any other file is a chip. */
  url?: string;
}

const release = (attached: readonly Attached[]) => attached.forEach((a) => a.url && URL.revokeObjectURL(a.url));

type Popup =
  | { kind: "files"; token: CompletionToken; rows: FileSearchMatch[]; loading: boolean; error?: string; /** H16: bugs above the files, under "Hive". */ bugs: BugMentionRow[] }
  | { kind: "invocations"; token: CompletionToken; rows: InvocationRow[]; loading: boolean; error?: string; total: number };

const FILE_DEBOUNCE_MS = 120;
let attachedSeq = 0;

export function Pill({
  draftKey,
  deviceId,
  deviceName,
  config,
  onConfigChange,
  scope,
  activity,
  blocked,
  referencesSupported,
  onSubmit,
  onStop,
  placeholder = NEW_SESSION_PLACEHOLDER,
  autoFocus = true,
  restore,
  bugMentions,
}: PillProps) {
  const backend = useBackend();
  const storage = useMemo(sessionDraftStorage, []);
  const [draft, setDraft] = useState<Draft>(() => loadDraft(storage, draftKey));
  const [cursor, setCursor] = useState(() => draft.text.length);
  const [images, setImages] = useState<Attached[]>(() => heldImages.get(draftKey) ?? []);
  const [problem, setProblem] = useState<string | undefined>(undefined);
  const [submitting, setSubmitting] = useState(false);
  const [dragging, setDragging] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const pendingCursor = useRef<number | null>(null);
  const listId = useId();
  const statusId = useId();

  // ── draft: kept per session for the visit ──
  const latest = useRef(draft);
  latest.current = draft;
  useEffect(() => {
    const timer = setTimeout(() => saveDraft(storage, draftKey, draft), 250);
    return () => clearTimeout(timer);
  }, [storage, draftKey, draft]);
  useEffect(() => () => saveDraft(storage, draftKey, latest.current), [storage, draftKey]);

  useEffect(() => {
    if (!restore || restore.text === "") return;
    setDraft((prev) => ({ text: prev.text.trim() === "" ? restore.text : `${restore.text}\n\n${prev.text}`, refs: prev.refs }));
    area.current?.focus();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- a new nonce is the signal
  }, [restore?.nonce]);

  // Another surface's example (prefill.ts): only into an empty draft; the keyboard comes here either way.
  useEffect(
    () =>
      prefillRequests.subscribe(() => {
        const req = prefillRequests.get();
        if (!req || req.key !== draftKey) return;
        setDraft((prev) => ({ text: withPrefill(prev.text, req.text), refs: prev.text.trim() === "" ? [] : prev.refs }));
        const el = area.current;
        el?.focus();
        pendingCursor.current = null;
      }),
    [draftKey],
  );

  useEffect(() => {
    if (autoFocus) {
      const el = area.current;
      el?.focus({ preventScroll: true });
      el?.setSelectionRange(el.value.length, el.value.length);
    }
  }, [autoFocus]);

  // Grow with the text: 76–260 (22.75 per line). Measured before paint, so no flicker.
  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(260, Math.max(76, el.scrollHeight))}px`;
    if (pendingCursor.current !== null) {
      el.setSelectionRange(pendingCursor.current, pendingCursor.current);
      pendingCursor.current = null;
    }
  }, [draft.text]);

  // Attached files stay with the draft while the person looks at another session or page
  // (kept in memory for the visit; files cannot go into storage). Image object URLs are
  // released when an image is removed or sent.
  useEffect(() => {
    if (images.length > 0) heldImages.set(draftKey, images);
    else heldImages.delete(draftKey);
  }, [draftKey, images]);

  const addFiles = useCallback((files: readonly File[]) => {
    if (files.length === 0) return;
    let firstProblem: string | undefined;
    const accepted: Attached[] = [];
    for (const file of files) {
      const why = attachmentProblem(file);
      if (why) {
        firstProblem ??= why;
        continue;
      }
      const image = isImageFile(file);
      accepted.push({ id: `att-${(attachedSeq += 1)}`, file, name: attachmentName(file, accepted.length), size: file.size, url: image ? URL.createObjectURL(file) : undefined });
    }
    setImages((prev) => {
      const room = Math.max(0, MAX_ATTACHMENTS - prev.length);
      if (accepted.length > room) {
        firstProblem ??= `Couldn’t attach more than ${MAX_ATTACHMENTS} files to one message.`;
        release(accepted.slice(room));
      }
      return [...prev, ...accepted.slice(0, room)];
    });
    setProblem(firstProblem);
  }, []);
  const removeImage = (id: string) => {
    setImages((prev) => {
      release(prev.filter((i) => i.id === id));
      return prev.filter((i) => i.id !== id);
    });
    setProblem(undefined);
    area.current?.focus();
  };

  // ── completions ──
  const [dismissed, setDismissed] = useState<string | null>(null);
  const [active, setActive] = useState(0);
  const [files, setFiles] = useState<{ query: string; rows: FileSearchMatch[]; loading: boolean; error?: string }>({ query: "", rows: [], loading: false });
  const [invocations, setInvocations] = useState<{ key: string; rows: InvocationRow[]; loading: boolean; error?: string }>({ key: "", rows: [], loading: false });
  const token = useMemo(() => completionToken(draft.text, cursor), [draft.text, cursor]);
  const tokenKey = token ? `${token.prefix}${token.start}:${token.query}` : null;
  const openToken = token && deviceId !== undefined && dismissed !== `${token.prefix}${token.start}` ? token : undefined;
  const catalog = deviceId !== undefined ? backend.catalog(deviceId) : undefined;
  const scopeKey = `${scope?.chatId ?? ""}|${scope?.spaceId ?? ""}|${scope?.path ?? ""}`;

  useEffect(() => {
    if (!token) setDismissed(null);
  }, [token]);
  useEffect(() => setActive(0), [tokenKey]);

  // "@": a debounced search; a stale reply never replaces a newer one.
  const fileQuery = openToken?.prefix === "@" ? openToken.query : undefined;
  useEffect(() => {
    if (fileQuery === undefined || !catalog) return;
    let live = true;
    setFiles({ query: fileQuery, rows: [], loading: true });
    const timer = setTimeout(() => {
      catalog.searchFiles(fileQuery.slice(0, 256), scope).then(
        (rows) => live && setFiles({ query: fileQuery, rows: rows.filter((r) => mentionPathIsSafe(r.path.replace(/\/+$/, ""))), loading: false }),
        (e: unknown) => live && setFiles({ query: fileQuery, rows: [], loading: false, error: e instanceof Error ? e.message : "Couldn’t search files." }),
      );
    }, FILE_DEBOUNCE_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- scope is compared by its fields
  }, [fileQuery, catalog, scopeKey]);

  // "/" and "$": the agent's commands and skills, fetched once per agent and scope, filtered here.
  const wantsInvocations = openToken !== undefined && openToken.prefix !== "@";
  const invocationKey = `${deviceId ?? ""}|${config.harness}|${scopeKey}`;
  useEffect(() => {
    if (!wantsInvocations || !catalog || (invocations.key === invocationKey && !invocations.loading)) return;
    let live = true;
    setInvocations({ key: invocationKey, rows: [], loading: true });
    Promise.allSettled([catalog.listCommands(config.harness, scope), catalog.listSkills(config.harness, scope)]).then(([commands, skills]) => {
      if (!live) return;
      const failed: unknown = commands.status === "rejected" ? commands.reason : undefined;
      setInvocations({
        // A failure is retried the next time the popup opens.
        key: failed ? "" : invocationKey,
        rows: invocationRows(commands.status === "fulfilled" ? commands.value : [], skills.status === "fulfilled" ? skills.value : []),
        loading: false,
        error: failed instanceof Error ? failed.message : failed ? "Couldn’t load commands." : undefined,
      });
    });
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- keyed by invocationKey
  }, [wantsInvocations, invocationKey, catalog]);

  const popup = useMemo<Popup | undefined>(() => {
    if (!openToken) return undefined;
    if (openToken.prefix === "@") {
      // None once the text holds a bug chip: a message goes to one bug.
      const chipped = liveReferences(draft.text, draft.refs).some((r) => r.kind === "bug");
      const bugs = bugMentions && !chipped ? bugRows(backend.workspace.get(), bugMentions.own, openToken.query) : [];
      // Old file hits must never be selectable during the next debounced request.
      if (files.query !== openToken.query) return { kind: "files", token: openToken, rows: [], loading: true, bugs };
      return { kind: "files", token: openToken, rows: files.rows, loading: files.loading, error: files.error, bugs };
    }
    const pool = openToken.prefix === "$" ? invocations.rows.filter((r) => r.kind === "skill") : invocations.rows;
    return { kind: "invocations", token: openToken, rows: filterRank(openToken.query, pool, (r) => r.name), loading: invocations.loading, error: invocations.error, total: pool.length };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the bugs are read when the popup is built
  }, [openToken, files, invocations, bugMentions?.own, draft]);
  const rowCount = (popup?.rows.length ?? 0) + (popup?.kind === "files" ? popup.bugs.length : 0);
  const activeRow = Math.min(active, Math.max(0, rowCount - 1));

  useEffect(() => {
    if (popup) document.getElementById(`${listId}-${activeRow}`)?.scrollIntoView({ block: "nearest" });
  }, [popup, activeRow, listId]);

  const accept = (index: number) => {
    if (!popup) return;
    let ref: DraftReference | undefined;
    if (popup.kind === "files") {
      const bug = popup.bugs[index];
      const row = popup.rows[index - popup.bugs.length];
      if (bug) ref = { kind: "bug", token: `@${bug.name}`, chatId: bug.chatId, name: bug.name };
      else if (row) ref = { kind: "file", token: mentionText(row.path, row.isDir), path: row.path.replace(/\/+$/, ""), isDir: row.isDir };
    } else {
      const row = popup.rows[index];
      if (row?.kind === "command") ref = { kind: "command", token: row.label, name: row.name };
      else if (row?.skill) ref = { kind: "skill", token: row.label, name: row.name, path: row.skill.path, command: row.skill.command };
    }
    if (!ref) return;
    const applied = applyCompletion(draft.text, popup.token, ref.token);
    pendingCursor.current = applied.cursor;
    setDraft({ text: applied.text, refs: [...liveReferences(applied.text, draft.refs).filter((r) => r.token !== ref.token), ref] });
    setCursor(applied.cursor);
    area.current?.focus();
  };

  // ── sending ──
  const trimmed = draft.text.trim();
  const hasContent = trimmed !== "" || images.length > 0;
  const button = actionButton(activity, { hasContent, submitting, blocked });

  const submit = () => {
    if (button.disabled || button.mode === "stop") return;
    setSubmitting(true);
    setProblem(undefined);
    const sent = images;
    onSubmit({
      text: encodeReferences(trimmed, liveReferences(trimmed, draft.refs), referencesSupported),
      images: sent.map(({ file, name }) => ({ file, name })),
      mode: button.mode,
    })
      .then(
        () => {
          setDraft((now) => (now.text.trim() === trimmed ? { text: "", refs: [] } : now));
          saveDraft(storage, draftKey, { text: "", refs: [] });
          release(sent);
          setImages((now) => now.filter((i) => !sent.includes(i)));
        },
        () => undefined,
      )
      .finally(() => setSubmitting(false));
  };

  const onPopupKey = (e: KeyboardEvent<HTMLElement>) => {
    // Tab accepts while typing. Shift+Tab can enter the list, where Tab leaves as usual.
    if (!popup || (e.key === "Tab" && e.currentTarget !== area.current)) return;
    const action = popupKey(e.nativeEvent);
    if (action === "dismiss") {
      e.preventDefault();
      e.stopPropagation();
      area.current?.focus({ preventScroll: true });
      setDismissed(`${popup.token.prefix}${popup.token.start}`);
    } else if (rowCount > 0 && action) {
      e.preventDefault();
      if (action === "next") setActive(stepIndex(activeRow, rowCount, 1));
      else if (action === "previous") setActive(stepIndex(activeRow, rowCount, -1));
      else accept(activeRow);
    }
  };
  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    onPopupKey(e);
    if (e.defaultPrevented) return;
    const enter = enterAction(e.nativeEvent);
    if (enter === "send") {
      e.preventDefault();
      submit();
    } else if (enter === "newline" && e.altKey) {
      // Alt+Enter types no line on its own.
      e.preventDefault();
      const { selectionStart: from, selectionEnd: to } = e.currentTarget;
      pendingCursor.current = from + 1;
      setDraft({ text: `${draft.text.slice(0, from)}\n${draft.text.slice(to)}`, refs: draft.refs });
      setCursor(from + 1);
    }
  };

  const onPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const pasted = Array.from(e.clipboardData.files);
    if (pasted.length === 0) return;
    e.preventDefault();
    addFiles(pasted);
  };
  const hasFiles = (e: DragEvent) => Array.from(e.dataTransfer.types).includes("Files");
  const onDrop = (e: DragEvent<HTMLDivElement>) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    setDragging(false);
    addFiles(Array.from(e.dataTransfer.files));
    area.current?.focus();
  };

  const status = problem ?? button.reason;
  const syncCursor = () => {
    const el = area.current;
    if (el && el.selectionStart !== cursor) setCursor(el.selectionStart);
  };
  const isCompletionControl = (el: Element | null) => el !== null && (el === area.current || el.id === listId);

  return (
    <div
      className="cmp-pill-wrap"
      onBlur={(e) => {
        if (!isCompletionControl(e.target) || isCompletionControl(e.relatedTarget)) return;
        setDismissed(token ? `${token.prefix}${token.start}` : null);
      }}
    >
      {popup ? (
        <CompletionPopup popup={popup} listId={listId} active={activeRow} onHover={setActive} onAccept={accept} onKeyDown={onPopupKey} />
      ) : null}
      <div
        className="cmp-pill frost-composer"
        data-dragging={dragging || undefined}
        onClick={(e) => e.target === e.currentTarget && area.current?.focus()}
        onDragEnter={(e) => hasFiles(e) && setDragging(true)}
        onDragOver={(e) => {
          if (!hasFiles(e)) return;
          e.preventDefault();
          e.dataTransfer.dropEffect = "copy";
        }}
        onDragLeave={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragging(false);
        }}
        onDrop={onDrop}
      >
        {images.length > 0 ? (
          <ul className="cmp-attachments" aria-label="Attached files">
            {images.map((image) => (
              <li key={image.id} className="cmp-attachment" data-kind={image.url ? "image" : "file"}>
                {image.url ? (
                  <img src={image.url} alt={image.name} title={image.name} draggable={false} />
                ) : (
                  <span className="cmp-attachment-file" title={image.name}>
                    <Icon name="document" size={16} className="cmp-attachment-icon" />
                    <span className="cmp-attachment-text">
                      <span className="cmp-attachment-name truncate">{image.name}</span>
                      <span className="cmp-attachment-size">{formatBytes(image.size)}</span>
                    </span>
                  </span>
                )}
                <button type="button" className="cmp-attachment-remove" aria-label={`Remove ${image.name}`} onClick={() => removeImage(image.id)}>
                  <Icon name="close" size={10} />
                </button>
              </li>
            ))}
          </ul>
        ) : null}
        <textarea
          ref={area}
          className="cmp-input"
          rows={1}
          value={draft.text}
          placeholder={placeholder}
          aria-label="Message"
          aria-describedby={status ? statusId : undefined}
          aria-autocomplete="list"
          aria-haspopup="listbox"
          aria-controls={popup && rowCount > 0 ? listId : undefined}
          aria-activedescendant={popup && rowCount > 0 ? `${listId}-${activeRow}` : undefined}
          onChange={(e) => {
            setDraft({ text: e.target.value, refs: draft.refs });
            setCursor(e.target.selectionStart);
          }}
          onSelect={syncCursor}
          onKeyDown={onKeyDown}
          onPaste={onPaste}
          onFocus={() => setDismissed(null)}
        />
        <div className="cmp-actions">
          <IconButton icon="paperclip" label="Attach files" shape="round" tooltipSide="top" onClick={() => fileInput.current?.click()} />
          <input
            ref={fileInput}
            type="file"
            multiple
            hidden
            tabIndex={-1}
            aria-hidden="true"
            onChange={(e) => {
              addFiles(Array.from(e.target.files ?? []));
              e.target.value = "";
              area.current?.focus();
            }}
          />
          <span className="cmp-spacer" />
          <ModelPicker deviceId={deviceId} deviceName={deviceName} config={config} onChange={onConfigChange} />
          <Tooltip label={button.tooltip} side="top">
            {button.mode === "stop" ? (
              <button type="button" className="cmp-send" aria-label={button.label} aria-disabled={button.disabled || undefined} data-busy={button.busy || undefined} onClick={() => !button.disabled && onStop?.()}>
                {button.busy ? <Spinner size={12} label="Stopping" /> : <span className="cmp-stop-glyph" />}
              </button>
            ) : (
              <button type="button" className="cmp-send" aria-label={button.label} aria-disabled={button.disabled || undefined} data-plate={button.disabled ? undefined : ""} aria-describedby={status ? statusId : undefined} onClick={submit}>
                {submitting ? <Spinner size={12} label="Sending" /> : <Icon name="arrow-up" size={14} />}
              </button>
            )}
          </Tooltip>
        </div>
        {dragging ? (
          <div className="cmp-drop" aria-hidden="true">
            Drop files to attach
          </div>
        ) : null}
      </div>
      {status ? (
        <div id={statusId} className="cmp-status" data-tone={problem ? "danger" : "muted"} role={problem ? "alert" : "status"}>
          {status}
        </div>
      ) : null}
    </div>
  );
}

// ───────────────────────────── "/" and "@" popup ─────────────────────────────

interface CompletionPopupProps {
  popup: Popup;
  listId: string;
  active: number;
  onHover: (index: number) => void;
  onAccept: (index: number) => void;
  onKeyDown: (event: KeyboardEvent<HTMLElement>) => void;
}

function CompletionPopup({ popup, listId, active, onHover, onAccept, onKeyDown }: CompletionPopupProps) {
  const menu = useRef<HTMLDivElement>(null);
  // The new-session composer sits in the middle, while a reply sits at the bottom.
  // Keep the active suggestion on screen as the keyboard or the draft changes height.
  useLayoutEffect(() => {
    const el = menu.current;
    const anchor = el?.parentElement;
    const host = anchor?.closest(".ns-stack, .conversation, .sc-conversation");
    if (!el || !host || !anchor) return;
    const place = () => {
      const bounds = host.getBoundingClientRect();
      const pill = anchor.getBoundingClientRect();
      const above = pill.top - bounds.top;
      const below = bounds.bottom - pill.bottom;
      const down = above < 280 && below > above;
      el.toggleAttribute("data-below", down);
      el.style.maxHeight = `${Math.max(52, (down ? below : above) - 12)}px`;
    };
    place();
    const observer = new ResizeObserver(place);
    observer.observe(anchor);
    observer.observe(host);
    host.addEventListener("scroll", place);
    return () => {
      observer.disconnect();
      host.removeEventListener("scroll", place);
    };
  }, []);
  const hasRows = popup.rows.length > 0 || (popup.kind === "files" && popup.bugs.length > 0);
  const empty =
    popup.kind === "files"
      ? popup.token.query === ""
        ? "No files available"
        : "No matching files"
      : popup.total === 0
        ? "No commands or skills available"
        : "No matching commands";
  return (
    // The choices belong to the text area: a press must not take its focus.
    <div ref={menu} className="cmp-popup frost-popover" onMouseDown={(e) => e.preventDefault()}>
      {popup.error ? (
        <div className="cmp-popup-note cmp-popup-error" role="alert">
          {popup.error}
        </div>
      ) : null}
      <div
        id={listId}
        role={hasRows ? "listbox" : "status"}
        aria-busy={popup.loading}
        aria-label={popup.kind === "files" ? (popup.bugs.length ? "Files and Hive" : "Files") : "Commands and skills"}
        tabIndex={hasRows ? 0 : undefined}
        aria-activedescendant={hasRows ? `${listId}-${active}` : undefined}
        onKeyDown={onKeyDown}
        className="cmp-popup-list"
      >
        {!hasRows && !popup.error ? (
          popup.loading ? (
            <div className="cmp-popup-skeleton" aria-label="Loading" role="status">
              <i />
              <i />
              <i />
            </div>
          ) : (
            <div className="cmp-popup-note">{empty}</div>
          )
        ) : null}
        {popup.kind === "files" && popup.bugs.length > 0 ? (
          <>
            <div className="cmp-popup-heading">Hive</div>
            {popup.bugs.map((bug, i) => (
              <div key={`bug-${bug.chatId}`} id={`${listId}-${i}`} role="option" aria-selected={i === active} className="cmp-popup-row" data-testid={`mention-bug-${bug.chatId}`} onPointerMove={() => i !== active && onHover(i)} onClick={() => onAccept(i)}>
                <FacePlate species={bug.species} hue={bug.hue} side={18} pitch={2} />
                <span className="cmp-popup-name">{bug.name}</span>
                <span className="cmp-popup-detail truncate">Send this message to {bug.name}</span>
              </div>
            ))}
          </>
        ) : null}
        {popup.kind === "files"
          ? popup.rows.map((row, j) => {
              const i = j + popup.bugs.length;
              const clean = row.path.replace(/\/+$/, "");
              const slash = clean.lastIndexOf("/");
              return (
                <div key={row.path} id={`${listId}-${i}`} role="option" aria-selected={i === active} className="cmp-popup-row" onPointerMove={() => i !== active && onHover(i)} onClick={() => onAccept(i)}>
                  <Icon name={row.isDir ? "folder" : "document"} size={14} className="cmp-popup-icon" />
                  <span className="cmp-popup-name">{clean.slice(slash + 1)}{row.isDir ? "/" : ""}</span>
                  {slash >= 0 ? <span className="cmp-popup-detail truncate">{clean.slice(0, slash)}</span> : null}
                </div>
              );
            })
          : popup.rows.map((row, i) => (
              <div key={row.label} id={`${listId}-${i}`} role="option" aria-selected={i === active} className="cmp-popup-row" onPointerMove={() => i !== active && onHover(i)} onClick={() => onAccept(i)}>
                <span className="cmp-popup-name">{row.label}</span>
                {row.description ? <span className="cmp-popup-detail truncate">{row.description}</span> : null}
              </div>
            ))}
      </div>
    </div>
  );
}
