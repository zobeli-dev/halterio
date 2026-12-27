// Settings → Account: who is signed in, as a Halterio pass (name, email, workspace,
// devices, the lock), then the cloud provider, the account's devices from the account
// device directory, the account lock with any device waiting to join, Sign out, and where
// to delete the account.
//
// The lock's cards and rules come from src/ui/account (LockCards.tsx, account-view.ts),
// the one place they live, so a request reads the same here as over the conversation.

import { useMemo, useState } from "react";
import { accountExit, useBackend } from "../../app/hooks";
import { leaveDemo, navigate } from "../../app/router";
import type { AccountDevice, AccountLockView } from "../../lib/backend/backend";
import { constantStore, useStore } from "../../lib/store";
import { DEVICE_STATUS_LABEL, badgeFooter, deviceLine, deviceStatus, sortDevices } from "../account/account-view";
import { JoinRequestCard, KindTile, RecoveryCodeCard } from "../account/LockCards";
import { connectionNote, machinesText, providerName } from "../computers/provider-rules";
import { Button, Dialog, Icon, Pill, Spinner, toastError } from "../primitives";
import { SettingsGroup, SettingsLayout, SettingsRow } from "./SettingsLayout";
import "./account-settings.css";

const NO_VIEW = constantStore<AccountLockView>({ enabled: false, approved: false, pending: [], hasRecoveryCode: false });

export function AccountSettings() {
  const backend = useBackend();
  const auth = useStore(backend.auth);
  const lockApi = backend.accountLock;
  const lock = useStore(lockApi?.view ?? NO_VIEW, (v) => v);
  const demo = backend.kind === "demo";
  const user = auth.status === "signedIn" || auth.status === "needsWorkspace" ? auth.user : undefined;
  const org = auth.status === "signedIn" ? auth.org : undefined;

  return (
    <SettingsLayout section="account" title="Account" lede={demo ? "The demo’s sample account. Sign in to see your own." : "Your Halterio account, the cloud provider Cloud runs at, and the devices signed in."}>
      <Badge name={user?.name} email={user?.email ?? ""} workspace={org?.name} lock={lock} />
      <ProviderGroup />
      <DevicesGroup lock={lock} live={lockApi !== undefined} />
      {lockApi ? <LockGroup lock={lock} onEnable={() => lockApi.enable()} onDisable={() => lockApi.disable()} /> : null}
      {lockApi && lock.pending.length > 0 ? (
        <section className="page-section" aria-labelledby="as-waiting">
          <h2 className="page-section-title" id="as-waiting">
            Waiting to join
          </h2>
          <div className="as-requests">
            {lock.pending.map((device) => (
              <JoinRequestCard key={device.deviceId} api={lockApi} device={device} />
            ))}
          </div>
        </section>
      ) : null}
      <SignOutGroup demo={demo} email={user?.email} signedIn={user !== undefined} />
      {!demo && user ? <DeleteAccountGroup /> : null}
    </SettingsLayout>
  );
}

// ───────────────────────────── the pass ─────────────────────────────

/** The dot field: amber dots that grow and brighten toward the top-right corner. */
function DotField() {
  const dots = useMemo(() => {
    const out: { x: number; y: number; r: number; o: number }[] = [];
    const pitch = 9;
    const reach = 225;
    for (let y = pitch / 2; y < 200; y += pitch) {
      for (let x = pitch / 2; x < 320; x += pitch) {
        const t = 1 - Math.hypot(320 - x, y) / reach;
        if (t <= 0.04) continue;
        out.push({ x, y, r: 0.4 + 1.8 * t ** 1.6, o: 0.1 + 0.8 * t ** 1.4 });
      }
    }
    return out;
  }, []);
  return (
    <svg className="as-badge-dots" viewBox="0 0 320 200" preserveAspectRatio="xMaxYMin slice" aria-hidden="true" focusable="false">
      {dots.map((d, i) => (
        <circle key={i} cx={d.x} cy={d.y} r={d.r} opacity={d.o} />
      ))}
    </svg>
  );
}

function Badge({ name, email, workspace, lock }: { name?: string; email: string; workspace?: string; lock: AccountLockView }) {
  const shown = name?.trim() || email || "Halterio";
  return (
    <figure className="as-badge" aria-label={`Halterio account: ${shown}`}>
      <DotField />
      <div className="as-badge-top">
        <span className="as-badge-brand">
          <img src="/brand/halterio-mark.svg" alt="" draggable={false} />
          Halterio
        </span>
      </div>
      <div className="as-badge-who">
        <div className="as-badge-name">{shown}</div>
        {email && shown !== email ? <div className="as-badge-email">{email}</div> : null}
      </div>
      <figcaption className="as-badge-foot">
        <span className="as-badge-field">
          <span className="as-badge-label">Workspace</span>
          <span className="as-badge-value">{workspace ?? "None yet"}</span>
        </span>
        <span className="as-badge-status">
          <span className="as-badge-dot" data-on={lock.enabled || undefined} aria-hidden="true" />
          {badgeFooter(lock)}
        </span>
      </figcaption>
    </figure>
  );
}

