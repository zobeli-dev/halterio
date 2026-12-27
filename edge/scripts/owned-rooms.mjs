// Puts the rooms from before src/owned-rooms.ts on their owners' lists, and
// says which ones know no owner (docs/design/account-deletion.md §4).
//
//   node scripts/owned-rooms.mjs --script <worker name> --url <edge address> [--write] [--ids] [--ownerless <n>]
//
// Reads only, unless --write. --ids also prints the ids of the rooms without
// an owner and of those it couldn't ask. --ownerless: that many chat, session
// and device rooms without an owner have been looked at. It ends with 0 only
// when nothing is left to do. Environment:
//   CLOUDFLARE_API_TOKEN   may read Workers scripts (lists the rooms)
//   CLOUDFLARE_ACCOUNT_ID  the account the Worker runs in
//   MAINTENANCE_KEY        the Worker's secret of that name
import { pathToFileURL } from "node:url";

/** Durable Object class → the edge's name for that kind of room. */
export const CLASSES = { ChatRoom: "chat", SessionRoom: "session", DeviceRoom: "device", RegistryRoom: "registry", PreviewRoom: "preview" };
/** The kinds a room of which has always known its owner. */
const NAMES_ITS_OWNER = ["chat", "session", "device"];
const BATCH = 50;
const TRIES = 4;

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** `fetch` for JSON; tries again when the other side is busy. */
const ask = async (deps, url, init, what) => {
  for (let attempt = 1; ; attempt++) {
    const res = await deps.fetch(url, init);
    if (res.ok) return res.json();
    if (attempt === TRIES || (res.status !== 429 && res.status < 500)) throw new Error(`${what}: HTTP ${res.status}`);
    await deps.sleep(1000 * 2 ** attempt);
  }
};

const cloudflare = (deps, path, what) =>
  ask(deps, `https://api.cloudflare.com/client/v4/accounts/${deps.account}/workers/durable_objects/namespaces${path}`, { headers: { authorization: `Bearer ${deps.token}` } }, what);

/** The namespace of each class this sweep knows, by class. */
export const namespacesOf = async (deps, script) => {
  const found = {};
  for (let page = 1; ; page++) {
    const { result } = await cloudflare(deps, `?page=${page}&per_page=100`, "listing the namespaces");
    for (const ns of result) if (ns.script === script && ns.class in CLASSES) found[ns.class] = ns.id;
    if (result.length < 100) return found;
  }
};

/** Every object of a namespace that may store something, a page at a time:
 * Cloudflare doesn't always say. */
export async function* storedObjects(deps, namespace) {
  let cursor = "";
  do {
    const page = await cloudflare(deps, `/${namespace}/objects?limit=1000${cursor && `&cursor=${encodeURIComponent(cursor)}`}`, "listing the rooms");
    yield page.result.filter((object) => object.hasStoredData !== false).map((object) => object.id);
    cursor = page.result_info?.cursor ?? "";
  } while (cursor !== "");
}

/** Ask the edge about every room; `{[kind]: {listed, unlisted, none, failed}}`,
 * each a list of ids. */
export const sweep = async (deps, { script, url, write }) => {
  const namespaces = await namespacesOf(deps, script);
  const missing = Object.keys(CLASSES).filter((name) => !(name in namespaces));
  if (missing.length > 0) throw new Error(`${script} has no ${missing.join(", ")} here: check --script, the account and the token`);
  const report = {};
  for (const [name, kind] of Object.entries(CLASSES)) {
    const found = (report[kind] = { listed: [], unlisted: [], none: [], failed: [] });
    for await (const ids of storedObjects(deps, namespaces[name])) {
      for (let i = 0; i < ids.length; i += BATCH) {
        const { rooms } = await ask(
          deps,
          `${url}/maintenance/rooms`,
          {
            method: "POST",
            headers: { authorization: `Bearer ${deps.key}`, "content-type": "application/json" },
            body: JSON.stringify({ kind, ids: ids.slice(i, i + BATCH), write })
          },
          "asking the edge (404: MAINTENANCE_KEY isn't set there)"
        );
        for (const room of rooms) found[room.ownership].push(room.id);
      }
      deps.log(`${kind}: ${Object.entries(found).map(([state, list]) => `${list.length} ${state}`).join(", ")}`);
    }
  }
  return report;
};

/** What still has to happen before accounts may be deleted there, one line
 * each. `ownerless`: how many rooms without an owner somebody has looked at. */
export const leftToDo = (report, ownerless = 0) => {
  const count = (states, kinds = Object.keys(report)) => kinds.reduce((sum, kind) => sum + states.reduce((n, state) => n + report[kind][state].length, 0), 0);
  const [failed, unlisted, none] = [count(["failed"]), count(["unlisted"]), count(["none"], NAMES_ITS_OWNER)];
  return [
    ...(failed > 0 ? [`${failed} rooms couldn't be asked: run it again.`] : []),
    ...(unlisted > 0 ? [`${unlisted} rooms aren't on their owner's list: run it with --write.`] : []),
    ...(none > ownerless ? [`${none} chat, session and device rooms know no owner: look at them (--ids), then pass --ownerless ${none}.`] : [])
  ];
};

const main = async () => {
  const args = process.argv.slice(2);
  const option = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
  const { CLOUDFLARE_API_TOKEN: token, CLOUDFLARE_ACCOUNT_ID: account, MAINTENANCE_KEY: key } = process.env;
  const script = option("--script");
  const url = option("--url")?.replace(/\/+$/, "");
  if (!script || !url || !token || !account || !key) {
    console.error("usage: node scripts/owned-rooms.mjs --script <worker name> --url <edge address> [--write] [--ids] [--ownerless <n>]");
    console.error("with CLOUDFLARE_API_TOKEN, CLOUDFLARE_ACCOUNT_ID and MAINTENANCE_KEY in the environment");
    process.exit(2);
  }
  const write = args.includes("--write");
  const report = await sweep({ fetch, sleep, log: console.log, token, account, key }, { script, url, write });
  if (args.includes("--ids")) {
    for (const [kind, found] of Object.entries(report)) for (const state of ["none", "failed"]) for (const id of found[state]) console.log(kind, state, id);
  }
  const left = leftToDo(report, Number(option("--ownerless") ?? 0) || 0);
  console.log(left.length > 0 ? `NOT READY\n${left.join("\n")}` : "Ready: every room that knows its owner is on their list.");
  process.exit(left.length > 0 ? 1 : 0);
};

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) await main();
