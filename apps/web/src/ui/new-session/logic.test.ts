import { describe, expect, test } from "bun:test";
import type { CloudComputer, CloudConnection, CloudProviders, GithubRepo, RepoRef, Space } from "../../lib/model/types";
import type { DeviceView, ProjectView, SessionView } from "../../lib/model/view";
import {
  blockedReason,
  canvasSummary,
  checkoutOptions,
  choiceOf,
  computerRows,
  filterRefs,
  gateText,
  githubChoice,
  githubChoiceRepo,
  githubRows,
  joinPath,
  matchesProject,
  orderProjects,
  parentPath,
  pathCrumbs,
  pickComputer,
  pickedRef,
  pickerCursor,
  projectForRepo,
  projectHint,
  resolveProject,
  sessionTarget,
} from "./logic";

describe("searchable picker cursor", () => {
  const actions = [{ id: "add", pinned: true }, { id: "none", pinned: true, checked: true }];

  test("Enter with no match does nothing unless an action was explicitly highlighted", () => {
    expect(pickerCursor(actions, "absent", undefined)).toBe(-1);
    expect(pickerCursor(actions, "absent", "add")).toBe(0);
    expect(pickerCursor([], "", undefined)).toBe(-1);
  });

  test("the cursor follows the choice across reloads and ignores a vanished row", () => {
    const rows = [{ id: "a" }, { id: "b" }, ...actions];
    expect(pickerCursor(rows, "  ", undefined)).toBe(3);
    expect(pickerCursor(rows, "ab", undefined)).toBe(0);
    expect(pickerCursor(rows, "ab", "b")).toBe(1);
    expect(pickerCursor(actions, "ab", "b")).toBe(-1);
  });
});

const space = (id: string, deviceId: string, over: Partial<Space> = {}): Space => ({ id, deviceId, path: `/src/${id}`, name: id, ...over }) as Space;

const project = (key: string, spaces: Space[], over: Partial<ProjectView> = {}): ProjectView =>
  ({ key, name: key, space: spaces[0], spaces, gitDetected: true, colorIndex: 0, indicator: "none", unseenCount: 0, sessionCount: 0, ...over }) as ProjectView;

const device = (id: string, presence: DeviceView["presence"], over: Partial<DeviceView> = {}): DeviceView =>
  ({ id, name: id, presence, isCloud: false, canHost: true, device: { id, capabilities: [] }, ...over }) as DeviceView;

const cloudComputer = (id: string, state: string, deviceId?: string): CloudComputer => ({ id, name: "Cloud computer", state, machine: "default", createdAt: 0, deviceId });

const connection = (provider: string, over: Partial<CloudConnection> = {}): CloudConnection => ({ id: `cx-${provider}`, provider, account: "", kind: "key", status: "connected", connectedAt: 0, computers: 0, sandboxes: 0, machines: [], ...over });
const cloudProviders = (connections: CloudConnection[]): CloudProviders => ({
  providers: [
    { id: "boat", name: "Boat", uses: ["computers", "sandboxes"], connect: ["key"], about: "" },
    { id: "daytona", name: "Daytona", uses: ["sandboxes"], connect: ["key"], about: "" },
  ],
  connections,
  defaults: {},
  available: true,
  supported: true,
});

const mac = device("mac", "online");
const box = device("box", "offline");
const cloud = device("cloud-1", "asleep", { isCloud: true, name: "Cloud computer" });
const phone = device("phone", "online", { canHost: false });

const kestrel = project("kestrel", [space("k-mac", "mac", { githubRepo: "fennel/kestrel" }), space("k-box", "box")], { githubRepo: "fennel/kestrel" });
const docs = project("docs", [space("d-mac", "mac")], { gitDetected: false });

