// What runs in the cloud, on the Computers page (docs/design/cloud-sandboxes.md §10.7):
// under each computer its agents (working, waiting on the person, or with a sandbox), each
// with its sandbox; a computer's sandbox switch; and the sandboxes whose session this
// browser can't see. Rules in sandbox-rules.ts. The sandbox actions are the account-wide
// calls (the edge), which work while the computer that owns one sleeps.
//
// An agent's row and its sandbox's row each can stop something, so their buttons say what:
// "Stop agent", "Stop sandbox" (as the desktop and phone apps do). On a phone the sandbox's
// Stop, Start and Delete go in a "⋯" menu beside Open, so its row stays one line. A session
// with several sandboxes has a row for each: the first reads "Sandbox", the others say their
// name ("Sandbox “shard-3”"), and Open shows that one.

import { useMemo, useState } from "react";
import { useBackend, useLoadable, useNow, useWorkspace } from "../../app/hooks";
import { SANDBOX_ACTION, type AccountSandboxes } from "../../lib/backend/apis/sandbox";
import type { DeviceView } from "../../lib/model/view";
import { useStore } from "../../lib/store";
import { AgentMark, Button, Dialog, Icon, IconButton, MenuButton, Spinner, toast, toastError, type MenuItem } from "../primitives";
import { navigate } from "../../app/router";
import { openSurface } from "../surfaces/open";
import { sandboxLabel } from "../../lib/model/cloud-sandbox";
import { billedText, connectionFor } from "./provider-rules";
import { cloudPicture, type AgentRow, type CloudPicture, type OtherSandbox, type SandboxAction, type SandboxRowView } from "./sandbox-rules";

/** The account's sessions and sandboxes, grouped by computer; the list polls while the page shows. */
export function useCloudPicture(): CloudPicture & { list: AccountSandboxes | undefined } {
  const backend = useBackend();
  const list = useStore(backend.sandbox.list, (l) => l.data);
  const use = useStore(backend.cloud.use);
  const sessions = useWorkspace((ws) => ws.sessions);
  const devices = useWorkspace((ws) => ws.devices);
  const now = useNow(30_000);
  return useMemo(() => {
    const cloud = new Set(devices.filter((d) => d.isCloud).map((d) => d.id));
    return { ...cloudPicture({ sessions, cloud, ...(list ? { sandboxes: list } : {}), ...(use ? { use } : {}), now }), list };
  }, [sessions, devices, list, use, now]);
}

/** The account can have sandboxes: the edge lists them (an older one with a cap above zero). */
export const sandboxesOffered = (list: AccountSandboxes | undefined): boolean => list?.available === true && list.limit > 0;

const ACTION_LABEL: Record<SandboxAction, string> = { stop: "Stop sandbox", start: "Start sandbox", delete: "Delete…" };
/** The same, in a menu, where "Delete…" needs its noun. */
const MENU_LABEL: Record<SandboxAction, string> = { stop: "Stop sandbox", start: "Start sandbox", delete: "Delete sandbox…" };
const ACTION_ICON = { stop: "stop", start: "action-play", delete: "trash-bin-minimalistic" } as const;

/**
 * The block under a computer's row: its agents, or one muted line, and its sandbox switch.
 * `kind` "cloud" lists every agent at work; "own" lists only the ones with a sandbox.
 */
export function AgentsBlock({ device, deviceId, rows, kind, offered, room }: { device: DeviceView | undefined; deviceId: string; rows: readonly AgentRow[]; kind: "cloud" | "own"; offered: boolean; room?: string }) {
  const online = device?.presence === "online";
  if (kind === "own" && rows.length === 0 && !(offered && online)) return null;
  const name = device?.name ?? "this computer";
  return (
    <li className="cp-agents" aria-label={`Agents on ${name}`}>
      {rows.length > 0 || kind === "cloud" ? (
        <div className="cp-agents-head">
          <span className="cp-agents-title">Agents</span>
        </div>
      ) : null}
      {rows.length > 0 ? (
        <ul className="cp-agent-list">
          {rows.map((row) => (
            <AgentItem key={row.session.id} row={row} />
          ))}
        </ul>
      ) : kind === "cloud" ? (
        <p className="cp-agents-empty">No agents running here.</p>
      ) : null}
      {offered && online ? <SandboxSwitch deviceId={deviceId} kind={kind} room={room} /> : null}
    </li>
  );
}

