/**
 * The SandboxProvider contract (src/cloud/sandbox-provider.ts), run against
 * every provider: Boat (over the same fake Boat HTTP API the workerd tier
 * uses) and the in-memory fake. A new provider joins this list, over a fake
 * of its own HTTP API.
 */
import { describe, expect, it } from "vitest";
import { BoatProvider } from "../../src/cloud/providers/boat";
import { DaytonaProvider } from "../../src/cloud/providers/daytona";
import type { ProviderFetch } from "../../src/cloud/providers/http";
import { FakeCloud, FakeProvider } from "../../src/cloud/providers/fake";
import { FreestyleProvider } from "../../src/cloud/providers/freestyle";
import { RailwayProvider } from "../../src/cloud/providers/railway";
import { SpritesProvider } from "../../src/cloud/providers/sprites";
import { FIXED_PORTS } from "../../src/cloud/sandboxes";
import { SandboxError, providerMachineName, type CreateSandbox, type SandboxProvider, type SandboxState } from "../../src/cloud/sandbox-provider";
import { createBoatFake } from "../workerd/boat-fake";
import { FakeDaytona } from "./daytona-fake";
import { FakeFreestyle } from "./freestyle-fake";
import { FakeRailway } from "./railway-fake";
import { FakeSprites } from "./sprites-fake";

/** One provider's service, seen with three credentials. */
interface Service {
  readonly mine: SandboxProvider;
  /** Another person's account there. */
  readonly theirs: SandboxProvider;
  /** A credential the provider doesn't take. */
  readonly revoked: SandboxProvider;
}

const boatService = (): Service => {
  const api = createBoatFake();
  const fetch: ProviderFetch = async (input, init) => (await api(new Request(input, init) as never)) as unknown as Response;
  const as = (apiKey: string) => new BoatProvider({ apiKey, base: "https://boat.test/api/v1", fetch });
  return { mine: as("boat_ada"), theirs: as("boat_bob"), revoked: as("nonsense") };
};

const fakeService = (): Service => {
  const cloud = new FakeCloud();
  const as = (token: string) => new FakeProvider(token, undefined, cloud);
  return { mine: as("fake_ada"), theirs: as("fake_bob"), revoked: as("fake_revoked") };
};

const spritesService = (): Service => {
  const api = new FakeSprites({ fm2_ada: "ada-org", fm2_bob: "bob-org" });
  const as = (token: string) => new SpritesProvider({ token, fetch: api.fetch });
  return { mine: as("fm2_ada"), theirs: as("fm2_bob"), revoked: as("nonsense") };
};

const freestyleService = (): Service => {
  const api = new FakeFreestyle(["key_ada", "key_bob"]);
  const as = (apiKey: string) => new FreestyleProvider({ apiKey, fetch: api.fetch, wait: async () => undefined });
  return { mine: as("key_ada"), theirs: as("key_bob"), revoked: as("nonsense") };
};

const railwayService = (): Service => {
  const api = new FakeRailway()
    .account("rw_ada", "ada@example.com", { id: "ws-ada", name: "Ada", plan: "HOBBY" })
    .account("rw_bob", "bob@example.com", { id: "ws-bob", name: "Bob", plan: "HOBBY" });
  const as = (token: string, workspace?: string) => new RailwayProvider({ token, workspace, fetch: api.fetch, sleep: async () => undefined });
  return { mine: as("rw_ada", "ws-ada"), theirs: as("rw_bob", "ws-bob"), revoked: as("nonsense", "ws-ada") };
};

const daytonaService = (): Service => {
  const api = new FakeDaytona().key("dtn_ada", "Ada", "Default").key("dtn_bob", "Bob", "Default-2");
  const as = (apiKey: string) => new DaytonaProvider({ apiKey, fetch: api.fetch });
  return { mine: as("dtn_ada"), theirs: as("dtn_bob"), revoked: as("nonsense") };
};

const services: [string, () => Service][] = [
  ["boat", boatService],
  ["sprites", spritesService],
  ["freestyle", freestyleService],
  ["railway", railwayService],
  ["daytona", daytonaService],
  ["fake", fakeService]
];

