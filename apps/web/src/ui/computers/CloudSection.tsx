// Cloud computers on the Computers page: each with its state, the actions that state
// allows, and the row that adds one. Rules in cloud-rules.ts; wording from
// crates/ui/src/settings/cloud.rs. With none of the person's computers online the list
// and its actions go through the edge (lib/backend/live/cloud-edge.ts); Connect
// then says none of them is online.

import { Fragment, useState } from "react";
import { useBackend, useWorkspace } from "../../app/hooks";
import type { CloudComputer, CloudComputers, CloudProviders } from "../../lib/model/types";
import type { AgentUseNow } from "../../lib/model/cloud-use";
import { useStore } from "../../lib/store";
import { Button, Dialog, Icon, SegmentedControl, Spinner, toastError } from "../primitives";
import { openSurface } from "../surfaces/open";
import { AgentsBlock, sandboxesOffered } from "./Agents";
import type { CloudPicture } from "./sandbox-rules";
import type { AccountSandboxes } from "../../lib/backend/apis/sandbox";
import {
  ACTION_LABEL,
  addState,
  computerActions,
  computerBusy,
  computerError,
  computerFacts,
  computerStateLabel,
  computerStateTone,
  PENDING_LABEL,
  sizeLabel,
  stoppedDiskNotice,
  type ComputerAction,
} from "./cloud-rules";
import { connectionFor, connectionTo, connectionsFor, providerName } from "./provider-rules";

export function CloudSection({ homeName, picture }: { homeName: string | undefined; picture: CloudPicture & { list: AccountSandboxes | undefined } }) {
  const backend = useBackend();
  const cloud = backend.cloud;
  const list = useStore(cloud.computers);
  const providers = useStore(cloud.providers, (p) => p.data);
  const use = useStore(cloud.use);
  const [refreshing, setRefreshing] = useState(false);
  const data = list.data;
  const devices = useWorkspace((ws) => ws.deviceById);
  const offered = sandboxesOffered(picture.list);

  const refresh = () => {
    setRefreshing(true);
    cloud
      .refresh()
      .catch(toastError)
      .finally(() => setRefreshing(false));
  };

  let body;
  if (!data && list.status === "error") {
    body = (
      <div className="card">
        <div className="card-row" role="alert">
          <div className="card-row-text">
            <div className="card-row-title">{list.error?.message ?? "Couldn’t load Cloud. Try again."}</div>
          </div>
          <Button size="sm" variant="subtle" disabled={refreshing} onClick={refresh}>
            Try again
          </Button>
        </div>
      </div>
    );
  } else if (!data) {
    body = (
      <div className="card">
        <div className="card-row cp-loading" role="status">
          <Spinner label="Loading Cloud computers" />
          <span>Loading Cloud computers…</span>
        </div>
      </div>
    );
  } else if (!data.available) {
    // Nothing connected: the Cloud provider card above says what Cloud is and connects one.
    if (providers?.available) return null;
    body = (
      <div className="card">
        <div className="card-row">
          <div className="card-row-text">
            <div className="card-row-title">Cloud isn’t available for this account yet.</div>
          </div>
        </div>
      </div>
    );
  } else {
    body = (
      <>
        {list.status === "error" ? (
          <p className="cp-strip" role="alert">
            <span>{list.error?.message ?? "Couldn’t load Cloud. Try again."}</span>
            <button type="button" className="cp-link" onClick={refresh}>
              Try again
            </button>
          </p>
        ) : null}
        {use?.warning ? (
          <p className="cp-strip" data-tone="warning" role="status">
            <span>{use.warning}</span>
            <button type="button" className="cp-link" onClick={() => document.getElementById("cp-use")?.scrollIntoView({ block: "center" })}>
              How agents use Cloud
            </button>
          </p>
        ) : null}
        <ul className="card cp-list">
          {data.computers.map((c) => (
            <Fragment key={c.id}>
              <ComputerRow computer={c} list={data} homeName={homeName} providers={providers} />
              {c.deviceId !== undefined && c.state !== "provisioning" && c.state !== "deleting" ? (
                <AgentsBlock device={devices.get(c.deviceId)} deviceId={c.deviceId} rows={picture.agents.get(c.deviceId) ?? []} kind="cloud" offered={offered} room={picture.room} />
              ) : null}
            </Fragment>
          ))}
          <AddRow list={data} providers={providers} use={use} />
        </ul>
      </>
    );
  }

  return (
    <section className="page-section" aria-labelledby="cp-cloud">
      <div className="cp-section-head">
        <h2 className="page-section-title" id="cp-cloud">
          Cloud computers
        </h2>
        {picture.summary ? (
          <span className="cp-section-note" aria-live="polite">
            {picture.summary}
          </span>
        ) : null}
      </div>
      {body}
    </section>
  );
}

