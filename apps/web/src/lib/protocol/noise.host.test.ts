// Live interop with the Rust host: RelayLink and noise.ts against the real
// `RemoteHost::serve_frames` (crates/remote/examples/web_link_host.rs), the code an
// engine runs for a relayed `dl` conn, with the browser mirrored as an account device of
// kind `browser`. Skipped unless the example is built:
//
//   cargo build -p halterio-remote --example web_link_host

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { userError } from "../backend/errors";
import { fixedKeys, nobleEphemeral } from "./device-key.fixed";
import { RelayLink, SECURE_REFUSED, type SocketLike } from "./relay-link";
import { staticTokenSource } from "./token";

const BIN = join(import.meta.dir, "../../../../../target/debug/examples/web_link_host");
const built = existsSync(BIN);
const hex = (bytes: Uint8Array): string => [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
const unhex = (text: string): Uint8Array => Uint8Array.from(text.match(/../g) ?? [], (b) => parseInt(b, 16));

const browser = fixedKeys(crypto.getRandomValues(new Uint8Array(32)), crypto.getRandomValues(new Uint8Array(32)));
let proc: ReturnType<typeof Bun.spawn> | undefined;
let address = "";
let hostKey: Uint8Array = new Uint8Array(32);

beforeAll(async () => {
  if (!built) return;
  proc = Bun.spawn([BIN, hex(browser.noise.publicKey)], { stdin: "pipe", stdout: "pipe", stderr: "inherit" });
  const reader = (proc.stdout as ReadableStream<Uint8Array>).getReader();
  let text = "";
  while (!text.includes("\n")) {
    const { value, done } = await reader.read();
    if (done) break;
    text += new TextDecoder().decode(value);
  }
  const ready = JSON.parse(text.split("\n")[0]!) as { address: string; hostKey: string };
  address = ready.address;
  hostKey = unhex(ready.hostKey);
});

afterAll(() => {
  (proc?.stdin as { end?: () => void } | undefined)?.end?.();
  proc?.kill();
});

function link(key = hostKey): RelayLink {
  return new RelayLink({
    deviceId: "web-link-host",
    tokens: staticTokenSource({ accessToken: "unused", edgeHttp: `http://${address}`, edgeWs: `ws://${address}`, user: { id: "u", email: "" }, org: { id: "o", name: "" } }),
    createSocket: (url) => new WebSocket(url) as unknown as SocketLike,
    secure: async () => ({ kind: "noise", key: browser.noise, hostKey: key, ephemeral: nobleEphemeral }),
  });
}

describe.skipIf(!built)("Direct Link against the Rust host", () => {
  test("handshakes, passes the readiness probe and carries calls", async () => {
    const l = link();
    try {
      const info = await l.call<{ deviceId: string; params: unknown }>("EngineInfo", { hello: "from the browser" }, { timeoutMs: 5_000 });
      expect(info).toEqual({ deviceId: "web-link-host", params: { hello: "from the browser" } });
      expect(l.status).toBe("connected");
      expect(l.secured).toBe(true);
      expect(l.harnesses).toEqual([{ id: "mock", name: "Mock" }]);
      // A large envelope crosses fragments both ways.
      const big = "x".repeat(200_000);
      const echoed = await l.call<{ params: { big: string } }>("EngineInfo", { big }, { timeoutMs: 10_000 });
      expect(echoed.params.big.length).toBe(200_000);
    } finally {
      l.dispose();
    }
  });

  test("a browser holds a browser's scopes: a terminal is refused, and the message says where to allow it", async () => {
    const l = link();
    try {
      const error = await l.call("OpenTerminal", { chatId: "c1", cols: 80, rows: 24 }, { timeoutMs: 5_000 }).catch((e: unknown) => e);
      expect(String(error)).toContain("needs the terminal scope");
      expect(userError("open the terminal", error, { deviceName: "Studio Mac" }).message).toBe(
        "Couldn’t open the terminal because this browser isn’t allowed to open terminals on Studio Mac. To allow it, open Settings → Remote access on that computer and turn on Terminal in this browser’s row.",
      );
      // Workspace is a browser default: reading a file gets through to the engine.
      expect(await l.call<unknown>("GetStorageUsage", {}, { timeoutMs: 5_000 })).toEqual({ method: "GetStorageUsage" });
    } finally {
      l.dispose();
    }
  });

  test("a key the host doesn't hold never gets a session", async () => {
    const l = link(crypto.getRandomValues(new Uint8Array(32)));
    try {
      l.setKeepAlive(true);
      for (let i = 0; i < 50 && l.status !== "backoff"; i++) await Bun.sleep(50);
      expect(l.status).toBe("backoff");
      expect(l.lastError?.message).toContain(SECURE_REFUSED);
    } finally {
      l.dispose();
    }
  });
});
