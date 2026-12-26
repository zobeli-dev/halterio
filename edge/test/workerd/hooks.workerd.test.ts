/**
 * Outside calls to webhooks (src/cloud/hooks.ts, H15 / HB1) against real
 * CloudAccount/CloudIndex DOs, real computer Workflows and the Boat fake.
 * The switch is off for this tier's routes, as on every deployment; a
 * request with `x-test-hooks-intake: on` turns it on (fixture.ts). The
 * Durable Objects see it on (vitest.workerd.config.ts) unless a test turns
 * it off in one (`switchOff`).
 */
import { SELF, env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { cloudIndexStub } from "../../src/cloud/cloud-index";
import { handleHookPublicRoute } from "../../src/cloud/hook-routes";
import { HOOK_RETENTION_MS, HOOK_WAKES_PER_DAY, MAX_HOOK_BODY, OUTCOME_NO_HOOK, OUTCOME_OUTDATED } from "../../src/cloud/hooks";
import { cloudAccountName } from "../../src/cloud/policy";
import { boatControl, boatKey, boatState, call, connectBoat, newUser, userBearer, type TestUser } from "./cloud-helpers";

const DAY = 86_400_000;
const ON = { "x-test-hooks-intake": "on" };
const hookId = () => `whk_${crypto.randomUUID().replace(/-/g, "")}`;

interface Computer {
  id: string;
  state: string;
  sandbox?: { provider: string; id: string };
}
interface HookCall {
  id: string;
  hookId: string;
  receivedAt: number;
  bytes: number;
  event?: string;
  state: string;
  outcome?: string;
  doneAt?: number;
}

const computers = async (u: TestUser) =>
  ((await (await call("GET", `/cloud/${u.orgId}/computers`, userBearer(u))).json()) as { computers: Computer[] }).computers;

const waitFor = async (u: TestUser, id: string, state: string) => {
  await expect.poll(async () => (await computers(u)).find((c) => c.id === id)?.state ?? "gone", { timeout: 15_000, interval: 50 }).toBe(state);
  return (await computers(u)).find((c) => c.id === id)!;
};

/** A person with a running Cloud computer. */
const withComputer = async () => {
  const u = newUser("hk");
  await connectBoat(u);
  const added = await call("POST", `/cloud/${u.orgId}/computers`, userBearer(u), {});
  expect(added.status, await added.clone().text()).toBe(200);
  const { id } = (await added.json()) as Computer;
  const ready = await waitFor(u, id, "ready");
  return { u, id, sandboxId: ready.sandbox!.id };
};

const register = (u: TestUser, computerId: string, hook: string, headers: Record<string, string> = ON) =>
  call("PUT", `/cloud/${u.orgId}/computers/${computerId}/hooks/${hook}`, userBearer(u), undefined, headers);

const send = (hook: string, body: BodyInit | null, headers: Record<string, string> = {}, on = true) =>
  SELF.fetch(`https://edge.test/hooks/${hook}`, { method: "POST", headers: { ...(on ? ON : {}), ...headers }, body });

const listed = async (u: TestUser) =>
  (await (await call("GET", `/cloud/${u.orgId}/hooks`, userBearer(u), undefined, ON)).json()) as {
    hooks: { hookId: string; computerId: string; url: string }[];
    calls: HookCall[];
  };

const account = (u: TestUser) => env.CLOUD_ACCOUNTS!.get(env.CLOUD_ACCOUNTS!.idFromName(cloudAccountName(u.orgId, u.userId)));

type Account = { acct: { nextHookAt?: number }; alarm(): Promise<void>; computers: Map<string, { state: string }> };

/** Run the account's alarm now, as when the hand-over is due. */
const alarmNow = (u: TestUser) =>
  runInDurableObject(account(u), async (instance, state) => {
    const self = instance as unknown as Account;
    if (self.acct.nextHookAt !== undefined) self.acct.nextHookAt = 0;
    state.storage.sql.exec("UPDATE hook_calls SET next_at = 0 WHERE state = 'waiting'");
    await self.alarm();
    return self.acct.nextHookAt;
  });

/** Every `deliver` command the machine ran, and the body its pieces carry. */
const handOvers = async (sandboxId: string, callId: string) => {
  const commands = (await boatState()).calls
    .filter((c) => c.sandboxId === sandboxId && c.path.endsWith("/commands"))
    .map((c) => String((c.body as { command?: unknown } | undefined)?.command ?? ""))
    .filter((c) => c.includes(`halterio-hook-${callId}"`));
  // The first try's pieces (a retry writes them all again).
  const first = commands.findIndex((c) => c.includes("halterio automations deliver "));
  const pieces = commands
    .slice(0, first + 1)
    .map((c) => /printf %s '([A-Za-z0-9+/=]*)'/.exec(c)![1]!)
    .join("");
  const body = Uint8Array.from(atob(pieces), (ch) => ch.charCodeAt(0));
  return { commands, delivers: commands.filter((c) => c.includes("halterio automations deliver ")), body };
};

const storedBodies = (u: TestUser) =>
  runInDurableObject(account(u), (_i, state) =>
    [...state.storage.sql.exec("SELECT id, body IS NULL AS gone, headers IS NULL AS no_headers FROM hook_calls")].map((r) => ({
      id: r.id as string,
      gone: r.gone === 1,
      noHeaders: r.no_headers === 1
    }))
  );

describe("outside calls, switched off (the default)", () => {
  it("answer 404 everywhere: the call, the list, registering", async () => {
    const { u, id } = await withComputer();
    const hook = hookId();
    // Off: a hook that would exist when on is still just "not found".
    expect((await register(u, id, hook, {})).status).toBe(404);
    expect((await register(u, id, hook)).status).toBe(200);
    const off = await send(hook, "{}", {}, false);
    expect(off.status).toBe(404);
    expect(await off.json()).toEqual({ error: "not_found", message: "Not found." });
    expect((await send(hookId(), "{}", {}, false)).status).toBe(404);
    expect((await call("GET", `/cloud/${u.orgId}/hooks`, userBearer(u))).status).toBe(404);
    expect((await call("DELETE", `/cloud/${u.orgId}/computers/${id}/hooks/${hook}`, userBearer(u))).status).toBe(404);
    // Nothing was kept from the call made while off.
    expect((await listed(u)).calls).toEqual([]);
  });
});

describe("outside calls, switched on", () => {
  it("reach the computer through `halterio automations deliver`, body and signature intact", async () => {
    const { u, id, sandboxId } = await withComputer();
    const hook = hookId();
    const registered = await register(u, id, hook);
    expect(registered.status, await registered.clone().text()).toBe(200);
    expect(await registered.json()).toMatchObject({ hookId: hook, computerId: id, url: `https://edge.test/hooks/${hook}` });

    const body = new Uint8Array(100_000).map((_, i) => (i * 13) % 256);
    const sent = await send(hook, body, {
      authorization: "Bearer not-for-the-computer",
      cookie: "session=1",
      "x-hub-signature-256": "sha256=abc123",
      "x-github-event": "issue_comment",
      "x-github-delivery": "gh-delivery-1",
      "content-type": "application/octet-stream"
    });
    expect(sent.status, await sent.clone().text()).toBe(202);
    const { id: callId } = (await sent.json()) as { id: string };
    // Listed at once (the account's alarm may already be handing it over).
    expect((await listed(u)).calls).toMatchObject([{ id: callId, hookId: hook, bytes: 100_000, event: "issue_comment" }]);

    // The alarm hands it over; the next look is when its record is forgotten.
    expect(await alarmNow(u)).toBeGreaterThan(Date.now() + HOOK_RETENTION_MS - DAY);
    const { commands, delivers, body: carried } = await handOvers(sandboxId, callId);
    expect(commands.length).toBe(3);
    expect(carried).toEqual(body);
    expect(delivers).toHaveLength(1);
    expect(delivers[0]).toContain(`halterio automations deliver ${hook} --body-file "$d/body"`);
    expect(delivers[0]).toContain(`--header 'X-Hub-Signature-256: sha256=abc123'`);
    expect(delivers[0]).toContain(`--header 'X-GitHub-Delivery: gh-delivery-1'`);
    for (const c of commands) {
      expect(c).not.toContain("not-for-the-computer");
      expect(c).not.toContain("session=1");
    }
    const [done] = (await listed(u)).calls;
    expect(done).toMatchObject({ id: callId, state: "delivered", outcome: "Ran: run r_fake" });
    // The body and headers are gone once the computer has them.
    expect(await storedBodies(u)).toEqual([{ id: callId, gone: true, noHeaders: true }]);

    // GitHub retrying the same delivery: taken, not kept twice.
    const again = await send(hook, body, { "x-github-delivery": "gh-delivery-1" });
    expect(again.status).toBe(200);
    expect(await again.json()).toEqual({ received: true, id: callId, duplicate: true });
    expect((await listed(u)).calls).toHaveLength(1);
  });

  it("keep their owners in the one CloudIndex", async () => {
    const { u, id } = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    expect(await cloudIndexStub(env)!.hookOwner(hook)).toEqual({ orgId: u.orgId, userId: u.userId });
  });

  it("refuse what they can't take, and keep nothing of it", async () => {
    const { u, id } = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    expect((await send(hookId(), "{}")).status).toBe(404);
    expect((await send("whk_short", "{}")).status).toBe(404);
    expect((await SELF.fetch(`https://edge.test/hooks/${hook}`, { headers: ON })).status).toBe(405);
    const big = await send(hook, new Uint8Array(MAX_HOOK_BODY + 1));
    expect(big.status).toBe(413);
    expect((await send(hook, new Uint8Array(MAX_HOOK_BODY))).status).toBe(202);
    expect((await listed(u)).calls).toHaveLength(1);
  });

  it("start a stopped computer first, then hand over once it's up", async () => {
    const { u, id, sandboxId } = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    expect((await call("POST", `/cloud/${u.orgId}/computers/${id}/stop`, userBearer(u))).status).toBe(200);
    await waitFor(u, id, "stopped");

    const sent = await send(hook, '{"action":"opened"}', { "content-type": "application/json" });
    expect(sent.status, await sent.clone().text()).toBe(202);
    const { id: callId } = (await sent.json()) as { id: string };
    await waitFor(u, id, "ready");
    const ledger = await runInDurableObject(account(u), (_i, state) =>
      [...state.storage.sql.exec("SELECT event, detail FROM ledger WHERE chat_id = ? ORDER BY seq", id)].map((r) => `${r.event}: ${r.detail ?? ""}`)
    );
    expect(ledger).toContain("wake: webhook");
    // Ready brought the hand-over forward: the account's own alarm does it.
    await expect.poll(async () => (await listed(u)).calls[0]?.state, { timeout: 10_000, interval: 50 }).toBe("delivered");
    expect(new TextDecoder().decode((await handOvers(sandboxId, callId)).body)).toBe('{"action":"opened"}');
  });

  it("try again when the computer doesn't answer, and stop on the computer's own verdict", async () => {
    const { u, id, sandboxId } = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    const set = (deliver: { exitCode: number; stdout: string; stderr?: string }) => boatControl("__set", { sandboxId, deliver });

    await set({ exitCode: 1, stdout: "", stderr: "Error: no engine listening on 127.0.0.1:27640 — is halterio running?" });
    const { id: first } = (await (await send(hook, "one")).json()) as { id: string };
    const next = await alarmNow(u);
    expect(next).toBeGreaterThan(Date.now() + 20_000);
    expect((await listed(u)).calls[0]).toMatchObject({ id: first, state: "waiting" });

    await set({ exitCode: 1, stdout: "Refused: the signature doesn’t match\n" });
    await alarmNow(u);
    expect((await listed(u)).calls[0]).toMatchObject({ id: first, state: "failed", outcome: "Refused: the signature doesn’t match" });
    // Tried until the computer answered; nothing after its verdict.
    const tries = (await handOvers(sandboxId, first)).delivers.length;
    expect(tries).toBeGreaterThanOrEqual(2);
    await alarmNow(u);
    expect((await handOvers(sandboxId, first)).delivers).toHaveLength(tries);

    // An engine from before webhooks: no use trying again.
    await set({ exitCode: 2, stdout: "", stderr: "error: unrecognized subcommand 'deliver'" });
    const { id: second } = (await (await send(hook, "two")).json()) as { id: string };
    expect(await alarmNow(u)).toBeGreaterThan(Date.now() + HOOK_RETENTION_MS - DAY);
    expect((await listed(u)).calls.find((c) => c.id === second)).toMatchObject({ state: "failed", outcome: OUTCOME_OUTDATED });
    expect((await storedBodies(u)).every((r) => r.gone)).toBe(true);
  });

  it("belong to one account; removing one drops what waits for it", async () => {
    const { u, id } = await withComputer();
    const other = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    const taken = await register(other.u, other.id, hook);
    expect(taken.status).toBe(409);
    expect(((await taken.json()) as { error: string }).error).toBe("hook_taken");
    // Not another person's computer either.
    expect((await register(other.u, id, hookId())).status).toBe(404);

    await boatControl("__set", { sandboxId: (await computers(u))[0]!.sandbox!.id, deliver: { exitCode: 1, stdout: "", stderr: "down" } });
    expect((await send(hook, "waits")).status).toBe(202);
    const removed = await call("DELETE", `/cloud/${u.orgId}/computers/${id}/hooks/${hook}`, userBearer(u), undefined, ON);
    expect(await removed.json()).toEqual({ removed: true });
    expect((await listed(u)).calls[0]).toMatchObject({ state: "failed", outcome: "The webhook was removed" });
    expect((await storedBodies(u)).every((r) => r.gone)).toBe(true);
    expect((await send(hook, "after")).status).toBe(404);
    // Free again: the other person may take it now.
    expect((await register(other.u, other.id, hook)).status).toBe(200);
  });

  it("forget a webhook its computer no longer has, so its URL starts nothing", async () => {
    const { u, id, sandboxId } = await withComputer();
    const other = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    // The automation was deleted on the computer: the engine doesn't know the hook.
    await boatControl("__set", { sandboxId, deliver: { exitCode: 1, stdout: "", stderr: "Error: No automation has that webhook" } });
    const { id: callId } = (await (await send(hook, "x")).json()) as { id: string };
    await alarmNow(u);
    expect((await listed(u)).calls.find((c) => c.id === callId)).toMatchObject({ state: "failed", outcome: OUTCOME_NO_HOOK });
    expect((await listed(u)).hooks).toEqual([]);
    // The next call is refused, and the computer, stopped now, stays so.
    expect((await call("POST", `/cloud/${u.orgId}/computers/${id}/stop`, userBearer(u))).status).toBe(200);
    await waitFor(u, id, "stopped");
    expect((await send(hook, "again")).status).toBe(404);
    expect((await computers(u)).find((c) => c.id === id)!.state).toBe("stopped");
    // Unbound from CloudIndex too.
    expect((await register(other.u, other.id, hook)).status).toBe(200);
  });

  it("can't start a computer whose cloud provider no longer accepts Halterio", async () => {
    const { u, id } = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    // Stopped, and its key revoked at Boat: refused rather than kept.
    expect((await call("POST", `/cloud/${u.orgId}/computers/${id}/stop`, userBearer(u))).status).toBe(200);
    await waitFor(u, id, "stopped");
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u)] });
    await runInDurableObject(account(u), (instance) =>
      (instance as unknown as { connections: { doubt(id: string): Promise<void>; defaultFor(use: string): { id: string } } }).connections.doubt(
        (instance as unknown as { connections: { defaultFor(use: string): { id: string } } }).connections.defaultFor("computers").id
      )
    );
    const refused = await send(hook, "x");
    expect(refused.status).toBe(503);
    expect(((await refused.json()) as { error: string }).error).toBe("cant_start");
    expect((await listed(u)).calls).toEqual([]);
  });

  it(`start a stopped computer at most ${HOOK_WAKES_PER_DAY} times a day`, async () => {
    const { u, id } = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    expect((await call("POST", `/cloud/${u.orgId}/computers/${id}/stop`, userBearer(u))).status).toBe(200);
    await waitFor(u, id, "stopped");
    await runInDurableObject(account(u), (_i, state) => {
      for (let i = 0; i < HOOK_WAKES_PER_DAY; i++) state.storage.sql.exec("INSERT INTO hook_wakes (at) VALUES (?)", Date.now() - i * 60_000);
    });
    const refused = await send(hook, "x");
    expect(refused.status).toBe(503);
    expect(((await refused.json()) as { message: string }).message).toContain("too often today");
    expect((await computers(u))[0]!.state).toBe("stopped");
  });

  it("take a failed call again when the sender redelivers it", async () => {
    const { u, id, sandboxId } = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    await boatControl("__set", { sandboxId, deliver: { exitCode: 2, stdout: "", stderr: "error: unrecognized subcommand 'deliver'" } });
    const first = await send(hook, "x", { "x-github-delivery": "gh-redeliver" });
    const { id: failed } = (await first.json()) as { id: string };
    await alarmNow(u);
    expect((await listed(u)).calls[0]).toMatchObject({ id: failed, state: "failed" });

    // Fixed; GitHub's Redeliver sends the same delivery id.
    await boatControl("__set", { sandboxId, deliver: { exitCode: 0, stdout: "Ran: run r_fake\n" } });
    const again = await send(hook, "x", { "x-github-delivery": "gh-redeliver" });
    expect(again.status).toBe(202);
    const { id: second, duplicate } = (await again.json()) as { id: string; duplicate?: boolean };
    expect(duplicate).not.toBe(true);
    expect(second).not.toBe(failed);
    await alarmNow(u);
    expect((await listed(u)).calls.find((c) => c.id === second)).toMatchObject({ state: "delivered" });
    // Taken now: a further retry is a duplicate.
    expect((await send(hook, "x", { "x-github-delivery": "gh-redeliver" })).status).toBe(200);
  });

  it("hand an unsigned call without a delivery id over as one event, however often it is tried", async () => {
    const { u, id, sandboxId } = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    await boatControl("__set", { sandboxId, deliver: { exitCode: 1, stdout: "", stderr: "down" } });
    const { id: callId } = (await (await send(hook, "plain")).json()) as { id: string };
    await alarmNow(u);
    await alarmNow(u);
    const { delivers } = await handOvers(sandboxId, callId);
    expect(delivers.length).toBe(2);
    for (const d of delivers) expect(d).toContain(`--header 'X-Halterio-Delivery: ${callId}'`);
  });

  it("keep waiting calls going when Cloud is turned off", async () => {
    const { u, id, sandboxId } = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    await boatControl("__set", { sandboxId, deliver: { exitCode: 1, stdout: "", stderr: "down" } });
    const { id: callId } = (await (await send(hook, "waits")).json()) as { id: string };
    // Cloud turned off, its last session gone (the end of `destroy`).
    const next = await runInDurableObject(account(u), async (instance) => {
      const self = instance as unknown as Account & {
        acct: { state: string; nextHookAt?: number };
        maybeFinishAccountDelete(): Promise<void>;
      };
      self.acct.state = "deleting";
      await self.maybeFinishAccountDelete();
      return self.acct.nextHookAt;
    });
    expect(next).toBeDefined();
    await boatControl("__set", { sandboxId, deliver: { exitCode: 0, stdout: "Ran: run r_fake\n" } });
    await alarmNow(u);
    expect((await listed(u)).calls[0]).toMatchObject({ id: callId, state: "delivered" });
    expect((await storedBodies(u)).every((r) => r.gone)).toBe(true);
  });

  it("forget a finished call's record after the retention, with no further call", async () => {
    const { u, id } = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    const { id: callId } = (await (await send(hook, "once")).json()) as { id: string };
    await alarmNow(u);
    expect((await listed(u)).calls[0]).toMatchObject({ id: callId, state: "delivered" });
    // Forty days on: hidden from the list at once, and the alarm deletes it.
    await runInDurableObject(account(u), (_i, state) => {
      const old = Date.now() - 40 * DAY;
      state.storage.sql.exec("UPDATE hook_calls SET received_at = ?, done_at = ? WHERE id = ?", old, old, callId);
    });
    expect((await listed(u)).calls).toEqual([]);
    expect(await alarmNow(u)).toBeUndefined();
    expect(await storedBodies(u)).toEqual([]);
  });

  it("stop handing over and starting computers once the switch is off", async () => {
    const { u, id, sandboxId } = await withComputer();
    const hook = hookId();
    expect((await register(u, id, hook)).status).toBe(200);
    // A call waits (its computer doesn't answer), then the computer stops.
    await boatControl("__set", { sandboxId, deliver: { exitCode: 1, stdout: "", stderr: "down" } });
    const sent = await send(hook, "x");
    expect(sent.status, await sent.clone().text()).toBe(202);
    const { id: callId } = (await sent.json()) as { id: string };
    await alarmNow(u);
    expect((await listed(u)).calls[0]).toMatchObject({ id: callId, state: "waiting" });
    expect((await call("POST", `/cloud/${u.orgId}/computers/${id}/stop`, userBearer(u))).status).toBe(200);
    await waitFor(u, id, "stopped");
    const before = (await handOvers(sandboxId, callId)).delivers.length;

    // The owner turns HOOKS_INTAKE off: the alarm closes what waits.
    await runInDurableObject(account(u), async (instance, state) => {
      const self = instance as unknown as Account & { env: Record<string, unknown> };
      const saved = self.env;
      self.env = { ...saved, HOOKS_INTAKE: undefined };
      try {
        state.storage.sql.exec("DELETE FROM hook_wakes");
        if (self.acct.nextHookAt !== undefined) self.acct.nextHookAt = 0;
        state.storage.sql.exec("UPDATE hook_calls SET next_at = 0 WHERE state = 'waiting'");
        await self.alarm();
      } finally {
        self.env = saved;
      }
    });
    const done = (await listed(u)).calls.find((c) => c.id === callId);
    expect(done).toMatchObject({ state: "failed", outcome: "Outside calls were switched off" });
    expect((await storedBodies(u)).every((r) => r.gone)).toBe(true);
    expect((await computers(u))[0]!.state).toBe("stopped");
    expect((await handOvers(sandboxId, callId)).delivers.length).toBe(before);
  });
});
