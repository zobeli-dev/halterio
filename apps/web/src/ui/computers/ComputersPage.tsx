// Computers: every computer of the account with its presence, which one this browser
// works through, the cloud provider Cloud runs at, Cloud computers, and how agents use Cloud.
// docs/design/web-app.md §3.1, §3.4; wording from crates/ui/src/settings/devices.rs and
// settings/cloud.rs.
//
// Each of the person's own computers also says which Halterio it runs and, when a newer
// one is out or installed, offers the update (./updates.ts). Cloud computers update on
// their own path (CloudSection).
//
// Not here: GitHub repositories for Cloud, agent sign-in on a Cloud
// computer, Mesh settings.

import { Fragment, useEffect, useMemo, useRef, useState, type FormEvent, type RefObject } from "react";
import { useBackend, useWorkspace } from "../../app/hooks";
import type { UpdateStatus } from "../../lib/backend/apis/updates";
import { BackendError, IDLE, type HomeEngineState, type Loadable } from "../../lib/backend/backend";
import { formatTimeAgo, type DeviceView } from "../../lib/model/view";
import { constantStore, useStore, type ReadableStore } from "../../lib/store";
import { Button, Dialog, Icon, IconButton, MenuButton, Pill, ScrollArea, TextField, toast, toastError, type MenuItem } from "../primitives";
import { CloudSection } from "./CloudSection";
import { AgentsBlock, OtherSandboxes, sandboxesOffered, useCloudPicture } from "./Agents";
import { platformIcon, platformLabel } from "./cloud-rules";
import { ProviderSection } from "./ProviderSection";
import { UseSection } from "./UseSection";
import { bare, busyQuestion, pendingDone, pendingUpdates, runUpdate, setPending, targetVersion, updatable, updateRow } from "./updates";
import "./computers.css";

/** The stream a row reads when it doesn't watch one (a phone, an offline computer). */
const NO_UPDATES: ReadableStore<Loadable<UpdateStatus>> = constantStore(IDLE);

/** Asks whether to stop what runs on a computer to update it; resolves with the answer. */
type Confirm = (device: DeviceView) => Promise<boolean>;

const PRESENCE: Record<DeviceView["presence"], { label: string; tone: "success" | "neutral" | "warning" } | undefined> = {
  online: { label: "Online", tone: "success" },
  offline: { label: "Offline", tone: "neutral" },
  asleep: { label: "Asleep", tone: "neutral" },
  // Not settled yet: say nothing rather than guess.
  unknown: undefined,
};

type DialogState = { kind: "rename"; device: DeviceView } | { kind: "remove"; device: DeviceView } | { kind: "update"; device: DeviceView; answer: (yes: boolean) => void } | undefined;

