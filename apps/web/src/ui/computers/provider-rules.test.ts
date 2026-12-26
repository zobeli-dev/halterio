import { describe, expect, test } from "bun:test";
import { BackendError, type ProviderSignInState } from "../../lib/backend/backend";
import type { CloudConnection, CloudProviders } from "../../lib/model/types";
import { computersOffered, connectionFor, connectionNote, connectionsFor, failureText, followSignIn, leftText, orList, providerName } from "./provider-rules";

const cx = (provider: string, over: Partial<CloudConnection> = {}): CloudConnection => ({ id: `cx-${provider}`, provider, account: "", kind: "key", status: "connected", connectedAt: 0, computers: 0, sandboxes: 0, machines: [], ...over });
const providers: CloudProviders = {
  providers: [
    { id: "daytona", name: "Daytona", uses: ["sandboxes"], connect: ["key"], about: "" },
    { id: "boat", name: "Boat", uses: ["computers", "sandboxes"], connect: ["browser", "key"], about: "" },
  ],
  connections: [cx("daytona"), cx("boat")],
  defaults: { sandboxes: "cx-boat" },
  available: true,
  supported: true,
};

describe("which account does what", () => {
  test("the default, else the first that can", () => {
    expect(connectionsFor(providers, "computers").map((c) => c.provider)).toEqual(["boat"]);
    expect(connectionFor(providers, "sandboxes")?.provider).toBe("boat");
    expect(connectionFor({ ...providers, defaults: {} }, "sandboxes")?.provider).toBe("daytona");
    expect(connectionFor({ ...providers, connections: [] }, "computers")).toBeUndefined();
  });

  test("a Cloud computer needs a provider that runs them, except on an edge from before providers", () => {
    expect(computersOffered(undefined)).toBe(true);
    expect(computersOffered(providers)).toBe(true);
    const none = { providers: [], connections: [], defaults: {}, available: false };
    expect(computersOffered({ ...none, supported: true })).toBe(false);
    expect(computersOffered({ ...none, supported: false })).toBe(true);
    expect(computersOffered({ ...providers, providers: providers.providers.slice(0, 1) })).toBe(false);
  });

  test("a provider the edge no longer offers still has a name", () => {
    expect(providerName(providers, "boat")).toBe("Boat");
    expect(providerName(providers, "acme")).toBe("Acme");
  });
});

describe("words", () => {
  test("lists and what is left in the account", () => {
    expect(orList(["Boat"])).toBe("Boat");
    expect(orList(["Boat", "Freestyle", "Railway"])).toBe("Boat, Freestyle or Railway");
    expect(leftText("Boat", { computers: 1, sandboxes: 3 })).toStartWith("Halterio has 1 Cloud computer and 3 sandboxes in your Boat account.");
  });

  test("a connection's trouble, and what helps", () => {
    expect(connectionNote(cx("boat"), "Boat")).toBeUndefined();
    expect(connectionNote(cx("boat", { status: "needsReconnect" }), "Boat")).toMatchObject({ fix: "reconnect" });
    expect(connectionNote(cx("boat", { problem: "Your trial has ended." }), "Boat")).toEqual({ text: "Your trial has ended.", fix: "billing" });
  });

  test("a failure in the provider's own words", () => {
    expect(failureText(new BackendError("rejected", "connect it", { detail: "Boat doesn’t accept this key." }), "x")).toBe("Boat doesn’t accept this key.");
    expect(failureText(null, "Try again.")).toBe("Try again.");
  });
});

describe("following a sign-in", () => {
  const follow = (answers: (ProviderSignInState | BackendError)[], over: { expiresAt?: number; abortAfter?: number } = {}) => {
    let now = 0;
    let asked = 0;
    return followSignIn(
      { flowId: "f", intervalSecs: 2, expiresAt: over.expiresAt ?? 60_000 },
      {
        ask: async () => {
          const a = answers[Math.min(asked++, answers.length - 1)]!;
          if (a instanceof BackendError) throw a;
          return a;
        },
        wait: async (ms) => void (now += ms),
        now: () => now,
        aborted: () => asked >= (over.abortAfter ?? Number.POSITIVE_INFINITY),
      },
    );
  };

  test("asks until it is connected, past an answer that never arrived", async () => {
    expect(await follow([{ state: "pending" }, new BackendError("network", "x"), { state: "connected" }])).toEqual({ connected: true });
  });

  test("ends with the reason: turned down, refused by the edge, or run out", async () => {
    expect(await follow([{ state: "failed", error: "You turned it down." }])).toEqual({ connected: false, error: "You turned it down." });
    expect(await follow([new BackendError("rejected", "x", { detail: "This sign-in isn’t yours." })])).toEqual({ connected: false, error: "This sign-in isn’t yours." });
    expect(await follow([{ state: "pending" }], { expiresAt: 5_000 })).toMatchObject({ connected: false, error: expect.stringContaining("too long") });
  });

  test("closing the dialog ends it quietly", async () => {
    expect(await follow([{ state: "connected" }], { abortAfter: 1 })).toBeUndefined();
  });
});