function AgentItem({ row }: { row: AgentRow }) {
  const backend = useBackend();
  const [stopping, setStopping] = useState(false);
  const s = row.session;
  const stop = () => {
    setStopping(true);
    backend
      .session(s.id)
      .stop()
      .catch(toastError)
      .finally(() => setStopping(false));
  };
  return (
    <li className="cp-agent">
      <div className="cp-agent-row">
        <AgentMark agent={s.harness ?? s.chat.config?.harness} size={15} className="cp-agent-mark" />
        <div className="cp-agent-text">
          <div className="cp-agent-title truncate">{s.title}</div>
          <div className="cp-agent-desc">
            <span className="truncate">{row.agent}</span>
            <span className="cp-agent-status" data-tone={row.tone}>
              {row.status}
            </span>
          </div>
        </div>
        <div className="cp-agent-actions">
          {row.working ? (
            <Button size="sm" variant="ghost" icon="stop" disabled={stopping} onClick={stop} aria-label={stopping ? undefined : `Stop agent, ${s.title}`}>
              {stopping ? "Stopping…" : "Stop agent"}
            </Button>
          ) : null}
          <Button size="sm" variant="ghost" onClick={() => navigate({ name: "session", chatId: s.id })} aria-label={`Open ${s.title}`}>
            Open
          </Button>
        </div>
      </div>
      {row.sandboxes.map((sandbox) => (
        <SandboxItem key={sandbox.id ?? sandbox.name ?? "first"} row={sandbox} title={s.title} />
      ))}
    </li>
  );
}

/** A sandbox: its state and what it runs, size, time awake, and Stop / Start / Delete… and Open. */
function SandboxItem({ row, title, hostName, orphan }: { row: SandboxRowView; title: string; hostName?: string; orphan?: boolean }) {
  const backend = useBackend();
  const [pending, setPending] = useState<SandboxAction | undefined>(undefined);
  const [confirming, setConfirming] = useState(false);
  const run = (action: SandboxAction) => {
    const id = row.id;
    if (id === undefined) return;
    setConfirming(false);
    setPending(action);
    const work = action === "start" ? backend.sandbox.start(id) : action === "stop" ? backend.sandbox.stop(id) : backend.sandbox.remove(id);
    work
      .then(() => {
        if (action === "delete") toast("Sandbox deleted");
      }, toastError)
      .finally(() => setPending(undefined));
  };
  const facts = [row.size, row.awake].filter(Boolean).join(" · ");
  const sessionId = row.sessionId;
  // What a button's label names: the session, and a named sandbox's name.
  const what = row.name !== undefined && !orphan ? `${title} · ${row.name}` : title;
  return (
    <div className={orphan ? "cp-sbx cp-sbx-orphan" : "cp-sbx"} data-tone={row.tone}>
      <div className="cp-sbx-row">
        <span className="cp-sbx-glyph" aria-hidden="true">
          {row.busy ? <Spinner size={11} label="" /> : <Icon name={row.tone === "error" ? "danger-triangle" : "sandbox"} size={13} />}
        </span>
        <div className="cp-sbx-text">
          <div className="cp-sbx-line">
            {orphan ? (
              <>
                <span className="cp-sbx-title truncate">{title}</span>
                {hostName ? <span className="cp-sbx-host">on {hostName}</span> : null}
              </>
            ) : (
              <span className="cp-sbx-word">{sandboxLabel(row.name)}</span>
            )}
            <span className="cp-sbx-state" role="status">
              {row.state}
            </span>
            {row.running ? (
              <code className="cp-sbx-cmd truncate" title={row.running}>
                {row.running}
              </code>
            ) : null}
          </div>
          <div className="cp-sbx-facts">{facts}</div>
          {row.error ? <div className="cp-sbx-error">{row.error}</div> : null}
        </div>
        <div className="cp-sbx-actions">
          {pending !== undefined ? (
            <span className="cp-sbx-pending" role="status">
              <Spinner size={10} label="" /> {pending === "stop" ? "Stopping…" : pending === "start" ? "Starting…" : "Deleting…"}
            </span>
          ) : (
            row.actions.map((a) => (
              <Button key={a} size="sm" variant="ghost" className={a === "delete" ? "cp-quiet-danger cp-sbx-wide" : "cp-sbx-wide"} onClick={() => (a === "delete" ? setConfirming(true) : run(a))} aria-label={`${MENU_LABEL[a].replace("…", "")}, ${what}`}>
                {ACTION_LABEL[a]}
              </Button>
            ))
          )}
          {!orphan && sessionId !== undefined ? (
            <Button size="sm" variant="ghost" onClick={() => openSurface("sandbox", { chatId: sessionId, ...(row.name !== undefined ? { params: { sandbox: row.name } } : {}) })} aria-label={`Open sandbox, ${what}`}>
              Open
            </Button>
          ) : null}
          {pending === undefined && row.actions.length > 0 ? (
            <span className="cp-sbx-narrow">
              <MenuButton
                items={row.actions.map((a): MenuItem => ({ label: MENU_LABEL[a], icon: ACTION_ICON[a], ...(a === "delete" ? { danger: true } : {}), onSelect: () => (a === "delete" ? setConfirming(true) : run(a)) }))}
                placement="bottom-end"
                width={200}
                ariaLabel={`Sandbox actions, ${what}`}
                trigger={(props) => <IconButton {...props} icon="more-horizontal" size={28} label={`Sandbox actions, ${what}`} tooltip={false} />}
              />
            </span>
          ) : null}
        </div>
      </div>
      <Dialog
        open={confirming}
        onClose={() => setConfirming(false)}
        title="Delete this sandbox?"
        actions={
          <>
            <Button onClick={() => setConfirming(false)}>Cancel</Button>
            <Button variant="danger" onClick={() => run("delete")}>
              Delete sandbox
            </Button>
          </>
        }
      >
        Its build caches are lost. The session’s files aren’t affected.
      </Dialog>
    </div>
  );
}

