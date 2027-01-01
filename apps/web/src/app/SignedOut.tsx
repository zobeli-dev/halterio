// What shows instead of the shell while there is no signed-in session: loading, the
// sign-in gate, or the workspace picker.

import type { AuthState } from "../lib/backend/backend";
import { useState, type FormEvent } from "react";
import { Button, Spinner, TextField, toastError, ToastHost } from "../ui/primitives";
import { useBackend } from "./backend-context";
import { gateActions, type GateAction } from "./gate";
import { leaveDemo } from "./router";
import "./shell.css";

export function SignedOut({ auth }: { auth: Exclude<AuthState, { status: "signedIn" }> }) {
  const backend = useBackend();
  // The demo has no account. Its "Sign in" must not sign back in to the demo: it leaves
  // for the real app, which signs the person in (or shows their sessions).
  const demo = backend.kind === "demo";

  if (auth.status === "loading") return <GateLoading />;

  if (auth.status === "needsWorkspace") return <WorkspaceGate auth={auth} />;

  return (
    <main className="gate">
      <GateMark />
      <h1 className="gate-title">Sign in to Halterio</h1>
      <p className="gate-text">
        {auth.message ??
          (demo
            ? "You’ve left the demo. Sign in to see your own sessions and run agents on your computers and Cloud computers."
            : auth.signInAvailable
            ? "See every session and run agents on your computers and Cloud computers."
            : "Sign-in isn’t set up on this server yet. The demo shows the app with sample sessions.")}
      </p>
      <div className="gate-actions">
        {gateActions(demo, auth.signInAvailable).map((action, at) => (
          <GateButton key={action} action={action} primary={at === 0} />
        ))}
      </div>
      {/* The way back to the site: someone who lands here cold can find out what Halterio
          is, and someone with no computer set up yet can get the desktop app. */}
      <p className="gate-site">
        <a href="https://halterio.com/">What is Halterio?</a>
        <a href="https://halterio.com/download">Get the desktop app</a>
      </p>
    </main>
  );
}

// Keep the same mark and footprint as index.html's first paint.
function GateMark() {
  return <span className="gate-logo" aria-hidden="true" />;
}

/** The page while the session is checked, and while the signed-in shell's code loads. */
export function GateLoading() {
  return (
    <main className="gate">
      <Spinner size={18} label="Loading Halterio" />
    </main>
  );
}

/** The server's limit for a workspace name (apps/web/server, `POST /api/workspace`). */
const WORKSPACE_NAME_MAX = 80;

/**
 * Signed in, no workspace chosen: pick one, or create one. A new account has none, so
 * creating is the only way on (the desktop's "Create your workspace" gate, shell.rs).
 */
function WorkspaceGate({ auth }: { auth: Extract<AuthState, { status: "needsWorkspace" }> }) {
  const backend = useBackend();
  const [name, setName] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const none = auth.orgs.length === 0;
  const trimmed = name.trim();

  const run = (key: string, work: () => Promise<void>) => {
    if (busy !== null) return;
    setBusy(key);
    work()
      .catch(toastError)
      .finally(() => setBusy(null));
  };
  const create = (e: FormEvent) => {
    e.preventDefault();
    if (trimmed.length === 0) return;
    run("create", () => backend.createWorkspace(trimmed));
  };

  return (
    <main className="gate">
      <GateMark />
      <h1 className="gate-title">{none ? "Create your workspace" : "Choose a workspace"}</h1>
      <p className="gate-text">
        {none ? "Halterio is organized around workspaces. Create one for yourself or your team. " : null}
        Signed in as {auth.user.email}
      </p>
      {none ? null : (
        <div className="gate-orgs">
          {auth.orgs.map((org) => (
            <button key={org.id} type="button" className="gate-org" disabled={busy !== null} onClick={() => run(org.id, () => backend.selectWorkspace(org.id))}>
              {org.name}
            </button>
          ))}
        </div>
      )}
      <form className="gate-create" onSubmit={create}>
        <label className="gate-create-label" htmlFor="workspace-name">{none ? "Workspace name" : "Or create a new workspace"}</label>
        <TextField
          id="workspace-name"
          name="workspace"
          placeholder={none ? "e.g. Studio" : "Workspace name"}
          value={name}
          maxLength={WORKSPACE_NAME_MAX}
          autoFocus={none && !window.matchMedia("(pointer: coarse)").matches}
          disabled={busy !== null}
          onChange={(e) => setName(e.target.value)}
        />
        <Button type="submit" variant={none ? "primary" : "subtle"} disabled={trimmed.length === 0 || busy !== null}>
          {busy === "create" ? "Creating…" : "Create"}
        </Button>
      </form>
      <div className="gate-actions">
        <Button variant="ghost" onClick={() => backend.signOut().catch(toastError)}>
          Use a different account
        </Button>
      </div>
      <ToastHost />
    </main>
  );
}

function GateButton({ action, primary }: { action: GateAction; primary: boolean }) {
  const backend = useBackend();
  const variant = primary ? "primary" : "ghost";
  switch (action) {
    case "signIn":
      return (
        <Button variant={variant} onClick={() => backend.signIn()}>
          Sign in
        </Button>
      );
    case "signInFromDemo":
      return (
        <Button variant={variant} onClick={leaveDemo}>
          Sign in
        </Button>
      );
    case "backToDemo":
      return (
        <Button variant={variant} onClick={() => backend.signIn()}>
          Back to the demo
        </Button>
      );
    case "openDemo":
      return (
        <a className={`btn btn-md btn-${variant}`} href="/?demo=1">
          Open the demo
        </a>
      );
  }
}