export function ComputersPage() {
  const backend = useBackend();
  const ws = useWorkspace();
  const home = useStore(backend.connection, (c) => c.home);
  const [dialog, setDialog] = useState<DialogState>(undefined);
  // Agents in the cloud and their sandboxes, by computer (Agents.tsx).
  const picture = useCloudPicture();
  const offered = sandboxesOffered(picture.list);

  // The computer this browser works through first, then the ones that are online, then by name.
  const hosts = useMemo(() => {
    const rank = (d: DeviceView) => (d.id === home.deviceId ? 0 : d.presence === "online" ? 1 : 2);
    return ws.devices.filter(updatable).sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
  }, [ws.devices, home.deviceId]);
  const others = useMemo(() => ws.devices.filter((d) => !d.canHost && !d.isCloud), [ws.devices]);
  const sessionCount = useMemo(() => {
    const counts = new Map<string, number>();
    for (const s of ws.sessions) if (s.topLevel && !s.settled) counts.set(s.deviceId, (counts.get(s.deviceId) ?? 0) + 1);
    return counts;
  }, [ws.sessions]);
  const homeName = home.deviceId !== null ? ws.deviceById.get(home.deviceId)?.name : undefined;
  const confirmUpdate: Confirm = (device) => new Promise((answer) => setDialog({ kind: "update", device, answer }));
  const closeUpdate = (yes: boolean) => {
    if (dialog?.kind === "update") dialog.answer(yes);
    setDialog(undefined);
  };

  return (
    <ScrollArea className="page">
      <div className="page-column cp-column">
        <h1 className="page-title">Computers</h1>
        <p className="page-lede">Agents run on the computers that are signed in to Halterio, and on Cloud computers. Here you see what each one is doing, and the sandboxes they use.</p>

        <section className="page-section" aria-labelledby="cp-yours">
          <h2 className="page-section-title" id="cp-yours">
            Your computers
          </h2>
          {hosts.length === 0 ? (
            <div className="card">
              <div className="card-row">
                <div className="card-row-text">
                  <div className="card-row-title">{ws.loaded ? "No computers yet." : "Loading your computers…"}</div>
                  {ws.loaded ? <div className="card-row-desc">Sign in to Halterio on a computer to run agents there.</div> : null}
                </div>
              </div>
            </div>
          ) : (
            <ul className="card cp-list">
              {hosts.map((d) => (
                <Fragment key={d.id}>
                  <DeviceRow device={d} home={home} now={ws.now} sessions={sessionCount.get(d.id) ?? 0} onDialog={setDialog} confirmUpdate={confirmUpdate} />
                  <AgentsBlock device={d} deviceId={d.id} rows={picture.agents.get(d.id) ?? []} kind="own" offered={offered} room={picture.room} />
                </Fragment>
              ))}
            </ul>
          )}
          <HomeNote home={home} homeName={homeName} hasHosts={hosts.length > 0} anyOnline={hosts.some((d) => d.presence === "online")} />
        </section>

        <ProviderSection />
        <CloudSection homeName={homeName} picture={picture} />
        <OtherSandboxes rows={picture.others} />
        <UseSection />

        {others.length > 0 ? (
          <section className="page-section" aria-labelledby="cp-others">
            <h2 className="page-section-title" id="cp-others">
              Other devices
            </h2>
            <ul className="card cp-list">
              {others.map((d) => (
                <DeviceRow key={d.id} device={d} home={home} now={ws.now} onDialog={setDialog} />
              ))}
            </ul>
            <p className="cp-hint">Phones and tablets follow your sessions. Agents don’t run on them.</p>
          </section>
        ) : null}
      </div>

      <RenameDialog device={dialog?.kind === "rename" ? dialog.device : undefined} onClose={() => setDialog(undefined)} />
      <RemoveDialog device={dialog?.kind === "remove" ? dialog.device : undefined} onClose={() => setDialog(undefined)} />
      <UpdateDialog device={dialog?.kind === "update" ? dialog.device : undefined} onAnswer={closeUpdate} />
    </ScrollArea>
  );
}

/** Under the list: which computer this browser works through, or what is missing without one. */
function HomeNote({ home, homeName, hasHosts, anyOnline }: { home: HomeEngineState; homeName: string | undefined; hasHosts: boolean; anyOnline: boolean }) {
  const backend = useBackend();
  if (!hasHosts) return null;
  if (home.deviceId === null) {
    return (
      <p className="cp-hint">
        {anyOnline ? "This browser isn’t connected to one of your computers yet." : "None of your computers is online."} Sessions stay readable and Cloud computers can be started and stopped; new sessions
        and renames need one of your computers online for now.
      </p>
    );
  }
  const name = homeName ?? "one of your computers";
  return (
    <p className="cp-hint">
      {home.status === "unreachable"
        ? `This browser can’t reach ${name} right now. It keeps trying.`
        : home.status === "connecting"
          ? `Connecting this browser through ${name}…`
          : `This browser works through ${name}: it carries new sessions, changes to your sessions and Cloud computers.`}
      {home.pinned ? (
        <>
          {" "}
          <button type="button" className="cp-link" onClick={() => backend.setHomeEngine(null)}>
            Choose automatically
          </button>
        </>
      ) : null}
    </p>
  );
}

