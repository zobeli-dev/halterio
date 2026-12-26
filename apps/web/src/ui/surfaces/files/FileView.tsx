// One file's tab: read it from the computer, show it (code with colours and line numbers,
// an image, or why it cannot be shown), edit and save it. Saving names the snapshot the
// edits started from, and the engine refuses the write when the file on the computer is
// no longer that snapshot (`WriteWorkspaceFile` → `conflict`); then, as on the desktop,
// Halterio keeps the edits and never writes over the change: the person reloads, or copies
// their edits first. Wording from crates/ui/src/files/preview.rs.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useBackend } from "../../../app/hooks";
import { userError, type BackendError } from "../../../lib/backend/backend";
import { FILES_ACTION, type FilesTarget, type FileText } from "../../../lib/backend/apis/files";
import { Button, Dialog, Icon, IconButton, MenuButton, Spinner } from "../../primitives";
import { revealFile } from "../open";
import { copyText } from "./clipboard";
import { CodeView, Editor } from "./CodeView";
import { answerClose, draftKey, getDraft, isDirty, markShowingClose, reloadDecision, setDraft, useCloseRequest, useDraft, type Draft } from "./drafts";
import { HIGHLIGHT_MAX_BYTES } from "./highlight";
import { absolutePath, baseName, formatSize, isImagePath, isOutside, parentPath } from "./paths";
import { downloadBytes, readOnlyNote, unreadableMessage } from "./view";

type Load = { status: "loading" } | { status: "ready"; file: FileText } | { status: "error"; error: BackendError };

function saveBlob(blob: Blob, name: string): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.rel = "noopener";
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

const CONFLICT_TEXT: Record<NonNullable<Draft["conflict"]>, string> = {
  changed: "The file changed on the computer. Your edits are kept, but can’t be saved over that change.",
  deleted: "The file was removed on the computer. Your edits are kept.",
  replaced: "The file was replaced on the computer. Your edits are kept.",
  notRegularFile: "The file on the computer can’t be written any more. Your edits are kept.",
};

export interface FileViewProps {
  target: FilesTarget;
  paneKey: string;
  path: string;
  line?: number;
  cwd?: string;
  active: boolean;
}

