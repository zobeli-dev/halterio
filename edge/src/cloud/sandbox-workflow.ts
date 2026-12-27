/**
 * SandboxWorkflow — one lifecycle action on a Cloud sandbox (sandboxes.ts):
 * create it (from the provider's prepared image when there is one) and wait
 * until its engine listens; start a
 * stopped one; stop one; resize one (stop, then resume on the new size, or
 * replace the machine where the provider can't); delete one. Reports to the CloudAccount (`wfCloudSandbox*`) tagged
 * with the generation it was started for, the same discipline as
 * `ComputerWorkflow`.
 *
 * What runs on the machine is the Cloud computer installer
 * (computer-script.ts) under the name "Cloud sandbox": the engine under
 * systemd or its own restart loop, with Direct Link where the provider's
 * public address reaches it. No vault enrollment, no sign-in, no account
 * secrets (the only env is the record id).
 *
 * Provider starts: every create and resume is one, and a provider limits
 * them for the whole account. Its short-lived refusals are retryable, so a
 * step waits them out under its backoff; nothing here stops and starts in a
 * loop.
 */
import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";
import { NonRetryableError } from "cloudflare:workflows";
import type { Env } from "../env";
import { releaseKeys } from "../release-keys";
import { COMPUTER_LINK_PORT, startComputerEngine, computerInstallCommand, parseInstall, type InstallReport } from "./computer-script";
import { recordCreateKey } from "./creates";
import type { SandboxMachine, SandboxProvider } from "./sandbox-provider";
import { SANDBOX_MACHINE_BROKEN, SANDBOX_NAME, type SandboxParams } from "./sandboxes";
import {
  DO_STEP,
  PROVIDER_STEP,
  accountStub,
  deleteMachine,
  dropMachine,
  failureMessage,
  makeMachine,
  newMachine,
  pollSandbox,
  providerCall,
  readState,
  requireProvider,
  stopAfterFailure,
  stopSandbox,
  tail
} from "./workflows";

/** Run the installer: the latest release, the engine started, Direct Link
 * on. Idempotent, so a retry is safe. */
const install = (
  keys: readonly string[],
  step: WorkflowStep,
  provider: SandboxProvider,
  sandboxId: string,
  recordId: string,
  releasesUrl: string,
  label: string,
  retries: number
): Promise<InstallReport> => {
  const { supervisor, linkBind } = provider.capabilities;
  const options = { releaseKeys: keys, sandboxId: recordId, host: { supervisor, linkBind } };
  return step.do(label, { retries: { limit: retries, delay: "15 seconds", backoff: "exponential" }, timeout: "11 minutes" }, async () => {
    const result = await providerCall("install Halterio on the Cloud sandbox", () =>
      provider.exec(sandboxId, { command: computerInstallCommand(releasesUrl, SANDBOX_NAME, options), timeoutSeconds: 600 })
    );
    if (result.exitCode !== 0) {
      throw new Error(
        `Installing Halterio failed (exit ${result.exitCode ?? "?"}${result.timedOut ? ", timed out" : ""}): ${tail(result.stderr || result.stdout)}`
      );
    }
    return { ...parseInstall(result.stdout) };
  });
};

/** After a resume: the latest release if it can be had, else the
 * installed engine (a failed update never keeps a sandbox down). */
const startEngine = async (
  env: Env,
  step: WorkflowStep,
  provider: SandboxProvider,
  sandboxId: string,
  recordId: string,
  releasesUrl: string | undefined,
  label: string
): Promise<InstallReport> => {
  if (releasesUrl) {
    try {
      return await install(releaseKeys(env), step, provider, sandboxId, recordId, releasesUrl, `${label}-install`, 0);
    } catch (e) {
      console.warn("cloud sandbox: install failed; starting the installed engine", failureMessage(e));
    }
  }
  await step.do(`${label}-start-engine`, { retries: { limit: 2, delay: "5 seconds", backoff: "constant" }, timeout: "2 minutes" }, async () => {
    const result = await providerCall("start Halterio on the Cloud sandbox", () =>
      provider.exec(sandboxId, { command: startComputerEngine(provider.capabilities.supervisor), timeoutSeconds: 60 })
    );
    if (result.exitCode !== 0) throw new Error(`Starting Halterio failed: ${tail(result.stderr || result.stdout)}`);
    return true;
  });
  return releasesUrl ? { failed: "install failed; started the installed engine" } : {};
};

/** Bring a stopped (or stopping) machine back, on `machine` when given. */
const resume = async (
  step: WorkflowStep,
  provider: SandboxProvider,
  sandboxId: string,
  ttlSeconds: number | null,
  machine: SandboxMachine | undefined,
  label: string
): Promise<void> => {
  let state = await readState(step, provider, sandboxId, `${label}-state`);
  if (state === "deleted" || state === "error") throw new NonRetryableError(SANDBOX_MACHINE_BROKEN);
  if (state === "stopping") state = await pollSandbox(step, provider, sandboxId, `${label}-stopped`, (s) => s === "stopped", 40);
  if (state === "stopped") {
    await step.do(`${label}-resume`, PROVIDER_STEP, async () => {
      await providerCall("start the Cloud sandbox", () => provider.resume(sandboxId, { ttlSeconds, ...(machine ? { machine } : {}) }));
      return true;
    });
  } else if (machine) {
    throw new NonRetryableError("The Cloud sandbox didn't stop before its resize.");
  }
  if ((await pollSandbox(step, provider, sandboxId, `${label}-ready`, (s) => s === "ready", 60)) !== "ready") {
    throw new NonRetryableError("The Cloud sandbox didn't start in time.");
  }
};

