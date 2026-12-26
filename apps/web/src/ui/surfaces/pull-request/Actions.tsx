// What the Pull request surface can do (WA15): hand the pull request to an agent (the
// desktop's hand-off actions and the phone apps' Merge, each a staged prompt the person
// reads and edits before sending), and comment on the conversation.
//
// A staged prompt goes to this session's agent or to a new session, as on the phones
// (HandoffSheet.swift). A new session is the desktop's only target (StartPullRequestSession):
// it runs on the session's computer, in a new worktree of a project checkout whose remote
// is the pull request's repository, off its base branch. The session itself is the default
// only for the pull request its own branch resolves to, because the prompts start with
// `gh pr checkout`.

import { useState } from "react";
import { useBackend, useSessionView, useWorkspace } from "../../../app/hooks";
import { navigate } from "../../../app/router";
import { userError } from "../../../lib/backend/backend";
import { MAX_COMMENT_BYTES } from "../../../lib/backend/apis/pullRequestComments";
import type { ChangeRequestComment, ChangeRequestDetail } from "../../../lib/model/types";
import { useStore } from "../../../lib/store";
import { Button, Dialog, Icon, MenuButton, SegmentedControl, toast } from "../../primitives";
import {
  assess,
  defaultTarget,
  HANDOFF,
  handoffPrompt,
  handoffSpaces,
  matchingCheckout,
  MERGE_METHODS,
  mergePrompt,
  mergeState,
  refName,
  repository,
  type HandoffTarget,
  type MergeMethod,
} from "./handoff";

interface Staged {
  title: string;
  prompt: string;
}

const TARGETS = [
  { value: "session" as const, label: "This session" },
  { value: "new" as const, label: "New session" },
];

export function HandoffActions({
  chatId,
  detail,
  url,
  online,
  computer,
  ownBranch,
}: {
  chatId: string;
  detail: ChangeRequestDetail;
  url: string;
  online: boolean;
  computer: string;
  /** The pull request is the one the session's own branch resolves to. */
  ownBranch: boolean;
}) {
  const [staged, setStaged] = useState<Staged | null>(null);
  const [method, setMethod] = useState<MergeMethod>("squash");
  const actions = assess(detail).actions;
  const merge = mergeState(detail, online, computer);
  const methodLabel = MERGE_METHODS.find((m) => m.value === method)?.label ?? "Merge";

  return (
    <section className="rp-section" aria-label="Actions">
      <h3 className="rp-section-title">Actions</h3>
      <div className="pr-merge">
        <div className="pr-merge-split">
          <Button variant="primary" size="sm" icon="pull-request" disabled={!merge.enabled} onClick={() => setStaged({ title: methodLabel, prompt: mergePrompt(detail, url, method) })}>
            {methodLabel}
          </Button>
          <MenuButton
            items={MERGE_METHODS.map((m) => ({ label: m.label, checked: m.value === method, onSelect: () => setMethod(m.value) }))}
            trigger={(props) => (
              <button {...props} type="button" className="btn btn-primary btn-sm pr-merge-more" aria-label="Merge method" disabled={!merge.enabled}>
                <Icon name="alt-arrow-down" size={12} />
              </button>
            )}
          />
        </div>
        <p className="pr-merge-note">{merge.note}</p>
      </div>
      {actions.length > 0 ? (
        <div className="pr-handoffs">
          {actions.map((kind) => (
            <Button
              key={kind}
              variant="subtle"
              size="sm"
              icon={HANDOFF[kind].icon}
              title={HANDOFF[kind].summary}
              aria-label={HANDOFF[kind].label}
              aria-description={HANDOFF[kind].summary}
              onClick={() => setStaged({ title: HANDOFF[kind].label, prompt: handoffPrompt(kind, detail, url) })}
            >
              {HANDOFF[kind].label}
            </Button>
          ))}
        </div>
      ) : null}
      {staged ? <StagedPrompt chatId={chatId} staged={staged} detail={detail} url={url} computer={computer} ownBranch={ownBranch} onClose={() => setStaged(null)} /> : null}
    </section>
  );
}

