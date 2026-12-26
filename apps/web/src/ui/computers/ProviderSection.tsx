// The cloud provider: whose account Cloud runs in (docs/design/cloud-providers.md §1). The
// connected accounts with what is in them, a provider's row and its Connect, where new Cloud
// computers and sandboxes go when several could have them, and "Your own server" last.
// Rules and words in provider-rules.ts. Everything here goes straight to the edge, so it
// works with no computer online. An edge from before providers: nothing shows.

import { useEffect, useRef, useState, type FormEvent } from "react";
import { useBackend } from "../../app/hooks";
import type { Backend, ProviderSignIn } from "../../lib/backend/backend";
import { BackendError } from "../../lib/backend/backend";
import type { CloudConnection, CloudProvider, CloudProviders, CloudUse } from "../../lib/model/types";
import { useStore } from "../../lib/store";
import { Button, Dialog, Icon, MenuButton, SegmentedControl, Spinner, TextField, toast, toastError } from "../primitives";
import { reserveTab } from "./new-tab";
import { connectionFor, connectionNote, connectionTo, connectionsFor, failureText, followSignIn, leftText, machinesText, makesText, ofName, providerName, usesText } from "./provider-rules";

const INSTALL_COMMAND = "curl -fsSL https://halterio.com/install.sh | sh";
const SIGN_IN_COMMAND = "systemctl --user stop halterio && halterio login && systemctl --user restart halterio";

type Open = { kind: "connect"; provider: CloudProvider } | { kind: "disconnect"; connection: CloudConnection; name: string } | { kind: "server" } | undefined;

/** Connected or disconnected: the lists of what runs there have changed. */
const reread = (backend: Backend) => {
  backend.cloud.refresh().catch(() => undefined);
  backend.sandbox.refresh().catch(() => undefined);
};

export function ProviderSection() {
  const backend = useBackend();
  const state = useStore(backend.cloud.providers);
  const [open, setOpen] = useState<Open>(undefined);
  const data = state.data;
  if (data && !data.available) return null;

  let body;
  if (!data && state.status === "error") {
    body = (
      <div className="card">
        <div className="card-row" role="alert">
          <div className="card-row-text">
            <div className="card-row-title">{state.error?.message ?? "Couldn’t load your cloud providers. Try again."}</div>
          </div>
          <Button size="sm" variant="subtle" onClick={() => reread(backend)}>
            Try again
          </Button>
        </div>
      </div>
    );
  } else if (!data) {
    body = (
      <div className="card">
        <div className="card-row cp-loading" role="status">
          <Spinner label="Loading cloud providers" />
          <span>Loading cloud providers…</span>
        </div>
      </div>
    );
  } else {
    const connect = (provider: CloudProvider) => setOpen({ kind: "connect", provider });
    const others = data.providers.filter((p) => connectionTo(data, p.id) === undefined);
    const none = data.connections.length === 0;
    body = (
      <>
        {none ? <p className="cp-intro">Cloud runs your sessions and your agents’ builds on machines in your own account at a cloud provider, so they keep going when your computers are off.</p> : null}
        <ul className="card cp-list">
          {data.connections.map((c) => (
            <ConnectionRow key={c.id} connection={c} providers={data} onReconnect={connect} onDisconnect={(name) => setOpen({ kind: "disconnect", connection: c, name })} />
          ))}
          <DefaultRow use="computers" label="New Cloud computers" providers={data} />
          <DefaultRow use="sandboxes" label="New sandboxes" providers={data} />
          {none ? others.map((p) => <ProviderRow key={p.id} provider={p} onConnect={() => connect(p)} />) : null}
          {!none && others.length > 0 ? (
            <li className="card-row cp-row">
              <span className="cp-tile cp-tile-quiet" aria-hidden="true">
                <Icon name="plus" size={16} />
              </span>
              <div className="card-row-text">
                <div className="card-row-title">Another cloud provider</div>
                <div className="card-row-desc">Several can be connected at once. A machine stays with the one that made it.</div>
              </div>
              <MenuButton
                items={others.map((p) => ({ label: p.name, description: usesText(p), onSelect: () => connect(p) }))}
                placement="bottom-end"
                width={240}
                ariaLabel="Connect another cloud provider"
                trigger={(props) => (
                  <Button {...props} size="sm" variant="ghost" aria-label="Connect another cloud provider">
                    Connect…
                  </Button>
                )}
              />
            </li>
          ) : null}
          <li className="card-row cp-row">
            <span className="cp-tile" aria-hidden="true">
              <Icon name="terminal" size={16} />
            </span>
            <div className="card-row-text">
              <div className="card-row-title">Your own server</div>
              <div className="card-row-desc">Any Linux machine works as a computer: install Halterio on it and sign in.</div>
            </div>
            <Button size="sm" variant="ghost" onClick={() => setOpen({ kind: "server" })}>
              Set up…
            </Button>
          </li>
        </ul>
      </>
    );
  }

  const close = () => setOpen(undefined);
  return (
    <section className="page-section" aria-labelledby="cp-provider">
      <h2 className="page-section-title" id="cp-provider">
        Cloud provider
      </h2>
      {body}
      {open?.kind === "connect" ? <ConnectDialog key={open.provider.id} provider={open.provider} onClose={close} /> : null}
      {open?.kind === "disconnect" ? <DisconnectDialog connection={open.connection} name={open.name} onClose={close} /> : null}
      <ServerDialog open={open?.kind === "server"} onClose={close} />
    </section>
  );
}

