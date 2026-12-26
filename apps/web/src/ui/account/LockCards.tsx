// The account lock's cards, shared by the banner over the conversation
// (AccountLockBanner.tsx) and Settings → Account (src/ui/settings/AccountSettings.tsx):
//
// - JoinRequestCard: a device waiting to join, in the amber "needs you" treatment: its
//   kind in a tile, its name, the join code large on an inset plate, Deny and Approve.
// - WaitingCard: this browser waits; where to approve it, its code, the recovery code.
// - RecoveryCodeCard: a recovery code just made, shown once.
// - OfferCard: "Turn on account lock", once, for an account from before the lock.
// - ConfirmLockCard: a lock turned on by a device this browser didn't know (F3-4), with
//   Accept.
// - WaitingPill: the waiting card put away with Later.

import { useState, type ReactNode } from "react";
import type { AccountLockApi, PendingDevice } from "../../lib/backend/backend";
import { Button, Icon, toast, toastError, type IconName } from "../primitives";
import { codeGroups, deviceLine } from "./account-view";
import { joinTitle, type LockBanner } from "./lock-banner";
import "./account.css";

/** A device kind's glyph: computer, phone, browser, Cloud computer. */
export function kindIcon(kind: string): IconName {
  return kind === "phone" ? "smartphone" : kind === "browser" ? "globe" : kind === "cloud" ? "cloud" : "laptop";
}

/** The glyph in its tile (36 px in a card, 32 px in a list row). */
export function KindTile({ kind, tone, small }: { kind: string; tone?: "needs"; small?: boolean }) {
  return (
    <span className="al-tile" data-tone={tone} data-small={small || undefined} aria-hidden="true">
      <Icon name={kindIcon(kind)} size={small ? 15 : 17} />
    </span>
  );
}

/** A code on its inset plate, in groups of four. `label` names it for screen readers. */
export function CodePlate({ code, label, size = "lg" }: { code: string; label: string; size?: "lg" | "md" }) {
  const groups = codeGroups(code);
  return (
    <div className="al-code" data-size={size} data-groups={groups.length} role="group" aria-label={`${label}: ${groups.join(" ")}`}>
      {groups.map((g, i) => (
        <span key={i} className="al-code-group" aria-hidden="true">
          {g}
        </span>
      ))}
    </div>
  );
}

function Card({ tone, icon, title, sub, meta, children, className, label }: { tone?: "needs"; icon: ReactNode; title: ReactNode; sub?: ReactNode; meta?: ReactNode; children?: ReactNode; className?: string; label?: string }) {
  return (
    <article className={`al-card${className ? ` ${className}` : ""}`} data-tone={tone} aria-label={label}>
      <header className="al-head">
        {icon}
        <div className="al-head-text">
          <div className="al-title">{title}</div>
          {sub ? <div className="al-sub">{sub}</div> : null}
          {meta ? <div className="al-meta">{meta}</div> : null}
        </div>
      </header>
      {children}
    </article>
  );
}

/** One device waiting to join the account. */
export function JoinRequestCard({ api, device }: { api: AccountLockApi; device: PendingDevice }) {
  const [busy, setBusy] = useState<"approve" | "deny" | null>(null);
  const name = device.name.trim() || "The device";
  const run = (what: "approve" | "deny") => {
    if (busy) return;
    setBusy(what);
    const work = what === "approve" ? api.approve(device.deviceId, device.joinCode).then(() => toast(`${name} joined your account.`)) : api.deny(device.deviceId);
    void work.catch(toastError).finally(() => setBusy(null));
  };
  return (
    <Card tone="needs" label={joinTitle(device)} icon={<KindTile kind={device.kind} tone="needs" />} title={device.name.trim() || "A device"} sub="wants to join your account" meta={deviceLine(device)}>
      <CodePlate code={device.joinCode} label="Join code" />
      <footer className="al-foot">
        <p className="al-hint">Check that {device.name.trim() || "the device"} shows this code.</p>
        <div className="al-actions">
          <Button disabled={busy !== null} onClick={() => run("deny")} variant="subtle">
            {busy === "deny" ? "Denying…" : "Deny"}
          </Button>
          <Button variant="primary" disabled={busy !== null} onClick={() => run("approve")}>
            {busy === "approve" ? "Approving…" : "Approve"}
          </Button>
        </div>
      </footer>
    </Card>
  );
}

