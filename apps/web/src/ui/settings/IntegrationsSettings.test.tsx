// Settings → Integrations, one state at a time: loading, signed out, not available yet,
// a failed load, not linked, linked, and a task list.

import { describe, expect, test } from "bun:test";
import { stubIcons } from "../test/icon-stub";
stubIcons();
import { renderToStaticMarkup } from "react-dom/server";
import type { BotSettings, BotTask } from "../../lib/backend/apis/bot";
const { IntegrationsView } = await import("./IntegrationsSettings");
import type { IntegrationsViewProps } from "./IntegrationsSettings";
import { ago, computerLabel, linearLine, stateLabel, targetChoices } from "./integrations";

const text = (html: string) => html.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();
const NOW = 1_800_000_000_000;

const NOT_LINKED: BotSettings = { target: "cloud", linear: { available: true, links: [] }, github: {} };
const LINKED: BotSettings = {
  target: "dev-1",
  linear: { available: true, links: [{ organizationId: "o", organizationName: "Zobeli", userId: "u", userName: "Dana", installed: true }] },
  github: { linked: { id: 7, login: "dana" }, installUrl: "https://github.com/apps/halterio/installations/new" },
};
const TASKS: BotTask[] = [
  { id: "t1", source: "linear", title: "DAN-117 Fix the login button", state: "running", computer: "cloud", createdAt: NOW - 600_000, updatedAt: NOW - 120_000, chatId: "chat-1" },
  { id: "t2", source: "github", title: "zobeli-dev/halterio#12 Flaky test", state: "finished", computer: "dev-1", createdAt: NOW - 9_000_000, updatedAt: NOW - 7_200_000, chatId: "chat-2", pullRequestUrl: "https://github.com/zobeli-dev/halterio/pull/13" },
  { id: "t3", source: "linear", title: "DAN-90 Old one", state: "failed", computer: "dev-gone", createdAt: NOW - 200_000_000, updatedAt: NOW - 172_800_000, outcome: "Your computer is offline" },
];

const noop = () => {};
function render(overrides: Partial<IntegrationsViewProps>) {
  const props: IntegrationsViewProps = {
    account: { kind: "loading" },
    tasks: { kind: "loading" },
    computers: [{ id: "dev-1", name: "Studio" }],
    now: NOW,
    computerName: (id) => (id === "dev-1" ? "Studio" : undefined),
    sessionReachable: (chatId) => chatId === "chat-1",
    actions: { connectLinear: noop, linkGithub: noop, disconnect: noop, setTarget: noop, retry: noop },
    ...overrides,
  };
  return renderToStaticMarkup(<IntegrationsView {...props} />);
}