// ───────────────────────────── cloud provider ─────────────────────────────

/** Whose account Cloud runs in; the Computers page connects and disconnects. An edge from before cloud providers: nothing. */
function ProviderGroup() {
  const backend = useBackend();
  const { status, data, error } = useStore(backend.cloud.providers);
  if (data && !data.available) return null;
  if (!data) {
    return (
      <SettingsGroup title="Cloud provider">
        {status === "error" ? (
          <SettingsRow title="Couldn’t load your cloud providers" description={error?.message}>
            <Button size="sm" variant="subtle" onClick={() => backend.cloud.refresh().catch(toastError)}>
              Try again
            </Button>
          </SettingsRow>
        ) : (
          <div className="card-row as-loading" role="status">
            <Spinner label="Loading your cloud providers" />
            <span>Loading your cloud providers…</span>
          </div>
        )}
      </SettingsGroup>
    );
  }
  const open = () => navigate({ name: "computers" });
  if (data.connections.length === 0) {
    return (
      <SettingsGroup title="Cloud provider">
        <SettingsRow title="None connected" description="Cloud runs in your own account at a cloud provider, which bills you for it.">
          <Button size="sm" variant="subtle" onClick={open}>
            Connect
          </Button>
        </SettingsRow>
      </SettingsGroup>
    );
  }
  return (
    <SettingsGroup title="Cloud provider">
      {data.connections.map((c) => {
        const name = providerName(data, c.provider);
        return (
          <SettingsRow key={c.id} title={name} description={connectionNote(c, name)?.text ?? [c.account, machinesText(c) ?? "Nothing in it yet"].filter(Boolean).join(" · ")}>
            <Button size="sm" variant="subtle" onClick={open} aria-label={`Manage ${name}`}>
              Manage
            </Button>
          </SettingsRow>
        );
      })}
    </SettingsGroup>
  );
}

// ───────────────────────────── devices ─────────────────────────────

function DeviceStatusLabel({ device, lockOn }: { device: AccountDevice; lockOn: boolean }) {
  const status = deviceStatus(device, lockOn);
  if (status === "none") return null;
  if (status === "self") return <Pill>{DEVICE_STATUS_LABEL.self}</Pill>;
  return (
    <span className="as-device-status" data-status={status}>
      {status === "approved" ? <Icon name="check" size={13} /> : <span className="as-needs-dot" aria-hidden="true" />}
      {DEVICE_STATUS_LABEL[status]}
    </span>
  );
}

function DevicesGroup({ lock, live }: { lock: AccountLockView; live: boolean }) {
  const devices = sortDevices(lock.devices ?? [], lock.enabled);
  return (
    <SettingsGroup title={devices.length > 0 ? `Devices · ${devices.length}` : "Devices"}>
      {devices.length === 0 ? (
        <div className="card-row as-loading" role="status">
          {live ? (
            <>
              <Spinner label="Loading your devices" />
              <span>Loading your devices…</span>
            </>
          ) : (
            <span>Sign in to see the devices on your account.</span>
          )}
        </div>
      ) : (
        devices.map((d) => (
          <div className="card-row as-device" key={d.deviceId}>
            <KindTile kind={d.kind} small tone={deviceStatus(d, lock.enabled) === "waiting" ? "needs" : undefined} />
            <div className="card-row-text">
              <div className="card-row-title truncate">{d.name.trim() || "Unnamed device"}</div>
              <div className="card-row-desc">{deviceLine(d)}</div>
            </div>
            <DeviceStatusLabel device={d} lockOn={lock.enabled} />
          </div>
        ))
      )}
    </SettingsGroup>
  );
}

// ───────────────────────────── account lock ─────────────────────────────

