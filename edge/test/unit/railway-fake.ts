/**
 * An in-memory Railway: the GraphQL calls the adapter makes, the endpoint
 * that hands out command sessions, and the command gateway, answering as
 * docs.railway.com and the public schema say. "Not Authorized" comes as it
 * does live: HTTP 200, for a dead token and for a thing it can't see alike.
 */
import type { ProviderFetch } from "../../src/cloud/providers/http";

interface FakeWorkspace {
  readonly id: string;
  readonly name: string;
  plan: string;
}

interface FakeToken {
  /** None: a workspace token, which has no `me`. */
  readonly email?: string;
  readonly workspaces: FakeWorkspace[];
}

interface FakeProject {
  readonly id: string;
  readonly workspaceId: string;
  readonly name: string;
  readonly description: string;
  readonly createdAt: string;
  readonly environmentId: string;
}

export interface FakeRailwaySandbox {
  readonly id: string;
  readonly environmentId: string;
  readonly input: Record<string, unknown>;
  status: string;
  failureReason: string | null;
  /** Told to go quiet: asleep at the read after next. */
  quiet: boolean;
  published: boolean;
}

export interface FakeCommand {
  readonly sandboxId: string;
  readonly name: string;
  readonly body: Record<string, unknown>;
  readonly exitCode: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly timedOut?: boolean;
  /** Waits that end with the command still running. */
  waits: number;
}

export interface FakeCall {
  /** The GraphQL field, `shell`, or the gateway's method and path. */
  readonly what: string;
  readonly url: string;
  readonly headers: Headers;
  readonly body: Record<string, unknown>;
}

export const GATEWAY = "https://ssh.railway.com:2226";

export const railwayJson = (status: number, body: unknown, headers: Record<string, string> = {}): Response =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json", ...headers } });

export const railwayFailure = (message: string, code = "INTERNAL_SERVER_ERROR"): Response =>
  railwayJson(200, { errors: [{ message, extensions: { code }, traceId: "1" }], data: null });

const FIELDS = ["projectCreate", "sandboxCreate", "sandboxDestroy", "sandboxes", "sandbox", "projects", "apiToken", "me", "workspace"];

export class FakeRailway {
  readonly tokens = new Map<string, FakeToken>();
  readonly projects: FakeProject[] = [];
  readonly sandboxes = new Map<string, FakeRailwaySandbox>();
  readonly commands: FakeCommand[] = [];
  readonly calls: FakeCall[] = [];
  /** Answers before the service does; a thrown error is a lost connection. */
  intercept: (call: FakeCall) => Response | undefined = () => undefined;
  /** What a command does. */
  answer: (command: string) => Partial<Pick<FakeCommand, "exitCode" | "stdout" | "stderr" | "timedOut" | "waits">> = () => ({});
  private serial = 0;
  private readonly shells = new Map<string, string>();

  readonly fetch: ProviderFetch = async (input, init) => {
    const url = new URL(input);
    const headers = new Headers(init?.headers);
    const body = init?.body ? (JSON.parse(init.body as string) as Record<string, unknown>) : {};
    const bearer = headers.get("authorization")?.replace("Bearer ", "") ?? "";
    const what =
      url.pathname === "/graphql/v2"
        ? FIELDS.find((f) => new RegExp(`\\{\\s*${f}\\b`).test(body.query as string))!
        : url.pathname === "/api/v1/shell-sessions"
          ? "shell"
          : `${init?.method} ${url.pathname.replace(/halterio-(awake|run)-[0-9a-f-]+/, "$1")}`;
    const call = { what, url: input, headers, body };
    this.calls.push(call);
    const early = this.intercept(call);
    if (early) return early;
    if (url.origin === GATEWAY) return this.gateway(url, init?.method ?? "GET", bearer, body);
    const token = this.tokens.get(bearer);
    if (what === "shell") return this.shell(token, body);
    return this.graphql(what, token, (body.variables ?? {}) as Record<string, never>);
  };

  account(token: string, email: string | undefined, ...workspaces: FakeWorkspace[]): this {
    this.tokens.set(token, { ...(email ? { email } : {}), workspaces });
    return this;
  }

  project(workspaceId: string, name: string, description = "", createdAt = new Date(1_766_000_000_000 + ++this.serial * 1000).toISOString()): FakeProject {
    const n = ++this.serial;
    const project = { id: `proj-${n}`, workspaceId, name, description, createdAt, environmentId: `env-${n}` };
    this.projects.push(project);
    return project;
  }

  private sees(token: FakeToken | undefined, environmentId: unknown): boolean {
    const project = this.projects.find((p) => p.environmentId === environmentId);
    return project !== undefined && (token?.workspaces.some((w) => w.id === project.workspaceId) ?? false);
  }

