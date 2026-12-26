// Development only: `?trStress=2000` puts that many made-up entries before the session's
// own, to check that a long session opens, scrolls and streams smoothly. Never active in a
// production build.

import type { MessagePart, SessionMessageEntry } from "../../lib/model/types";

export function stressCount(): number {
  if (!import.meta.env.DEV || typeof window === "undefined") return 0;
  const n = Number(new URLSearchParams(window.location.search).get("trStress"));
  return Number.isFinite(n) && n > 0 ? Math.min(Math.floor(n), 20_000) : 0;
}

const PROSE = [
  "The handler reads the cursor, clamps `limit`, and fetches one row more than it returns so it knows whether another page exists.",
  "Two things stand out:\n\n- the retry loop sleeps with a **fixed** delay\n- the listener is dropped before the server binds\n\nI’ll fix the second first.",
  "```rust\nfn backoff(attempt: u32) -> Duration {\n    let base = Duration::from_millis(250);\n    base * 2u32.pow(attempt.min(6))\n}\n```\n\nThat caps the wait at 16 s.",
  "| Case | Before | After |\n| --- | --- | --- |\n| cold | 412 ms | 96 ms |\n| warm | 38 ms | 31 ms |\n\nThe cold path no longer rebuilds the fixture.",
];

let cache: { count: number; entries: SessionMessageEntry[] } | undefined;

export function stressEntries(count: number, endAt: number): SessionMessageEntry[] {
  if (cache?.count === count) return cache.entries;
  const entries: SessionMessageEntry[] = [];
  for (let i = 0; i < count; i++) {
    const createdAt = endAt - (count - i) * 45_000;
    if (i % 4 === 0) {
      entries.push({ id: `stress-${i}`, role: "user", createdAt, deviceId: "", status: "complete", parts: [{ kind: "text", id: `stress-${i}-t`, text: `Step ${i / 4 + 1}: carry on, and tell me what you find in module ${i % 17}.` }] });
      continue;
    }
    const parts: MessagePart[] = [];
    if (i % 4 === 1) {
      parts.push({ kind: "reasoning", id: `stress-${i}-r`, text: "The failing case only shows under load, so look at what the tests share." });
      parts.push({ kind: "tool", id: `stress-${i}-a`, call: { kind: "exec", command: `cargo test -p relay module_${i % 17}` }, isError: false, resolved: true, output: "test result: ok. 14 passed; 0 failed" });
      parts.push({ kind: "tool", id: `stress-${i}-b`, call: { kind: "readFile", path: `src/module_${i % 17}/mod.rs` }, isError: false, resolved: true });
      parts.push({ kind: "tool", id: `stress-${i}-c`, call: { kind: "editFile", path: `src/module_${i % 17}/mod.rs`, old_string: "let port = 0;", new_string: "let port = pick_port();\nlet guard = hold(port);" }, isError: false, resolved: true, diffStats: [{ path: `src/module_${i % 17}/mod.rs`, additions: 2, deletions: 1 }] });
    }
    parts.push({ kind: "text", id: `stress-${i}-t`, text: `${PROSE[i % PROSE.length]}\n\nEntry ${i} of ${count}.` });
    entries.push({ id: `stress-${i}`, role: "assistant", createdAt, deviceId: "", status: "complete", durationMs: 4000 + (i % 9) * 1700, parts });
  }
  cache = { count, entries };
  return entries;
}