const CALL: Record<ComputerAction, "connectComputer" | "updateComputer" | "stopComputer" | "startComputer" | "removeComputer"> = {
  connect: "connectComputer",
  update: "updateComputer",
  stop: "stopComputer",
  start: "startComputer",
  delete: "removeComputer",
};

function ComputerRow({ computer: c, list, homeName, providers }: { computer: CloudComputer; list: CloudComputers; homeName: string | undefined; providers: CloudProviders | undefined }) {
  const backend = useBackend();
  const paired = useWorkspace((ws) => c.deviceId !== undefined && ws.deviceById.has(c.deviceId));
  const [pending, setPending] = useState<ComputerAction | undefined>(undefined);
  const [confirming, setConfirming] = useState(false);

  const run = (action: ComputerAction) => {
    setPending(action);
    backend.cloud[CALL[action]](c.id)
      .catch(toastError)
      .finally(() => setPending(undefined));
  };

  const busy = computerBusy(c.state) || pending !== undefined;
  // This page's own call is in flight and the list has not caught up: read as the step it asked for.
  const label = pending !== undefined && !computerBusy(c.state) ? PENDING_LABEL[pending] : computerStateLabel(c.state);
  const tone = pending !== undefined && !computerBusy(c.state) ? "warning" : computerStateTone(c.state);
  const { actions, main } = pending !== undefined ? { actions: [], main: undefined } : computerActions(c, { paired, latestVersion: list.latestVersion });
  // Two providers may each have a "default" size: read it at its own.
  const sizes = connectionTo(providers, c.provider)?.machines ?? [];
  const facts = computerFacts(c, { paired, homeName, latestVersion: list.latestVersion, machines: sizes.length > 0 ? sizes : list.machines, ...(c.provider !== undefined ? { provider: providerName(providers, c.provider) } : {}) });
  const error = computerError(c);
  // Stopped long enough that the provider will soon delete its disk. Not while this page's own Start runs.
  const disk = pending === undefined ? stoppedDiskNotice(c, Date.now()) : undefined;
  // A running computer's screen opens in the pane beside the page (Cloud desktop, Cloud
  // browser), when its provider has screens.
  const screenDevice = c.state === "ready" && pending === undefined && c.screen !== false ? c.deviceId : undefined;

  return (
    <li className="card-row cp-row cp-cloud-row" aria-busy={busy}>
      <span className="cp-tile" aria-hidden="true">
        <Icon name="cloud" size={16} />
      </span>
      <div className="card-row-text">
        <div className="card-row-title cp-title">
          <span className="truncate">{c.name}</span>
          <span className="cp-state" data-tone={tone} role="status">
            {busy ? <Spinner size={10} label="In progress" /> : <span className="cp-state-dot" aria-hidden="true" />}
            {label}
          </span>
        </div>
        <div className="card-row-desc">{facts.join(" · ")}</div>
        {screenDevice !== undefined ? (
          <div className="cp-screen-links">
            <button type="button" className="cp-link" aria-label={`Open the desktop of ${c.name}`} onClick={() => openSurface("cloudDesktop", { computer: screenDevice })}>
              Open desktop
            </button>
            <button type="button" className="cp-link" aria-label={`Open the browser of ${c.name}`} onClick={() => openSurface("cloudBrowser", { computer: screenDevice })}>
              Open browser
            </button>
          </div>
        ) : null}
        {error ? (
          <div className="cp-error" role="alert">
            {error}
          </div>
        ) : null}
        {disk ? (
          <div className={disk.warning ? "cp-warning" : "cp-disk-note"} role={disk.warning ? "alert" : undefined}>
            {disk.text}
          </div>
        ) : null}
      </div>
      {actions.length > 0 ? (
        <div className="cp-actions">
          {actions.map((a) =>
            a === "delete" ? (
              <Button key={a} size="sm" variant={main === "delete" ? "subtle" : "ghost"} className="cp-quiet-danger" aria-label={`Delete ${c.name}`} onClick={() => setConfirming(true)}>
                Delete
              </Button>
            ) : (
              <Button key={a} size="sm" variant={a === main ? "subtle" : "ghost"} aria-label={`${ACTION_LABEL[a]} ${c.name}`} onClick={() => run(a)}>
                {ACTION_LABEL[a]}
              </Button>
            ),
          )}
        </div>
      ) : null}
      <Dialog
        open={confirming}
        onClose={() => setConfirming(false)}
        title={`Delete ${c.name}?`}
        actions={
          <>
            <Button onClick={() => setConfirming(false)} data-autofocus>
              Cancel
            </Button>
            <Button
              variant="danger"
              onClick={() => {
                setConfirming(false);
                run("delete");
              }}
            >
              Delete it and its files
            </Button>
          </>
        }
      >
        Everything on it is deleted: checkouts, uncommitted work and the agents’ sign-ins. Its sessions stay in your list but can’t continue. This can’t be undone.
      </Dialog>
    </li>
  );
}

