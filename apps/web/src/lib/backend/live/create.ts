// Create a session and send its first message (relay-surface §5.2).
//
//   1. Mint the chat id and the message id here.
//   2. Stage images on the computer that will run the agent, so a failure creates nothing.
//   3. `Mutate createChat` on the engine that will take the command. For Cloud the home
//      engine places the session: it picks, starts, wakes or pairs a Cloud computer
//      (`deviceId`, or `cloudComputerId` for one not paired yet), clones the project, or
//      the GitHub repository `githubRepo` when there is no project, there and answers
//      with where the session landed.
//   4. `QueueCommand run`. A new worktree is not made beforehand: its spec rides the run
//      and the host makes it when it takes the command.
//      `createChat` failing is fatal only for Cloud (no machine, no session) and for a
//      side chat (its parent link); otherwise the run goes out and the host makes the row.
//   5. Anything failing after 3: `Mutate deleteChat`, best effort, and nothing is left.

import type { Chat, CloudChatPlacement, RunRequest, WorktreeSpec } from "../../model/types";
import { scratchCwd, withAttachments } from "../../model/view";
import { uuid } from "../../protocol/ids";
import { ACTION, BackendError, type NewSessionInput, type NewSessionProgress, type NewSessionResult, type NewSessionStep } from "../backend";
import type { Core, Route } from "./core";
import type { CloudPlacementHooks } from "./cloud";
import { uploadImage } from "./files";
import type { Sessions } from "./session";

/** Starting a machine, pairing with it and cloning a repository on it. */
const CLOUD_PLACE_TIMEOUT_MS = 900_000;

/** A deleteChat the home engine may not route yet (it learns a placed chat's host from that host's rows): one more try after this. */
const UNDO_RETRY_MS = 10_000;

/** Each step starts, then finishes, once and in that order, whatever reports it (backend.ts `NewSessionProgress`). */
function stepper(emit: (event: NewSessionProgress) => void) {
  const started = new Set<NewSessionStep>();
  const finished = new Set<NewSessionStep>();
  const start = (step: NewSessionStep) => {
    if (started.has(step)) return;
    started.add(step);
    emit({ step, done: false });
  };
  return {
    start,
    finish(step: NewSessionStep) {
      if (finished.has(step)) return;
      start(step);
      finished.add(step);
      emit({ step, done: true });
    },
  };
}

/** The computer this browser works through, by name, for "needs an update" sentences. */
const homeName = (core: Core): string => {
  const name = core.homeId !== null ? core.deviceName(core.homeId) : undefined;
  return name !== undefined ? `${name}, the computer this browser works through,` : "the computer this browser works through";
};

/** Call `then` once, when `deviceId` reads online; returns a function that stops listening. */
function whenOnline(core: Core, deviceId: string, then: () => void): () => void {
  let done = false;
  const stop = core.workspace.subscribe(() => {
    if (done || core.presenceOf(deviceId) !== "online") return;
    done = true;
    then();
  });
  return () => {
    done = true;
    stop();
  };
}