function DeviceRow({
  device: d,
  home,
  now,
  sessions,
  onDialog,
  confirmUpdate,
}: {
  device: DeviceView;
  home: HomeEngineState;
  now: number;
  sessions?: number;
  onDialog: (d: DialogState) => void;
  /** Set on the person's own computers: their rows offer Halterio updates. */
  confirmUpdate?: Confirm;
}) {
  const backend = useBackend();
  const isHome = home.deviceId === d.id;
  const presence = PRESENCE[d.presence];
  // Read only while this page shows the row, and not for a computer that's offline.
  const watches = confirmUpdate !== undefined && updatable(d) && d.presence !== "offline";
  const status = useStore(watches ? backend.updates.watch(d.id) : NO_UPDATES, (l) => l.data);
  const pending = useStore(pendingUpdates, (all) => all.get(d.id));
  useEffect(() => {
    if (pending && pendingDone(pending, status, d.device.version, Date.now())) setPending(d.id, undefined);
  }, [pending, status, d.device.version, d.id, now]);
  const update = confirmUpdate !== undefined && updatable(d) ? updateRow(d.name, status, pending) : { kind: "none" as const };
  const startUpdate = () => {
    if (!status || !confirmUpdate) return;
    const from = status.currentVersion;
    const fromDevice = d.device.version;
    const to = targetVersion(status);
    runUpdate({
      apply: (opts) => {
        setPending(d.id, { from, ...(fromDevice !== undefined ? { fromDevice } : {}), to });
        return backend.updates.apply(d.id, opts).catch((error: unknown) => {
          // The engine restarts once it has installed: a link that drops while it works most
          // likely took the reply with it. Wait for the computer to come back instead.
          if (error instanceof BackendError && error.code === "connection") return { version: to };
          setPending(d.id, undefined);
          throw error;
        });
      },
      confirm: () => confirmUpdate(d),
    }).then(
      (done) => {
        if (done) setPending(d.id, { from, ...(fromDevice !== undefined ? { fromDevice } : {}), to: done.version === "update" ? to : done.version, answeredAt: Date.now() });
      },
      toastError,
    );
  };

  const facts: string[] = [];
  if (d.device.platform) facts.push(platformLabel(d.device.platform));
  // The engine's own word beats the registry row, which it writes on start.
  const version = status?.currentVersion ?? d.device.version;
  if (version) facts.push(`Halterio ${bare(version)}`);
  if (sessions !== undefined) facts.push(`${sessions} ${sessions === 1 ? "session" : "sessions"}`);
  if (d.presence === "offline" && d.lastSeenAt !== undefined) facts.push(`Last seen ${formatTimeAgo(d.lastSeenAt, now)} ago`);

  const copyId = () => {
    navigator.clipboard.writeText(d.id).then(
      () => toast("Device ID copied"),
      () => toast("Couldn’t copy the device ID. Your browser blocked the clipboard.", { tone: "danger" }),
    );
  };
  // The menu's button takes focus first, so the dialog hands focus back to it when it closes.
  const menuButton = useRef<RefObject<HTMLButtonElement | null> | null>(null);
  const openDialog = (next: DialogState) => {
    menuButton.current?.current?.focus();
    onDialog(next);
  };
  const items: MenuItem[] = [];
  // Only a computer that is online can carry this browser's calls.
  if (d.canHost && (isHome || home.choices.includes(d.id))) {
    items.push({
      label: "Use for this browser",
      icon: "remote-server",
      description: isHome ? "This browser works through it" : "New sessions, changes and Cloud go through it",
      checked: isHome,
      disabled: isHome,
      onSelect: () => backend.setHomeEngine(d.id),
    });
    items.push({ type: "separator" });
  }
  items.push({ label: "Rename…", icon: "pen", onSelect: () => openDialog({ kind: "rename", device: d }) });
  items.push({ label: "Copy ID", icon: "copy", onSelect: copyId });
  // As on the desktop: only a computer that is not running Halterio can be removed.
  if (d.presence === "offline" && !isHome) {
    items.push({ type: "separator" });
    items.push({ label: "Remove…", icon: "trash-bin-minimalistic", danger: true, onSelect: () => openDialog({ kind: "remove", device: d }) });
  }

  return (
    <li className="card-row cp-row">
      <span className="cp-tile" aria-hidden="true">
        <Icon name={platformIcon(d.device.platform, d.isCloud)} size={16} />
      </span>
      <div className="card-row-text">
        <div className="card-row-title cp-title">
          <span className="truncate">{d.name}</span>
          {isHome ? (
            <Pill tone={home.status === "unreachable" ? "warning" : "accent"} title="New sessions, changes to your sessions and Cloud computers go through this computer">
              {home.status === "connected" ? "Used by this browser" : home.status === "unreachable" ? "Can’t be reached" : "Connecting…"}
            </Pill>
          ) : null}
        </div>
        <div className="card-row-desc truncate">{facts.join(" · ")}</div>
        {update.kind !== "none" ? (
          <div className="card-row-desc cp-update-note" data-testid={`cp-update-${d.id}`}>
            {update.note}
          </div>
        ) : null}
      </div>
      {update.kind === "apply" || update.kind === "finish" ? (
        <Button size="sm" variant="subtle" icon="download" className="cp-update-action" onClick={startUpdate} aria-label={`${update.label} on ${d.name}`}>
          {update.label}
        </Button>
      ) : update.kind === "updating" ? (
        <Button size="sm" variant="subtle" className="cp-update-action" disabled>
          Updating…
        </Button>
      ) : null}
      {presence ? (
        <Pill tone={presence.tone} dot>
          {presence.label}
        </Pill>
      ) : null}
      <MenuButton
        items={items}
        placement="bottom-end"
        width={280}
        ariaLabel={`Actions for ${d.name}`}
        trigger={(props) => {
          menuButton.current = props.ref;
          return <IconButton {...props} icon="more-horizontal" size={28} label={`Actions for ${d.name}`} tooltip={false} />;
        }}
      />
    </li>
  );
}