describe("projects", () => {
  test("the most recently used project comes first; unused ones keep their order", () => {
    const tide = project("tide", [space("t-mac", "mac")]);
    const sessions = [
      { projectKey: "docs", sortAt: 50, active: true },
      { projectKey: "kestrel", sortAt: 20, active: true },
      { projectKey: "tide", sortAt: 99, active: false },
    ];
    expect(orderProjects([kestrel, tide, docs], sessions).map((p) => p.key)).toEqual(["docs", "kestrel", "tide"]);
    expect(orderProjects([kestrel, tide, docs], []).map((p) => p.key)).toEqual(["kestrel", "tide", "docs"]);
  });

  test("search matches the name, the repository and the folder", () => {
    expect(matchesProject(kestrel, "")).toBe(true);
    expect(matchesProject(kestrel, " KEST ")).toBe(true);
    expect(matchesProject(kestrel, "fennel/")).toBe(true);
    expect(matchesProject(kestrel, "/src/k-mac")).toBe(true);
    expect(matchesProject(kestrel, "docs")).toBe(false);
  });

  test("the hint names where the project lives", () => {
    const names: Record<string, string> = { mac: "Mara’s MacBook Pro", box: "build-box", c: "Cloud computer" };
    const name = (id: string) => names[id];
    expect(projectHint(kestrel, name)).toBe("Mara’s MacBook Pro, build-box");
    expect(projectHint({ spaces: [space("a", "mac"), space("b", "box"), space("c", "c")] }, name)).toBe("3 computers");
    expect(projectHint({ spaces: [space("a", "gone")] }, name)).toBe("");
  });

  test("the stored choice: none yet picks the first, empty means no project, a stale key means none", () => {
    expect(resolveProject([kestrel, docs], null)?.key).toBe("kestrel");
    expect(resolveProject([kestrel, docs], "docs")?.key).toBe("docs");
    expect(resolveProject([kestrel, docs], "")).toBeUndefined();
    expect(resolveProject([kestrel, docs], "removed")).toBeUndefined();
    expect(resolveProject([], null)).toBeUndefined();
  });
});