export async function createSession(core: Core, sessions: Sessions, input: NewSessionInput, cloud?: CloudPlacementHooks): Promise<NewSessionResult> {
  const action = ACTION.startSession;
  if (core.auth.get().status !== "signedIn") throw new BackendError("signedOut", action);
  const chatId = input.chatId ?? uuid();
  const messageId = uuid();
  const now = core.clock.now();
  const target = input.target;
  const steps = stepper(input.onProgress ?? (() => {}));
  const attachments = [...(input.attachments ?? [])];
  const images = input.images ?? [];

  const { autoApprove: _run, ...rowConfig } = input.config;
  const create: Record<string, unknown> = { op: "createChat", chatId, config: rowConfig };
  if (input.parentChatId !== undefined) create.parentChatId = input.parentChatId;

  let host: string | undefined;
  let cwd: string;
  let spaceId: string | undefined;
  let branch: string | undefined;
  let worktree: WorktreeSpec | undefined;
  /** The engine that gets `createChat`, and `deleteChat` if the send then fails. */
  let mutateOn: Route | undefined;
  let created = false;
  /** Stops listening for the Cloud computer to come online. */
  let stopWatching: (() => void) | undefined;
  /** Ends the Cloud list's busy polling for this send. */
  let endWatch: ((refresh: boolean) => void) | undefined;
  /** What `beforeRun` threw, as it said it. */
  let ownError: BackendError | undefined;
  /** The Cloud computer the home engine placed the session on: `deleteChat` goes there. */
  let placedOn: string | undefined;

  const stage = async (deviceId: string) => {
    for (const image of images) attachments.push((await uploadImage(core, deviceId, image.file, image.name)).path);
  };
  const undo = () => {
    core.localChats.delete(chatId);
    core.recomputeLocal();
    if (!created) return;
    const op = { op: "deleteChat", chatId };
    if (placedOn !== undefined) {
      // Addressed to the computer that has it. The home engine forwards a Mutate by the
      // chat's host once it has heard of the chat, so it is asked once more a little later.
      const on = placedOn;
      const del = () => void core.hostCall(on, action, "Mutate", op, { timeoutMs: 5_000 }).catch(() => undefined);
      del();
      core.clock.setTimeout(del, UNDO_RETRY_MS);
      return;
    }
    const done = mutateOn && mutateOn.target === undefined ? core.callRoute(mutateOn, action, "Mutate", op, { timeoutMs: 5_000 }) : core.mutate(action, op, { timeoutMs: 5_000 });
    void done.catch(() => undefined);
  };

  try {
    if (target.kind === "cloud") {
      if (core.homeId === null) throw core.noRoute(action);
      const computer = target.computerDeviceId;
      const cloning = target.spaceId !== undefined || target.githubRepo !== undefined;
      // A computer not named, not paired yet or not online is started or woken by the home engine.
      const starting = computer === undefined || core.presenceOf(computer) !== "online";
      if (starting) {
        steps.start("computer");
        // Watch the Cloud list closely meanwhile: pairing shows there before any beat does.
        endWatch = cloud?.watchSend();
        if (computer !== undefined) {
          stopWatching = whenOnline(core, computer, () => {
            steps.finish("computer");
            if (cloning) steps.start("clone");
          });
        }
      } else if (cloning) steps.start("clone");
      if (target.spaceId !== undefined) create.spaceId = target.spaceId;
      else if (target.githubRepo !== undefined) create.githubRepo = target.githubRepo;
      if (target.branch !== undefined) create.branch = target.branch;
      if (computer !== undefined) create.deviceId = computer;
      else if (target.cloudComputerId !== undefined) create.cloudComputerId = target.cloudComputerId;
      create.cloud = true;
      const placed = await core.mutate<Partial<CloudChatPlacement>>(action, create, { timeoutMs: CLOUD_PLACE_TIMEOUT_MS }).catch(async (error: unknown) => Promise.reject(cloud ? await cloud.refusal(action, error) : error));
      created = true;
      stopWatching?.();
      if (typeof placed?.deviceId !== "string") throw new BackendError("unknown", action, { raw: "createChat on Cloud answered without a computer" });
      placedOn = placed.deviceId;
      // A Cloud computer at once, before the Cloud list says so.
      cloud?.notePlaced(placedOn);
      // An engine that does not know `githubRepo` yet places a session with no project.
      if (target.spaceId === undefined && target.githubRepo !== undefined && typeof placed.spaceId !== "string") {
        throw new BackendError("outdated", action, { raw: "createChat on Cloud ignored githubRepo", detail: `Halterio on ${homeName(core)} needs an update to open GitHub repositories on a Cloud computer.` });
      }
      // One that does not know `cloudComputerId` places it on some other Cloud computer.
      if (computer === undefined && target.cloudComputerId !== undefined && cloud) {
        const listed = await cloud.deviceOf(target.cloudComputerId).catch(() => undefined);
        endWatch?.(false);
        if (listed !== undefined && listed !== placedOn) {
          throw new BackendError("outdated", action, { raw: `createChat on Cloud ignored cloudComputerId ${target.cloudComputerId}: placed on ${placedOn}, listed ${listed}`, detail: `Halterio on ${homeName(core)} needs an update to start a session on a Cloud computer that isn’t connected yet.` });
        }
      }
      endWatch?.(true);
      if (starting) steps.finish("computer");
      if (cloning) steps.finish("clone");
      host = placedOn;
      core.noteReachable(placedOn);
      cwd = typeof placed.cwd === "string" ? placed.cwd : scratchCwd(chatId, now);
      spaceId = typeof placed.spaceId === "string" ? placed.spaceId : undefined;
      branch = target.branch;
      worktree = placed.worktree;
      await stage(placedOn);
    } else {
      let on: string;
      if (target.kind === "project") {
        const space = core.spaces().find((s) => s.id === target.spaceId);
        if (!space) throw new BackendError("notFound", action, { raw: `no such space: ${target.spaceId}` });
        on = host = space.deviceId;
        spaceId = space.id;
        create.spaceId = space.id;
        const plan = target.checkout;
        if (plan.kind === "existingWorktree") {
          cwd = plan.path;
          branch = plan.branch;
          create.cwd = plan.path;
        } else if (plan.kind === "newWorktree") {
          cwd = space.path;
          branch = plan.base;
          worktree = { repoPath: space.path, base: plan.base ?? "HEAD", spaceId: space.id };
        } else {
          cwd = space.path;
          branch = plan.branch;
        }
        if (branch !== undefined && branch !== "") create.branch = branch;
      } else {
        on = host = target.deviceId;
        cwd = target.cwd ?? scratchCwd(chatId, now, core.deviceView(on)?.device);
        create.deviceId = on;
        create.cwd = cwd;
      }
      const first = core.routeTo(on, "doc");
      if (!first) throw core.noRoute(action, on);
      await stage(on);
      const waking = core.deviceView(on)?.isCloud === true && core.presenceOf(on) !== "online";
      if (waking) steps.start("computer");
      if (first.target !== undefined) {
        // A Cloud computer picked as a plain device: the home engine creates the row on it.
        await core.mutate(action, create, { timeoutMs: CLOUD_PLACE_TIMEOUT_MS });
        created = true;
        if (waking) steps.finish("computer");
      } else {
        // The engine that will take the command, so it knows the session when the run arrives.
        // As on the desktop (composer.rs, "Best-effort Mutate createChat"), a failure here
        // does not stop the send: the host makes the session from its first command. A side
        // chat is the exception, because only this call carries its parent.
        try {
          mutateOn = (await core.docCall(on, action, "Mutate", create)).route;
          created = true;
        } catch (error) {
          if (input.parentChatId !== undefined || input.beforeRun !== undefined) throw error;
        }
      }
    }

    const deviceId: string = host;
    const chat: Chat = {
      id: chatId,
      deviceId,
      archived: false,
      cwd,
      config: rowConfig,
      createdAt: now,
      lastMessageAt: now,
      ...(branch !== undefined && branch !== "" ? { branch } : {}),
      ...(spaceId !== undefined ? { spaceId } : {}),
      ...(input.parentChatId !== undefined ? { parentChatId: input.parentChatId } : {}),
    };
    core.localChats.set(chatId, chat);
    core.recomputeLocal();

    const config = input.config;
    const prompt = withAttachments(input.prompt, attachments);
    const request: RunRequest = {
      prompt,
      harness: config.harness,
      model: config.model,
      reasoning: config.reasoning,
      modelOptions: config.modelOptions ?? {},
      cwd,
      sandbox: config.sandbox ?? "workspace-write",
      autoApprove: config.autoApprove === true,
      resume: null,
      ...(attachments.length > 0 ? { attachments } : {}),
      ...(worktree ? { worktree } : {}),
      ...(config.account !== undefined ? { account: config.account } : {}),
    };
    if (input.beforeRun) {
      const on = deviceId;
      const route = mutateOn;
      // The engine that created it: a Cloud computer through the home engine, else the link `createChat` took.
      const mutate = (op: Record<string, unknown>) =>
        route !== undefined && placedOn === undefined ? core.callRoute(route, action, "Mutate", op) : core.hostCall(on, action, "Mutate", op);
      try {
        await input.beforeRun({ chatId, deviceId, mutate });
      } catch (error) {
        // Its own words ("Couldn’t name the bug…"), not the session's.
        ownError = error instanceof BackendError ? error : undefined;
        throw error;
      }
    }
    steps.start("agent");
    await sessions.get(chatId).begin(messageId, { text: input.prompt, attachments, config }, { request, fresh: true, state: "sending" });
    steps.finish("agent");
    return { chatId, deviceId };
  } catch (error) {
    stopWatching?.();
    endWatch?.(true);
    sessions.get(chatId).dropPending(messageId);
    undo();
    throw error === ownError && ownError !== undefined ? ownError : core.toError(action, error, host);
  }
}
