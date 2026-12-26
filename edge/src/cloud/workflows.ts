/**
 * Cloud session lifecycle workflows (docs/design/cloud-device.md, "Workflows"):
 * provision, wake, sleep, and the explicit delete — one instance per session
 * lifecycle, since every session has its own sandbox.
 *
 * The CloudAccount DO decides; these do the slow work durably. Every provider
 * call is its own `step.do` with retries and backoff, polling sleeps with
 * `step.sleep`, and the engine's enrollment / first contact arrive as
 * events. Each workflow reports back to the DO tagged with the `generation`
 * it was started for, and any terminal failure becomes `state: "error"` with
 * a message the user can act on. Provider-neutral: the params name the
 * connection the machine is on, and every provider call leases its
 * credential for itself (leased-provider.ts), so none is in a step's result.
 *
 * Secrets: the enrollment code arrives in the instance params and is used
 * only inside the create/install steps; no step returns it (those steps are
 * also marked `sensitive: "output"`).
 */
import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";
import { NonRetryableError } from "cloudflare:workflows";
import type { Env } from "../env";
import { releaseKeys } from "../release-keys";
import type { LifecycleParams, ProvisionParams } from "./cloud-account";
import {
  COMPUTER_LINK_PORT,
  COMPUTER_QUIESCE_COMMAND,
  DEFAULT_COMPUTER_NAME,
  startComputerEngine,
  computerInstallCommand,
  computerVaultEnrollCommand,
  parseInstall,
  type InstallReport
} from "./computer-script";
import type { ComputerParams } from "./computers";
import { createKey, recordCreateKey, sessionCreateKey, type MachineKind } from "./creates";
import { FIXED_PORTS } from "./sandboxes";
import {
  QUIESCE_BUSY_EXIT,
  QUIESCE_ENGINE_COMMAND,
  RESTART_ENGINE_COMMAND,
  START_ENGINE_COMMAND,
  STOP_ENGINE_COMMAND,
  installCommand,
  type SessionEnv
} from "./install-script";
import { machineProvider, type ConnectionRef, type LeasePurpose } from "./leased-provider";
import { cloudAccountName, parseMachine, parseTtlSeconds } from "./policy";
import {
  NOT_CONNECTED,
  SandboxError,
  classifyFailure,
  effectiveTtl,
  stopRetryable,
  type CreateSandbox,
  type SandboxProvider,
  type SandboxState
} from "./sandbox-provider";

type StepConfig = Parameters<WorkflowStep["do"]>[1] & object;

/** Provider calls: idempotent reads/actions, retried with backoff. */
export const PROVIDER_STEP = {
  retries: { limit: 6, delay: "5 seconds", backoff: "exponential" },
  timeout: "2 minutes"
} as const satisfies StepConfig;

/** Reports to the CloudAccount DO (cheap, idempotent per generation). */
export const DO_STEP = {
  retries: { limit: 10, delay: "2 seconds", backoff: "exponential" },
  timeout: "30 seconds"
} as const satisfies StepConfig;

/** A refused stop keeps being retried. */
const STOP_STEP = {
  retries: { limit: 8, delay: "30 seconds", backoff: "exponential" },
  timeout: "2 minutes"
} as const satisfies StepConfig;

/** Errors a step throws: retryable ones go back to the step's policy, the
 * rest end the workflow at once with the user-facing message. */
export const providerCall = async <T>(doing: string, run: () => Promise<T>): Promise<T> => {
  try {
    return await run();
  } catch (e) {
    const failure = classifyFailure(e, doing);
    throw failure.retryable ? new Error(failure.message) : new NonRetryableError(failure.message);
  }
};

/** The user-facing message of a failure. Errors that crossed a step
 * boundary come back as "NonRetryableError: …" — the class name is noise. */
export const failureMessage = (e: unknown): string => {
  const message = (e instanceof Error ? e.message : String(e)).replace(/^(?:[A-Za-z]*Error: )+/, "");
  return (message || "Cloud setup failed.").slice(0, 300);
};

export const tail = (text: string): string => text.trim().split("\n").slice(-5).join(" | ").slice(-300);

const pollDelay = (attempt: number) => (attempt <= 5 ? 2 : 10);

export const readState = (step: WorkflowStep, provider: SandboxProvider, sandboxId: string, name: string) =>
  step.do(name, PROVIDER_STEP, async () =>
    (await providerCall("check the Cloud sandbox", () => provider.get(sandboxId))).state
  );