function ProviderRow({ provider: p, onConnect }: { provider: CloudProvider; onConnect: () => void }) {
  return (
    <li className="card-row cp-row">
      <span className="cp-tile" aria-hidden="true">
        <Icon name="cloud" size={16} />
      </span>
      <div className="card-row-text">
        <div className="card-row-title">{p.name}</div>
        <div className="card-row-desc">{[p.about, p.costNote].filter(Boolean).join(" ")}</div>
        <div className="cp-uses">{p.uses.length === 1 ? `${usesText(p)} only` : usesText(p)}</div>
      </div>
      <Button size="sm" variant="subtle" onClick={onConnect} aria-label={`Connect ${p.name}`}>
        Connect
      </Button>
    </li>
  );
}

function ConnectionRow({ connection: c, providers, onReconnect, onDisconnect }: { connection: CloudConnection; providers: CloudProviders; onReconnect: (provider: CloudProvider) => void; onDisconnect: (name: string) => void }) {
  const provider = providers.providers.find((p) => p.id === c.provider);
  const name = providerName(providers, c.provider);
  const note = connectionNote(c, name);
  const reconnect = c.status === "needsReconnect";
  return (
    <li className="card-row cp-row cp-cloud-row">
      <span className="cp-tile" aria-hidden="true">
        <Icon name="cloud" size={16} />
      </span>
      <div className="card-row-text">
        <div className="card-row-title cp-title">
          <span className="truncate">{name}</span>
          <span className="cp-state" data-tone={reconnect ? "danger" : note ? "warning" : "success"} role="status">
            <span className="cp-state-dot" aria-hidden="true" />
            {reconnect ? "Reconnect" : note ? "Can’t start machines" : "Connected"}
          </span>
        </div>
        <div className="card-row-desc cp-wrap">{[c.account, machinesText(c) ?? "Nothing in it yet"].filter(Boolean).join(" · ")}</div>
        {note ? (
          <div className="cp-warning" role="alert">
            {note.text}
          </div>
        ) : null}
        {provider?.billingUrl || provider?.agentsUrl ? (
          <div className="cp-screen-links">
            {provider.billingUrl ? (
              <a className="cp-link" href={provider.billingUrl} target="_blank" rel="noopener noreferrer">
                {ofName(name)} billing page
              </a>
            ) : null}
            {provider.agentsUrl ? (
              <a className="cp-link" href={provider.agentsUrl} target="_blank" rel="noopener noreferrer">
                {ofName(name)} agents page
              </a>
            ) : null}
          </div>
        ) : null}
      </div>
      <div className="cp-actions">
        {reconnect && provider ? (
          <Button size="sm" variant="subtle" onClick={() => onReconnect(provider)} aria-label={`Reconnect ${name}`}>
            Reconnect
          </Button>
        ) : null}
        <Button size="sm" variant="ghost" className="cp-quiet-danger" onClick={() => onDisconnect(name)} aria-label={`Disconnect ${name}`}>
          Disconnect
        </Button>
      </div>
    </li>
  );
}

