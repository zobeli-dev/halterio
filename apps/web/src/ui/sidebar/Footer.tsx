// The sidebar's foot: the connection note ("No computer is online", with what still
// works) and the account menu (workspace, the computer the app connects through, theme,
// sign out). In the demo there is no account to sign out of: the menu and the footer
// offer "Exit demo" instead, which loads the real app.

import { useEffect, useRef, useState } from "react";
import { accountExit, setTheme, useBackend, useTheme, type ThemeChoice } from "../../app/hooks";
import { leaveDemo, Link, navigate } from "../../app/router";
import type { ConnectionState } from "../../lib/backend/backend";
import type { DeviceView, WorkspaceSnapshot } from "../../lib/model/view";
import { useStore } from "../../lib/store";
import { Button, Dialog, Icon, IconButton, Menu, toastError, type IconName, type MenuItem } from "../primitives";
import type { ConnectionNote } from "./model";

// ───────────────────────────── connection note ─────────────────────────────

export function ConnectionCard({ note, onRetry }: { note: ConnectionNote; onRetry: () => void }) {
  return (
    <div className="sb-note" role="status">
      <Icon name={note.icon} size={14} className="sb-note-icon" />
      <div className="sb-note-text">
        <div className="sb-note-title">{note.title}</div>
        <div className="sb-note-body">{note.body}</div>
        {note.action === "retry" ? (
          <button type="button" className="sb-note-action" onClick={onRetry}>
            Retry
          </button>
        ) : note.action === "computers" ? (
          <Link to={{ name: "computers" }} className="sb-note-action">
            Computers
          </Link>
        ) : null}
      </div>
    </div>
  );
}

// ───────────────────────────── account footer ─────────────────────────────

const THEMES: { value: ThemeChoice; label: string; icon: IconName }[] = [
  { value: "dark", label: "Dark", icon: "moon" },
  { value: "light", label: "Light", icon: "sun" },
  { value: "system", label: "System", icon: "monitor" },
];

const HOME_STATUS = { none: "", connecting: "Connecting…", connected: "Connected", unreachable: "Can’t be reached" } as const;

export function SidebarFooter({ ws, connection }: { ws: WorkspaceSnapshot; connection: ConnectionState }) {
  const backend = useBackend();
  const auth = useStore(backend.auth);
  const theme = useTheme();
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [signingOut, setSigningOut] = useState(false);

  const demo = backend.kind === "demo";
  const user = auth.status === "signedIn" || auth.status === "needsWorkspace" ? auth.user : undefined;
  const signedIn = user !== undefined;
  const org = auth.status === "signedIn" ? auth.org : undefined;
  const who = user?.name ?? user?.email;
  const label = org?.name ?? who ?? "Not signed in";

  const home = connection.home;
  const choices = home.choices.flatMap((id) => ws.deviceById.get(id) ?? []);
  const deviceRow = (d: DeviceView): MenuItem => ({
    id: `home-${d.id}`,
    label: d.name,
    leading: <span className={`sb-presence sb-presence-${d.presence}`} />,
    description: home.deviceId === d.id && HOME_STATUS[home.status] ? HOME_STATUS[home.status] : undefined,
    checked: home.pinned && home.deviceId === d.id,
    keepOpen: true,
    onSelect: () => backend.setHomeEngine(d.id),
  });
  const exit = accountExit(demo, signedIn);
  const auto = home.deviceId !== null ? ws.deviceById.get(home.deviceId)?.name : undefined;

  const items: MenuItem[] = [
    { type: "heading", label: "Connect through" },
    ...(choices.length === 0
      ? [{ id: "home-none", label: "No computer is online", leading: <span className="sb-presence sb-presence-offline" />, disabled: true } satisfies MenuItem]
      : [
          {
            id: "home-auto",
            label: "Automatic",
            leading: <span className={`sb-presence sb-presence-${home.status === "connected" ? "online" : "unknown"}`} />,
            description: !home.pinned && auto ? auto : undefined,
            checked: !home.pinned,
            keepOpen: true,
            onSelect: () => backend.setHomeEngine(null),
          } satisfies MenuItem,
          ...choices.map(deviceRow),
        ]),
    { type: "separator" },
    { type: "heading", label: "Theme" },
    ...THEMES.map((t): MenuItem => ({ id: `theme-${t.value}`, label: t.label, icon: t.icon, checked: theme === t.value, keepOpen: true, onSelect: () => setTheme(t.value) })),
    { type: "separator" },
    { id: "computers", label: "Computers", icon: "laptop", onSelect: () => navigate({ name: "computers" }) },
    { id: "settings", label: "Settings", icon: "settings", onSelect: () => navigate({ name: "settings", section: "account" }) },
    ...(exit === "exitDemo"
      ? [{ type: "separator" } satisfies MenuItem, { id: "exit-demo", label: "Exit demo", icon: "logout-2", onSelect: leaveDemo } satisfies MenuItem]
      : exit === "signOut"
        ? [{ type: "separator" } satisfies MenuItem, { id: "sign-out", label: "Sign out", icon: "logout-2", onSelect: () => setConfirm(true) } satisfies MenuItem]
        : []),
  ];

  // The menu has a header, so the primitive leaves the keyboard on the card: start it on the first row.
  useEffect(() => {
    if (!open) return;
    const frame = requestAnimationFrame(() => document.querySelector<HTMLElement>('.sb-account-menu [role^="menuitem"]:not([aria-disabled="true"])')?.focus({ preventScroll: true }));
    return () => cancelAnimationFrame(frame);
  }, [open]);

  const signOut = () => {
    setSigningOut(true);
    backend
      .signOut()
      .then(() => setConfirm(false), toastError)
      .finally(() => setSigningOut(false));
  };

  return (
    <div className="sb-footer">
      <button ref={anchor} type="button" className="sb-account" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span className="visually-hidden">Account </span>
        <span className="sb-avatar" aria-hidden="true">
          {(who ?? label).slice(0, 1).toUpperCase()}
        </span>
        <span className="truncate">{label}</span>
        <span className={`sb-presence sb-presence-${home.status === "connected" ? "online" : home.status === "connecting" ? "unknown" : "offline"}`} title={home.status === "connected" && auto ? `Connected through ${auto}` : home.status === "connecting" ? "Connecting…" : "No computer is online"} />
      </button>
      <Menu
        open={open}
        onClose={() => setOpen(false)}
        anchor={anchor}
        placement="top-start"
        width={248}
        className="sb-account-menu"
        ariaLabel="Account"
        items={items}
        header={
          <div className="sb-account-head">
            <span className="sb-avatar sb-avatar-lg" aria-hidden="true">
              {(who ?? label).slice(0, 1).toUpperCase()}
            </span>
            <div className="sb-account-who">
              <div className="truncate">{org ? org.name : (who ?? "Halterio")}</div>
              <div className="sb-account-email truncate">{demo ? "Demo with sample sessions" : user ? `Signed in as ${user.email}` : "Not signed in"}</div>
            </div>
          </div>
        }
      />
      <span className="sb-spacer" />
      {demo ? (
        <button type="button" className="sb-exit-demo" onClick={leaveDemo}>
          Exit demo
        </button>
      ) : null}
      <IconButton icon="settings" label="Settings" tooltipSide="top" onClick={() => navigate({ name: "settings", section: "account" })} />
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
    </div>
  );
}