describe("computers", () => {
  test("Cloud first, then online computers, then the ones that cannot be chosen; phones never", () => {
    const rows = computerRows({ devices: [box, phone, mac, cloud], project: kestrel });
    expect(rows.map((r) => r.id)).toEqual(["cloud-1", "mac", "box"]);
    expect(rows.map((r) => r.hint)).toEqual(["Asleep — wakes when you send", "Online", "Offline"]);
    expect(rows[2]?.disabled).toBe("box is offline.");
    expect(rows[0]?.disabled).toBeUndefined();
  });

  test("a computer without the project is listed with the reason", () => {
    const other = device("other", "online");
    const row = computerRows({ devices: [other], project: kestrel })[0];
    expect(row?.hint).toBe("Project not here");
    expect(row?.disabled).toBe("kestrel isn’t on other. Add its folder there first.");
    expect(computerRows({ devices: [other], project: undefined })[0]?.disabled).toBeUndefined();
  });

  test("Cloud computers: transitional states, not connected", () => {
    expect(computerRows({ devices: [cloud], project: undefined, cloudComputers: [cloudComputer("cc-1", "starting", "cloud-1")] })[0]).toMatchObject({ hint: "Starting…", boot: "start", cloudComputerId: "cc-1" });
    expect(computerRows({ devices: [cloud], project: undefined, cloudComputers: [cloudComputer("cc-1", "error", "cloud-1")] })[0]?.disabled).toBe("Cloud computer isn’t available right now.");
    expect(computerRows({ devices: [cloud], project: undefined, cloudComputers: [cloudComputer("cc-1", "deleting", "cloud-1")] })[0]?.disabled).toBe("Cloud computer isn’t available right now.");
    // Not paired yet: listed by its own id, and it can be chosen: the home engine pairs it when you send.
    const unpaired = computerRows({ devices: [mac], project: undefined, cloudComputers: [cloudComputer("cc-2", "ready")] });
    expect(unpaired.map((r) => r.id)).toEqual(["cc-2", "mac"]);
    expect(unpaired[0]).toMatchObject({ hint: "Connects when you send", isCloud: true, boot: "start", cloudComputerId: "cc-2" });
    expect(unpaired[0]?.device).toBeUndefined();
    expect(unpaired[0]?.disabled).toBeUndefined();
  });

  test("no cloud provider connected: one Cloud row that leads to connecting, never picked over a computer", () => {
    const providers = cloudProviders([]);
    const rows = computerRows({ devices: [mac], project: kestrel, providers });
    expect(rows[0]).toMatchObject({ id: "cloud", name: "Cloud", hint: "Connect a cloud provider", gate: { kind: "connect" } });
    expect(rows[0]?.disabled).toBeUndefined();
    expect(pickComputer(rows, null)?.id).toBe("mac");
    expect(pickComputer(rows, "cloud")?.gate).toEqual({ kind: "connect" });
    // Sending isn't blocked: it says what is missing, and there is nothing to run it on.
    expect(blockedReason({ loaded: true, computer: rows[0], rows, target: undefined })).toBeUndefined();
    expect(gateText({ kind: "connect" }).action).toBe("Connect a cloud provider");
    // Connected, an older edge, or not known yet: no such row.
    expect(computerRows({ devices: [mac], project: kestrel, providers: cloudProviders([connection("boat")]) })).toHaveLength(1);
    expect(computerRows({ devices: [mac], project: kestrel, providers: { ...providers, available: false } })).toHaveLength(1);
    expect(computerRows({ devices: [mac], project: kestrel })).toHaveLength(1);
    // Nothing to connect either: no row, and the checkout menu doesn't send anyone to the Computers page for it.
    const local = computerRows({ devices: [mac], project: kestrel, providers: { providers: [], connections: [], defaults: {}, available: false, supported: true } });
    expect(local).toHaveLength(1);
    expect(checkoutOptions(undefined, local, false)[2]?.disabled).toBe("Cloud isn’t available for this account yet.");
    expect(checkoutOptions(undefined, local)[2]?.disabled).toContain("Add one on the Computers page.");
    // Only sandboxes run at what is connected: Cloud computers still need one.
    expect(computerRows({ devices: [mac], project: kestrel, providers: cloudProviders([connection("daytona")]) })[0]?.gate).toEqual({ kind: "connect" });
  });

  test("a provider that must be connected again stands in the way of a start only", () => {
    const providers = cloudProviders([connection("boat", { status: "needsReconnect" })]);
    const row = (state: string, presence: DeviceView["presence"]) => computerRows({ devices: [{ ...cloud, presence }], project: kestrel, providers, cloudComputers: [{ ...cloudComputer("cc-1", state, "cloud-1"), provider: "boat" }] })[0];
    expect(row("stopped", "asleep")).toMatchObject({ hint: "Reconnect Boat", gate: { kind: "reconnect", provider: "Boat" } });
    expect(row("ready", "online")?.gate).toBeUndefined();
  });

  test("a Cloud computer that registered as a plain Linux device is a Cloud row, not “Project not here”", () => {
    // HC11: the Cloud computer's engine registers like any Linux computer; only the account's Cloud list names it.
    const linux = device("3f9c2d1e-linux", "online", { name: "Cloud computer", device: { id: "3f9c2d1e-linux", platform: "linux", capabilities: [] } as unknown as DeviceView["device"] });
    const zobeli = project("zobeli-web", [space("z-mac", "mac", { githubRepo: "zobeli-dev/zobeli-web" })], { githubRepo: "zobeli-dev/zobeli-web" });
    const rows = computerRows({ devices: [mac, linux], project: zobeli, cloudComputers: [cloudComputer("cc-9", "ready", "3f9c2d1e-linux")] });
    const row = rows.find((r) => r.id === "3f9c2d1e-linux");
    expect(row).toMatchObject({ isCloud: true, hint: "Online", cloudComputerId: "cc-9" });
    expect(row?.disabled).toBeUndefined();
    expect(rows.map((r) => r.id)).toEqual(["3f9c2d1e-linux", "mac"]);
    expect(sessionTarget({ project: zobeli, computer: row, kind: "local", picked: undefined })).toEqual({ kind: "cloud", spaceId: "z-mac", branch: undefined, computerDeviceId: "3f9c2d1e-linux" });
    expect(checkoutOptions(undefined, rows)[2]?.disabled).toBeUndefined();
  });

  test("a Cloud computer that isn’t up yet can be chosen, with an honest hint", () => {
    const asleepDevice = device("cloud-1", "asleep", { isCloud: true, name: "Cloud computer" });
    const hints = (state: string, presence: DeviceView["presence"] = "asleep") => computerRows({ devices: [{ ...asleepDevice, presence }], project: kestrel, cloudComputers: [cloudComputer("cc-1", state, "cloud-1")] })[0];
    expect(hints("stopped")).toMatchObject({ hint: "Asleep — wakes when you send", boot: "start" });
    expect(hints("provisioning")).toMatchObject({ hint: "Starting…", boot: "start" });
    expect(hints("ready", "online")).toMatchObject({ hint: "Online" });
    expect(hints("ready", "online")?.boot).toBeUndefined();
    // A Cloud computer whose beat stopped is asleep, never "Offline".
    expect(hints("ready", "offline")).toMatchObject({ hint: "Asleep — wakes when you send", boot: "wake" });
    for (const state of ["stopped", "provisioning", "starting", "stopping", "updating"]) expect(hints(state)?.disabled).toBeUndefined();
  });

  test("the remembered computer when usable, else a local online one, else something to explain", () => {
    const rows = computerRows({ devices: [box, mac, cloud], project: kestrel });
    expect(pickComputer(rows, "cloud-1")?.id).toBe("cloud-1");
    expect(pickComputer(rows, "box")?.id).toBe("mac");
    expect(pickComputer(rows, null)?.id).toBe("mac");
    const onlyOffline = computerRows({ devices: [box], project: kestrel });
    expect(pickComputer(onlyOffline, null)?.id).toBe("box");
    expect(pickComputer([], "mac")).toBeUndefined();
    const cloudOnly = computerRows({ devices: [box, cloud], project: kestrel });
    expect(pickComputer(cloudOnly, null)?.id).toBe("cloud-1");
  });
});