function AddRow({ list, providers, use }: { list: CloudComputers; providers: CloudProviders | undefined; use: AgentUseNow | undefined }) {
  const backend = useBackend();
  const [size, setSize] = useState<string | undefined>(undefined);
  const [at, setAt] = useState<string | undefined>(undefined);
  const [adding, setAdding] = useState(false);
  // Where it goes: the default connection, or another of the ones that can have it.
  const usual = connectionFor(providers, "computers");
  const places = connectionsFor(providers, "computers").filter((c) => c.status === "connected");
  const place = places.find((c) => c.id === at) ?? usual;
  const able = (providers?.providers ?? []).filter((p) => p.uses.includes("computers")).map((p) => p.name);
  // Without a word from the edge about providers (an older one), nothing stands in the way.
  const source = use?.providerSignIns === true ? providers?.providers.find((p) => p.id === place?.provider && p.agentsUrl !== undefined) : undefined;
  const state = addState(list, providers?.supported ? { ...(place ? { connection: place } : {}), able, ...(source ? { signInsFrom: source.name } : {}) } : undefined, use === undefined);
  const chosen = state.sizes.find((s) => s.id === size) ?? state.sizes[0];

  const add = () => {
    setAdding(true);
    backend.cloud
      .addComputer(chosen?.id, place && place.id !== usual?.id ? place.provider : undefined)
      .catch(toastError)
      .finally(() => setAdding(false));
  };

  return (
    <li className="card-row cp-row cp-add">
      <span className="cp-tile cp-tile-quiet" aria-hidden="true">
        <Icon name="plus" size={16} />
      </span>
      <div className="card-row-text">
        <div className="card-row-title">{state.title}</div>
        <div className="card-row-desc">{state.note}</div>
        {state.canAdd && places.length > 1 && place ? (
          <div className="cp-sizes">
            <SegmentedControl label="Cloud provider of the new Cloud computer" options={places.map((c) => ({ value: c.id, label: providerName(providers, c.provider) }))} value={place.id} onChange={setAt} />
          </div>
        ) : null}
        {state.canAdd && state.sizes.length > 1 ? (
          <div className="cp-sizes">
            <SegmentedControl label="Size of the new Cloud computer" options={state.sizes.map((s) => ({ value: s.id, label: sizeLabel(s) }))} value={chosen?.id ?? ""} onChange={setSize} />
            {chosen?.price ? <span className="cp-sizes-note">{place ? `${chosen.price} at ${providerName(providers, place.provider)}` : chosen.price}</span> : null}
          </div>
        ) : null}
        {state.canAdd && use?.warning ? <div className="cp-warning">{use.warning}</div> : null}
      </div>
      {state.canAdd ? (
        <Button size="sm" variant="subtle" disabled={adding} onClick={add}>
          {adding ? "Adding…" : "Add"}
        </Button>
      ) : null}
    </li>
  );
}