function RenameDialog({ device, onClose }: { device: DeviceView | undefined; onClose: () => void }) {
  const backend = useBackend();
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);
  const seeded = useRef<string | undefined>(undefined);
  if (device && seeded.current !== device.id) {
    seeded.current = device.id;
    setName(device.name);
    setError(undefined);
    setBusy(false);
  } else if (!device && seeded.current !== undefined) {
    seeded.current = undefined;
  }
  const trimmed = name.trim();
  const valid = trimmed.length > 0 && trimmed.length <= 80;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!device || !valid || busy) return;
    if (trimmed === device.name) {
      onClose();
      return;
    }
    setBusy(true);
    setError(undefined);
    backend.renameComputer(device.id, trimmed).then(onClose, (cause: unknown) => {
      setBusy(false);
      setError(cause instanceof Error ? cause.message : "Couldn’t rename the computer. Try again.");
    });
  };
  return (
    <Dialog open={device !== undefined} onClose={onClose} title="Rename device">
      <form onSubmit={submit} className="cp-form">
        <TextField label="Device name" value={name} maxLength={80} onChange={(e) => setName(e.target.value)} aria-invalid={!valid} data-autofocus />
        {error ? (
          <p className="cp-form-error" role="alert">
            {error}
          </p>
        ) : null}
        <div className="cp-form-actions">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={!valid || busy}>
            {busy ? "Renaming…" : "Rename"}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function RemoveDialog({ device, onClose }: { device: DeviceView | undefined; onClose: () => void }) {
  const backend = useBackend();
  const [busy, setBusy] = useState(false);
  const remove = () => {
    if (!device) return;
    setBusy(true);
    backend
      .forgetComputer(device.id)
      .then(() => toast(`Removed ${device.name}`), toastError)
      .finally(() => {
        setBusy(false);
        onClose();
      });
  };
  return (
    <Dialog
      open={device !== undefined}
      onClose={onClose}
      title={`Remove ${device?.name ?? "this computer"}?`}
      actions={
        <>
          <Button onClick={onClose} data-autofocus>
            Cancel
          </Button>
          <Button variant="danger" disabled={busy} onClick={remove}>
            {busy ? "Removing…" : "Remove"}
          </Button>
        </>
      }
    >
      It leaves this list, and nothing on the computer is deleted. It comes back if Halterio starts on it again.
    </Dialog>
  );
}

function UpdateDialog({ device, onAnswer }: { device: DeviceView | undefined; onAnswer: (yes: boolean) => void }) {
  const ask = busyQuestion(device?.name ?? "this computer");
  return (
    <Dialog
      open={device !== undefined}
      onClose={() => onAnswer(false)}
      title={ask.title}
      actions={
        <>
          <Button onClick={() => onAnswer(false)} data-autofocus>
            Cancel
          </Button>
          <Button variant="danger" onClick={() => onAnswer(true)}>
            {ask.confirm}
          </Button>
        </>
      }
    >
      {ask.body}
    </Dialog>
  );
}