const refs: RepoRef[] = [
  { name: "origin/main", current: false },
  { name: "feature/a", current: false, worktreePath: "/wt/a" },
  { name: "main", current: true },
  { name: "release/0.5", current: false },
];

describe("checkout and branch", () => {
  test("the picked ref while it exists, else the current branch", () => {
    expect(pickedRef(refs, "feature/a")?.name).toBe("feature/a");
    expect(pickedRef(refs, "gone")?.name).toBe("main");
    expect(pickedRef(refs, undefined)?.name).toBe("main");
    expect(pickedRef(undefined, "main")).toBeUndefined();
  });

  test("refs: current first, local, then remote; filtered case-insensitively", () => {
    expect(filterRefs(refs, "").map((r) => r.name)).toEqual(["main", "feature/a", "release/0.5", "origin/main"]);
    expect(filterRefs(refs, "MAIN").map((r) => r.name)).toEqual(["main", "origin/main"]);
    expect(filterRefs(refs, "nope")).toEqual([]);
  });

  test("the menu's labels follow the picked ref, and say why an option is off", () => {
    const rows = computerRows({ devices: [mac], project: kestrel });
    const plain = checkoutOptions(refs[2], rows);
    expect(plain.map((o) => o.label)).toEqual(["Current checkout", "New worktree", "Cloud"]);
    expect(plain[1]?.description).toBe("A fresh worktree on a new branch off main");
    expect(plain[2]?.disabled).toBe("You have no Cloud computer yet. Add one on the Computers page.");
    expect(checkoutOptions(refs[1], rows)[0]?.label).toBe("Current worktree");
    const offline = checkoutOptions(undefined, computerRows({ devices: [box, cloud], project: kestrel }));
    expect(offline[0]?.disabled).toBe("None of your computers with this project is online.");
    expect(offline[2]?.disabled).toBeUndefined();
  });
});