/** This browser waits for an approval. */
export function WaitingCard({ api, banner, onHide }: { api: AccountLockApi; banner: Extract<LockBanner, { kind: "waiting" }>; onHide?: () => void }) {
  // With no device that could approve it, the recovery code is the way in: open it at once.
  const [recovering, setRecovering] = useState(!banner.elsewhere);
  const [typed, setTyped] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const submit = async () => {
    setChecking(true);
    setError(null);
    try {
      await api.recover(typed);
      setTyped("");
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      setError(message === "that isn’t a recovery code" ? "That isn’t a recovery code. It has 24 letters and digits." : message === "that recovery code isn’t right" ? "That recovery code isn’t right." : `Couldn’t use the recovery code: ${message}`);
    } finally {
      setChecking(false);
    }
  };
  return (
    <Card tone="needs" className="al-waiting" icon={<KindTile kind="browser" tone="needs" />} title="Approve this browser on another device" sub={banner.copy}>
      {banner.elsewhere ? (
        <>
          <CodePlate code={banner.code} label="This browser’s code" />
          {banner.hint ? <p className="al-hint al-hint-under">{banner.hint}</p> : null}
        </>
      ) : null}
      {recovering ? (
        <form
          className="al-recover"
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          <label className="al-recover-label" htmlFor="al-recovery-input">
            Recovery code
          </label>
          <div className="al-recover-row">
            <input
              id="al-recovery-input"
              aria-invalid={error !== null || undefined}
              aria-describedby={error !== null ? "al-recovery-error" : undefined}
              placeholder="XXXX-XXXX-XXXX-XXXX-XXXX-XXXX"
              value={typed}
              onChange={(e) => {
                setTyped(e.target.value);
                setError(null);
              }}
              autoComplete="off"
              autoCapitalize="characters"
              spellCheck={false}
              autoFocus={banner.elsewhere}
            />
            <Button variant="primary" type="submit" disabled={checking || typed.trim() === ""}>
              {checking ? "Checking…" : "Approve"}
            </Button>
          </div>
          {error !== null ? (
            <span className="al-error" id="al-recovery-error" role="alert">
              {error}
            </span>
          ) : null}
        </form>
      ) : null}
      {!recovering || onHide ? (
        <footer className="al-foot al-foot-links">
          {!recovering ? (
            <button type="button" className="al-link" onClick={() => setRecovering(true)}>
              Use a recovery code
            </button>
          ) : null}
          {onHide ? (
            <button type="button" className="al-link" onClick={onHide}>
              Later
            </button>
          ) : null}
        </footer>
      ) : null}
    </Card>
  );
}

/** A recovery code just made: shown this once. */
export function RecoveryCodeCard({ code, onSaved }: { code: string; onSaved: () => void }) {
  return (
    <Card
      className="al-recovery"
      icon={
        <span className="al-tile" aria-hidden="true">
          <Icon name="key-minimalistic" size={17} />
        </span>
      }
      title="Save your recovery code"
      sub="It’s shown this once. With it, a new device can approve itself when none of yours is at hand. Keep it somewhere safe, like a password manager."
    >
      <CodePlate code={code} label="Recovery code" size="md" />
      <footer className="al-foot">
        <span className="al-hint" />
        <div className="al-actions">
          <Button
            variant="subtle"
            icon="copy"
            onClick={() =>
              void navigator.clipboard
                .writeText(code)
                .then(() => toast("Copied the recovery code."))
                .catch(() => toast("Couldn’t copy. Select the code and copy it.", { tone: "danger" }))
            }
          >
            Copy
          </Button>
          <Button variant="primary" onClick={onSaved}>
            I saved it
          </Button>
        </div>
      </footer>
    </Card>
  );
}

/** Turn on account lock (an account from before it), asked once. */
export function OfferCard({ copy, busy, onDecline, onEnable }: { copy: string; busy: boolean; onDecline: () => void; onEnable: () => void }) {
  return (
    <Card
      icon={
        <span className="al-tile" aria-hidden="true">
          <Icon name="key-minimalistic" size={17} />
        </span>
      }
      title="Turn on account lock"
      sub={copy}
    >
      <footer className="al-foot">
        <span className="al-hint" />
        <div className="al-actions">
          <Button variant="subtle" disabled={busy} onClick={onDecline}>
            Not now
          </Button>
          <Button variant="primary" disabled={busy} onClick={onEnable}>
            Turn on
          </Button>
        </div>
      </footer>
    </Card>
  );
}

/** "Account lock was turned on from …" (F3-4): the browser keeps working as before until
 * the person accepts it here. */
export function ConfirmLockCard({ title, body, busy, onAccept }: { title: string; body: string; busy: boolean; onAccept: () => void }) {
  return (
    <Card
      icon={
        <span className="al-tile" data-tone="needs" aria-hidden="true">
          <Icon name="key-minimalistic" size={17} />
        </span>
      }
      title={title}
      sub={body}
    >
      <footer className="al-foot">
        <span className="al-hint">This browser keeps working as before.</span>
        <div className="al-actions">
          <Button variant="primary" disabled={busy} onClick={onAccept}>
            Accept
          </Button>
        </div>
      </footer>
    </Card>
  );
}

/** The waiting card put away: one line that opens it again. */
export function WaitingPill({ code, onShow }: { code: string; onShow: () => void }) {
  return (
    <div className="al-pill" role="status">
      <span className="al-pill-dot" aria-hidden="true" />
      <span className="al-pill-text">
        Waiting for approval <span className="al-pill-code">{codeGroups(code).join(" ")}</span>
      </span>
      <Button size="sm" variant="subtle" onClick={onShow}>
        Show
      </Button>
    </div>
  );
}
