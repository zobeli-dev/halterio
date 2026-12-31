/**
 * The cloud provider that exists only under `AUTH_MODE=dev`: in-memory
 * machines, for `wrangler dev` and the apps' work against no real account.
 * State is per isolate, so it is only coherent where one isolate runs
 * everything (local dev); it never provisions anything.
 *
 * Its credential is `fake`, or `fake_<account>` for another account; each
 * account sees only its own machines, as at a real provider. Two accounts
 * misbehave on purpose: `fake_nobilling` can't start machines until it pays,
 * and `fake_revoked`'s credential is refused.
 *
 * Semantics mirror what a real provider must guarantee: create is
 * idempotent per key (a different request under the same key conflicts), a
 * fresh machine becomes ready on its first `get`, and stop/resume pass
 * through `stopping`/`provisioning`.
 */
import {
  SandboxError,
  type CreatedSandbox,
  type CreateKey,
  type CreateSandbox,
  type ExecResult,
  type ResumeOptions,
  type SandboxCapabilities,
  type SandboxProvider,
  type SandboxScreen,
  type SandboxState,
  type ScreenTheme,
  type ScreenView
} from "../sandbox-provider";
import type { ProviderDefinition } from "./definition";

const PROVIDER = "fake";
const BILLING_URL = "https://fake.invalid/billing";

interface FakeMachine {
  readonly id: string;
  readonly account: string;
  readonly name: string;
  readonly labels: Readonly<Record<string, string>>;
  state: SandboxState;
  machine: string;
  env: Record<string, string>;
  createdAt: number;
  ttlSeconds: number | null;
  execs: string[];
}

/** Every fake account's machines. One per isolate, so a dev worker's DO and
 * workflows (one isolate under `wrangler dev`) see the same ones. */
export class FakeCloud {
  readonly machines = new Map<string, FakeMachine>();
  readonly keys = new Map<string, { id: string; request: string }>();

  /** Dev hook (`GET /dev/cloud/fake-sandboxes`): every machine with the env
   * it was created with and what ran on it, so a local e2e can start a real
   * runner engine with the enrollment a real machine would have received. */
  snapshot() {
    return [...this.machines.values()].map(({ id, account, name, labels, state, env, execs }) => ({ id, account, name, labels, state, env, execs }));
  }
}

export const fakeCloud = new FakeCloud();

const ACCOUNT_RE = /^fake(?:_([a-z0-9-]{1,40}))?$/i;

/** The account a fake credential is for. */
const accountOf = (token: string): string => {
  const match = ACCOUNT_RE.exec(token);
  if (!match || match[1] === "revoked") {
    throw new SandboxError("auth", "Fake doesn’t know that key. Use “fake”, or “fake_” and a name.", "unauthorized", PROVIDER);
  }
  return match[1] ?? "fake";
};

const FAKE_CAPABILITIES: SandboxCapabilities = {
  supervisor: "systemd",
  linkBind: "loopback",
  ports: "dynamic",
  createEnv: true,
  ttlRequired: false,
  maxTtlSeconds: null,
  retentionDays: null,
  screen: true,
  gpu: false,
  resizeOnResume: true,
  sizes: [
    { id: "small", vcpu: 2, memoryGb: 4, price: "Free" },
    { id: "default", vcpu: 4, memoryGb: 8, price: "Free" },
    { id: "large", vcpu: 8, memoryGb: 16, price: "Free" }
  ]
};

export class FakeProvider implements SandboxProvider {
  readonly name = PROVIDER;
  constructor(
    private readonly token: string,
    readonly capabilities: SandboxCapabilities = FAKE_CAPABILITIES,
    private readonly cloud: FakeCloud = fakeCloud,
    private readonly now: () => number = Date.now
  ) {}

  private find(id: string): FakeMachine {
    const account = accountOf(this.token);
    const machine = this.cloud.machines.get(id);
    if (!machine || machine.account !== account || machine.state === "deleted") {
      throw new SandboxError("notFound", `no machine ${id}`, "not_found", PROVIDER);
    }
    return machine;
  }

  async lookup(key: CreateKey): Promise<string | undefined> {
    const made = this.cloud.keys.get(`${accountOf(this.token)}/${key.idempotencyKey}`)?.id;
    return made && this.cloud.machines.get(made)?.state !== "deleted" ? made : undefined;
  }

