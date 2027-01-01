// Check that a real browser keeps this browser's device keys (src/lib/protocol/device-key.ts)
// across a reload: same device id, a working DH and signature, and which storage it used
// (v1 plain CryptoKeys, v2 the Noise key wrapped, as Safari needs).
//
//   bun scripts/device-key-check.ts             # prints a URL; open it in each browser
//   bun scripts/device-key-check.ts --open Safari --open "Google Chrome"   # macOS
//
// Results print here, one line per browser. Ctrl-C to stop. The page uses its own
// IndexedDB database, never the web app's.
import { $ } from "bun";
import { join } from "node:path";

const port = Number(process.env.PORT ?? 5392);
const opens = process.argv.flatMap((arg, i, all) => (all[i - 1] === "--open" ? [arg] : []));
const built = await Bun.build({ entrypoints: [join(import.meta.dir, "../src/lib/protocol/device-key.ts")], target: "browser", format: "esm" });
if (!built.success) throw new AggregateError(built.logs, "build failed");
const bundle = await built.outputs[0]!.text();

const page = `<!doctype html><meta charset="utf-8"><title>device key check</title><pre id="out">running…</pre>
<script type="module">
import { browserDeviceKeys } from "/device-key.js";
const out = (line) => { document.getElementById("out").textContent = line; return fetch("/report", { method: "POST", body: line }); };
const ua = navigator.userAgent.match(/(Firefox|Edg|Chrome|Version)\\/[\\d.]+/)?.[0] ?? navigator.userAgent;
const realOpen = indexedDB.open.bind(indexedDB);
const idb = { open: (_name, version) => realOpen("halterio-device-check", version), deleteDatabase: (n) => indexedDB.deleteDatabase(n) };
const userId = "device-check"; // Reload as the same test user.
const S = crypto.subtle;
async function check(keys) {
  const peer = await S.generateKey({ name: "X25519" }, false, ["deriveBits"]);
  const peerPublic = new Uint8Array(await S.exportKey("raw", peer.publicKey));
  const mine = await keys.noise.dh(peerPublic);
  const theirs = new Uint8Array(await S.deriveBits({ name: "X25519", public: await S.importKey("raw", keys.noise.publicKey, { name: "X25519" }, true, []) }, peer.privateKey, 256));
  const message = new TextEncoder().encode("check");
  const verifier = await S.importKey("raw", keys.signingPublic, { name: "Ed25519" }, true, ["verify"]);
  return mine.join() === theirs.join() && (await S.verify({ name: "Ed25519" }, verifier, await keys.sign(message), message));
}
async function storedVersion() {
  const db = await new Promise((ok, no) => { const r = realOpen("halterio-device-check", 1); r.onsuccess = () => ok(r.result); r.onerror = () => no(r.error); });
  const v = await new Promise((ok) => { const r = db.transaction("keys").objectStore("keys").get("device"); r.onsuccess = () => ok(r.result); });
  db.close();
  return v?.v;
}
try {
  const first = sessionStorage.getItem("first");
  if (!first) {
    const provider = browserDeviceKeys(idb);
    await provider.forget();
    const keys = await provider.load(userId);
    if (!(await check(keys))) throw new Error("DH or signature failed on first load");
    sessionStorage.setItem("first", keys.deviceId);
    location.reload();
  } else {
    sessionStorage.removeItem("first");
    const keys = await browserDeviceKeys(idb).load(userId);
    const ok = keys.deviceId === first && (await check(keys));
    await out((ok ? "OK   " : "FAIL ") + ua + ": v" + (await storedVersion()) + (keys.deviceId === first ? ", same device after reload" : ", NEW device after reload") + ", DH + signature " + ((await check(keys)) ? "work" : "FAIL"));
  }
} catch (error) {
  sessionStorage.removeItem("first");
  await out("FAIL " + ua + ": " + error);
}
</script>`;

Bun.serve({
  port,
  hostname: "127.0.0.1",
  async fetch(req) {
    const url = new URL(req.url);
    if (url.pathname === "/device-key.js") return new Response(bundle, { headers: { "content-type": "text/javascript" } });
    if (url.pathname === "/report") {
      console.log(await req.text());
      return new Response("ok");
    }
    return new Response(page, { headers: { "content-type": "text/html; charset=utf-8" } });
  },
});
const address = `http://localhost:${port}/`;
console.log(`open ${address} in each browser (localhost is a secure context)`);
for (const app of opens) await $`open -a ${app} ${address}`;
