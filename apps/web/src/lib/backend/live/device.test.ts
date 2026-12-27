import { describe, expect, test } from "bun:test";
import { b64url, InsecureBrowserError, type DeviceKeyProvider } from "../../protocol/device-key";
import { fixedDeviceKeys } from "../../protocol/device-key.fixed";
import { BrowserDevice, type EdgeHttp } from "./device";
import { approvalMessage, joinCode, lockMessage, recoveryKey, revocationMessage, verifyB64, type LockRecord } from "../../protocol/account-lock";
import { userError } from "../errors";

const HOST_KEY = new Uint8Array(32).fill(9);

/** The edge's directory routes, in memory, recording what was asked. */
function fakeDirectory(initial: Record<string, unknown>[] = [], lock?: LockRecord, extra: Record<string, unknown> = {}) {
  const devices = [...initial];
  const calls: { method: string; path: string; body?: unknown }[] = [];
  const state = { lock, extra };
  const edge: EdgeHttp = async (method, path, body) => {
    calls.push({ method, path, body });
    if (method === "GET" && path.split("?")[0] === "/account/devices") return { status: 200, body: { userId: "u1", devices, ...(state.lock ? { lock: state.lock } : {}), ...state.extra } };
    if (method === "POST" && path === "/account/lock") {
      state.lock = (body as { lock: LockRecord }).lock;
      return { status: 200, body: { lock: state.lock, changed: true } };
    }
    const approve = /^\/account\/devices\/([^/]+)\/approve$/.exec(path);
    if (method === "POST" && approve) {
      const d = devices.find((x) => x.deviceId === decodeURIComponent(approve[1]!));
      if (d) d.approvedBy = (body as { approval: unknown }).approval;
      return { status: d ? 200 : 404, body: {} };
    }
    if (method === "POST" && path === "/account/devices") {
      const b = body as Record<string, unknown>;
      const existing = devices.find((d) => d.deviceId === b.deviceId);
      if (existing?.revokedAt) return { status: 409, body: { error: "revoked" } };
      const device = { ...b, addedAt: 1, updatedAt: 1 };
      delete (device as Record<string, unknown>).proof;
      if (existing) Object.assign(existing, device);
      else devices.push(device);
      return { status: 200, body: { device, changed: true } };
    }
    const revoke = /^\/account\/devices\/([^/]+)\/revoke$/.exec(path);
    if (method === "POST" && revoke) {
      const d = devices.find((x) => x.deviceId === decodeURIComponent(revoke[1]!));
      if (d) d.revokedAt = 2;
      return { status: d ? 200 : 404, body: {} };
    }
    return { status: 404, body: {} };
  };
  return { devices, calls, edge, state };
}

const settle = async () => {
  for (let i = 0; i < 20; i++) await Promise.resolve();
};