describe("Settings → Integrations", () => {
  test("loading", () => {
    expect(text(render({}))).toContain("Loading…");
  });

  test("signed out asks to sign in", () => {
    expect(text(render({ account: { kind: "signedOut" } }))).toContain("Sign in to Halterio to connect Linear and GitHub.");
  });

  test("the bot switched off is a calm “Not available yet”, no controls", () => {
    const t = text(render({ account: { kind: "off" } }));
    expect(t).toContain("Not available yet.");
    expect(t).not.toContain("Couldn’t");
    expect(t).not.toContain("Connect");
    expect(t).not.toContain("Recent tasks");
  });

  test("a failed load says so with Try again", () => {
    const t = text(render({ account: { kind: "error", message: "Couldn’t load Integrations because Halterio’s servers can’t be reached." } }));
    expect(t).toContain("Couldn’t load Integrations");
    expect(t).toContain("Try again");
  });

  test("not linked: Connect Linear, Link GitHub, tasks on the Cloud computer", () => {
    const t = text(render({ account: { kind: "ready", settings: NOT_LINKED }, tasks: { kind: "ready", tasks: [] } }));
    expect(t).toContain("Linear Connect your Linear workspace, then delegate an issue to Halterio. Connect");
    expect(t).toContain("GitHub Link your GitHub sign-in so your mentions reach your computers. Link");
    expect(t).toContain("Your Cloud computer");
    expect(t).toContain("Your Cloud computer starts when a task arrives");
    expect(t).toContain("None yet. Tasks from Linear and GitHub show up here.");
    expect(t).not.toContain("This computer");
  });

  test("Link GitHub without a GitHub sign-in says where to sign in", () => {
    const t = text(render({ account: { kind: "ready", settings: NOT_LINKED }, tasks: { kind: "ready", tasks: [] }, githubSignInFirst: true }));
    expect(t).toContain("Sign in to GitHub in the Halterio app (Settings → Cloud) first, then link it here.");
    expect(t).toContain("Try again");
  });

  test("linked: who, where, the App install link and Disconnect; the chosen computer", () => {
    const html = render({ account: { kind: "ready", settings: LINKED }, tasks: { kind: "ready", tasks: [] } });
    const t = text(html);
    expect(t).toContain("Linked as Dana in Zobeli.");
    expect(t).toContain("Linked as @dana. Mention @halterio in an issue or pull request.");
    expect(html).toContain('href="https://github.com/apps/halterio/installations/new"');
    expect(t.match(/Disconnect/g)?.length).toBe(2);
    expect(html).toContain('aria-label="Tasks run on: Studio"');
    expect(t).toContain("If that computer is offline for an hour");
  });

  test("Disconnect asks once more", () => {
    const t = text(render({ account: { kind: "ready", settings: LINKED }, tasks: { kind: "ready", tasks: [] }, confirm: "github" }));
    expect(t).toContain("Disconnect for good");
  });

  test("recent tasks: source, title, state, computer, time; session and pull request links", () => {
    const html = render({ account: { kind: "ready", settings: LINKED }, tasks: { kind: "ready", tasks: TASKS } });
    const t = text(html);
    expect(t).toContain("DAN-117 Fix the login button Running Cloud computer 2m ago");
    expect(t).toContain("zobeli-dev/halterio#12 Flaky test Done Studio 2h ago Pull request");
    expect(t).toContain("DAN-90 Old one Failed A computer no longer listed 2d ago Your computer is offline");
    // Only the reachable session opens from here.
    expect(html).toContain('href="/s/chat-1"');
    expect(html).not.toContain('href="/s/chat-2"');
    expect(html).toContain('href="https://github.com/zobeli-dev/halterio/pull/13"');
    expect(html).toContain('data-icon="github-mark"');
    expect(html).toContain('data-icon="linear-mark"');
  });

  test("Linear's consent page open: the row says to finish there", () => {
    const t = text(render({ account: { kind: "ready", settings: NOT_LINKED }, tasks: { kind: "ready", tasks: [] }, linearPending: true }));
    expect(t).toContain("Finish in the Linear tab.");
    expect(t).toContain("Open again");
  });
});

describe("what the page says", () => {
  test("Linear's line", () => {
    const link = { organizationId: "o", userId: "u", installed: true };
    expect(linearLine([{ ...link, userName: "Dana", organizationName: "Zobeli" }], true)).toBe("Linked as Dana in Zobeli.");
    expect(linearLine([{ ...link, organizationName: "Zobeli" }], true)).toBe("Linked in Zobeli.");
    expect(linearLine([{ ...link, userName: "Dana", organizationName: "Zobeli", installed: false }], true)).toContain("Halterio isn’t installed in Zobeli yet");
    expect(linearLine([], false)).toContain("can’t be connected");
  });

  test("states, computers, times and choices", () => {
    expect(stateLabel("asking")).toEqual({ label: "Needs you", tone: "warning" });
    expect(computerLabel("cloud", () => undefined)).toBe("Cloud computer");
    expect(ago(NOW - 30_000, NOW)).toBe("just now");
    expect(ago(NOW - 3 * 86_400_000, NOW)).toBe("3d ago");
    expect(targetChoices("dev-9", [{ id: "dev-1", name: " " }]).map((c) => c.label)).toEqual(["Your Cloud computer", "Unnamed computer", "A computer no longer listed"]);
  });
});