export function FileView({ target, paneKey, path, line, cwd, active }: FileViewProps) {
  const api = useBackend().files;
  const key = draftKey(paneKey, path);
  const draft = useDraft(key);
  const dirty = isDirty(draft);
  const name = baseName(path);
  const [load, setLoad] = useState<Load>(() => {
    const d = getDraft(key);
    return d ? { status: "ready", file: d.base } : { status: "loading" };
  });
  const [nonce, setNonce] = useState(0);
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  /** A change notice came in while a save was on its way: read again once it is done. */
  const rereadAfterSave = useRef(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  /** A newer version on the computer while there are unsaved edits. */
  const [external, setExternal] = useState<FileText | null>(null);
  const externalRef = useRef<FileText | null>(null);
  externalRef.current = external;
  const [status, setStatus] = useState<string | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  /** "Reload from disk" was pressed with unsaved edits: the strip asks "Discard unsaved changes?" (the desktop's `reload_confirmation`). */
  const [confirmReload, setConfirmReload] = useState(false);

  // ── reading ──

  /** Take a fresh read: show it, or, with edits open, decide whether the computer moved under them. */
  const adopt = useCallback(
    (file: FileText) => {
      const d = getDraft(key);
      if (!d) {
        setLoad({ status: "ready", file });
        return;
      }
      if (file.contentHash !== undefined && file.contentHash === d.base.contentHash) return;
      // Our own save echoed back, or the same edit made on the computer.
      if (file.text !== undefined && file.text === d.text) {
        setDraft(key, { base: file, text: d.text });
        setLoad({ status: "ready", file });
        setExternal(null);
        return;
      }
      if (!isDirty(d) && file.text !== undefined && file.readOnlyReason === undefined) {
        setDraft(key, { base: file, text: file.text });
        setLoad({ status: "ready", file });
        return;
      }
      setExternal(file);
    },
    [key],
  );

  useEffect(() => {
    let live = true;
    if (!getDraft(key)) setLoad((prev) => (prev.status === "ready" ? prev : { status: "loading" }));
    api.read(target, path).then(
      (file) => live && adopt(file),
      (error: unknown) => {
        if (!live) return;
        const e = userError(FILES_ACTION.read, error);
        const d = getDraft(key);
        if (d && isDirty(d)) {
          if (e.code === "notFound") setDraft(key, { ...d, conflict: "deleted" });
          return;
        }
        setLoad({ status: "error", error: e });
      },
    );
    return () => {
      live = false;
    };
  }, [api, target, path, key, nonce, adopt]);

  // Changes on the computer: read again (our own saves come back here too; `adopt` sees them).
  const changes = useMemo(() => api.changes(target), [api, target]);
  useEffect(() => {
    let seen = changes.get().version;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const un = changes.subscribe(() => {
      const v = changes.get();
      if (v.version === seen) return;
      seen = v.version;
      if (!v.resync && !v.changes.some((c) => c.path === path || c.oldPath === path)) return;
      if (timer !== undefined) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = undefined;
        // Mid-save, a read could race the write's reply: wait for it, never drop the notice
        // (the agent may have written the file just after us). Our own write's notice reads
        // back the hash the reply gave, and `adopt` leaves that alone.
        if (savingRef.current) rereadAfterSave.current = true;
        else setNonce((n) => n + 1);
      }, 300);
    });
    return () => {
      un();
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [changes, path]);

  const file = draft?.base ?? (load.status === "ready" ? load.file : undefined);
  const editable = file !== undefined && file.text !== undefined && file.readOnlyReason === undefined && !!file.contentHash && !isOutside(path);
  const editing = draft !== undefined;
  const image = file !== undefined && file.text === undefined && file.readOnlyReason === "binary" && isImagePath(path);

  // ── the image ──

  const [imageUrl, setImageUrl] = useState<{ url: string; blob: Blob } | null>(null);
  const [imageError, setImageError] = useState<string | null>(null);
  const imageCheckout = image ? file.checkoutId : undefined;
  const imageHash = image ? file.contentHash : undefined;
  useEffect(() => {
    if (imageCheckout === undefined) return;
    let live = true;
    let url: string | undefined;
    setImageError(null);
    api.readImage(target, path, imageCheckout).then(
      (blob) => {
        if (!live) return;
        url = URL.createObjectURL(blob);
        setImageUrl({ url, blob });
      },
      (error: unknown) => live && setImageError(userError(FILES_ACTION.readImage, error).message),
    );
    return () => {
      live = false;
      if (url) URL.revokeObjectURL(url);
      setImageUrl(null);
    };
  }, [api, target, path, imageCheckout, imageHash]);

  // ── editing and saving ──

  const startEdit = () => {
    if (!file || !editable) return;
    setDraft(key, { base: file, text: file.text ?? "" });
  };

  const onChange = useCallback(
    (text: string) => {
      const d = getDraft(key);
      if (d) setDraft(key, { ...d, text });
      setStatus(null);
    },
    [key],
  );

  const save = useCallback(async () => {
    const d = getDraft(key);
    if (!d || !isDirty(d) || d.conflict || externalRef.current || savingRef.current) return;
    if (!d.base.contentHash) return;
    savingRef.current = true;
    setSaving(true);
    setSaveError(null);
    const text = d.text.replace(/\r\n?/g, "\n");
    try {
      const outcome = await api.write(target, {
        path,
        text,
        expectedCheckoutId: d.base.checkoutId,
        expectedContentHash: d.base.contentHash,
        encoding: d.base.encoding === "utf8Bom" ? "utf8Bom" : "utf8",
        lineEnding: d.base.lineEnding === "crlf" ? "crlf" : "lf",
      });
      const now = getDraft(key) ?? d;
      if (outcome.status === "written") {
        const saved: FileText = { ...d.base, text, contentHash: outcome.contentHash, size: outcome.size, modifiedAt: outcome.modifiedAt ?? d.base.modifiedAt };
        // Typing during the save stays as unsaved edits on top of what was saved.
        setDraft(key, { base: saved, text: now.text });
        setLoad({ status: "ready", file: saved });
        setExternal(null);
        setStatus("Saved");
      } else {
        setDraft(key, { ...now, conflict: outcome.reason });
      }
    } catch (error) {
      setSaveError(userError(FILES_ACTION.write, error).message);
    } finally {
      setSaving(false);
      savingRef.current = false;
      if (rereadAfterSave.current) {
        rereadAfterSave.current = false;
        setNonce((n) => n + 1);
      }
    }
  }, [api, target, path, key]);

  const discardAndReload = () => {
    setDraft(key, undefined);
    setExternal(null);
    setSaveError(null);
    setStatus(null);
    setConfirmDiscard(false);
    setConfirmReload(false);
    setLoad((prev) => (prev.status === "ready" ? prev : { status: "loading" }));
    setNonce((n) => n + 1);
  };

  // The question belongs to the change it was asked about.
  useEffect(() => {
    if (external === null) setConfirmReload(false);
  }, [external]);

  /** The strip’s "Reload from disk": with unsaved edits it asks first, as the desktop does. */
  const requestReload = () => {
    if (reloadDecision(getDraft(key)) === "reloadNow") discardAndReload();
    else setConfirmReload(true);
  };

  const doneEditing = () => {
    if (dirty) {
      setConfirmDiscard(true);
      return;
    }
    setDraft(key, undefined);
    setStatus(null);
  };

  // The tab's close button asks here when there are unsaved edits.
  const closeRequest = useCloseRequest(key);
  useEffect(() => {
    markShowingClose(key, closeRequest !== null && active);
    return () => markShowingClose(key, false);
  }, [key, closeRequest, active]);

  // ── what it shows ──

  const shownText = draft?.text ?? file?.text;
  const outside = isOutside(path);
  const download = () => {
    if (image && imageUrl) saveBlob(imageUrl.blob, name);
    else if (file && shownText !== undefined) saveBlob(downloadBytes(file, shownText), name);
  };
  const canDownload = (image && imageUrl !== null) || (file !== undefined && shownText !== undefined);
  const abs = absolutePath(path, cwd);

  const menu = [
    { label: "Copy relative path", icon: "copy" as const, disabled: outside, onSelect: () => void copyText(path, "Copied the relative path") },
    { label: "Copy contents", icon: "copy" as const, disabled: shownText === undefined, onSelect: () => shownText !== undefined && void copyText(shownText, "Copied the file’s contents") },
    { type: "separator" as const },
    { label: "Reveal in Files", icon: "folder-tree" as const, disabled: outside, onSelect: () => revealFile(path, { chatId: target.chatId }) },
    { label: "Reload", icon: "refresh" as const, disabled: dirty, description: dirty ? "Save or discard your edits first." : undefined, onSelect: () => setNonce((n) => n + 1) },
  ];

  let body;
  if (load.status === "loading" && !file) {
    body = (
      <div className="rp-center">
        <Spinner size={16} label="Loading file" />
        <span className="rp-center-label">Loading file…</span>
      </div>
    );
  } else if (load.status === "error" && !file) {
    body = (
      <div className="rp-center">
        <span className="rp-center-label fx-error">{load.error.message}</span>
        <Button size="sm" variant="subtle" onClick={() => setNonce((n) => n + 1)}>
          Try again
        </Button>
      </div>
    );
  } else if (file && image) {
    body = (
      <div className="fx-image-wrap">
        {imageUrl ? (
          <img className="fx-image" src={imageUrl.url} alt={name} draggable={false} />
        ) : imageError ? (
          <span className="rp-center-label fx-error">{imageError}</span>
        ) : (
          <Spinner size={16} label="Loading image" />
        )}
        <span className="fx-image-meta">{formatSize(file.size)}</span>
      </div>
    );
  } else if (file && shownText === undefined) {
    body = (
      <div className="rp-center">
        <Icon name="document" size={20} className="rp-unavailable-icon" />
        <span className="rp-center-label">{unreadableMessage(file.readOnlyReason)}</span>
        <span className="fx-meta">{formatSize(file.size)}</span>
      </div>
    );
  } else if (file && shownText !== undefined) {
    body = editing ? (
      <Editor value={shownText} onChange={onChange} onSave={() => void save()} label={`Edit ${name}`} line={line} autoFocus spotKey={`${key}\nedit`} />
    ) : (
      <CodeView path={path} text={shownText} colour={file.size <= HIGHLIGHT_MAX_BYTES} line={line} label={name} spotKey={`${key}\nview`} />
    );
  }

  const note = file && shownText !== undefined ? readOnlyNote(file) : undefined;
  const canSave = editing && dirty && !draft?.conflict && !external && !saving;
  const dir = parentPath(path);

  return (
    <>
      <div className="rp-toolbar fx-bar">
        <span className="fx-crumbs" title={abs}>
          {dir ? <span className="fx-crumb-dir truncate">{dir}/</span> : null}
          <span className="fx-crumb-name">{name}</span>
          {dirty ? <span className="fx-dirty" aria-label="Unsaved changes" title="Unsaved changes">●</span> : null}
        </span>
        <span className="fx-status" role="status" aria-live="polite">
          {saving ? "Saving…" : status}
        </span>
        {editing ? (
          <>
            <Button size="sm" variant={dirty ? "ghost" : "subtle"} onClick={doneEditing}>
              {dirty ? "Discard" : "Done"}
            </Button>
            <Button size="sm" variant="primary" icon="floppy-disk" disabled={!canSave} onClick={() => void save()} aria-keyshortcuts="Meta+S Control+S" title="Save (⌘S)">
              Save
            </Button>
          </>
        ) : editable ? (
          <IconButton icon="pen" size={24} iconSize={14} label="Edit" onClick={startEdit} />
        ) : null}
        <IconButton icon="copy" size={24} iconSize={14} label="Copy path" onClick={() => void copyText(abs, "Copied the path")} />
        <IconButton icon="download" size={24} iconSize={14} label="Download" disabled={!canDownload} onClick={download} />
        <MenuButton
          items={menu}
          placement="bottom-end"
          trigger={(props, open) => <IconButton {...props} icon="more-horizontal" size={24} iconSize={14} label="More" pressed={open} />}
        />
      </div>
      {draft?.conflict ? (
        <div className="rp-strip" role="alert">
          <span className="rp-strip-text">{CONFLICT_TEXT[draft.conflict]}</span>
          <button type="button" className="rp-strip-action" onClick={() => void copyText(draft.text, "Copied your edits")}>
            Copy my edits
          </button>
          <button type="button" className="rp-strip-action" onClick={discardAndReload}>
            Discard &amp; reload
          </button>
        </div>
      ) : external && confirmReload ? (
        <div className="rp-strip" role="alert">
          <span className="rp-strip-text">Discard unsaved changes?</span>
          <button type="button" className="rp-strip-action" onClick={() => setConfirmReload(false)}>
            Cancel
          </button>
          <button type="button" className="rp-strip-action" onClick={discardAndReload}>
            Discard &amp; reload
          </button>
        </div>
      ) : external ? (
        <div className="rp-strip" role="alert">
          <span className="rp-strip-text">This file changed outside Halterio.</span>
          <button
            type="button"
            className="rp-strip-action"
            onClick={() => {
              const d = getDraft(key);
              if (d) setDraft(key, { ...d, conflict: "changed" });
              setExternal(null);
              setConfirmReload(false);
            }}
          >
            Keep editing
          </button>
          <button type="button" className="rp-strip-action" onClick={requestReload}>
            Reload from disk
          </button>
        </div>
      ) : null}
      {saveError ? (
        <div className="rp-strip fx-strip-danger" role="alert">
          <span className="rp-strip-text">{saveError}</span>
          <button type="button" className="rp-strip-action" onClick={() => void save()}>
            Try again
          </button>
        </div>
      ) : null}
      {note ? <div className="fx-note">{note}</div> : null}
      {body}
      <Dialog
        open={confirmDiscard || (closeRequest !== null && active)}
        onClose={() => {
          if (closeRequest) answerClose(false);
          setConfirmDiscard(false);
        }}
        title="Discard unsaved changes?"
        actions={
          <>
            <Button
              variant="ghost"
              onClick={() => {
                if (closeRequest) answerClose(false);
                setConfirmDiscard(false);
              }}
            >
              Keep editing
            </Button>
            <Button
              variant="danger"
              onClick={() => {
                if (closeRequest) answerClose(true);
                else discardAndReload();
                setConfirmDiscard(false);
              }}
            >
              Discard changes
            </Button>
          </>
        }
      >
        Your edits to {name} haven’t been saved.
      </Dialog>
    </>
  );
}