export class SandboxWorkflow extends WorkflowEntrypoint<Env, SandboxParams> {
  async run(event: WorkflowEvent<SandboxParams>, step: WorkflowStep): Promise<void> {
    const p = event.payload;
    const account = accountStub(this.env, p);
    // The machine this run made or works on, for the cleanup below.
    let machineId = p.sandboxId;
    try {
      const provider = requireProvider(this.env, p, p.action === "stop" || p.action === "delete" ? "cleanup" : "use");

      /** Delete one machine. False: stale. */
      const removeMachine = async (sandboxId: string, label: string, replaced: boolean): Promise<boolean> => {
        if (replaced && !(await step.do(`${label}-may-delete`, DO_STEP, () => account.wfCloudSandboxReplacing(p.id, p.generation)))) return false;
        const ref = { provider: p.provider, sandboxId };
        const operationId = await deleteMachine(step, provider, sandboxId, `${label}-delete-sandbox`, "delete the Cloud sandbox");
        return step.do(`${label}-mark-deleted`, DO_STEP, () =>
          account.wfCloudSandboxDeleted(p.id, p.generation, ref, operationId, replaced)
        );
      };

      /** Where its host dials it. */
      const publish = async (sandboxId: string, label: string): Promise<string> => {
        const url = await step.do(`${label}-host-port`, PROVIDER_STEP, () =>
          providerCall("publish the Cloud sandbox's address", () => provider.hostPort(sandboxId, COMPUTER_LINK_PORT))
        );
        return url.replace(/^https:/, "wss:");
      };

      /** A new machine, recorded, running, engine up. */
      const createMachine = async (machine: SandboxMachine, label: string): Promise<void> => {
        const key = recordCreateKey(p.id, p.generation);
        const created = await makeMachine(step, account, provider, `${label}-create-sandbox`, "create the Cloud sandbox", {
          ...newMachine(p, provider, { kind: "sandbox", id: p.id, key, env: { HALTERIO_CLOUD_SANDBOX: p.id } }),
          machine,
          ttlSeconds: p.ttlSeconds
        });
        const current = await step.do(`${label}-record-sandbox`, DO_STEP, () =>
          account.wfCloudSandboxCreated(p.id, p.generation, p.provider, created.id, machine, created.createdAt, created.retentionDays)
        );
        if (!current) {
          // Deleted or superseded while it was being made: no machine may
          // go on costing with nobody owning it.
          await dropMachine(step, account, provider, key, created.id, `${label}-drop-superseded-sandbox`, "delete a superseded Cloud sandbox");
          return;
        }
        machineId = created.id;
        if ((await pollSandbox(step, provider, created.id, `${label}-ready`, (s) => s === "ready", 60)) !== "ready") {
          throw new NonRetryableError("The Cloud sandbox didn't start in time.");
        }
        const address = await publish(created.id, label);
        if (!p.releasesUrl) throw new NonRetryableError("This server has no Halterio release to install on Cloud sandboxes.");
        const installed = await install(releaseKeys(this.env), step, provider, created.id, p.id, p.releasesUrl, `${label}-install-engine`, 3);
        await step.do(`${label}-mark-ready`, DO_STEP, () => account.wfCloudSandboxReady(p.id, p.generation, address, installed));
      };

      switch (p.action) {
        case "create":
          await createMachine(p.machine, "create");
          return;
        case "start": {
          await resume(step, provider, p.sandboxId!, p.ttlSeconds, undefined, "start");
          // Its create got no further than the machine.
          const address = p.publish ? await publish(p.sandboxId!, "start") : undefined;
          const report = await startEngine(this.env, step, provider, p.sandboxId!, p.id, p.releasesUrl, "start");
          await step.do("mark-ready", DO_STEP, () => account.wfCloudSandboxReady(p.id, p.generation, address, report));
          return;
        }
        case "resize": {
          if (p.replace) {
            if (!(await removeMachine(p.sandboxId!, "old", true))) return;
            machineId = undefined;
            await createMachine(p.machine, "new");
            return;
          }
          // Boat moves a machine to another size only while it's stopped:
          // stop (disk kept), then resume on the new size.
          const state = await readState(step, provider, p.sandboxId!, "resize-state");
          if (state !== "stopped") await stopSandbox(step, provider, p.sandboxId!, "stop the Cloud sandbox to resize it");
          await resume(step, provider, p.sandboxId!, p.ttlSeconds, p.machine, "resize");
          const address = p.publish ? await publish(p.sandboxId!, "resize") : undefined;
          const report = await startEngine(this.env, step, provider, p.sandboxId!, p.id, p.releasesUrl, "resize");
          await step.do("mark-ready", DO_STEP, () => account.wfCloudSandboxReady(p.id, p.generation, address, report));
          return;
        }
        case "stop":
          await stopSandbox(step, provider, p.sandboxId!, "stop the Cloud sandbox");
          await step.do("mark-stopped", DO_STEP, () => account.wfCloudSandboxStopped(p.id, p.generation));
          return;
        case "delete":
          machineId = undefined;
          await removeMachine(p.sandboxId!, "delete", false);
          return;
      }
    } catch (e) {
      if (machineId && p.action !== "stop" && p.action !== "delete") await stopAfterFailure(this.env, step, p, machineId);
      await step.do("mark-error", DO_STEP, () => account.wfCloudSandboxFailed(p.id, p.generation, failureMessage(e)));
    }
  }
}