/** Where new ones go. Shown only when there is a choice. */
function DefaultRow({ use, label, providers }: { use: CloudUse; label: string; providers: CloudProviders }) {
  const backend = useBackend();
  const [saving, setSaving] = useState<string | undefined>(undefined);
  const able = connectionsFor(providers, use);
  if (able.length < 2) return null;
  const current = saving ?? connectionFor(providers, use)?.id ?? "";
  const choose = (id: string) => {
    if (id === current) return;
    setSaving(id);
    backend.cloud
      .setDefaultProvider(use, id)
      .catch(toastError)
      .finally(() => setSaving(undefined));
  };
  return (
    <li className="card-row cp-default">
      <span className="card-row-title">{label}</span>
      <SegmentedControl label={`Where ${label.toLowerCase().replace("cloud", "Cloud")} go`} options={able.map((c) => ({ value: c.id, label: providerName(providers, c.provider) }))} value={current} onChange={choose} />
    </li>
  );
}

// ───────────────────────────── connecting ─────────────────────────────

type SignIn = { step: "opening" } | { step: "waiting"; flow: ProviderSignIn; blocked: boolean };

function ConnectDialog({ provider: p, onClose }: { provider: CloudProvider; onClose: () => void }) {
  const backend = useBackend();
  // The key lives in the field only, and leaves it as soon as it has been sent or refused.
  const field = useRef<HTMLInputElement>(null);
  const [typed, setTyped] = useState(false);
  const [saving, setSaving] = useState(false);
  const [signIn, setSignIn] = useState<SignIn | undefined>(undefined);
  const [error, setError] = useState<string | undefined>(undefined);
  /** The sign-in being followed: closing the dialog or cancelling ends it. */
  const following = useRef(0);
  useEffect(() => () => void following.current++, []);

  const done = () => {
    toast(`${p.name} is connected`);
    reread(backend);
    onClose();
  };

  const submitKey = (e: FormEvent) => {
    e.preventDefault();
    const input = field.current;
    const key = input?.value.trim() ?? "";
    if (!input || key === "" || saving) return;
    const mine = following.current;
    setSaving(true);
    setError(undefined);
    backend.cloud.connectProvider(p.id, key).then(
      () => {
        input.value = "";
        if (mine === following.current) done();
      },
      (cause: unknown) => {
        if (mine !== following.current) return;
        setSaving(false);
        // A key that never arrived may be sent again; one that was refused is cleared.
        if (!(cause instanceof BackendError && cause.retryable)) {
          input.value = "";
          setTyped(false);
        }
        setError(failureText(cause, `Couldn’t connect ${p.name}. Try again.`));
        input.focus();
      },
    );
  };

  const startSignIn = () => {
    const mine = ++following.current;
    const current = () => mine === following.current;
    const tab = reserveTab();
    setError(undefined);
    setSignIn({ step: "opening" });
    void (async () => {
      try {
        const flow = await backend.cloud.signInToProvider(p.id);
        if (!current()) return tab.close();
        setSignIn({ step: "waiting", flow, blocked: !tab.go(flow.url) });
        const end = await followSignIn(flow, {
          ask: (id) => backend.cloud.providerSignInState(id),
          wait: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
          now: () => Date.now(),
          aborted: () => !current(),
        });
        if (!end) return;
        if (end.connected) return done();
        setError(end.error);
        setSignIn(undefined);
      } catch (cause) {
        tab.close();
        if (!current()) return;
        setError(failureText(cause, `Couldn’t open ${ofName(p.name)} sign-in page. Try again.`));
        setSignIn(undefined);
      }
    })();
  };
  const cancelSignIn = () => {
    following.current++;
    setSignIn(undefined);
  };

  const browser = p.connect.includes("browser");
  const byKey = p.connect.includes("key");
  const problem = error ? (
    <p className="cp-form-error" role="alert">
      {error}
    </p>
  ) : null;

  if (signIn) {
    return (
      <Dialog
        open
        onClose={onClose}
        width={420}
        title={`Connect ${p.name}`}
        actions={<Button onClick={cancelSignIn}>Cancel</Button>}
      >
        <div className="cp-waiting" role="status">
          <Spinner size={14} label="" />
          <span>{signIn.step === "opening" ? `Opening ${p.name}…` : signIn.blocked ? `Your browser blocked the new tab. Open ${ofName(p.name)} page to sign in.` : `Finish signing in on ${ofName(p.name)} page, then come back here.`}</span>
        </div>
        {signIn.step === "waiting" ? (
          <a className="cp-link" href={signIn.flow.url} target="_blank" rel="noopener noreferrer">
            {signIn.blocked ? `Open ${ofName(p.name)} page` : `Open ${ofName(p.name)} page again`}
          </a>
        ) : null}
      </Dialog>
    );
  }

  return (
    <Dialog open onClose={onClose} width={420} title={`Connect ${p.name}`}>
      <p>{makesText(p.name)}</p>
      {p.costNote ? <p className="cp-connect-cost">{p.costNote}</p> : null}
      {browser ? (
        <Button variant="primary" className="cp-connect-signin" disabled={saving} onClick={startSignIn} data-autofocus>
          Sign in to {p.name}
        </Button>
      ) : null}
      {browser && byKey ? <div className="cp-or">or use an API key</div> : null}
      <form className="cp-form" onSubmit={submitKey}>
        {byKey ? (
          <>
            <TextField
              ref={field}
              label={browser ? undefined : "API key"}
              aria-label="API key"
              type="password"
              autoComplete="new-password"
              data-1p-ignore=""
              data-lpignore="true"
              placeholder={p.keyPlaceholder ?? "API key"}
              disabled={saving}
              onChange={(e) => setTyped(e.target.value.trim() !== "")}
            />
            <p className="cp-key-hint">
              {p.keyUrl ? (
                <a className="cp-link" href={p.keyUrl} target="_blank" rel="noopener noreferrer">
                  Make a key at {p.name}
                </a>
              ) : null}
              {p.keyHint ? <span>{p.keyHint}</span> : null}
            </p>
          </>
        ) : null}
        {problem}
        <div className="cp-form-actions">
          <Button onClick={onClose}>Cancel</Button>
          {byKey ? (
            <Button type="submit" variant={browser ? "subtle" : "primary"} disabled={!typed || saving}>
              {saving ? "Connecting…" : "Connect"}
            </Button>
          ) : null}
        </div>
      </form>
    </Dialog>
  );
}