const gone = (state: SandboxState): never => {
  throw new NonRetryableError(
    state === "deleted"
      ? "This Cloud machine no longer exists. Delete it and make a new one."
      : "The Cloud sandbox is in an error state."
  );
};

/** Poll until `done(state)`; returns the last state seen (the caller decides
 * what a timeout means). A failed or vanished sandbox ends the workflow.
 * `maxPolls` is the patience at the usual pace; a provider that counts
 * requests (`pollSeconds`) is asked less often for as long. */
export const pollSandbox = async (
  step: WorkflowStep,
  provider: SandboxProvider,
  sandboxId: string,
  label: string,
  done: (state: SandboxState) => boolean,
  maxPolls: number
): Promise<SandboxState> => {
  let patience = 0;
  for (let i = 1; i < maxPolls; i++) patience += pollDelay(i);
  for (let i = 1, waited = 0; ; i++) {
    const state = await readState(step, provider, sandboxId, `${label}-poll-${i}`);
    if (done(state)) return state;
    if (state === "error" || state === "deleted") gone(state);
    if (waited >= patience) return state;
    const seconds = Math.max(pollDelay(i), provider.capabilities.pollSeconds ?? 0);
    waited += seconds;
    await step.sleep(`${label}-wait-${i}`, `${seconds} seconds`);
  }
};

/** Bring the sandbox up from whatever state it is in: wait out a stop in
 * progress, resume if stopped, then wait until it is ready. */
const ensureRunning = async (
  step: WorkflowStep,
  provider: SandboxProvider,
  sandboxId: string,
  ttlSeconds: number | null,
  label: string
): Promise<void> => {
  let state = await readState(step, provider, sandboxId, `${label}-state`);
  if (state === "error" || state === "deleted") gone(state);
  if (state === "stopping") {
    state = await pollSandbox(step, provider, sandboxId, `${label}-stopped`, (s) => s === "stopped", 40);
  }
  if (state === "stopped") {
    await step.do(`${label}-resume`, PROVIDER_STEP, async () => {
      await providerCall("wake the Cloud sandbox", () => provider.resume(sandboxId, { ttlSeconds }));
      return true;
    });
  }
  if (state !== "ready") {
    const final = await pollSandbox(step, provider, sandboxId, `${label}-ready`, (s) => s === "ready", 60);
    if (final !== "ready") throw new NonRetryableError("The Cloud sandbox didn't start in time.");
  }
};

/**
 * Stop and wait until stopped. Never forced; a refused stop is retried with
 * backoff (STOP_STEP), and a stop the provider silently undid is re-issued,
 * up to three rounds. Returns "stopped", or "error" for a sandbox in the
 * provider's error state (which cannot be snapshotted); throws when it
 * simply won't stop.
 */
export const stopSandbox = async (
  step: WorkflowStep,
  provider: SandboxProvider,
  sandboxId: string,
  doing: string
): Promise<"stopped" | "error"> => {
  for (let round = 1; round <= 3; round++) {
    const state = await readState(step, provider, sandboxId, `state-${round}`);
    if (state === "stopped" || state === "error") return state;
    if (state === "deleted") gone(state);
    if (state !== "stopping") {
      await step.do(`stop-${round}`, STOP_STEP, async () => {
        try {
          await provider.stop(sandboxId);
        } catch (e) {
          const { message } = classifyFailure(e, doing);
          throw stopRetryable(e) ? new Error(message) : new NonRetryableError(message);
        }
        return true;
      });
    }
    if ((await pollSandbox(step, provider, sandboxId, `stopped-${round}`, (s) => s === "stopped", 30)) === "stopped") {
      return "stopped";
    }
  }
  throw new NonRetryableError(`Couldn't ${doing}: the Cloud sandbox didn't stop.`);
};

/** Wait for the DO-tracked signal: check first (it may already have
 * happened), wait for the event, re-check after a timeout (an event sent
 * before the wait began is not lost — just slower). */
const awaitSignal = async (
  step: WorkflowStep,
  type: "enrolled" | "online",
  suffix: string,
  check: () => Promise<boolean>,
  timeout: "5 minutes" | "10 minutes"
): Promise<boolean> => {
  if (await step.do(`check-${type}${suffix}`, DO_STEP, check)) return true;
  try {
    await step.waitForEvent(`wait-${type}${suffix}`, { type, timeout });
    return true;
  } catch {
    return step.do(`recheck-${type}${suffix}`, DO_STEP, check);
  }
};

