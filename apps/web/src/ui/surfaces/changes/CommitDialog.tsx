// Commit from the Changes pane (Q9; crates/ui/src/shell/commit_dialog.rs). The dialog
// opens over the working tree on screen, asks the session's computer to draft a message
// with the session's agent, and commits, pushes or opens a pull request with the message
// as edited. The computer checks again that the tree is the one shown and that no agent
// is working in it, and never pushes the default branch.
//
// A dismissed dialog doesn't stop a commit or a push halfway: its result arrives as a toast.
// Leaving the page does: the host runs the commit only while the call is open, so the page
// asks before it unloads while one runs, and a link that fails mid-call says the commit may
// or may not have been made (never "Try again") and reloads the changes.

import { useEffect, useRef, useState } from "react";
import { useBackend } from "../../../app/hooks";
import { userError } from "../../../lib/backend/backend";
import type { CommitFollowUp, CommitOutcome } from "../../../lib/backend/apis/commit";
import { Button, Dialog, toast } from "../../primitives";
import { canPush, commitFailure, partialTitle, runningCopy, successCopy, summary, type TreeSnapshot } from "./commit";

type Phase = { kind: "editing"; error?: string } | { kind: "running"; then: CommitFollowUp } | { kind: "partial"; title: string; error: string };

export interface CommitDialogProps {
  tree: TreeSnapshot;
  onClose: () => void;
  /** The commit landed (fully or not): the pane loads the changes again. */
  onCommitted: () => void;
}

export function CommitDialog({ tree, onClose, onCommitted }: CommitDialogProps) {
  const backend = useBackend();
  const [message, setMessage] = useState("");
  const [drafting, setDrafting] = useState(true);
  const [draftNote, setDraftNote] = useState<string | undefined>();
  const [phase, setPhase] = useState<Phase>({ kind: "editing" });
  const field = useRef<HTMLTextAreaElement>(null);
  /** The dialog is still on screen: results go to it, else to a toast. */
  const open = useRef(true);
  const typed = useRef("");
  typed.current = message;

  useEffect(() => {
    open.current = true;
    let live = true;
    backend.commit.draftMessage({ chatId: tree.chatId, checkoutId: tree.checkoutId }).then(
      (draft) => {
        if (!live) return;
        setDrafting(false);
        // Whatever the person typed meanwhile stays.
        if (!typed.current.trim() && draft.message.trim()) setMessage(draft.message.trim());
      },
      (cause: unknown) => {
        if (!live) return;
        setDrafting(false);
        setDraftNote(userError("write a commit message", cause).message);
      },
    );
    return () => {
      live = false;
      open.current = false;
    };
  }, [backend, tree.chatId, tree.checkoutId]);

  const running = phase.kind === "running";
  const pushable = canPush(tree);
  const empty = message.trim() === "";

  const submit = (then: CommitFollowUp) => {
    if (running || phase.kind === "partial") return;
    if (then !== "commit" && !pushable) return;
    const text = message.trim();
    if (!text) {
      setPhase({ kind: "editing", error: "Write a commit message first." });
      field.current?.focus();
      return;
    }
    setPhase({ kind: "running", then });
    // Held until the call settles, even when the dialog is dismissed meanwhile.
    const release = holdPage();
    backend.commit.commit({ chatId: tree.chatId, checkoutId: tree.checkoutId, expectedChecksum: tree.checksum, message: text, then }).finally(release).then(
      (outcome: CommitOutcome) => {
        onCommitted();
        if (outcome.error) {
          const title = partialTitle(outcome);
          if (open.current) setPhase({ kind: "partial", title, error: outcome.error });
          else toast(`${title}. ${outcome.error}`, { tone: "danger" });
          return;
        }
        if (open.current) onClose();
        const copy = successCopy(then, outcome);
        const url = copy.url;
        toast(copy.text, url ? { action: { label: "Open", run: () => window.open(url, "_blank", "noopener,noreferrer") } } : {});
      },
      (cause: unknown) => {
        const { message: error, unknown } = commitFailure(cause);
        // It may have landed: show what the checkout holds now.
        if (unknown) onCommitted();
        if (open.current) setPhase({ kind: "editing", error });
        else toast(error, { tone: "danger" });
      },
    );
  };

  if (phase.kind === "partial") {
    return (
      <Dialog
        open
        onClose={onClose}
        title={phase.title}
        width={480}
        actions={
          <Button variant="primary" onClick={onClose}>
            Close
          </Button>
        }
      >
        <p>{phase.error}</p>
      </Dialog>
    );
  }

  const note: { text: string; error: boolean } | undefined =
    phase.kind === "running"
      ? { text: `${runningCopy(phase.then)} Keep this page open until it finishes.`, error: false }
      : phase.kind === "editing" && phase.error
        ? { text: phase.error, error: true }
        : drafting
          ? { text: "Writing a message…", error: false }
          : draftNote
            ? { text: draftNote, error: false }
            : undefined;
  const disabled = (then: CommitFollowUp) => running || empty || (then !== "commit" && !pushable);

  return (
    <Dialog
      open
      onClose={onClose}
      title="Commit changes"
      width={520}
      actions={
        <div className="cx-commit-actions">
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <span className="rp-spacer" />
          {pushable ? (
            <Button variant="ghost" disabled={disabled("pullRequest")} onClick={() => submit("pullRequest")}>
              Commit and open PR
            </Button>
          ) : null}
          {pushable ? (
            <Button variant="ghost" disabled={disabled("push")} onClick={() => submit("push")}>
              Commit and push
            </Button>
          ) : null}
          <Button variant="primary" disabled={disabled("commit")} onClick={() => submit("commit")}>
            Commit
          </Button>
        </div>
      }
    >
      <p className="cx-commit-summary">{summary(tree)}</p>
      <textarea
        ref={field}
        data-autofocus
        className="cx-commit-message"
        aria-label="Commit message"
        placeholder="Commit message"
        value={message}
        disabled={running}
        spellCheck
        rows={6}
        onChange={(e) => {
          setMessage(e.target.value);
          if (phase.kind === "editing" && phase.error) setPhase({ kind: "editing" });
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
            e.preventDefault();
            submit("commit");
          }
        }}
      />
      {note ? (
        <p className="cx-commit-note" data-error={note.error || undefined} role={note.error ? "alert" : "status"}>
          {note.text}
        </p>
      ) : null}
    </Dialog>
  );
}

/**
 * Ask before the page unloads (close, reload, navigate away) while a commit runs: the host
 * drops a commit whose call goes away, which can leave the changes staged and uncommitted.
 * Returns the release; nested holds are counted.
 */
let holds = 0;
const onBeforeUnload = (e: BeforeUnloadEvent) => {
  e.preventDefault();
  // Older browsers need returnValue set to show the prompt.
  e.returnValue = "";
};
export function holdPage(): () => void {
  if (holds++ === 0) window.addEventListener("beforeunload", onBeforeUnload);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    if (--holds === 0) window.removeEventListener("beforeunload", onBeforeUnload);
  };
}