describe("BrowserDevice", () => {
  test("publishes this browser once with a proof, then reads computers' keys", async () => {
    const keys = fixedDeviceKeys();
    const dir = fakeDirectory([{ deviceId: "mac", kind: "computer", name: "Studio", publicKey: b64url(HOST_KEY) }]);
    const device = new BrowserDevice({ provider: keys, edge: dir.edge, userId: "u1", name: "Chrome on macOS" });
    device.start();
    await settle();
    const mine = await keys.load("u1");
    expect(device.state.get()).toEqual({ status: "ready", deviceId: mine.deviceId });
    const posts = dir.calls.filter((c) => c.method === "POST");
    expect(posts.length).toBe(1);
    expect(posts[0]!.body).toMatchObject({ deviceId: mine.deviceId, kind: "browser", platform: "web", name: "Chrome on macOS", addresses: [] });
    expect(typeof (posts[0]!.body as { proof?: unknown }).proof).toBe("string");
    expect(device.hostKey("mac")).toEqual(HOST_KEY);

    // A second start (a reload) finds it listed and publishes nothing.
    const again = new BrowserDevice({ provider: keys, edge: dir.edge, userId: "u1", name: "Chrome on macOS" });
    again.start();
    await settle();
    expect(dir.calls.filter((c) => c.method === "POST").length).toBe(1);
  });

  test("routes: Direct Link, or nothing for a computer too old for it", async () => {
    const dir = fakeDirectory([{ deviceId: "mac", kind: "computer", publicKey: b64url(HOST_KEY) }]);
    const device = new BrowserDevice({ provider: fixedDeviceKeys(), edge: dir.edge, userId: "u1" });
    device.start();
    const old = await device.route("old-mac", false);
    expect(old.kind).toBe("refuse");
    if (old.kind === "refuse") {
      expect(userError("open the terminal", new Error(old.reason), { deviceName: "Attic" }).message).toBe("Couldn’t open the terminal. Halterio on Attic needs an update.");
    }
    // A Cloud session's machine has no Direct Link; the edge made it and its id.
    expect(await device.route("cloud-s1", false)).toEqual({ kind: "plain" });
    // No row read yet: the listed key decides.
    expect((await device.route("mac", undefined)).kind).toBe("noise");
    const route = await device.route("mac", true);
    expect(route.kind).toBe("noise");
    if (route.kind === "noise") expect(route.hostKey).toEqual(HOST_KEY);
    // Listed nowhere: the directory is read again once, then the link refuses (never plaintext).
    const unknown = await device.route("ghost", true);
    expect(unknown.kind).toBe("refuse");
  });

  test("a browser without WebCrypto X25519 refuses Direct Link computers and says why", async () => {
    const provider: DeviceKeyProvider = { load: async () => Promise.reject(new InsecureBrowserError("X25519: NotSupportedError")), forget: async () => {} };
    const device = new BrowserDevice({ provider, edge: fakeDirectory().edge, userId: "u1" });
    device.start();
    await settle();
    expect(device.state.get()).toEqual({ status: "unsupported" });
    const route = await device.route("mac", true);
    expect(route).toMatchObject({ kind: "refuse" });
    if (route.kind === "refuse") expect(userError("open the terminal", new Error(route.reason)).message).toBe("Couldn’t open the terminal because this browser can’t connect securely. Use a recent version of Chrome, Edge, Firefox or Safari.");
    expect((await device.route("old-mac", false)).kind).toBe("refuse");
  });

  test("sign-out revokes this browser's entry and deletes its keys", async () => {
    const keys = fixedDeviceKeys();
    const dir = fakeDirectory();
    const device = new BrowserDevice({ provider: keys, edge: dir.edge, userId: "u1" });
    device.start();
    await settle();
    const id = (await keys.load("u1")).deviceId;
    const signingKey = b64url((await keys.load("u1")).signingPublic);
    await device.revoke();
    const last = dir.calls.at(-1)!;
    expect(last).toMatchObject({ method: "POST", path: `/account/devices/${id}/revoke`, body: { by: id, admission: 1 } });
    // Signed by this browser: its own revocation, which lets nobody else remove it while the lock is on.
    expect(await verifyB64(signingKey, revocationMessage("u1", id, 1, id), (last.body as { sig: string }).sig)).toBe(true);
    expect(dir.devices.find((d) => d.deviceId === id)?.revokedAt).toBe(2);
    expect(keys.forgotten).toBe(1);
    expect((await keys.load("u1")).deviceId).not.toBe(id);
  });

  test("keys from before they were tied to a user are dropped when this user’s directory doesn’t list them (WB-4)", async () => {
    const { fixedKeys } = await import("../../protocol/device-key.fixed");
    // A provider whose stored keys are unclaimed until forgotten, as browserDeviceKeys loads an old record.
    const old = { ...fixedKeys(crypto.getRandomValues(new Uint8Array(32)), crypto.getRandomValues(new Uint8Array(32))), unclaimed: true };
    const fresh = fixedKeys(crypto.getRandomValues(new Uint8Array(32)), crypto.getRandomValues(new Uint8Array(32)));
    let forgotten = 0;
    const provider: DeviceKeyProvider = { load: async () => (forgotten ? fresh : old), forget: async () => void forgotten++ };
    const dir = fakeDirectory();
    const device = new BrowserDevice({ provider, edge: dir.edge, userId: "u2" });
    device.start();
    await settle();
    expect(forgotten).toBe(1);
    expect(device.deviceId).toBe(fresh.deviceId);
    const posts = dir.calls.filter((c) => c.method === "POST" && c.path === "/account/devices");
    expect(posts.map((p) => (p.body as { deviceId: string }).deviceId)).toEqual([fresh.deviceId]);

    // A directory read that fails claims nothing: the keys stay unclaimed (F1-15).
    const claims: string[] = [];
    const failing = new BrowserDevice({
      provider: { load: async () => old, forget: async () => {}, claim: async (u) => void claims.push(u) },
      edge: async () => ({ status: 503, body: {} }),
      userId: "u1",
    });
    failing.start();
    await settle();
    failing.stop();
    expect(claims).toEqual([]);

    // Listed in this user's directory: they are this user's, kept, and claimed only now.
    let dropped = 0;
    const listed = new BrowserDevice({
      provider: { load: async () => old, forget: async () => void dropped++, claim: async (u) => void claims.push(u) },
      edge: fakeDirectory([{ deviceId: old.deviceId, kind: "browser", publicKey: b64url(old.noise.publicKey) }]).edge,
      userId: "u1",
    });
    listed.start();
    await settle();
    expect(dropped).toBe(0);
    expect(listed.deviceId).toBe(old.deviceId);
    expect(claims).toEqual(["u1"]);
  });

  test("a browser revoked elsewhere is told, from the directory or a `devices` frame", async () => {
    const keys = fixedDeviceKeys();
    const id = (await keys.load("u1")).deviceId;
    const dir = fakeDirectory([{ deviceId: id, kind: "browser", publicKey: b64url((await keys.load("u1")).noise.publicKey), revokedAt: 5 }]);
    let revoked = 0;
    const device = new BrowserDevice({ provider: keys, edge: dir.edge, userId: "u1", onRevoked: () => revoked++ });
    device.start();
    await settle();
    expect(revoked).toBe(1);
    expect(dir.calls.filter((c) => c.method === "POST").length).toBe(0);

    const live = new BrowserDevice({ provider: fixedDeviceKeys(), edge: fakeDirectory().edge, userId: "u1", onRevoked: () => revoked++ });
    live.start();
    await settle();
    const liveId = live.deviceId!;
    live.applyDirectory([{ deviceId: liveId, kind: "browser", publicKey: b64url(HOST_KEY), revokedAt: 9 }]);
    expect(revoked).toBe(2);
  });
});