function LockGroup({ lock, onEnable, onDisable }: { lock: AccountLockView; onEnable: () => Promise<string>; onDisable: () => Promise<void> }) {
  const [code, setCode] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmOff, setConfirmOff] = useState(false);
  const enable = () => {
    if (busy) return;
    setBusy(true);
    onEnable()
      .then(setCode, toastError)
      .finally(() => setBusy(false));
  };
  const disable = () => {
    if (busy) return;
    setBusy(true);
    onDisable()
      .then(() => setCode(null), toastError)
      .finally(() => {
        setBusy(false);
        setConfirmOff(false);
      });
  };
  const waiting = lock.enabled && !lock.approved;
  const description = !lock.enabled
    ? "Any device you sign in on joins your account at once. Turn it on so a new device joins only once one of yours approves it."
    : waiting
      ? "This browser is waiting for approval. Approve it on another of your devices, or use your recovery code."
      : "A new device joins your account only once one of yours approves it. Turn it off to let one join as soon as you sign in on it.";
  return (
    <>
      <SettingsGroup title="Account lock">
        <SettingsRow title="Account lock" description={description}>
          {waiting ? (
            <span className="as-lock-state" data-waiting>
              <span className="as-badge-dot" aria-hidden="true" />
              Waiting
            </span>
          ) : lock.enabled ? (
            <>
              <span className="as-lock-state">
                <span className="as-badge-dot" data-on aria-hidden="true" />
                On
              </span>
              <Button size="sm" variant="subtle" disabled={busy} onClick={() => setConfirmOff(true)}>
                Turn off
              </Button>
            </>
          ) : (
            <Button size="sm" variant="subtle" disabled={busy} onClick={enable}>
              {busy ? "Turning on…" : "Turn on"}
            </Button>
          )}
        </SettingsRow>
        {lock.enabled ? (
          <SettingsRow
            title="Recovery code"
            description={
              lock.hasRecoveryCode
                ? "Set. With it, a new device can approve itself when none of yours is at hand."
                : "Not set. Without one, only your approved devices can let a new one in."
            }
          >
            <span className="as-lock-state">{lock.hasRecoveryCode ? "Set" : "Not set"}</span>
          </SettingsRow>
        ) : null}
      </SettingsGroup>
      {code !== null ? (
        <div className="as-requests as-new-code">
          <RecoveryCodeCard code={code} onSaved={() => setCode(null)} />
        </div>
      ) : null}
      <Dialog
        open={confirmOff}
        onClose={() => setConfirmOff(false)}
        title="Turn off account lock?"
        actions={
          <>
            <Button onClick={() => setConfirmOff(false)}>Cancel</Button>
            <Button variant="primary" disabled={busy} onClick={disable}>
              Turn off
            </Button>
          </>
        }
      >
        Any device you sign in on joins your account at once, also the ones waiting now. Your computers still tell you when one joins.
      </Dialog>
    </>
  );
}

// ───────────────────────────── delete account ─────────────────────────────

/** On the website, the same for every app (docs/design/account-deletion.md): it asks what happens to Cloud machines, and for a fresh sign-in. */
function DeleteAccountGroup() {
  return (
    <SettingsGroup>
      <SettingsRow title="Delete account" description="Deletes your account and everything synced with it. It opens halterio.com, which says what goes before anything happens.">
        <a className="btn btn-subtle btn-sm" href="https://halterio.com/delete-account" target="_blank" rel="noopener noreferrer">
          Delete account…
        </a>
      </SettingsRow>
    </SettingsGroup>
  );
}

// ───────────────────────────── sign out ─────────────────────────────

function SignOutGroup({ demo, email, signedIn }: { demo: boolean; email?: string; signedIn: boolean }) {
  const backend = useBackend();
  const [confirm, setConfirm] = useState(false);
  const [signingOut, setSigningOut] = useState(false);
  const exit = accountExit(demo, signedIn);
  if (!exit) return null;
  const signOut = () => {
    setSigningOut(true);
    backend
      .signOut()
      .then(() => setConfirm(false), toastError)
      .finally(() => setSigningOut(false));
  };
  return (
    <SettingsGroup>
      {exit === "exitDemo" ? (
        <SettingsRow title="Exit demo" description="Leave the sample sessions for the real app, where you sign in.">
          <Button size="sm" variant="subtle" icon="logout-2" onClick={leaveDemo}>
            Exit demo
          </Button>
        </SettingsRow>
      ) : (
        <SettingsRow title="Sign out" description={`${email ? `Signed in as ${email}. ` : ""}Your computers stay signed in and keep working.`}>
          <Button size="sm" variant="subtle" icon="logout-2" onClick={() => setConfirm(true)}>
            Sign out
          </Button>
        </SettingsRow>
      )}
      <Dialog
        open={confirm}
        onClose={() => setConfirm(false)}
        title="Sign out?"
        actions={
          <>
            <Button onClick={() => setConfirm(false)}>Cancel</Button>
            <Button variant="primary" disabled={signingOut} onClick={signOut}>
              Sign out
            </Button>
          </>
        }
      >
        You’ll need to sign in again to see your sessions here. Your computers stay signed in and keep working.
      </Dialog>
    </SettingsGroup>
  );
}
