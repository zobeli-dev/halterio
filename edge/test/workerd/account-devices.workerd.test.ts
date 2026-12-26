import { SELF, env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { DeviceDirectory, MAX_DEVICES, proofMessage } from "../../src/account-devices";

/** Dev auth: the bearer `user@org` is that user, signed in to that org. */
const bearer = (user: string, org = "org1") => ({ authorization: `Bearer ${user}@${org}` });
const runner = (user: string) => ({ authorization: `Bearer runner:${user}@org1:cloud-x` });

const b64url = (bytes: ArrayBuffer | Uint8Array): string => {
  const raw = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let text = "";
  for (const b of raw) text += String.fromCharCode(b);
  return btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};
const randomKey = (): string => b64url(crypto.getRandomValues(new Uint8Array(32)));

interface Device {
  deviceId: string;
  kind: "computer" | "phone" | "browser" | "cloud";
  publicKey: string;
  signingKey: string;
  sign: (message: string) => Promise<string>;
}

const newDevice = async (deviceId: string, kind: Device["kind"] = "computer"): Promise<Device> => {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
  const signingKey = b64url((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer);
  return {
    deviceId,
    kind,
    publicKey: randomKey(),
    signingKey,
    sign: async (message) => b64url(await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, new TextEncoder().encode(message)))
  };
};

const entry = async (device: Device, user: string, over: Record<string, unknown> = {}) => ({
  deviceId: device.deviceId,
  kind: device.kind,
  name: "Studio Mac",
  platform: "macos",
  publicKey: device.publicKey,
  signingKey: device.signingKey,
  addresses: ["192.168.1.20:28655"],
  proof: await device.sign(proofMessage(user, device)),
  ...over
});

const publish = (user: string, body: unknown, headers = bearer(user)) =>
  SELF.fetch("https://edge.test/account/devices", {
    method: "POST",
    headers: { ...headers, "content-type": "application/json" },
    body: JSON.stringify(body)
  });
const list = async (user: string) => {
  const res = await SELF.fetch("https://edge.test/account/devices", { headers: bearer(user) });
  expect(res.status).toBe(200);
  return (await res.json()) as { userId: string; devices: (Record<string, unknown> & { deviceId: string })[] };
};
const revoke = (user: string, id: string, headers = bearer(user), body: unknown = {}) =>
  SELF.fetch(`https://edge.test/account/devices/${id}/revoke`, {
    method: "POST",
    headers: { ...headers, "content-type": "application/json" },
    body: JSON.stringify(body)
  });
const user = () => `dir-${crypto.randomUUID().slice(0, 8)}`;

describe("account device directory", () => {
  it("lists what a device publishes with a valid proof; republishing is a no-op", async () => {
    const u = user();
    const mac = await newDevice("mac-1");
    expect(await list(u)).toEqual({ userId: u, devices: [] });
    const first = await publish(u, await entry(mac, u));
    expect(first.status, await first.clone().text()).toBe(200);
    expect(await first.json()).toMatchObject({ changed: true, device: { deviceId: "mac-1", kind: "computer", publicKey: mac.publicKey } });
    const again = await publish(u, await entry(mac, u));
    expect(await again.json()).toMatchObject({ changed: false });
    // A new name or address is a change; the keys stay.
    const renamed = await publish(u, await entry(mac, u, { name: "Work Mac", addresses: [] }));
    expect(await renamed.json()).toMatchObject({ changed: true, device: { name: "Work Mac", addresses: [] } });
    const listed = (await list(u)).devices;
    expect(listed).toHaveLength(1);
    expect(listed[0]).toMatchObject({ deviceId: "mac-1", name: "Work Mac", signingKey: mac.signingKey });
    expect(listed[0]!.proof).toBeUndefined();
  });

  it("refuses a proof that doesn't bind this user, this id, kind and keys", async () => {
    const u = user();
    const mac = await newDevice("mac-1");
    const cases: Record<string, unknown>[] = [
      // Signed for another account: useless here.
      await entry(mac, u, { proof: await mac.sign(proofMessage("someone-else", mac)) }),
      // Signed for another id, kind or key.
      await entry(mac, u, { deviceId: "mac-2" }),
      await entry(mac, u, { kind: "phone" }),
      await entry(mac, u, { publicKey: randomKey() }),
      // By another signing key.
      await entry(mac, u, { signingKey: (await newDevice("x")).signingKey }),
      await entry(mac, u, { proof: undefined })
    ];
    for (const body of cases) {
      const res = await publish(u, body);
      expect(res.status, JSON.stringify(body)).toBe(400);
    }
    expect((await list(u)).devices).toEqual([]);
    // Malformed fields are refused before any check.
    for (const over of [{ deviceId: "a/b" }, { publicKey: "short" }, { addresses: "x" }, { addresses: Array(9).fill("a:1") }]) {
      expect((await publish(u, await entry(mac, u, over))).status).toBe(400);
    }
  });

  it("lists a browser (the web app) like any device", async () => {
    const u = user();
    const chrome = await newDevice("browser-0123456789abcdef", "browser");
    const res = await publish(u, await entry(chrome, u, { name: "Chrome on macOS", platform: "web", addresses: [] }));
    expect(res.status, await res.clone().text()).toBe(200);
    expect((await list(u)).devices).toMatchObject([{ deviceId: "browser-0123456789abcdef", kind: "browser", name: "Chrome on macOS", platform: "web" }]);
    // Its proof binds the kind: the same keys can't be listed as a computer.
    const other = await newDevice("browser-fedcba9876543210", "browser");
    const lying = await publish(u, { ...(await entry(other, u)), kind: "computer" });
    expect(lying.status).toBe(400);
  });

  it("keeps each user's devices apart", async () => {
    const [a, b] = [user(), user()];
    const mac = await newDevice("mac-1");
    expect((await publish(a, await entry(mac, a))).status).toBe(200);
    expect((await list(b)).devices).toEqual([]);
    // The same entry posted by another user doesn't verify there.
    expect((await publish(b, await entry(mac, a))).status).toBe(400);
    // Another org of the same user is the same directory: devices are the user's.
    const otherOrg = await SELF.fetch("https://edge.test/account/devices", { headers: bearer(a, "org2") });
    expect(((await otherOrg.json()) as { devices: unknown[] }).devices).toHaveLength(1);
    // Revoking another user's device id finds nothing.
    expect((await revoke(b, "mac-1")).status).toBe(404);
    expect((await list(a)).devices[0]!.revokedAt).toBeUndefined();
  });

  it("pins keys: an id keeps its keys and a key keeps its id", async () => {
    const u = user();
    const mac = await newDevice("mac-1");
    expect((await publish(u, await entry(mac, u))).status).toBe(200);
    const impostor = await newDevice("mac-1");
    const swapped = await publish(u, await entry(impostor, u));
    expect(swapped.status).toBe(409);
    expect(((await swapped.json()) as { error: string }).error).toBe("key_changed");
    const copy = { ...(await newDevice("mac-2")), publicKey: mac.publicKey };
    const reused = await publish(u, await entry(copy, u));
    expect(reused.status).toBe(409);
    expect(((await reused.json()) as { error: string }).error).toBe("key_in_use");
    expect((await list(u)).devices.map((d) => d.publicKey)).toEqual([mac.publicKey]);
  });

  it("revokes by the user's bearer or the device itself, and a revoked id stays revoked", async () => {
    const u = user();
    const phone = await newDevice("phone-1", "phone");
    const mac = await newDevice("mac-1");
    await publish(u, await entry(phone, u, { platform: "ios" }));
    await publish(u, await entry(mac, u));
    const res = await revoke(u, "phone-1", bearer(u), { by: "mac-1" });
    expect(res.status).toBe(200);
    expect(await res.json()).toMatchObject({ changed: true, device: { deviceId: "phone-1", revokedBy: "mac-1", addresses: [] } });
    expect((await revoke(u, "phone-1")).status).toBe(200);
    expect((await revoke(u, "nobody")).status).toBe(404);
    const back = await publish(u, await entry(phone, u, { platform: "ios" }));
    expect(back.status).toBe(409);
    expect(((await back.json()) as { error: string }).error).toBe("revoked");
    // Its keys can't come back under another id either.
    expect((await publish(u, await entry({ ...phone, deviceId: "phone-2" }, u))).status).toBe(409);
    const listed = (await list(u)).devices;
    expect(listed.find((d) => d.deviceId === "phone-1")?.revokedAt).toBeGreaterThan(0);
    expect(listed.find((d) => d.deviceId === "mac-1")?.revokedAt).toBeUndefined();
  });

  it("refuses runner bearers and Cloud entries from a bearer", async () => {
    const u = user();
    const mac = await newDevice("mac-1");
    expect((await SELF.fetch("https://edge.test/account/devices", { headers: runner(u) })).status).toBe(403);
    expect((await publish(u, await entry(mac, u), runner(u))).status).toBe(403);
    await publish(u, await entry(mac, u));
    expect((await revoke(u, "mac-1", runner(u))).status).toBe(403);
    const cloud = await newDevice("cloud-1", "cloud");
    expect((await publish(u, await entry(cloud, u))).status).toBe(400);
    expect((await list(u)).devices.map((d) => [d.deviceId, d.revokedAt])).toEqual([["mac-1", undefined]]);
  });

  it(`keeps at most ${MAX_DEVICES} live devices per user`, async () => {
    const u = user();
    // Straight into the directory: the route's rate limit would stop a burst
    // this size first (F3-1).
    const stub = env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`acct1/${u}`));
    const keys = [];
    for (let i = 0; i < MAX_DEVICES; i++) keys.push(await newDevice(`d-${i}`));
    await runInDurableObject(stub, (_i, state) => {
      const directory = new DeviceDirectory(state.storage.sql);
      for (const d of keys) {
        const added = directory.publish({ deviceId: d.deviceId, kind: d.kind, name: d.deviceId, platform: "", publicKey: d.publicKey, signingKey: d.signingKey, addresses: [] }, Date.now());
        expect(added.ok).toBe(true);
      }
    });
    const over = await publish(u, await entry(await newDevice("one-more"), u));
    expect(over.status).toBe(429);
    // Removing one makes room.
    expect((await revoke(u, "d-0")).status).toBe(200);
    expect((await publish(u, await entry(await newDevice("one-more"), u))).status).toBe(200);
  });

  it("pushes changes to the registry sockets that watch the directory", async () => {
    const u = user();
    const socket = async (watch: boolean) => {
      const res = await SELF.fetch("https://edge.test/registry/org1/ws?device=mac-1", {
        headers: { ...bearer(u), upgrade: "websocket" }
      });
      expect(res.status).toBe(101);
      const ws = res.webSocket!;
      ws.accept();
      const frames: Record<string, unknown>[] = [];
      ws.addEventListener("message", (event) => frames.push(JSON.parse(event.data as string)));
      ws.send(JSON.stringify({ t: "hello", cursor: null, device: "mac-1", ...(watch ? { watch: ["devices"] } : {}) }));
      await expect.poll(() => frames.some((f) => f.t === "state")).toBe(true);
      return frames;
    };
    // The directory learns which registry rooms to push to from the calls.
    await list(u);
    const watching = await socket(true);
    const deaf = await socket(false);
    const phone = await newDevice("phone-1", "phone");
    expect((await publish(u, await entry(phone, u))).status).toBe(200);
    await expect.poll(() => watching.filter((f) => f.t === "devices").length).toBe(1);
    expect(watching.find((f) => f.t === "devices")).toMatchObject({ devices: [{ deviceId: "phone-1" }] });
    // A no-op publish pushes nothing; a revoke does.
    await publish(u, await entry(phone, u));
    await revoke(u, "phone-1");
    await expect.poll(() => watching.filter((f) => f.t === "devices").length).toBe(2);
    // Older clients never see the new frame (they'd redial on it).
    expect(deaf.some((f) => f.t === "devices")).toBe(false);
  });
});