export const accountStub = (env: Env, p: { orgId: string; userId: string }) => {
  const ns = env.CLOUD_ACCOUNTS;
  if (!ns) throw new NonRetryableError("Cloud is not configured on this server.");
  return ns.get(ns.idFromName(cloudAccountName(p.orgId, p.userId)));
};

/** The provider of the machine a workflow works on, through the connection
 * it was made on. `cleanup` for what stops or deletes machines. */
export const requireProvider = (
  env: Env,
  p: { readonly orgId: string; readonly userId: string; readonly provider: string; readonly connection?: ConnectionRef },
  purpose: LeasePurpose = "use"
): SandboxProvider => {
  const owner = { orgId: p.orgId, userId: p.userId };
  const provider = machineProvider(env, owner, p, { purpose, onRejected: (id) => accountStub(env, p).wfProviderRejected(id) });
  if (!provider) throw new NonRetryableError(NOT_CONNECTED);
  return provider;
};

/** What a new machine is made with, whatever it is for. Only on a person's
 * own connection: nothing new is made on Halterio's account. */
export const newMachine = (
  p: { readonly connection?: ConnectionRef },
  provider: SandboxProvider,
  what: { readonly kind: MachineKind; readonly id: string; readonly key: string; readonly env: Record<string, string> }
): Pick<CreateSandbox, "idempotencyKey" | "name" | "labels" | "env" | "ports" | "base"> => {
  if (!p.connection) throw new NonRetryableError(NOT_CONNECTED);
  return {
    ...createKey({ kind: what.kind, recordId: what.id, key: what.key }),
    env: provider.capabilities.createEnv ? { ...what.env } : {},
    ports: provider.capabilities.ports === "fixed" ? FIXED_PORTS : [],
    // A session installs a runner, not what the prepared image holds.
    base: what.kind !== "session"
  };
};

export interface MadeMachine {
  readonly id: string;
  readonly createdAt: number;
  readonly retentionDays?: number | null;
}

type AccountStub = ReturnType<typeof accountStub>;

/**
 * Make a machine. A create whose answer is lost may have made one all the
 * same: when every try failed it is looked up by its key and used if it is
 * there. The account keeps the create open (creates.ts) until the machine is
 * on a record, and is told here when there is none, or when nobody can say.
 */
export const makeMachine = async (
  step: WorkflowStep,
  account: AccountStub,
  provider: SandboxProvider,
  name: string,
  doing: string,
  request: CreateSandbox
): Promise<MadeMachine> => {
  const key = request.idempotencyKey;
  let none = false;
  try {
    const made = await step.do(name, { ...PROVIDER_STEP, sensitive: "output" }, async (ctx): Promise<MadeMachine | { readonly no: string; readonly none: boolean }> => {
      try {
        const { sandboxId, createdAt = Date.now(), retentionDays } = await provider.create(request);
        return { id: sandboxId, createdAt, ...(retentionDays === undefined ? {} : { retentionDays }) };
      } catch (e) {
        const failure = classifyFailure(e, doing);
        if (failure.retryable) throw new Error(failure.message);
        // A plain no to the first try made nothing.
        return { no: failure.message, none: ctx?.attempt === 1 && !(e instanceof SandboxError && e.kind === "conflict") };
      }
    });
    if ("id" in made) return made;
    none = made.none;
    throw new NonRetryableError(made.no);
  } catch (e) {
    if (!none) {
      const found = await step.do(`${name}-lookup`, { retries: { limit: 2, delay: "10 seconds", backoff: "constant" }, timeout: "1 minute" }, async () => {
        try {
          return (await provider.lookup(request)) ?? null;
        } catch (lookupError) {
          console.warn("cloud: looking up a lost create failed", key, failureMessage(lookupError));
          return null;
        }
      });
      if (found) return { id: found, createdAt: Date.now() };
    }
    await step.do(`${name}-over`, DO_STEP, () => (none ? account.wfCreateEnded(key) : account.wfCreateLost(key)));
    throw e;
  }
};

/** Delete a machine that was made for a record no longer there. Never
 * throws: one that can't be deleted now is the account's to delete later. */
export const dropMachine = async (
  step: WorkflowStep,
  account: AccountStub,
  provider: SandboxProvider,
  key: string,
  sandboxId: string,
  label: string,
  doing: string
): Promise<void> => {
  try {
    await deleteMachine(step, provider, sandboxId, label, doing);
    await step.do(`${label}-done`, DO_STEP, () => account.wfCreateEnded(key));
  } catch (e) {
    console.warn("cloud: a superseded machine is still there", sandboxId, failureMessage(e));
    await step.do(`${label}-left`, DO_STEP, () => account.wfCreateLost(key, sandboxId));
  }
};

