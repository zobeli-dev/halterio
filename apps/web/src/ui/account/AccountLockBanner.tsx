// Account lock in the web app (docs/design/one-connection-model.md §6, P5): a banner over
// the conversation column.
//
// - Approved, with devices waiting: "Pixel 9 wants to join your account", its code, Deny
//   and Approve (LockCards.tsx). The first device only, with "2 more devices are waiting"
//   leading to Settings → Account, which lists them all in the same cards (so the banner
//   leaves them out on that page).
// - Waiting itself: "Approve this browser on another device", naming the devices that can
//   approve it, with this browser's code and a recovery code field. Later folds it into a
//   one-line pill that opens it again (kept for the tab), never gone until approved.
// - Approved after waiting: "This browser is approved", once; the links to computers
//   refused while it waited dial again by themselves (core.ts).
// - An account from before the lock: "Turn on account lock" once (Not now / Turn on). A new
//   account's first device turns it on by itself.
// - A recovery code just made: shown once, with Copy and "I saved it".

import { useEffect, useRef, useState } from "react";
import { useBackend } from "../../app/backend-context";
import { Link, useRoute } from "../../app/router";
import type { AccountLockView } from "../../lib/backend/backend";
import { useStore, constantStore } from "../../lib/store";
import { toast, toastError } from "../primitives";
import { ConfirmLockCard, JoinRequestCard, OfferCard, RecoveryCodeCard, WaitingCard, WaitingPill } from "./LockCards";
import { justApproved, lockBanner } from "./lock-banner";
import "./account.css";

const NO_VIEW = constantStore<AccountLockView>({ enabled: false, approved: false, pending: [], hasRecoveryCode: false });
/** Later, for this tab: a reload keeps the pill rather than the full card. */
const LATER_KEY = "halterio.accountLock.later";

function readLater(): boolean {
  try {
    return sessionStorage.getItem(LATER_KEY) === "1";
  } catch {
    return false;
  }
}

function writeLater(on: boolean): void {
  try {
    if (on) sessionStorage.setItem(LATER_KEY, "1");
    else sessionStorage.removeItem(LATER_KEY);
  } catch {
    /* private mode: the pill lasts until the reload */
  }
}

export function AccountLockBanner({ belowNotice = false }: { belowNotice?: boolean }) {
  const backend = useBackend();
  const api = backend.accountLock;
  const view = useStore(api?.view ?? NO_VIEW, (v) => v);
  const route = useRoute();
  const onAccountPage = route.name === "settings" && route.section === "account";
  const [code, setCode] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [hidden, setHiddenState] = useState(readLater);
  const setHidden = (on: boolean) => {
    writeLater(on);
    setHiddenState(on);
  };
  const autoEnabled = useRef(false);
  const before = useRef<AccountLockView | undefined>(undefined);

  // Approved on another device (or with the recovery code): say so once.
  useEffect(() => {
    if (justApproved(before.current, view)) {
      setHidden(false);
      toast("This browser is approved. Your computers are connecting.");
    }
    before.current = view;
  }, [view]);

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    try {
      await work();
    } catch (error) {
      toastError(error);
    } finally {
      setBusy(false);
    }
  };

  // A new account's first device turns the lock on, once, and shows the code.
  useEffect(() => {
    if (!api || view.offer !== "new" || autoEnabled.current) return;
    autoEnabled.current = true;
    void run(async () => setCode(await api.enable()));
  }, [api, view.offer]);

  if (!api) return null;
  const banner = lockBanner(view, hidden);
  // Settings → Account lists the requests itself; the banner leaves them to it there.
  const pending = banner.kind === "requests" && !onAccountPage ? banner.pending : [];
  if ((banner.kind === "none" || banner.kind === "requests") && pending.length === 0 && code === null) return null;
  const more = pending.length - 1;
  return (
    <div className="account-lock" role="region" aria-label="Account lock" data-below-notice={belowNotice || undefined}>
      {code !== null ? <RecoveryCodeCard code={code} onSaved={() => setCode(null)} /> : null}
      {pending[0] ? <JoinRequestCard key={pending[0].deviceId} api={api} device={pending[0]} /> : null}
      {more > 0 ? (
        <Link to={{ name: "settings", section: "account" }} className="al-pill al-more">
          <span className="al-pill-dot" aria-hidden="true" />
          <span className="al-pill-text">
            {more === 1 ? "1 more device is waiting" : `${more} more devices are waiting`}
          </span>
          <span className="al-more-go">Review</span>
        </Link>
      ) : null}
      {banner.kind === "waiting" ? <WaitingCard api={api} banner={banner} onHide={() => setHidden(true)} /> : null}
      {banner.kind === "waitingPill" ? <WaitingPill code={banner.code} onShow={() => setHidden(false)} /> : null}
      {banner.kind === "offer" ? <OfferCard copy={banner.copy} busy={busy} onDecline={() => void run(() => api.decline())} onEnable={() => void run(async () => setCode(await api.enable()))} /> : null}
      {banner.kind === "confirm" ? <ConfirmLockCard title={banner.title} body={banner.body} busy={busy} onAccept={() => void run(() => api.acceptLock(banner.sig))} /> : null}
    </div>
  );
}
