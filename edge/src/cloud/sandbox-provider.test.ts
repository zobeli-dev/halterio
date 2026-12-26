import { describe, expect, it } from "vitest";
import { sessionCreateKey } from "./creates";
import {
  SandboxError,
  classifyFailure,
  effectiveTtl,
  providerMachineName,
  sandboxUserMessage,
  stopRetryable,
  type SandboxErrorKind
} from "./sandbox-provider";

const err = (kind: SandboxErrorKind, message = "detail") => new SandboxError(kind, message, "code", "p");

describe("provider-neutral failure handling", () => {
  it("retries only retryable provider errors (and non-provider hiccups)", () => {
    expect(classifyFailure(err("retryable"), "x").retryable).toBe(true);
    expect(classifyFailure(new Error("socket hang up"), "check the Cloud sandbox")).toEqual({
      retryable: true,
      message: "Couldn't check the Cloud sandbox: socket hang up"
    });
    for (const kind of ["auth", "refused", "notFound", "conflict", "fatal"] as const) {
      expect(classifyFailure(err(kind), "x").retryable, kind).toBe(false);
    }
  });

  it("starts with the words the engine and the apps know a refusal by", () => {
    expect(sandboxUserMessage(err("auth", "Boat no longer accepts Halterio’s access."), "x")).toBe(
      "Reconnect your cloud provider: Boat no longer accepts Halterio’s access."
    );
    expect(sandboxUserMessage(err("refused", "This account has no card."), "x")).toBe("Your cloud provider said no: This account has no card.");
    expect(sandboxUserMessage(err("notFound"), "x")).toBe("This Cloud machine no longer exists. Delete it and make a new one.");
    expect(sandboxUserMessage(err("fatal", "at capacity"), "create the Cloud sandbox")).toBe("Couldn't create the Cloud sandbox: at capacity");
  });

  it("keeps retrying a stop the machine wasn't ready for, but not a forbidden or vanished one", () => {
    for (const kind of ["conflict", "retryable", "fatal"] as const) expect(stopRetryable(err(kind)), kind).toBe(true);
    for (const kind of ["auth", "refused", "notFound"] as const) expect(stopRetryable(err(kind)), kind).toBe(false);
  });

  it("clamps the configured TTL to the provider's capabilities", () => {
    expect(effectiveTtl({ ttlRequired: false, maxTtlSeconds: null }, null)).toBeNull();
    expect(effectiveTtl({ ttlRequired: false, maxTtlSeconds: 2_592_000 }, 7200)).toBe(7200);
    expect(effectiveTtl({ ttlRequired: false, maxTtlSeconds: 3600 }, 7200)).toBe(3600);
    expect(effectiveTtl({ ttlRequired: true, maxTtlSeconds: 7200 }, null)).toBe(7200);
  });

  it("names machines after the key, within a DNS label", () => {
    expect(providerMachineName("sandbox-sb-1-g2")).toBe("halterio-sandbox-sb-1-g2");
    expect(providerMachineName("Dev_ABC:9")).toBe("halterio-dev-abc-9");
    // A computer's and a sandbox's are well inside.
    expect(providerMachineName(`sb-${crypto.randomUUID()}-12`).endsWith("-12")).toBe(true);
    expect(providerMachineName("x".repeat(54))).toBe(`halterio-${"x".repeat(54)}`);
    const long = providerMachineName(`${"x".repeat(53)}-${"y".repeat(40)}`);
    expect(long).toMatch(/^halterio-x{40}-[a-z0-9]{13}$/);
    expect(long).toBe(providerMachineName(`${"x".repeat(53)}-${"y".repeat(40)}`));
  });

  it("names every create of a chat differently", () => {
    // The generation counts up from a time in ms, and is the key's end.
    const device = `cloud-${crypto.randomUUID()}`;
    const names = Array.from({ length: 1_000 }, (_, i) => providerMachineName(sessionCreateKey(device, 1_766_400_000_000 + i)));
    expect(new Set(names).size).toBe(names.length);
    for (const name of names) expect(name).toMatch(/^halterio-[a-z0-9-]{1,53}[a-z0-9]$/);
  });
});