  async create(request: CreateSandbox): Promise<CreatedSandbox> {
    const account = accountOf(this.token);
    if (account === "nobilling") {
      throw new SandboxError("refused", "This fake account has no card.", "billing_required", PROVIDER, { billingUrl: BILLING_URL });
    }
    const key = `${account}/${request.idempotencyKey}`;
    const fingerprint = JSON.stringify([request.env, request.machine, request.ttlSeconds, request.base]);
    const prior = this.cloud.keys.get(key);
    if (prior) {
      if (prior.request !== fingerprint) {
        throw new SandboxError("conflict", "idempotency key reused with a different request", "idempotency_key_reused", PROVIDER);
      }
      const machine = this.find(prior.id);
      return { sandboxId: machine.id, createdAt: machine.createdAt };
    }
    const now = this.now();
    const id = `fk_${crypto.randomUUID().slice(0, 8)}`;
    this.cloud.machines.set(id, {
      id,
      account,
      name: request.name,
      labels: { ...request.labels },
      state: "provisioning",
      machine: request.machine,
      env: { ...request.env },
      createdAt: now,
      ttlSeconds: request.ttlSeconds,
      execs: []
    });
    this.cloud.keys.set(key, { id, request: fingerprint });
    return { sandboxId: id, createdAt: now };
  }

  async get(sandboxId: string) {
    const account = accountOf(this.token);
    const machine = this.cloud.machines.get(sandboxId);
    if (!machine || machine.account !== account || machine.state === "deleted") return { state: "deleted" as const };
    if (machine.state === "provisioning") machine.state = "ready";
    else if (machine.state === "stopping") machine.state = "stopped";
    return { state: machine.state };
  }

  async stop(sandboxId: string): Promise<void> {
    const machine = this.find(sandboxId);
    if (machine.state !== "stopped") machine.state = "stopping";
  }

  async resume(sandboxId: string, options: ResumeOptions): Promise<void> {
    const machine = this.find(sandboxId);
    if (machine.state !== "stopped") {
      throw new SandboxError("conflict", `cannot resume a ${machine.state} machine`, "not_stopped", PROVIDER);
    }
    machine.state = "provisioning";
    machine.ttlSeconds = options.ttlSeconds;
    if (options.machine) machine.machine = options.machine;
  }

  async delete(sandboxId: string): Promise<{ operationId: string }> {
    this.find(sandboxId).state = "deleted";
    return { operationId: `fkop_${sandboxId}` };
  }

  async extendTtl(sandboxId: string, ttlSeconds: number | null): Promise<void> {
    this.find(sandboxId).ttlSeconds = ttlSeconds;
  }

  async exec(sandboxId: string, options: { command: string; timeoutSeconds: number }): Promise<ExecResult> {
    const machine = this.find(sandboxId);
    if (machine.state !== "ready") {
      throw new SandboxError("conflict", `the machine is ${machine.state}`, "not_ready", PROVIDER);
    }
    machine.execs.push(options.command);
    return { exitCode: 0, stdout: "", stderr: "" };
  }

  async hostPort(sandboxId: string, port: number, _options?: { readonly localhost?: boolean }): Promise<string> {
    this.find(sandboxId);
    return `https://${sandboxId}-${port}.fake.invalid`;
  }

  async screen(sandboxId: string, options: { view: ScreenView; theme: ScreenTheme }): Promise<SandboxScreen> {
    const machine = this.find(sandboxId);
    if (machine.state !== "ready") {
      throw new SandboxError("retryable", `the machine is ${machine.state}`, "machine_not_running", PROVIDER);
    }
    return {
      url: `https://${sandboxId}-${options.view}.fake.invalid/stream.html?theme=${options.theme}&overlay=0#token=fake`,
      expiresAt: this.now() + 600_000
    };
  }

  async openLink(sandboxId: string, url: string): Promise<void> {
    await this.exec(sandboxId, { command: `open ${url}`, timeoutSeconds: 1 });
  }
}

export const fake: ProviderDefinition = {
  info: {
    id: PROVIDER,
    name: "Fake",
    uses: ["computers", "sandboxes"],
    connect: ["browser", "key"],
    about: "Machines that don’t exist, for working on Halterio.",
    keyUrl: "https://fake.invalid/keys",
    keyHint: "Type “fake”.",
    keyPlaceholder: "fake",
    billingUrl: BILLING_URL
  },
  capabilities: FAKE_CAPABILITIES,
  create: ({ credential, capabilities }) => new FakeProvider(credential.token, capabilities),
  verify: async (credential) => {
    const account = accountOf(credential.token);
    return {
      accountKey: account,
      account: `${account}@fake.invalid`,
      capabilities: FAKE_CAPABILITIES,
      ...(account === "nobilling" ? { problem: { message: "This fake account has no card.", billingUrl: BILLING_URL } } : {})
    };
  }
};