/** A create or a start that failed leaves a machine running for nobody: ask
 * for a stop, best effort. The account looks after it from there
 * (strays.ts). */
export const stopAfterFailure = (env: Env, step: WorkflowStep, p: Parameters<typeof requireProvider>[1], sandboxId: string): Promise<boolean> =>
  step.do("stop-after-failure", { retries: { limit: 1, delay: "5 seconds", backoff: "constant" }, timeout: "1 minute" }, async () => {
    try {
      await requireProvider(env, p, "cleanup").stop(sandboxId);
    } catch (e) {
      console.warn("cloud: stop after a failure failed", sandboxId, failureMessage(e));
    }
    return true;
  });

/** Delete a machine, running or not. One the provider won't delete while it
 * runs is stopped first. Answers the provider's operation id. */
export const deleteMachine = async (
  step: WorkflowStep,
  provider: SandboxProvider,
  sandboxId: string,
  label: string,
  doing: string
): Promise<string | undefined> => {
  const remove = (name: string) =>
    step.do(name, PROVIDER_STEP, async (): Promise<{ readonly deleted: boolean; readonly operationId?: string }> => {
      try {
        return { deleted: true, ...(await provider.delete(sandboxId)) };
      } catch (e) {
        if (e instanceof SandboxError && e.kind === "notFound") return { deleted: true };
        if (e instanceof SandboxError && e.kind === "conflict") return { deleted: false };
        const failure = classifyFailure(e, doing);
        throw failure.retryable ? new Error(failure.message) : new NonRetryableError(failure.message);
      }
    });
  const first = await remove(label);
  if (first.deleted) return first.operationId;
  await stopSandbox(step, provider, sandboxId, doing);
  const second = await remove(`${label}-stopped`);
  if (!second.deleted) throw new NonRetryableError(`Couldn't ${doing}. Try again in a minute.`);
  return second.operationId;
};

const ttlFor = (env: Env, provider: SandboxProvider) =>
  effectiveTtl(provider.capabilities, parseTtlSeconds(env.CLOUD_TTL_SECONDS));

/** Everything a session sandbox is provisioned with: its enrollment and its
 * project. Used as the create-time env and passed again to the install. */
const sessionEnv = (p: ProvisionParams): SessionEnv => ({
  HALTERIO_RUNNER_ENROLL: `${p.orgId}.${p.userId}.${p.deviceId}.${p.enrollCode}`,
  HALTERIO_EDGE_URL: p.edgeUrl,
  HALTERIO_DEVICE_NAME: "Cloud session",
  HALTERIO_DEVICE_PLATFORM: "cloud",
  HALTERIO_CLOUD_ACCOUNT: p.accountDeviceId,
  HALTERIO_CLOUD_CHAT: p.chatId,
  HALTERIO_CLOUD_REPO: p.project.cloneUrl,
  HALTERIO_CLOUD_PATH: p.project.path,
  HALTERIO_CLOUD_BRANCH: p.project.defaultBranch
});

/**
 * ProvisionWorkflow — create (or reuse) the session's sandbox, install the
 * engine as a system service, wait for it to enroll, mark the session ready.
 * The engine clones the project itself (with its own GitHub grant) before it
 * runs anything.
 */
