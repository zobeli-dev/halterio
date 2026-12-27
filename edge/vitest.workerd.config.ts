import { generateKeyPairSync } from "node:crypto";
import { kCurrentWorker } from "miniflare";
import { defineConfig } from "vitest/config";
import { cloudflareTest } from "@cloudflare/vitest-pool-workers";
import { createBoatFake } from "./test/workerd/boat-fake.ts";
import { createBotFake } from "./test/workerd/bot-fake.ts";

// Runtime-real test tier: runs inside actual workerd via
// @cloudflare/vitest-pool-workers, against a real SQLite-backed Durable
// Object, so platform limits like the ~2MB SQLITE_TOOBIG row cap (the
// 2026-08-05 whale sync freeze) are the runtime's own, not FakeSql constants.
// `npm run test:workerd`.
//
// loro-wasm does NOT work in this tier: the pool's test runner evaluates
// modules where wasm codegen is disallowed, while a real worker compiles the
// base64-inlined module at startup (deployed edge and `wrangler dev` are
// fine). loro-on-workerd coverage lives in the wrangler-dev scripts
// (scripts/whale-check.mjs, scripts/fold-check.mjs).
//
// Cloud tier: real CloudAccount/CloudIndex DOs and real Workflows
// (Miniflare's engine), with Boat replaced by an in-process fake reached as
// the outbound service (every fetch to https://boat.test), the VAULT
// binding pointed at a recording stub entrypoint in the fixture, and a
// throwaway ES256 pair so runner JWTs are real.
const runnerKeys = generateKeyPairSync("ec", { namedCurve: "P-256" });

const outbound = () => {
  const boat = createBoatFake();
  const bot = createBotFake();
  return (request: Parameters<typeof boat>[0]) => {
    const host = new URL(request.url).hostname;
    if (host === "linear.test" || host === "github.test") return bot(request);
    return boat(request);
  };
};

export default defineConfig({
  plugins: [
    cloudflareTest({
      main: "./test/workerd/fixture.ts",
      miniflare: {
        compatibilityDate: "2026-07-01",
        r2Buckets: ["BLOBS", "RELEASES"],
        durableObjects: {
          DEVICE_ROOMS: { className: "DeviceRoom", useSQLite: true },
          TEST_LOG: { className: "TestLogRoom", useSQLite: true },
          CHAT_ROOMS: { className: "ChatRoom", useSQLite: true },
          PREVIEW_ROOMS: { className: "PreviewRoom", useSQLite: true },
          REGISTRY_ROOMS: { className: "RegistryRoom", useSQLite: true },
          CLOUD_ACCOUNTS: { className: "CloudAccount", useSQLite: true },
          CLOUD_INDEX: { className: "CloudIndex", useSQLite: true },
          BOT_INDEX: { className: "BotIndex", useSQLite: true }
        },
        workflows: {
          CLOUD_PROVISION: { name: "test-cloud-provision", className: "ProvisionWorkflow" },
          CLOUD_WAKE: { name: "test-cloud-wake", className: "WakeWorkflow" },
          CLOUD_SLEEP: { name: "test-cloud-sleep", className: "SleepWorkflow" },
          CLOUD_DELETE: { name: "test-cloud-delete", className: "DeleteWorkflow" },
          CLOUD_COMPUTER: { name: "test-cloud-computer", className: "ComputerWorkflow" },
          CLOUD_SANDBOX: { name: "test-cloud-sandbox", className: "SandboxWorkflow" },
          ACCOUNT_DELETE: { name: "test-account-delete", className: "AccountDeletionWorkflow" }
        },
        serviceBindings: {
          VAULT: { name: kCurrentWorker, entrypoint: "VaultStub" }
        },
        r2Buckets: ["BLOBS", "RELEASES"],
        bindings: {
          AUTH_MODE: "dev",
          WORKOS_CLIENT_ID: "test-only",
          MAINTENANCE_KEY: "test-maintenance-key-0123456789abcdef",
          ACCOUNT_DELETION: "on",
          // Halterio's own account, for machines from before connections.
          BOAT_API_KEY: "test-boat-key",
          BOAT_API_BASE: "https://boat.test/api/v1",
          CLOUD_TTL_SECONDS: "7200",
          // As once the day has passed; a test sets one where it needs to.
          OPEN_COMPUTER_REPOS_UNTIL: "",
          CLOUD_RETURN_ORIGINS: "https://site.test, http://localhost:3000",
          // The Durable Objects see outside calls switched on; the fixture's
          // routes see them off unless a request says `x-test-hooks-intake: on`
          // (test/workerd/fixture.ts), so "off answers 404" stays the default.
          HOOKS_INTAKE: "on",
          // The Halterio bot, the same way: on for the Durable Objects, off
          // for the routes unless a request says `x-test-bot-intake: on`.
          BOT_INTAKE: "on",
          LINEAR_BOT_CLIENT_ID: "lin-client",
          LINEAR_BOT_CLIENT_SECRET: "lin-secret",
          LINEAR_BOT_WEBHOOK_SECRET: "lin-webhook-secret",
          GITHUB_APP_WEBHOOK_SECRET: "gh-webhook-secret",
          GITHUB_APP_SLUG: "halterio-test",
          BOT_LINEAR_API_URL: "https://linear.test",
          BOT_GITHUB_API_URL: "https://github.test",
          RUNNER_JWT_PRIVATE_KEY: JSON.stringify(runnerKeys.privateKey.export({ format: "jwk" })),
          RUNNER_JWT_PUBLIC_KEY: JSON.stringify(runnerKeys.publicKey.export({ format: "jwk" }))
        },
        outboundService: outbound()
      }
    })
  ],
  resolve: {
    // Mirror wrangler.jsonc: workerd cannot fetch loro's WASM by URL; the
    // base64 entry inlines it.
    alias: { "loro-crdt": "loro-crdt/base64" }
  },
  test: {
    include: ["test/workerd/**/*.test.ts"],
    // Cloud lifecycle tests drive real Workflows end to end.
    testTimeout: 30_000
  }
});