/** Sandboxes the edge lists whose session this browser can't see: last, so nothing that costs money hides. */
export function OtherSandboxes({ rows }: { rows: readonly OtherSandbox[] }) {
  const backend = useBackend();
  const providers = useStore(backend.cloud.providers, (p) => p.data);
  if (rows.length === 0) return null;
  const at = new Set(rows.map((row) => row.provider));
  return (
    <section className="page-section" aria-labelledby="cp-other-sandboxes">
      <h2 className="page-section-title" id="cp-other-sandboxes">
        Other sandboxes
      </h2>
      <ul className="card cp-list">
        {rows.map((row) => (
          <li key={row.id ?? row.title} className="cp-agents cp-agents-solo">
            <SandboxItem row={row} title={row.title} {...(row.hostName ? { hostName: row.hostName } : {})} orphan />
          </li>
        ))}
      </ul>
      <p className="cp-hint">Their sessions are on computers this browser can’t see. {billedText(providers, at.size === 1 ? [...at][0] : undefined)}</p>
    </section>
  );
}

/** A computer's sandbox switch: `enabled` on a Cloud computer, `localSessions` on the person's own. */
function SandboxSwitch({ deviceId, kind, room }: { deviceId: string; kind: "cloud" | "own"; room: string | undefined }) {
  const backend = useBackend();
  const providers = useStore(backend.cloud.providers, (p) => p.data);
  const settings = useLoadable(SANDBOX_ACTION.settings, () => backend.sandbox.settings(deviceId), [backend, deviceId]);
  const [saving, setSaving] = useState(false);
  const [value, setValue] = useState<boolean | undefined>(undefined);
  const key = kind === "cloud" ? "enabled" : "localSessions";
  const on = value ?? settings.data?.[key];
  const toggle = () => {
    if (on === undefined) return;
    const next = !on;
    setValue(next);
    setSaving(true);
    backend.sandbox
      .setSettings(deviceId, { [key]: next })
      .then(
        (s) => setValue(s[key]),
        (e: unknown) => {
          setValue(!next);
          toastError(e);
        },
      )
      .finally(() => setSaving(false));
  };
  const label = "Agents on this computer can use sandboxes";
  const desc =
    kind === "cloud"
      ? ["A sandbox is a short-lived Cloud machine an agent runs builds, tests and servers on, so they don’t crowd this computer.", room].filter(Boolean).join(" ")
      : billedText(providers, connectionFor(providers, "sandboxes")?.provider);
  if (settings.status === "error" && settings.data === undefined) return null;
  return (
    <div className="cp-sbx-setting">
      <div className="cp-sbx-setting-text">
        <div className="cp-sbx-setting-title" id={`cp-sbx-switch-${deviceId}`}>
          {label}
        </div>
        <div className="cp-sbx-setting-desc">{desc}</div>
      </div>
      <button type="button" role="switch" className="cp-switch" aria-checked={on === true} aria-labelledby={`cp-sbx-switch-${deviceId}`} aria-busy={saving || settings.status === "loading" || undefined} disabled={on === undefined || saving} onClick={toggle}>
        <span className="cp-switch-knob" />
      </button>
    </div>
  );
}