export class ProvisionWorkflow extends WorkflowEntrypoint<Env, ProvisionParams> {
  async run(event: WorkflowEvent<ProvisionParams>, step: WorkflowStep): Promise<void> {
    const p = event.payload;
    const account = accountStub(this.env, p);
    let sandboxId = p.sandboxId;
    try {
      const provider = requireProvider(this.env, p);
      const ttlSeconds = ttlFor(this.env, provider);
      const machine = parseMachine(this.env.CLOUD_MACHINE);
      const env = sessionEnv(p);
      if (!sandboxId) {
        // Per (session device, generation): step retries reuse the sandbox; a
        // retry-after-error (new code, so a new request) gets its own key.
        const key = sessionCreateKey(p.deviceId, p.generation);
        const created = await makeMachine(step, account, provider, "create-sandbox", "create the Cloud sandbox", {
          ...newMachine(p, provider, { kind: "session", id: p.chatId, key, env: { ...env } }),
          machine,
          ttlSeconds
        });
        const current = await step.do("record-sandbox", DO_STEP, () =>
          account.wfSandboxCreated(p.chatId, p.generation, p.provider, created.id, machine, created.createdAt)
        );
        // Superseded (the chat was deleted while we created): the sandbox we
        // just made is ours to remove — nobody else knows it exists — unless
        // a session has adopted it since.
        if (!current) {
          const adopted = await step.do("sandbox-adopted", DO_STEP, () => account.wfSandboxAdopted(created.id));
          if (adopted) await step.do("create-over", DO_STEP, () => account.wfCreateEnded(key));
          else await dropMachine(step, account, provider, key, created.id, "drop-superseded-sandbox", "delete a superseded Cloud sandbox");
          return;
        }
        sandboxId = created.id;
      }
      const id = sandboxId;
      await ensureRunning(step, provider, id, ttlSeconds, "boot");
      await step.do(
        "install-engine",
        { retries: { limit: 3, delay: "15 seconds", backoff: "exponential" }, timeout: "11 minutes", sensitive: "output" },
        async () => {
          const result = await providerCall("install the Cloud engine", () =>
            provider.exec(id, { command: installCommand(env, releaseKeys(this.env)), timeoutSeconds: 600 })
          );
          if (result.exitCode !== 0) {
            // The script is idempotent, so a retry is safe even if the
            // provider lost track of a run that is still going.
            throw new Error(
              `Cloud engine install failed (exit ${result.exitCode ?? "?"}${result.timedOut ? ", timed out" : ""}): ${tail(result.stderr || result.stdout)}`
            );
          }
          return { installed: true };
        }
      );
      if (!(await awaitSignal(step, "enrolled", "", () => account.wfEnrolled(p.chatId, p.generation), "10 minutes"))) {
        throw new NonRetryableError("The Cloud engine didn't come online (no enrollment within 10 minutes).");
      }
      await step.do("mark-ready", DO_STEP, () => account.wfReady(p.chatId, p.generation));
    } catch (e) {
      if (sandboxId) await stopAfterFailure(this.env, step, p, sandboxId);
      await step.do("mark-error", DO_STEP, () => account.wfFailed(p.chatId, p.generation, failureMessage(e)));
    }
  }
}

/**
 * WakeWorkflow — resume the sandbox, start the engine, and wait for its first
 * contact. If the engine stays silent, one idempotent `systemctl restart`
 * before giving up.
 */
export class WakeWorkflow extends WorkflowEntrypoint<Env, LifecycleParams> {
  async run(event: WorkflowEvent<LifecycleParams>, step: WorkflowStep): Promise<void> {
    const p = event.payload;
    const account = accountStub(this.env, p);
    try {
      const provider = requireProvider(this.env, p);
      await ensureRunning(step, provider, p.sandboxId, ttlFor(this.env, provider), "wake");
      // Start the engine rather than trust the resume to: a machine resumed
      // from its sleep snapshot comes back with the unit stopped, and waited
      // out the full silence below (5 minutes) before the restart.
      await step.do("start-engine", { retries: { limit: 2, delay: "5 seconds", backoff: "constant" }, timeout: "2 minutes" }, async () => {
        try {
          const result = await provider.exec(p.sandboxId, { command: START_ENGINE_COMMAND, timeoutSeconds: 60 });
          return { exitCode: result.exitCode };
        } catch (e) {
          // Best effort: the wait (and its restart) below still covers it.
          console.warn("cloud wake: starting the engine failed", String(e));
          return { exitCode: null };
        }
      });
      const online = () => account.wfOnline(p.chatId, p.generation);
      let up = await awaitSignal(step, "online", "", online, "5 minutes");
      if (!up) {
        await step.do(
          "restart-engine",
          { retries: { limit: 2, delay: "10 seconds", backoff: "constant" }, timeout: "2 minutes" },
          async () => {
            const result = await providerCall("restart the Cloud engine", () =>
              provider.exec(p.sandboxId, { command: RESTART_ENGINE_COMMAND, timeoutSeconds: 60 })
            );
            return { exitCode: result.exitCode };
          }
        );
        up = await awaitSignal(step, "online", "-2", online, "5 minutes");
      }
      if (!up) {
        throw new NonRetryableError("The Cloud engine didn't come back after waking (no contact within 10 minutes).");
      }
      await step.do("mark-ready", DO_STEP, () => account.wfReady(p.chatId, p.generation));
    } catch (e) {
      await stopAfterFailure(this.env, step, p, p.sandboxId);
      await step.do("mark-error", DO_STEP, () => account.wfFailed(p.chatId, p.generation, failureMessage(e)));
    }
  }
}