describe("the target", () => {
  const rows = computerRows({ devices: [mac, box, cloud], project: kestrel });
  const row = (id: string) => rows.find((r) => r.id === id);

  test("a project on a computer, with the checkout plan", () => {
    expect(sessionTarget({ project: kestrel, computer: row("mac"), kind: "local", picked: refs[2] })).toEqual({ kind: "project", spaceId: "k-mac", checkout: { kind: "current", branch: "main" } });
    expect(sessionTarget({ project: kestrel, computer: row("mac"), kind: "local", picked: refs[1] })).toEqual({ kind: "project", spaceId: "k-mac", checkout: { kind: "existingWorktree", path: "/wt/a", branch: "feature/a" } });
    expect(sessionTarget({ project: kestrel, computer: row("mac"), kind: "newWorktree", picked: refs[3] })).toEqual({ kind: "project", spaceId: "k-mac", checkout: { kind: "newWorktree", base: "release/0.5" } });
  });

  test("a folder that is not a repository runs as it is", () => {
    const r = computerRows({ devices: [mac], project: docs })[0];
    expect(sessionTarget({ project: docs, computer: r, kind: "newWorktree", picked: undefined })).toEqual({ kind: "project", spaceId: "d-mac", checkout: { kind: "current" } });
  });

  test("Cloud uses the computer's own checkout when it has one", () => {
    const withCloud = project("kestrel", [space("k-mac", "mac", { githubRepo: "fennel/kestrel" }), space("k-box", "box"), space("k-cloud", "cloud-1")], { githubRepo: "fennel/kestrel" });
    const r = computerRows({ devices: [mac, cloud], project: withCloud }).find((x) => x.id === "cloud-1");
    expect(sessionTarget({ project: withCloud, computer: r, kind: "local", picked: undefined })).toMatchObject({ kind: "cloud", spaceId: "k-cloud" });
    // Not there: the checkout that knows its repository, else the project's own.
    const noRepo = project("x", [space("x-box", "box"), space("x-mac", "mac")]);
    expect(sessionTarget({ project: noRepo, computer: r, kind: "local", picked: undefined })).toMatchObject({ spaceId: "x-box" });
  });

  test("Cloud clones the checkout that knows its repository", () => {
    expect(sessionTarget({ project: kestrel, computer: row("cloud-1"), kind: "local", picked: refs[3] })).toEqual({ kind: "cloud", spaceId: "k-mac", branch: "release/0.5", computerDeviceId: "cloud-1" });
    expect(sessionTarget({ project: undefined, computer: row("cloud-1"), kind: "local", picked: undefined })).toEqual({ kind: "cloud", spaceId: undefined, branch: undefined, computerDeviceId: "cloud-1" });
  });

  test("no project is a scratch folder; no computer or no checkout there is no target", () => {
    expect(sessionTarget({ project: undefined, computer: row("mac"), kind: "local", picked: undefined })).toEqual({ kind: "none", deviceId: "mac" });
    expect(sessionTarget({ project: kestrel, computer: undefined, kind: "local", picked: undefined })).toBeUndefined();
    const other = computerRows({ devices: [device("other", "online")], project: undefined })[0];
    expect(sessionTarget({ project: kestrel, computer: other, kind: "local", picked: undefined })).toBeUndefined();
    // A Cloud computer that isn't paired yet is named by its own id.
    const unpaired = computerRows({ devices: [], project: undefined, cloudComputers: [cloudComputer("cc-2", "ready")] })[0];
    expect(sessionTarget({ project: undefined, computer: unpaired, kind: "local", picked: undefined })).toEqual({ kind: "cloud", spaceId: undefined, branch: undefined, cloudComputerId: "cc-2" });
  });

  test("why the first send cannot happen yet", () => {
    const target = sessionTarget({ project: kestrel, computer: row("mac"), kind: "local", picked: refs[2] });
    expect(blockedReason({ loaded: false, computer: row("mac"), rows, target })).toBe("Loading your computers…");
    expect(blockedReason({ loaded: true, computer: undefined, rows: [], target: undefined })).toBe("No computers yet. Sign in to Halterio on a computer to run agents there.");
    expect(blockedReason({ loaded: true, computer: undefined, rows, target: undefined })).toBe("Choose a computer to run on.");
    expect(blockedReason({ loaded: true, computer: row("box"), rows, target: undefined })).toBe("box is offline.");
    expect(blockedReason({ loaded: true, computer: row("mac"), rows, target: undefined })).toBe("Choose a computer that has this project.");
    expect(blockedReason({ loaded: true, computer: row("mac"), rows, target })).toBeUndefined();
  });
});