describe("refusals read as sentences", () => {
  const say = (raw: string, deviceName = "Studio Mac") => userError("open a terminal", new Error(raw), { deviceName }).message;
  test("a missing scope says what to turn on, and where", () => {
    expect(say("OpenTerminal needs the terminal scope")).toBe(
      "Couldn’t open a terminal because this browser isn’t allowed to open terminals on Studio Mac. To allow it, open Settings → Remote access on that computer and turn on Terminal in this browser’s row.",
    );
    expect(say("Mutate createChat on Cloud needs the cloud scope")).toContain("turn on Cloud in this browser’s row");
    expect(say("paired devices can't forward calls to other devices")).toBe("Couldn’t open a terminal because this browser can’t reach Studio Mac through another computer.");
    expect(userError("open a terminal", new Error("SetRemoteAccess is not available to paired devices")).code).toBe("unsupported");
  });
  test("a computer that turns the browser down", () => {
    expect(say("peer mac: unreachable (secure_refused: mac)")).toBe("Couldn’t open a terminal because Studio Mac doesn’t accept this browser yet. Try again in a moment.");
    expect(say("secure_revoked: mac")).toBe("Couldn’t open a terminal because this browser was removed on Studio Mac.");
  });

  test("with account lock on, it dials only approved computers and approves who waits", async () => {
    const keys = fixedDeviceKeys();
    const me = await keys.load("u1");
    const mac = await signer();
    const macEntry = { deviceId: "mac", kind: "computer", name: "Studio", platform: "macos", publicKey: b64url(HOST_KEY), signingKey: mac.signingKey };
    const lock = await signedLock(mac, "mac", 1);
    const macApproval = { deviceId: "mac", generation: 1, sig: await mac.sign(approvalMessage("u1", 1, "mac", macEntry)) };
    const browserEntry = { deviceId: me.deviceId, kind: "browser", name: "Chrome on macOS", platform: "web", publicKey: b64url(me.noise.publicKey), signingKey: b64url(me.signingPublic) };
    const intruder = { deviceId: "intruder", kind: "computer", name: "Spare Mac", platform: "macos", publicKey: b64url(new Uint8Array(32).fill(7)), signingKey: (await signer()).signingKey };
    const phone = { deviceId: "pixel", kind: "phone", name: "Pixel 9", platform: "android", publicKey: b64url(new Uint8Array(32).fill(5)), signingKey: (await signer()).signingKey };
    const dir = fakeDirectory(
      [
        { ...macEntry, approvedBy: macApproval },
        { ...browserEntry, approvedBy: { deviceId: "mac", generation: 1, sig: await mac.sign(approvalMessage("u1", 1, "mac", browserEntry)) } },
        intruder,
        phone,
      ],
      lock,
    );
    const device = new BrowserDevice({ provider: keys, edge: dir.edge, userId: "u1", name: "Chrome on macOS" });
    device.start();
    await settle();
    await waitFor(() => device.lock.get().enabled);
    expect(device.lock.get()).toMatchObject({ enabled: true, approved: true });
    expect(device.lock.get().pending.map((p) => p.deviceId).sort()).toEqual(["intruder", "pixel"]);
    expect(device.lock.get().pending.find((p) => p.deviceId === "pixel")?.joinCode).toBe(joinCode(phone));
    // Settings → Account lists every device, with what the chain says about each.
    const listed = new Map((device.lock.get().devices ?? []).map((d) => [d.deviceId, d]));
    expect([...listed.keys()].sort()).toEqual(["intruder", "mac", me.deviceId, "pixel"].sort());
    expect(listed.get(me.deviceId)).toMatchObject({ self: true, approved: true, kind: "browser", name: "Chrome on macOS" });
    expect(listed.get("mac")).toMatchObject({ self: false, approved: true, platform: "macos" });
    expect(listed.get("pixel")).toMatchObject({ self: false, approved: false, kind: "phone" });
    // An unapproved computer's key is never dialed.
    expect(device.hostKey("mac")).toEqual(HOST_KEY);
    expect(device.hostKey("intruder")).toBeUndefined();
    expect((await device.route("intruder", true)).kind).toBe("refuse");

    // MB-3: the phone's keys change after its code was shown (a swap on the edge): the
    // directory is read again, the code doesn't match, and nothing is signed.
    const shown = joinCode(phone);
    const pixelRow = dir.devices.find((d) => d.deviceId === "pixel")!;
    const genuine = pixelRow.publicKey;
    pixelRow.publicKey = b64url(new Uint8Array(32).fill(6));
    await expect(device.approve("pixel", shown)).rejects.toThrow("keys changed since its code was shown");
    expect(dir.calls.some((c) => c.path === "/account/devices/pixel/approve")).toBe(false);
    pixelRow.publicKey = genuine;
    await device.approve("pixel", shown);
    const posted = dir.calls.find((c) => c.path === "/account/devices/pixel/approve")!.body as { approval: { deviceId: string; generation: number; sig: string } };
    expect(posted.approval).toMatchObject({ deviceId: me.deviceId, generation: 1 });
    expect(await verifyB64(b64url(me.signingPublic), approvalMessage("u1", 1, me.deviceId, phone), posted.approval.sig)).toBe(true);
    await waitFor(() => device.lock.get().pending.length === 1);

    await device.deny("intruder");
    const denied = dir.calls.find((c) => c.path === "/account/devices/intruder/revoke")!.body as { by: string; sig: string };
    expect(await verifyB64(b64url(me.signingPublic), revocationMessage("u1", "intruder", 1, me.deviceId), denied.sig)).toBe(true);

    // Turned off from here: signed by this browser, one step on, and signing in is enough.
    await device.disable();
    const { sig, ...off } = dir.state.lock!;
    expect(off).toEqual({ enabled: false, generation: 1, seq: 2, rootDeviceId: "mac", by: me.deviceId });
    expect(await verifyB64(b64url(me.signingPublic), lockMessage("u1", off), sig)).toBe(true);
    await waitFor(() => !device.lock.get().enabled);
    expect(device.lock.get().pending).toEqual([]);
    await expect(device.disable()).rejects.toThrow("isn’t approved");
    device.stop();
  });

  test("a waiting browser shows its join code, and the recovery code approves it", async () => {
    const keys = fixedDeviceKeys();
    const me = await keys.load("u1");
    const mac = await signer();
    const macEntry = { deviceId: "mac", kind: "computer", publicKey: b64url(HOST_KEY), signingKey: mac.signingKey };
    const code = "GJWCXD5J9GT7C24XVRKZXEC7";
    const recovery = await recoveryKey(code);
    const lock = await signedLock(mac, "mac", 1, recovery.publicKey);
    const dir = fakeDirectory([{ ...macEntry, approvedBy: { deviceId: "mac", generation: 1, sig: await mac.sign(approvalMessage("u1", 1, "mac", macEntry)) } }], lock);
    const device = new BrowserDevice({ provider: keys, edge: dir.edge, userId: "u1", name: "Chrome on macOS" });
    device.start();
    await settle();
    await waitFor(() => device.lock.get().enabled);
    const view = device.lock.get();
    expect(view.approved).toBe(false);
    expect(view.joinCode).toMatch(/^\d{4}-\d{4}-\d{4}-\d{4}$/);
    expect(view.hasRecoveryCode).toBe(true);
    await expect(device.recover("AAAA-AAAA-AAAA-AAAA-AAAA-AAAA")).rejects.toThrow("isn’t right");
    await device.recover("gjwc-xd5j-9gt7-c24x-vrkz-xec7");
    await waitFor(() => device.lock.get().approved);
    device.stop();
  });

  test("a lock record no listed device signed reads as off", async () => {
    const keys = fixedDeviceKeys();
    const stranger = await signer();
    const lock = await signedLock(stranger, "mac", 1);
    const dir = fakeDirectory([{ deviceId: "mac", kind: "computer", publicKey: b64url(HOST_KEY), signingKey: (await signer()).signingKey }], lock);
    const device = new BrowserDevice({ provider: keys, edge: dir.edge, userId: "u1" });
    device.start();
    await settle();
    await settle();
    expect(device.lock.get().enabled).toBe(false);
    expect(device.hostKey("mac")).toEqual(HOST_KEY);
    device.stop();
  });
  // F3-4: a lock turned on by a device this browser didn't see while it was off isn't
  // taken: the browser keeps working as before and asks the person.
  test("holds back a lock turned on by a device it didn't know, until the person accepts it", async () => {
    const keys = fixedDeviceKeys();
    const me = await keys.load("u1");
    const mac = { deviceId: "mac", kind: "computer", name: "Studio", platform: "macos", publicKey: b64url(HOST_KEY), signingKey: (await signer()).signingKey };
    const saved: string[] = [];
    const pinStorage = { load: () => saved.at(-1) ?? null, save: (t: string) => void saved.push(t) };
    const dir = fakeDirectory([mac]);
    const device = new BrowserDevice({ provider: keys, edge: dir.edge, userId: "u1", name: "Chrome on macOS", pinStorage });
    device.start();
    await settle();
    await waitFor(() => saved.length > 0);

    const intruderKey = await signer();
    const intruder = { deviceId: "intruder", kind: "computer", name: "Studio", platform: "macos", publicKey: b64url(new Uint8Array(32).fill(7)), signingKey: intruderKey.signingKey, addedAt: 1764892800000 };
    dir.devices.push({ ...intruder, approvedBy: { deviceId: "intruder", generation: 1, sig: await intruderKey.sign(approvalMessage("u1", 1, "intruder", intruder)) } });
    dir.state.lock = await signedLock(intruderKey, "intruder", 1);
    await device.refresh().catch(() => undefined);
    (device as unknown as { lastRead: number }).lastRead = 0;
    await device.refresh();
    await waitFor(() => device.lock.get().confirm !== undefined);
    const view = device.lock.get();
    expect(view.enabled).toBe(false);
    expect(device.hostKey("mac")).toEqual(HOST_KEY);
    expect(view.confirm!.title).toBe("Account lock was turned on from “Studio”");
    expect(view.confirm!.body).toContain("This browser didn’t know “Studio” (computer) before");
    expect(view.confirm!.body).toContain("joined your account on");
    expect(view.confirm!.body).toContain("Another of your devices is also called “Studio”");

    // A reload keeps the pin: still held back.
    const again = new BrowserDevice({ provider: keys, edge: dir.edge, userId: "u1", name: "Chrome on macOS", pinStorage });
    again.start();
    await settle();
    await waitFor(() => again.lock.get().confirm !== undefined);
    expect(again.lock.get().enabled).toBe(false);
    await expect(again.acceptLock("nope")).rejects.toThrow();
    await again.acceptLock(view.confirm!.sig);
    (again as unknown as { lastRead: number }).lastRead = 0;
    await again.refresh();
    await waitFor(() => again.lock.get().enabled);
    expect(again.hostKey("mac")).toBeUndefined();
    expect(again.lock.get().confirm).toBeUndefined();
    void me;
    device.stop();
    again.stop();
  });

  // Signing in is enough: a server from 0.13.0 or before still offers the lock to a new account.
  test("never turns the lock on by itself", async () => {
    const keys = fixedDeviceKeys();
    const dir = fakeDirectory([], undefined, { lockOffer: "new" });
    const device = new BrowserDevice({ provider: keys, edge: dir.edge, userId: "u1", name: "Chrome on macOS", pinStorage: { load: () => null, save: () => {} } });
    device.start();
    await settle();
    await waitFor(() => device.state.get().status === "ready");
    expect(device.lock.get()).toMatchObject({ enabled: false, pending: [] });
    expect(dir.calls.some((c) => c.path === "/account/lock")).toBe(false);
    device.stop();
  });
});

async function signer(): Promise<{ signingKey: string; sign: (m: string) => Promise<string> }> {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
  return {
    signingKey: b64url(new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey))),
    sign: async (m) => b64url(new Uint8Array(await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, new TextEncoder().encode(m)))),
  };
}

async function signedLock(by: { sign: (m: string) => Promise<string> }, id: string, generation: number, recoveryKey?: string): Promise<LockRecord> {
  const unsigned = { enabled: true, generation, seq: 1, rootDeviceId: id, ...(recoveryKey ? { recoveryKey } : {}), by: id };
  return { ...unsigned, sig: await by.sign(lockMessage("u1", unsigned)) };
}

async function waitFor(condition: () => boolean): Promise<void> {
  for (let i = 0; i < 200 && !condition(); i++) await new Promise((r) => setTimeout(r, 5));
  expect(condition()).toBe(true);
}