/**
 * SleepWorkflow — quiesce the session's engine, stop it, then its sandbox;
 * the session reads `sleeping`.
 *
 * Quiesce first: the engine starts no new work from here on (a send arriving
 * now waits in its chat for the woken machine instead of starting a turn the
 * stop would kill — the engine marks a command handled before running it, so
 * a killed turn is never retried). A turn in flight or a message already
 * waiting declines the sleep: the session stays `ready`. An engine that
 * can't answer (gone, or too old for the handshake) doesn't block the sleep.
 *
 * The engine goes first. A provider reports the sandbox stopped once its disk
 * snapshot is taken, and the machine may run on a moment longer: an engine
 * still connected then accepts a send (acknowledging its nudge) and writes
 * that the snapshot never sees — the woken machine knew nothing of the
 * message, and its document missed changes other devices already had. A
 * stopped engine has drained to disk, and its device room has no host, so
 * sends queue there until the woken engine joins. Best effort: a sandbox
 * that won't run the command still sleeps.
 */
export class SleepWorkflow extends WorkflowEntrypoint<Env, LifecycleParams> {
  async run(event: WorkflowEvent<LifecycleParams>, step: WorkflowStep): Promise<void> {
    const p = event.payload;
    const account = accountStub(this.env, p);
    try {
      const provider = requireProvider(this.env, p, "cleanup");
      const quiesce = await step.do(
        "quiesce-engine",
        { retries: { limit: 1, delay: "5 seconds", backoff: "constant" }, timeout: "2 minutes" },
        async () => {
          try {
            const result = await provider.exec(p.sandboxId, { command: QUIESCE_ENGINE_COMMAND, timeoutSeconds: 60 });
            return { exitCode: result.exitCode, output: tail(result.stderr || result.stdout) };
          } catch (e) {
            return { exitCode: null, output: failureMessage(e) };
          }
        }
      );
      if (quiesce.exitCode === QUIESCE_BUSY_EXIT) {
        await step.do("decline-sleep", DO_STEP, () => account.wfSleepDeclined(p.chatId, p.generation, quiesce.output));
        return;
      }
      if (quiesce.exitCode !== 0) {
        console.warn("cloud sleep: the engine didn't quiesce; stopping it anyway", quiesce.exitCode, quiesce.output);
      }
      await step.do("stop-engine", { retries: { limit: 1, delay: "5 seconds", backoff: "constant" }, timeout: "2 minutes" }, async () => {
        try {
          const result = await provider.exec(p.sandboxId, { command: STOP_ENGINE_COMMAND, timeoutSeconds: 60 });
          return { exitCode: result.exitCode };
        } catch (e) {
          console.warn("cloud sleep: stopping the engine failed; stopping the sandbox anyway", failureMessage(e));
          return { exitCode: null };
        }
      });
      if ((await stopSandbox(step, provider, p.sandboxId, "put Cloud to sleep")) === "error") {
        throw new NonRetryableError("The Cloud sandbox is in an error state.");
      }
      await step.do("mark-sleeping", DO_STEP, () => account.wfStopped(p.chatId, p.generation));
    } catch (e) {
      await step.do("mark-error", DO_STEP, () => account.wfFailed(p.chatId, p.generation, failureMessage(e)));
    }
  }
}

/**
 * DeleteWorkflow — explicit user delete. If the provider refuses it for good,
 * the session shows the error and a retried delete resumes.
 */
export class DeleteWorkflow extends WorkflowEntrypoint<Env, LifecycleParams> {
  async run(event: WorkflowEvent<LifecycleParams>, step: WorkflowStep): Promise<void> {
    const p = event.payload;
    const account = accountStub(this.env, p);
    const ref = { provider: p.provider, sandboxId: p.sandboxId };
    try {
      const provider = requireProvider(this.env, p, "cleanup");
      const operationId = await deleteMachine(step, provider, p.sandboxId, "delete-sandbox", "delete the Cloud sandbox");
      await step.do("mark-deleted", DO_STEP, () => account.wfDeleted(p.chatId, p.generation, ref, operationId));
    } catch (e) {
      await step.do("mark-error", DO_STEP, () => account.wfDeleteFailed(p.chatId, p.generation, failureMessage(e)));
    }
  }
}

/**
 * Run the Cloud computer installer (computer-script.ts): idempotent, so a
 * retry is safe even if the provider lost track of a run still going. It
 * moves the machine to the latest release, restarting the engine only when
 * that changed and the engine isn't busy, and reports what it left running.
 */