describe("GitHub repositories", () => {
  const gh = (fullName: string, pushedAt: number, over: Partial<GithubRepo> = {}): GithubRepo => ({ fullName, cloneUrl: `https://github.com/${fullName}.git`, defaultBranch: "main", private: false, pushedAt, ...over });
  const repos = [gh("fennel/old", 1), gh("Fennel/Kestrel", 50), gh("fennel/heron", 90), gh("fennel/docs", 70)];

  test("the section lists repositories no project covers, newest push first, searchable", () => {
    // kestrel's project covers fennel/kestrel, whatever the case.
    expect(githubRows(repos, [kestrel]).map((r) => r.fullName)).toEqual(["fennel/heron", "fennel/docs", "fennel/old"]);
    expect(githubRows(repos, [kestrel], " HER ").map((r) => r.fullName)).toEqual(["fennel/heron"]);
    // A space's own repository covers it too.
    const viaSpace = project("x", [space("x-mac", "mac", { githubRepo: "fennel/heron" })]);
    expect(githubRows(repos, [kestrel, viaSpace]).map((r) => r.fullName)).toEqual(["fennel/docs", "fennel/old"]);
    expect(projectForRepo([docs, kestrel], "FENNEL/kestrel")?.key).toBe("kestrel");
    expect(projectForRepo([docs], "fennel/kestrel")).toBeUndefined();
  });

  test("the stored choice for a repository", () => {
    expect(githubChoice("fennel/heron")).toBe("github:fennel/heron");
    expect(githubChoiceRepo("github:fennel/heron")).toBe("fennel/heron");
    expect(githubChoiceRepo("kestrel")).toBeUndefined();
    expect(githubChoiceRepo(null)).toBeUndefined();
  });

  test("a repository only on GitHub runs on Cloud only; the target clones it there", () => {
    const rows = computerRows({ devices: [mac, box, cloud], project: undefined, githubOnly: "fennel/heron" });
    expect(rows.find((r) => r.id === "mac")).toMatchObject({ hint: "Only on GitHub", disabled: "fennel/heron is only on GitHub. Run it on a Cloud computer." });
    expect(rows.find((r) => r.id === "cloud-1")?.disabled).toBeUndefined();
    expect(pickComputer(rows, "mac")?.id).toBe("cloud-1");
    const picked = { name: "main", current: true };
    expect(sessionTarget({ project: undefined, githubRepo: "fennel/heron", computer: rows.find((r) => r.id === "cloud-1"), kind: "local", picked })).toEqual({ kind: "cloud", githubRepo: "fennel/heron", branch: "main", computerDeviceId: "cloud-1" });
    expect(sessionTarget({ project: undefined, githubRepo: "fennel/heron", computer: rows.find((r) => r.id === "mac"), kind: "local", picked })).toBeUndefined();
    const unpaired = computerRows({ devices: [], project: undefined, githubOnly: "fennel/heron", cloudComputers: [cloudComputer("cc-2", "provisioning")] })[0];
    expect(sessionTarget({ project: undefined, githubRepo: "fennel/heron", computer: unpaired, kind: "local", picked: undefined })).toEqual({ kind: "cloud", githubRepo: "fennel/heron", branch: undefined, cloudComputerId: "cc-2" });
  });

  test("a remembered Cloud computer is kept while the Cloud list loads: no quick send to another computer", () => {
    // HC11: before the list is in, the Cloud computer looks like a plain Linux device without the project.
    const hc11 = device("hc11", "online", { name: "Cloud computer" });
    const linked = computerRows({ devices: [mac, hc11], project: kestrel, cloudComputers: [cloudComputer("cc-9", "ready", "hc11")] });
    const chosen = linked.find((r) => r.id === "hc11");
    expect(chosen && choiceOf(chosen)).toBe("hc11|cc-9");
    const loading = computerRows({ devices: [mac, hc11], project: kestrel });
    expect(loading.find((r) => r.id === "hc11")?.isCloud).toBe(false);
    expect(pickComputer(loading, "hc11|cc-9", { cloudLoading: true })).toBeUndefined();
    expect(blockedReason({ loaded: true, computer: undefined, rows: loading, target: undefined, cloudLoading: true })).toBe("Loading your computers…");
    // Once loaded, the same choice; without it (the account has no Cloud) the usual fallback.
    expect(pickComputer(linked, "hc11|cc-9")?.id).toBe("hc11");
    expect(pickComputer(loading, "hc11|cc-9")?.id).toBe("mac");
    // A Cloud computer the workspace already knows (a `cloud-` id) matches by its device id at once.
    const known = computerRows({ devices: [mac, cloud], project: kestrel });
    expect(pickComputer(known, "cloud-1|cc-1", { cloudLoading: true })?.id).toBe("cloud-1");
    // A remembered local computer never waits.
    expect(pickComputer(loading, "mac", { cloudLoading: true })?.id).toBe("mac");
  });

  test("a remembered Cloud computer survives pairing: the choice is its own id", () => {
    const before = computerRows({ devices: [mac], project: undefined, cloudComputers: [cloudComputer("cc-2", "ready")] });
    const chosen = before.find((r) => r.isCloud);
    expect(chosen && choiceOf(chosen)).toBe("cc-2");
    const after = computerRows({ devices: [mac, device("cloud-cc-2", "online", { isCloud: true })], project: undefined, cloudComputers: [cloudComputer("cc-2", "ready", "cloud-cc-2")] });
    expect(pickComputer(after, "cc-2")?.id).toBe("cloud-cc-2");
    expect(choiceOf(computerRows({ devices: [mac], project: undefined })[0]!)).toBe("mac");
  });
});