// ───────────────────────────── disconnecting ─────────────────────────────

function DisconnectDialog({ connection: c, name, onClose }: { connection: CloudConnection; name: string; onClose: () => void }) {
  const backend = useBackend();
  // What Halterio still has there: from the row, then from the edge's own word.
  const [left, setLeft] = useState<{ computers?: number; sandboxes?: number } | undefined>(c.computers + c.sandboxes > 0 ? c : undefined);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);
  const disconnect = () => {
    setBusy(true);
    setError(undefined);
    backend.cloud.disconnectProvider(c.provider, left ? { forget: true } : {}).then(
      () => {
        toast(`${name} is disconnected`);
        reread(backend);
        onClose();
      },
      (cause: unknown) => {
        setBusy(false);
        if (cause instanceof BackendError && cause.refusal?.code === "machines_left") setLeft(cause.refusal);
        else setError(failureText(cause, `Couldn’t disconnect ${name}. Try again.`));
      },
    );
  };
  return (
    <Dialog
      open
      onClose={onClose}
      width={420}
      title={`Disconnect ${name}?`}
      actions={
        <>
          <Button onClick={onClose} data-autofocus>
            Cancel
          </Button>
          <Button variant="danger" disabled={busy} onClick={disconnect}>
            {busy ? "Disconnecting…" : left ? "Disconnect and leave them" : "Disconnect"}
          </Button>
        </>
      }
    >
      <p>{left ? leftText(name, left) : `Halterio stops using your ${name} account and deletes its ${c.kind === "key" ? "API key" : "sign-in"}. You can connect it again.`}</p>
      {error ? (
        <p className="cp-form-error" role="alert">
          {error}
        </p>
      ) : null}
    </Dialog>
  );
}

// ───────────────────────────── your own server ─────────────────────────────

function Command({ text, label }: { text: string; label: string }) {
  const copy = () => {
    navigator.clipboard.writeText(text).then(
      () => toast("Command copied"),
      () => toast("Couldn’t copy the command. Your browser blocked the clipboard.", { tone: "danger" }),
    );
  };
  return (
    <div className="cp-command">
      <code>{text}</code>
      <Button size="sm" variant="ghost" icon="copy" onClick={copy} aria-label={label}>
        Copy
      </Button>
    </div>
  );
}

function ServerDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  return (
    <Dialog
      open={open}
      onClose={onClose}
      width={460}
      title="Use your own server"
      actions={
        <Button onClick={onClose} data-autofocus>
          Done
        </Button>
      }
    >
      <ol className="cp-steps">
        <li>
          Install Halterio on any Linux machine:
          <Command text={INSTALL_COMMAND} label="Copy the install command" />
        </li>
        <li>
          Sign in there with this Halterio account:
          <Command text={SIGN_IN_COMMAND} label="Copy the sign-in command" />
        </li>
      </ol>
      <p>It then shows under Your computers. To use it without signing in, pair it from the Halterio desktop app.</p>
    </Dialog>
  );
}