const settle = async (provider: SandboxProvider, id: string, want: SandboxState) => {
  let state: SandboxState = "provisioning";
  for (let i = 0; i < 5 && state !== want; i++) state = (await provider.get(id)).state;
  return state;
};

const KEY = "cc-00000000-0000-0000-0000-000000000000-1";

/** A create as the workflows make one (workflows.ts `newMachine`). */
const requestFor = (provider: SandboxProvider): CreateSandbox => ({
  idempotencyKey: KEY,
  name: providerMachineName(KEY),
  env: provider.capabilities.createEnv ? { HALTERIO_X: "1" } : {},
  machine: provider.capabilities.sizes[0]!.id,
  ttlSeconds: 7200,
  ports: provider.capabilities.ports === "fixed" ? FIXED_PORTS : [],
  labels: { halterio: "computer", "halterio-id": "cc-00000000-0000-0000-0000-000000000000" },
  base: true
});

describe.each(services)("%s provider contract", (_name, make) => {
  it("creates idempotently, runs, stops, resumes and deletes", async () => {
    const { mine: provider } = make();
    const { sandboxId } = await provider.create(requestFor(provider));
    expect((await provider.create(requestFor(provider))).sandboxId).toBe(sandboxId);

    expect(await settle(provider, sandboxId, "ready")).toBe("ready");
    expect((await provider.exec(sandboxId, { command: "true", timeoutSeconds: 10 })).exitCode).toBe(0);
    await provider.extendTtl(sandboxId, 3600);
    const url = await provider.hostPort(sandboxId, 3000);
    expect(url).toMatch(/^https:\/\/[^?]+$/);
    expect(await provider.hostPort(sandboxId, 3000)).toBe(url);

    await provider.stop(sandboxId);
    expect(await settle(provider, sandboxId, "stopped")).toBe("stopped");
    await provider.resume(sandboxId, { ttlSeconds: 7200 });
    expect(await settle(provider, sandboxId, "ready")).toBe("ready");

    await provider.stop(sandboxId);
    await settle(provider, sandboxId, "stopped");
    await provider.delete(sandboxId);
    expect((await provider.get(sandboxId)).state).toBe("deleted");
    await expect(provider.delete(sandboxId)).rejects.toMatchObject({ kind: "notFound" });
  });

  it("finds the machine of a create whose answer was lost, and makes none", async () => {
    const { mine, theirs } = make();
    const { idempotencyKey, name, labels } = requestFor(mine);
    const key = { idempotencyKey, name, labels };
    expect(await mine.lookup(key)).toBeUndefined();
    const { sandboxId } = await mine.create(requestFor(mine));
    expect(await mine.lookup(key)).toBe(sandboxId);
    const next = `${KEY.slice(0, -1)}2`;
    expect(await mine.lookup({ idempotencyKey: next, name: providerMachineName(next), labels })).toBeUndefined();
    expect(await theirs.lookup(key)).toBeUndefined();
    await mine.delete(sandboxId);
    expect(await mine.lookup(key)).toBeUndefined();
  });

  it("reports unknown machines as deleted / notFound", async () => {
    const { mine } = make();
    expect((await mine.get("bx_zzzzzzzz")).state).toBe("deleted");
    await expect(mine.stop("bx_zzzzzzzz")).rejects.toMatchObject({ kind: "notFound" });
  });

  it("sees only its own account's machines", async () => {
    const { mine, theirs } = make();
    const { sandboxId } = await mine.create(requestFor(mine));
    expect((await theirs.get(sandboxId)).state).toBe("deleted");
    await expect(theirs.delete(sandboxId)).rejects.toMatchObject({ kind: "notFound" });
    // The same key in another account is another machine.
    expect((await theirs.create(requestFor(theirs))).sandboxId).not.toBe(sandboxId);
    expect(await settle(mine, sandboxId, "ready")).toBe("ready");
  });

  it("tells a rejected credential from a missing machine", async () => {
    const { mine, revoked } = make();
    const { sandboxId } = await mine.create(requestFor(mine));
    for (const ask of [() => revoked.get(sandboxId), () => revoked.delete(sandboxId), () => revoked.create(requestFor(revoked))]) {
      const error = await ask().catch((e: unknown) => e);
      expect(error).toBeInstanceOf(SandboxError);
      expect(error).toMatchObject({ kind: "auth" });
    }
  });
});