  private graphql(field: string, token: FakeToken | undefined, v: Record<string, never>): Response {
    const denied = () => railwayFailure("Not Authorized");
    const data = (value: unknown) => railwayJson(200, { data: { [field]: value } });
    const page = (nodes: unknown[]) => data({ edges: nodes.map((node) => ({ node })), pageInfo: { hasNextPage: false, endCursor: null } });
    if (!token) return denied();
    const inWorkspace = (id: unknown) => token.workspaces.find((w) => w.id === id);
    switch (field) {
      case "me":
        return token.email ? data({ email: token.email, workspaces: token.workspaces }) : denied();
      case "apiToken":
        return data({ workspaces: token.workspaces.map(({ id, name }) => ({ id, name })) });
      case "workspace":
        return inWorkspace(v.workspaceId ?? v.id) ? data({ plan: inWorkspace(v.workspaceId ?? v.id)!.plan }) : denied();
      case "projects":
        if (!inWorkspace(v.workspaceId)) return denied();
        return page(
          this.projects
            .filter((p) => p.workspaceId === v.workspaceId)
            .map((p) => ({ ...p, deletedAt: null, primaryEnvironmentId: p.environmentId, environments: { edges: [{ node: { id: p.environmentId } }] } }))
        );
      case "projectCreate": {
        const input = v.input as { workspaceId: string; name: string; description: string };
        const workspace = inWorkspace(input.workspaceId);
        if (!workspace) return denied();
        if (workspace.plan === "FREE" && this.projects.some((p) => p.workspaceId === workspace.id)) {
          return railwayFailure("Free plan resource provision limit exceeded. Please upgrade to provision more resources!");
        }
        return data({ id: this.project(workspace.id, input.name, input.description).id });
      }
      case "sandboxCreate": {
        const input = v.input as Record<string, unknown>;
        if (!this.sees(token, input.environmentId)) return denied();
        if ([...this.sandboxes.values()].some((s) => s.environmentId === input.environmentId && s.input.name === input.name && s.status !== "DESTROYED")) {
          return railwayFailure(`A sandbox named "${String(input.name)}" already exists in this environment`);
        }
        const id = `sbx-${++this.serial}`;
        const made = { id, environmentId: input.environmentId as string, input, status: "CREATING", failureReason: null, quiet: false, published: false };
        this.sandboxes.set(id, made);
        return data(this.view(made));
      }
      case "sandboxes":
        if (!this.sees(token, v.environmentId)) return denied();
        return page([...this.sandboxes.values()].filter((s) => s.environmentId === v.environmentId && s.status !== "DESTROYED").map((s) => this.view(s)));
      case "sandbox": {
        if (!this.sees(token, v.environmentId)) return denied();
        const s = this.sandboxes.get(v.id);
        if (!s || s.environmentId !== v.environmentId) return data(null);
        const seen = this.view(s);
        // Time passes between two reads.
        if (s.status === "CREATING") {
          s.status = "RUNNING";
          s.published = true;
        } else if (s.status === "RUNNING" && s.quiet) s.status = "SLEEPING";
        return data(seen);
      }
      case "sandboxDestroy": {
        if (!this.sees(token, v.environmentId)) return denied();
        const s = this.sandboxes.get(v.id);
        if (s) s.status = "DESTROYED";
        return data(s ? this.view(s) : null);
      }
    }
    return railwayFailure(`Cannot query field "${field}" on type "Query".`, "GRAPHQL_VALIDATION_FAILED");
  }

  private view(s: FakeRailwaySandbox) {
    const ports = s.input.publicDomains as { port: number }[];
    return {
      id: s.id,
      name: s.input.name,
      status: s.status,
      failureReason: s.failureReason,
      createdAt: "2026-12-22T10:00:00.000Z",
      domains: s.published ? ports.map(({ port }) => ({ prefix: `p${port}`, port, domain: `p${port}-${s.id}.up.railway.app` })) : []
    };
  }

  private shell(token: FakeToken | undefined, body: Record<string, unknown>): Response {
    if (!token) return railwayJson(401, { error: "Authentication required" });
    if (!this.sees(token, body.environmentId)) return railwayJson(403, { error: "Not authorized" });
    const s = this.sandboxes.get(body.instanceId as string);
    if (!s || s.status === "DESTROYED") return railwayJson(404, { error: "Sandbox not found" });
    const session = `session-${++this.serial}`;
    this.shells.set(session, s.id);
    return railwayJson(200, { token: session, baseUrl: GATEWAY, expiresInSec: 300 });
  }

  private gateway(url: URL, method: string, bearer: string, body: Record<string, unknown>): Response {
    const s = this.sandboxes.get(this.shells.get(bearer) ?? "");
    if (!s) return railwayJson(401, { error: "unauthorized", message: "invalid session token" });
    if (s.status === "SLEEPING") {
      s.status = "RUNNING";
      s.quiet = false;
    }
    const running = (name: string) => railwayJson(202, { sessionName: name, running: true });
    if (method === "POST") {
      const name = body.sessionName as string;
      let command = this.commands.find((c) => c.sandboxId === s.id && c.name === name);
      if (!command) {
        const text = body.command as string;
        if (text.includes("echo stop >\"$till\"\nexec env")) s.quiet = true;
        command = { sandboxId: s.id, name, body, exitCode: 0, stdout: "", stderr: "", waits: 0, ...this.answer(text) };
        this.commands.push(command);
      }
      if (!body.wait || command.waits > 0) return running(name);
      const { exitCode, stdout, stderr, timedOut = false } = command;
      return railwayJson(200, { sessionName: name, exitCode, stdout, stderr, truncated: false, timedOut });
    }
    const [, , , name, logs] = url.pathname.split("/");
    const command = this.commands.find((c) => c.sandboxId === s.id && c.name === name);
    if (!command) return railwayJson(404, { error: "not_found", message: `no session ${name}` });
    if (logs) {
      const records = [
        { type: "stdout", seq: 1, data: command.stdout },
        { type: "stderr", seq: 2, data: command.stderr },
        { type: "exit", exitCode: command.exitCode, exitedAt: "2026-12-22T10:00:00Z" }
      ];
      return new Response(records.map((r) => `${JSON.stringify(r)}\n`).join(""), { headers: { "content-type": "application/x-ndjson" } });
    }
    if (--command.waits > 0) return railwayJson(200, { sessionName: name, running: true });
    return railwayJson(200, { sessionName: name, running: false, exitCode: command.exitCode, timedOut: command.timedOut ?? false });
  }
}