const installHalterio = (
  keys: readonly string[],
  step: WorkflowStep,
  provider: SandboxProvider,
  sandboxId: string,
  p: ComputerParams,
  label: string,
  retries: number,
  delay: "5 seconds" | "15 seconds" = "15 seconds",
  adopt = false
): Promise<InstallReport> => {
  const { supervisor, linkBind } = provider.capabilities;
  const options = { adopt, releaseKeys: keys, host: { supervisor, linkBind } };
  return step.do(label, { retries: { limit: retries, delay, backoff: "exponential" }, timeout: "11 minutes" }, async () => {
    const result = await providerCall("install Halterio on the Cloud computer", () =>
      provider.exec(sandboxId, {
        command: computerInstallCommand(p.releasesUrl!, p.name ?? DEFAULT_COMPUTER_NAME, options),
        timeoutSeconds: 600
      })
    );
    if (result.exitCode !== 0) {
      throw new Error(
        `Installing Halterio failed (exit ${result.exitCode ?? "?"}${result.timedOut ? ", timed out" : ""}): ${tail(result.stderr || result.stdout)}`
      );
    }
    return { ...parseInstall(result.stdout) };
  });
};

/**
 * Give the running engine its vault identity (API keys only). Best effort:
 * a machine that can't enroll now (an engine too old for it, one not up
 * yet) still runs on the sign-ins made on it, and its next start or update
 * brings a new code. Until then its engine asks neither the vault nor the
 * provider's sign-ins (computer_vault.rs, `attach`).
 */
const enrollVault = async (step: WorkflowStep, provider: SandboxProvider, sandboxId: string, p: ComputerParams): Promise<void> => {
  if (!p.vaultEnroll || !p.edgeUrl) return;
  try {
    const command = computerVaultEnrollCommand(p.vaultEnroll, p.edgeUrl);
    await step.do("vault-enroll", { retries: { limit: 2, delay: "5 seconds", backoff: "constant" }, timeout: "2 minutes" }, async () => {
      const result = await providerCall("give the Cloud computer its API key access", () =>
        provider.exec(sandboxId, { command, timeoutSeconds: 90 })
      );
      if (result.exitCode !== 0) throw new Error(`vault enrollment failed: ${tail(result.stderr || result.stdout)}`);
      return true;
    });
  } catch (e) {
    console.warn("cloud computer: vault enrollment failed", p.computerId, failureMessage(e));
  }
};

/**
 * ComputerWorkflow — one lifecycle action on a Cloud computer
 * (computers.ts): create it (from the provider's prepared image when there is
 * one) and wait until it runs; start a stopped one; stop one; update a running one to the
 * latest release; or delete one. Create,
 * start and update all run the installer, so a machine picks up a new
 * release whenever it starts (HC13). Reports to the CloudAccount tagged with
 * the generation it was started for.
 */
