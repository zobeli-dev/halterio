import { describe, expect, test } from "bun:test";
import { BackendError } from "../backend";
import { S } from "./data";
import { createDemoBackend, demoOptionsFromQuery } from "./index";
import type { DemoProviderState } from "./providers";

const failure = (p: Promise<unknown>) => p.then(() => undefined, (e: unknown) => e as BackendError);
const demo = (provider?: DemoProviderState) => {
  const b = createDemoBackend({ speed: 0, provider });
  return { b, providers: () => b.cloud.providers.get().data!, computers: () => b.cloud.computers.get().data! };
};

describe("the demo's cloud providers", () => {
  test("?demoProvider= takes the known states", () => {
    expect(demoOptionsFromQuery("?demo=1&demoProvider=refused").provider).toBe("refused");
    expect(demoOptionsFromQuery("?demo=1&demoProvider=x").provider).toBeUndefined();
  });

  test("disconnecting waits for what is in the account, or leaves it there", async () => {
    const { b, providers, computers } = demo();
    const [boat] = providers().connections;
    expect(boat).toMatchObject({ provider: "boat", status: "connected", computers: 1 });
    const left = await failure(b.cloud.disconnectProvider("boat"));
    expect(left?.refusal).toEqual({ code: "machines_left", computers: 1, sandboxes: boat!.sandboxes });
    await b.cloud.disconnectProvider("boat", { forget: true });
    expect(providers()).toMatchObject({ connections: [], defaults: {} });
    expect(computers()).toMatchObject({ available: false, computers: [] });
    b.dispose();
  });

  test("nothing connected: no Cloud computer or its sessions until one is connected and added", async () => {
    const { b, providers, computers } = demo("none");
    expect(computers().available).toBe(false);
    expect(b.workspace.get().devices.some((d) => d.isCloud)).toBe(false);
    expect(b.workspace.get().byId.has(S.bench)).toBe(false);
    expect((await failure(b.cloud.addComputer()))?.refusal?.code).toBe("provider_not_connected");

    expect((await failure(b.cloud.connectProvider("sprites", "a bad key")))?.refusal?.code).toBe("key_rejected");
    await b.cloud.connectProvider("sprites", "good");
    expect(providers().defaults).toEqual({ computers: "cx-demo-sprites", sandboxes: "cx-demo-sprites" });
    expect(computers().available).toBe(true);
    await b.cloud.addComputer();
    expect(computers().computers[0]).toMatchObject({ provider: "sprites", screen: false });
    expect(providers().connections[0]?.computers).toBe(1);
    b.dispose();
  });

  test("a sign-in is pending first, then connected; it mends a connection in place", async () => {
    const { b, providers } = demo("reconnect");
    expect((await failure(b.cloud.startComputer("cc-5e2f8a10")))?.refusal?.code).toBe("provider_needs_reconnect");
    const before = providers().connections[0]!;
    const { flowId, url } = await b.cloud.signInToProvider("boat");
    expect(url).toStartWith("https://");
    expect((await b.cloud.providerSignInState(flowId)).state).toBe("pending");
    let state = "pending";
    for (let i = 0; i < 5 && state === "pending"; i++) state = (await b.cloud.providerSignInState(flowId)).state;
    expect(state).toBe("connected");
    expect(providers().connections[0]).toMatchObject({ id: before.id, status: "connected" });
    await b.cloud.startComputer("cc-5e2f8a10");
    b.dispose();
  });

  test("a provider that refuses says why and where to sort it out", async () => {
    const { b } = demo("refused");
    expect((await failure(b.cloud.startComputer("cc-5e2f8a10")))?.refusal).toMatchObject({ code: "provider_refused", billingUrl: expect.stringContaining("https://boat.dev/") });
    b.dispose();
  });
});
