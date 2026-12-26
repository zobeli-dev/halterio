// A surface folder's index.ts may import ../open (to open another surface from its
// descriptor or `useTab`). That makes a cycle: list → folder → open → store → registry →
// list. These tests load the modules in a fresh process, with a plugin that adds that
// import to the Changes folder, and check that nothing reads the list before it is complete:
// not the registry (a TDZ ReferenceError) and not the store's restore (it would drop every
// stored tab, since its read is guarded).

import { describe, expect, test } from "bun:test";
import { join } from "node:path";

const HERE = import.meta.dir;

// Bun preload: makes changes/index.ts import ../open, as a surface opening another would.
const PLUGIN = `
import { plugin } from "bun";
plugin({
  name: "surface-imports-open",
  setup(build) {
    build.onLoad({ filter: /surfaces\\/changes\\/index\\.ts$/ }, async (args) => {
      const text = await Bun.file(args.path).text();
      return { contents: 'import { openSurface } from "../open";\\nvoid openSurface;\\n' + text, loader: "tsx" };
    });
  },
});
`;

/** Runs `body` (after a fake browser storage holding one Changes tab) in a fresh bun. */
async function run(first: string, body: string): Promise<{ code: number; out: string }> {
  const dir = join(process.env.TMPDIR ?? "/tmp", `surface-load-order-${process.pid}-${Math.random().toString(36).slice(2)}`);
  await Bun.write(join(dir, "plugin.ts"), PLUGIN);
  const entry = `
const stored = { "halterio.surfaces": JSON.stringify({ panes: { "s:c1": { tabs: [{ key: "changes", surface: "changes", params: {} }], active: "changes", visits: ["changes"], maximized: false, touched: 1 } } }) };
globalThis.window = globalThis;
globalThis.location ??= { pathname: "/" };
globalThis.localStorage = { getItem: (k) => stored[k] ?? null, setItem: () => {}, removeItem: () => {} };
await import(${JSON.stringify(join(HERE, first))});
${body}
`;
  await Bun.write(join(dir, "entry.ts"), entry);
  const proc = Bun.spawn([process.execPath, "--preload", join(dir, "plugin.ts"), join(dir, "entry.ts")], { stdout: "pipe", stderr: "pipe" });
  const [out, err, code] = await Promise.all([new Response(proc.stdout).text(), new Response(proc.stderr).text(), proc.exited]);
  await Bun.$`rm -rf ${dir}`.quiet();
  return { code, out: out + err };
}

describe("a surface folder that imports ../open", () => {
  for (const first of ["list.ts", "open.ts", "store.ts", "registry.ts"]) {
    test(`loads, and keeps stored tabs, when ${first} loads first`, async () => {
      const { code, out } = await run(
        first,
        `
const { surfaces } = await import(${JSON.stringify(join(HERE, "registry.ts"))});
const { getPane } = await import(${JSON.stringify(join(HERE, "store.ts"))});
console.log(JSON.stringify({ ids: surfaces().map((s) => s.id), tabs: getPane("s:c1").tabs.map((t) => t.surface) }));
`,
      );
      expect(out).not.toContain("before initialization");
      expect({ code, out }).toMatchObject({ code: 0 });
      const line = out.trim().split("\n").at(-1) ?? "";
      const result = JSON.parse(line) as { ids: string[]; tabs: string[] };
      expect(result.ids).toContain("changes");
      expect(result.ids).toContain("pullRequest");
      expect(result.tabs).toEqual(["changes"]);
    }, 20_000);
  }
});