export class ComputerWorkflow extends WorkflowEntrypoint<Env, ComputerParams> {
  async run(event: WorkflowEvent<ComputerParams>, step: WorkflowStep): Promise<void> {
    const p = event.payload;
    const account = accountStub(this.env, p);
    // The machine this run made or starts, for the cleanup below.
    let machineId = p.action === "start" ? p.sandboxId : undefined;
    try {
      const provider = requireProvider(this.env, p, p.action === "stop" || p.action === "delete" ? "cleanup" : "use");
      /** Where the app dials it. */
      const publish = async (sandboxId: string): Promise<string> => {
        const url = await step.do("host-port", PROVIDER_STEP, () =>
          providerCall("publish the Cloud computer's address", () => provider.hostPort(sandboxId, COMPUTER_LINK_PORT))
        );
        return url.replace(/^https:/, "wss:");
      };
      switch (p.action) {
        case "create": {
          const key = recordCreateKey(p.computerId, p.generation);
          const created = await makeMachine(step, account, provider, "create-sandbox", "create the Cloud computer", {
            ...newMachine(p, provider, { kind: "computer", id: p.computerId, key, env: {} }),
            ...(p.signIns ? { signIns: true } : {}),
            machine: p.machine,
            ttlSeconds: ttlFor(this.env, provider)
          });
          const current = await step.do("record-sandbox", DO_STEP, () =>
            account.wfComputerSandboxCreated(p.computerId, p.generation, p.provider, created.id, p.machine, created.createdAt, created.retentionDays)
          );
          if (!current) {
            // Deleted (or superseded) while the machine was being made: it
            // must not go on costing with nobody owning it.
            await dropMachine(step, account, provider, key, created.id, "drop-superseded-sandbox", "delete a superseded Cloud computer");
            return;
          }
          machineId = created.id;
          const state = await pollSandbox(step, provider, created.id, "ready", (s) => s === "ready", 60);
          if (state !== "ready") throw new NonRetryableError("The Cloud computer didn't start in time.");
          const address = await publish(created.id);
          const installed = await installHalterio(releaseKeys(this.env), step, provider, created.id, p, "install-engine", 3);
          await enrollVault(step, provider, created.id, p);
          await step.do("mark-ready", DO_STEP, () => account.wfComputerReady(p.computerId, p.generation, address, installed));
          return;
        }
        case "start": {
          await ensureRunning(step, provider, p.sandboxId!, ttlFor(this.env, provider), "start");
          // Its create got no further than the machine.
          const address = p.publish ? await publish(p.sandboxId!) : undefined;
          // The installer starts the engine too, on the latest release. If it
          // can't run (the release server is down), the installed engine
          // still starts: a failed update never keeps a computer down, nor
          // holds its start up with retries (the next start tries again).
          let installed: InstallReport | undefined;
          let installError: string | undefined;
          if (p.releasesUrl) {
            try {
              installed = await installHalterio(releaseKeys(this.env), step, provider, p.sandboxId!, p, "install-engine", 0);
            } catch (e) {
              installError = failureMessage(e);
              console.warn("cloud computer start: install failed; starting the installed engine", installError);
            }
          }
          if (!installed) {
            await step.do("start-engine", { retries: { limit: 2, delay: "5 seconds", backoff: "constant" }, timeout: "2 minutes" }, async () => {
              const result = await providerCall("start Halterio on the Cloud computer", () =>
                provider.exec(p.sandboxId!, { command: startComputerEngine(provider.capabilities.supervisor), timeoutSeconds: 60 })
              );
              if (result.exitCode !== 0) throw new Error(`Starting Halterio failed: ${tail(result.stderr || result.stdout)}`);
              return true;
            });
          }
          await enrollVault(step, provider, p.sandboxId!, p);
          const report: InstallReport = installed ?? (installError ? { failed: installError } : {});
          await step.do("mark-ready", DO_STEP, () => account.wfComputerReady(p.computerId, p.generation, address, report));
          return;
        }
        case "update": {
          // On a running machine. The engine restarts only if the release
          // changed; that drops Direct Link connections, and the app dials
          // again (remote_peers reconnects on its own). The person asked
          // for the release, so a dev image's build moves to it too.
          if (!p.releasesUrl) throw new NonRetryableError("This server has no release to update Cloud computers to.");
          const installed = await installHalterio(releaseKeys(this.env), step, provider, p.sandboxId!, p, "update-engine", 1, "5 seconds", true);
          await enrollVault(step, provider, p.sandboxId!, p);
          await step.do("mark-ready", DO_STEP, () => account.wfComputerReady(p.computerId, p.generation, undefined, installed));
          return;
        }
        case "stop": {
          if (p.idle) {
            const quiesce = await step.do("quiesce-engine", { retries: { limit: 1, delay: "5 seconds", backoff: "constant" }, timeout: "2 minutes" }, async () => {
              try {
                const result = await provider.exec(p.sandboxId!, { command: COMPUTER_QUIESCE_COMMAND, timeoutSeconds: 60 });
                return { exitCode: result.exitCode, output: tail(result.stderr || result.stdout) };
              } catch (e) {
                return { exitCode: null, output: failureMessage(e) };
              }
            });
            if (quiesce.exitCode === QUIESCE_BUSY_EXIT) {
              await step.do("decline-stop", DO_STEP, () => account.wfComputerStopDeclined(p.computerId, p.generation));
              return;
            }
            if (quiesce.exitCode === null && p.unanswered) {
              await step.do("put-off-stop", DO_STEP, () => account.wfComputerStopDeclined(p.computerId, p.generation, true));
              return;
            }
          }
          await stopSandbox(step, provider, p.sandboxId!, "stop the Cloud computer");
          await step.do("mark-stopped", DO_STEP, () => account.wfComputerStopped(p.computerId, p.generation));
          return;
        }
        case "delete": {
          const ref = { provider: p.provider, sandboxId: p.sandboxId! };
          const operationId = await deleteMachine(step, provider, ref.sandboxId, "delete-sandbox", "delete the Cloud computer");
          await step.do("mark-deleted", DO_STEP, () => account.wfComputerDeleted(p.computerId, p.generation, ref, operationId));
          return;
        }
      }
    } catch (e) {
      if (machineId) await stopAfterFailure(this.env, step, p, machineId);
      await step.do("mark-error", DO_STEP, () => account.wfComputerFailed(p.computerId, p.generation, failureMessage(e)));
    }
  }
}