describe("folder paths", () => {
  test("join", () => {
    expect(joinPath("/Users/mara", "src")).toBe("/Users/mara/src");
    expect(joinPath("/", "Users")).toBe("/Users");
    expect(joinPath("C:\\Users", "mara")).toBe("C:\\Users\\mara");
    expect(joinPath("C:\\", "Users")).toBe("C:\\Users");
  });

  test("parent, stopping at a root", () => {
    expect(parentPath("/Users/mara/src")).toBe("/Users/mara");
    expect(parentPath("/Users/mara/")).toBe("/Users");
    expect(parentPath("/Users")).toBe("/");
    expect(parentPath("/")).toBeUndefined();
    expect(parentPath("C:\\Users\\mara")).toBe("C:\\Users");
    expect(parentPath("C:\\Users")).toBe("C:\\");
    expect(parentPath("C:\\")).toBeUndefined();
  });

  test("crumbs lead to each folder on the way", () => {
    expect(pathCrumbs("/Users/mara")).toEqual([
      { label: "/", path: "/" },
      { label: "Users", path: "/Users" },
      { label: "mara", path: "/Users/mara" },
    ]);
    expect(pathCrumbs("/")).toEqual([{ label: "/", path: "/" }]);
    expect(pathCrumbs("C:\\Users\\mara")).toEqual([
      { label: "C:", path: "C:\\" },
      { label: "Users", path: "C:\\Users" },
      { label: "mara", path: "C:\\Users\\mara" },
    ]);
  });
});

describe("the canvas's live line", () => {
  const row = (id: string, groupIndicator: SessionView["groupIndicator"], sortAt: number, extra: Partial<SessionView> = {}) => ({
    id,
    groupIndicator,
    sortAt,
    topLevel: true,
    settled: false,
    snoozed: false,
    active: true,
    projectKey: "kestrel",
    ...extra,
  });
  test("counts running sessions and the ones that need you, top-level and live only", () => {
    const summary = canvasSummary([
      row("a", "working", 50),
      row("b", "working", 40),
      row("c", "awaitingInput", 30),
      row("d", "errored", 10),
      row("e", "completed", 20),
      row("f", "idle", 60),
      row("side", "awaitingInput", 1, { topLevel: false }),
      row("settled", "working", 1, { settled: true }),
      row("snoozed", "working", 1, { snoozed: true }),
      row("orphan", "awaitingInput", 1, { active: false }),
    ]);
    expect(summary).toEqual({ running: 2, needYou: 3, oldestNeedingYou: "d" });
  });
  test("nothing running and nothing waiting: no line", () => {
    expect(canvasSummary([row("f", "idle", 60)])).toEqual({ running: 0, needYou: 0, oldestNeedingYou: undefined });
    expect(canvasSummary([])).toEqual({ running: 0, needYou: 0, oldestNeedingYou: undefined });
  });
  test("scoped like the sidebar: only the filtered project's sessions, and its own oldest", () => {
    const rows = [
      row("run-k", "working", 50),
      row("run-d", "working", 40, { projectKey: "docs" }),
      row("ask-k-new", "awaitingInput", 30),
      row("ask-k-old", "awaitingInput", 20),
      row("ask-d", "awaitingInput", 5, { projectKey: "docs" }),
    ];
    expect(canvasSummary(rows)).toEqual({ running: 2, needYou: 3, oldestNeedingYou: "ask-d" });
    expect(canvasSummary(rows, undefined)).toEqual({ running: 2, needYou: 3, oldestNeedingYou: "ask-d" });
    expect(canvasSummary(rows, "kestrel")).toEqual({ running: 1, needYou: 2, oldestNeedingYou: "ask-k-old" });
    expect(canvasSummary(rows, "docs")).toEqual({ running: 1, needYou: 1, oldestNeedingYou: "ask-d" });
    expect(canvasSummary(rows, "elsewhere")).toEqual({ running: 0, needYou: 0, oldestNeedingYou: undefined });
  });
});