/** The prompt, editable, before it goes to this session's agent or a new session. */
function StagedPrompt({
  chatId,
  staged,
  detail,
  url,
  computer,
  ownBranch,
  onClose,
}: {
  chatId: string;
  staged: Staged;
  detail: ChangeRequestDetail;
  url: string;
  computer: string;
  ownBranch: boolean;
  onClose: () => void;
}) {
  const backend = useBackend();
  const handle = backend.session(chatId);
  const activity = useStore(handle.activity);
  const view = useSessionView(chatId);
  const ws = useWorkspace();
  const [text, setText] = useState(staged.prompt);
  const [target, setTarget] = useState<HandoffTarget>(defaultTarget(ownBranch));
  const [sending, setSending] = useState(false);
  const [progress, setProgress] = useState<string | undefined>();
  const [error, setError] = useState<string | undefined>();
  const busy = activity.busy;
  const blocked = target === "session" ? activity.sendBlocked : undefined;
  const repo = repository(url);
  const base = refName(detail.baseRefName);

  const toSession = (body: string) => {
    const call = busy ? handle.queueMessage({ text: body }).then(() => "Queued for when the agent finishes") : handle.send({ text: body }).then(() => "Sent to the agent");
    call.then(
      (done) => {
        onClose();
        toast(done);
      },
      (cause: unknown) => {
        setSending(false);
        setError(userError(busy ? "queue the message" : "send the message", cause).message);
      },
    );
  };

  const toNewSession = async (body: string) => {
    if (!view) return;
    try {
      setProgress("Looking for a checkout of the repository…");
      const spaces = handoffSpaces(
        ws.projects.flatMap((p) => p.spaces),
        view.deviceId,
        view.chat.spaceId,
      );
      const space = await matchingCheckout(spaces, repo, computer, (cwd) => backend.pullRequestHandoff.checkoutRepository(view.deviceId, cwd, repo));
      setProgress("Starting the session…");
      const config = view.chat.config;
      if (!config) throw new Error("Couldn’t start the session because this session’s agent isn’t known yet. Try again in a moment.");
      const made = await backend.createSession({ prompt: body, config, target: { kind: "project", spaceId: space.id, checkout: { kind: "newWorktree", base: base || undefined } } });
      onClose();
      toast(`Started a session for #${detail.number}`);
      navigate({ name: "session", chatId: made.chatId });
    } catch (cause) {
      setSending(false);
      setProgress(undefined);
      setError(cause instanceof Error && /^Couldn[’']t /.test(cause.message) ? cause.message : userError("start the session", cause).message);
    }
  };

  const send = () => {
    const body = text.trim();
    if (!body || sending) return;
    setSending(true);
    setError(undefined);
    if (target === "session") toSession(body);
    else void toNewSession(body);
  };

  const where =
    target === "session"
      ? ownBranch
        ? `This goes to the session’s agent on ${computer}.`
        : `This goes to the session’s agent on ${computer}, and asks it to check out #${detail.number} in this session’s working tree, which is on another branch.`
      : `This starts a new session on ${computer}, in a new worktree of ${repo}${base ? ` off ${base}` : ""}, with this session’s agent and model.`;

  return (
    <Dialog
      open
      onClose={onClose}
      title={staged.title}
      width={600}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" disabled={sending || !text.trim() || blocked !== undefined || (target === "new" && !view)} onClick={send}>
            {sending ? (target === "new" ? "Starting…" : "Sending…") : target === "new" ? "Start session" : busy ? "Queue" : "Send"}
          </Button>
        </>
      }
    >
      <div className="pr-target">
        <SegmentedControl label="Send to" options={TARGETS} value={target} onChange={(t) => {
            if (sending) return;
            setTarget(t);
            setError(undefined);
          }} />
      </div>
      <p data-warn={target === "session" && !ownBranch ? true : undefined} className="pr-target-note">
        {where} Read it first: the pull request’s title, branch and check names are written by whoever opened it.
      </p>
      <textarea className="pr-prompt" aria-label="Prompt" value={text} spellCheck={false} rows={12} disabled={sending} onChange={(e) => setText(e.target.value)} />
      {blocked || error ? (
        <p className="pr-note" data-error role="alert">
          {error ?? blocked}
        </p>
      ) : progress ? (
        <p className="pr-note" role="status">
          {progress}
        </p>
      ) : target === "session" && busy ? (
        <p className="pr-note">The agent is working: this is queued and sent when its turn ends.</p>
      ) : null}
    </Dialog>
  );
}

/** Comment on the pull request's conversation (PostChangeRequestComment). */
export function CommentBox({ deviceId, url, online, computer, onPosted }: { deviceId: string; url: string; online: boolean; computer: string; onPosted: (comment: ChangeRequestComment) => void }) {
  const backend = useBackend();
  const [body, setBody] = useState("");
  const [posting, setPosting] = useState(false);
  const [error, setError] = useState<string | undefined>();
  const tooLong = new TextEncoder().encode(body).length > MAX_COMMENT_BYTES;

  const post = () => {
    if (!body.trim() || posting || tooLong) return;
    setPosting(true);
    setError(undefined);
    const sent = body;
    backend.pullRequestComments.post(deviceId, url, sent).then(
      (comment) => {
        setPosting(false);
        // Whatever was typed while it posted stays.
        setBody((now) => (now === sent ? "" : now));
        onPosted(comment);
      },
      (cause: unknown) => {
        setPosting(false);
        setError(userError("confirm your comment was posted", cause).message);
      },
    );
  };

  return (
    <div className="pr-comment-box">
      <textarea
        className="pr-comment-input"
        aria-label="Comment"
        placeholder="Write a comment…"
        value={body}
        rows={3}
        disabled={posting}
        onChange={(e) => setBody(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
            e.preventDefault();
            post();
          }
        }}
      />
      <div className="pr-comment-row">
        <span className="pr-note" data-error={error || tooLong ? true : undefined} role={error ? "alert" : undefined}>
          {tooLong ? "The comment is too long (at most 60,000 bytes)." : error ?? (online ? "" : `${computer} is offline. Comments are posted from there.`)}
        </span>
        <Button variant="subtle" size="sm" disabled={!online || posting || !body.trim() || tooLong} onClick={post}>
          {posting ? "Commenting…" : "Comment"}
        </Button>
      </div>
    </div>
  );
}
