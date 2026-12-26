// One unary call to a running engine's IPC (crates/rpc: ndjson envelopes over
// WebSocket, `Authorization: Bearer <ipc-token>`), printing the `ok` value as
// JSON. Used by provision.sh on the base-image builder only.
//
//   node ipc-call.mjs <port> <token-file> <method> [params-json] [timeout-seconds]
import { readFileSync } from "node:fs";

const [port, tokenFile, method, params = "{}", timeout = "120"] = process.argv.slice(2);
if (!port || !tokenFile || !method) {
  console.error("usage: ipc-call.mjs <port> <token-file> <method> [params-json] [timeout-seconds]");
  process.exit(2);
}
const token = readFileSync(tokenFile, "utf8").trim();
// Node's WebSocket (undici) takes request headers as an extension.
const ws = new WebSocket(`ws://127.0.0.1:${port}`, { headers: { authorization: `Bearer ${token}` } });
const timer = setTimeout(() => {
  console.error(`${method}: no answer in ${timeout} s`);
  process.exit(1);
}, Number(timeout) * 1000);
ws.addEventListener("open", () => ws.send(JSON.stringify({ id: 1, method, params: JSON.parse(params) })));
ws.addEventListener("message", (event) => {
  const frame = JSON.parse(String(event.data));
  if (frame.id !== 1) return;
  clearTimeout(timer);
  if ("err" in frame) {
    console.error(`${method}: ${JSON.stringify(frame.err)}`);
    process.exit(1);
  }
  process.stdout.write(`${JSON.stringify(frame.ok)}\n`);
  ws.close();
  process.exit(0);
});
ws.addEventListener("error", (event) => {
  console.error(`${method}: ${event.message ?? "WebSocket error"}`);
  process.exit(1);
});
