// Run against the local production build and demo data. See apps/web/README.md.
// Playwright and axe are opt-in test tools, outside the app's dependency graph.
import assert from "node:assert/strict";
import { access, mkdir, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { chromium, firefox, webkit } = require("playwright");
const dist = fileURLToPath(new URL("../../apps/web/dist/", import.meta.url));
const origin = "https://demo.halterio.test";
const relay = "/s/d0c1a7e2-relay-working";
const approval = "/s/7b1e44aa-needs-you";
const failed = "/s/31f09c5d-failed";
const button = (page, name) => page.getByRole("button", { name, exact: true });

async function settle(page) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  });
}

async function demo(browser, width, height, path = "/", query = "", light = false, speed = 0) {
  const touch = width < 1024;
  const colorScheme = light ? "light" : "dark";
  const page = await browser.newPage({
    // Firefox offers touch and a narrow viewport, without mobile viewport emulation.
    viewport: { width, height }, isMobile: touch && browser.browserType() !== firefox, hasTouch: touch, reducedMotion: "reduce",
    colorScheme, locale: "en-US", serviceWorkers: "block",
  });
  page.setDefaultTimeout(5000);
  await page.addInitScript((theme) => localStorage.setItem("halterio.theme", theme), colorScheme);
  // No server, account, paired computers or external requests.
  await page.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) return route.abort();
    if (url.pathname === "/api/session") return route.fulfill({ json: { signedIn: false } });
    const asset = route.request().isNavigationRequest() ? "index.html" : "." + url.pathname;
    const file = resolve(dist, asset);
    if (!file.startsWith(resolve(dist) + sep)) return route.abort();
    try {
      await access(file);
    } catch {
      return route.fulfill({ status: 404 });
    }
    await route.fulfill({ path: file });
  });
  const params = query === "signed-out" ? "" : "?demo=1&demoSpeed=" + speed + "&" + query;
  await page.goto(origin + path + params, { waitUntil: "networkidle" });
  await page.locator("#root > :not(.boot)").first().waitFor();
  await settle(page);
  return page;
}

async function focused(locator) {
  await settle(locator.page());
  assert(await locator.evaluate((el) => el === document.activeElement), "Expected focus on " + locator);
}

async function inView(locator) {
  await settle(locator.page());
  assert(await locator.evaluate((el) => {
    const box = el.getBoundingClientRect();
    const hit = document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2);
    return box.top >= -1 && box.bottom <= innerHeight + 1 && box.left >= -1 &&
      box.right <= innerWidth + 1 && el.contains(hit);
  }), "Clipped or covered control " + locator);
}

async function searchAndDialogs(browser, inspect) {
  const p = await demo(browser, 1250, 720);
  await p.locator(".ns-chips-above .ns-chip").first().click();
  const project = p.getByRole("combobox", { name: "Search projects" });
  await inspect(p, "projects");
  await project.fill("orchid");
  await project.press("Enter");
  await focused(project);
  assert.equal(await project.getAttribute("aria-activedescendant"), null);
  await inspect(p, "no-projects");
  await project.press("ArrowDown");
  assert(await project.getAttribute("aria-activedescendant"), "Pinned actions must remain reachable");
  await button(p, "Clear search").click();
  await focused(project);
  assert.equal(await project.inputValue(), "");
  await project.fill("orchid");
  await project.press("ArrowDown");
  await project.press("Enter");
  const root = button(p, "/");
  await inView(root);
  await inspect(p, "project-folders");
  await p.keyboard.press("Escape");
  await root.waitFor({ state: "hidden" });

  const newBug = button(p, "New bug in the Hive");
  await newBug.focus();
  await newBug.press("Enter");
  const projects = button(p, "Projects Choose a project");
  await projects.click();
  const searchProjects = p.getByRole("textbox", { name: "Search projects" });
  await focused(searchProjects);
  await inspect(p, "new-bug-projects");
  await p.getByRole("switch", { name: "Select multiple" }).click();
  await searchProjects.press("ArrowDown");
  await p.keyboard.press("End");
  const last = p.getByRole("menuitemcheckbox").last();
  await focused(last);
  const name = await last.innerText();
  await p.keyboard.press("Enter");
  const checked = p.getByRole("menuitemcheckbox", { checked: true });
  await focused(checked);
  assert.equal(await checked.innerText(), name);
  await inspect(p, "new-bug-multi");
  await p.keyboard.press("Enter");
  await focused(last);
  await p.keyboard.press("Escape");
  await focused(projects);
  await p.keyboard.press("Escape");
  await focused(newBug);

  await p.locator(".hive-bug-link").first().focus();
  // WebKit's full keyboard navigation shortcut includes links and buttons.
  await p.keyboard.press(browser.browserType() === webkit ? "Alt+Tab" : "Tab");
  const more = p.locator(".hive-bug-more").first();
  await focused(more);
  await p.keyboard.press("Enter");
  await inspect(p, "bug-actions");
  await p.getByRole("menuitem", { name: "Edit…" }).click();
  await focused(p.getByRole("textbox", { name: "Name", exact: true }));
  await p.keyboard.press("Escape");
  await focused(more);

  const search = p.getByRole("searchbox", { name: "Search sessions" });
  await search.fill("checkout");
  assert.match(await p.locator(".sb").innerText(), /2 results found/);
  await inspect(p, "search-checkout");
  await search.press("ArrowDown");
  await focused(p.locator(".hive-bug-link"));
  await p.keyboard.press("Enter");
  await p.waitForURL("**/s/5e0b7a11-hive-lead*");
  // The Overview loads independently of the session. Wait for its settled crew row
  // and ensure the session and its pull request remain separate keyboard stops.
  const done = p.getByRole("button", { name: /Open Coupon codes at checkout/ });
  const pr = p.locator(".ov-done-pr", { hasText: "#409" });
  await done.focus();
  await p.keyboard.press(browser.browserType() === webkit ? "Alt+Tab" : "Tab");
  await focused(pr);
  await inView(pr);
  await inspect(p, "overview-done");
  await button(p, "Project: all projects").click();
  await inspect(p, "sidebar-projects");
  await p.getByRole("menuitemradio", { name: /Docs site/ }).click();
  await search.fill("port collide");
  await inspect(p, "search-other-project");
  await button(p, "Search all projects").click();
  await focused(search);
  assert.equal(await search.inputValue(), "port collide");
  await search.press("ArrowDown");
  await focused(p.getByRole("tree", { name: "Sessions" }));
  await p.keyboard.press("Enter");
  await p.getByRole("tab", { name: /Why does the port collide/ }).waitFor();
  await inspect(p, "side-pane");
  await search.fill("orchid");
  await inspect(p, "search-empty");
  await button(p, "Show all sessions").click();
  await focused(search);
  assert.equal(await search.inputValue(), "");
  const tree = p.getByRole("tree", { name: "Sessions" });
  const sessions = tree.locator(".sb-open");
  await sessions.first().click();
  await sessions.nth(1).click({ modifiers: ["Meta"] });
  assert.equal(await tree.locator("[data-multi]").count(), 2);
  await search.fill("Paginate the audit log API");
  assert.equal(await p.locator(".sb-bulk").count(), 0, "A new search must drop the old bulk selection");
  await search.press("ArrowDown");
  await tree.press("F2");
  await focused(p.getByRole("textbox", { name: "Session name" }));
  await inspect(p, "session-rename");
  await p.keyboard.press("Escape");
  await focused(tree);
  await tree.press("Shift+F10");
  await p.getByRole("menuitem", { name: /Open pull request #/ }).waitFor();
  await inspect(p, "session-menu");
  await p.keyboard.press("Escape");
  await focused(tree);
  await p.close();
}

async function checkHitArea(control) {
  await control.evaluate((el) => el.scrollIntoView({ block: "center" }));
  await settle(control.page());
  assert(await control.evaluate((el) => {
    const { x, y, width, height } = el.getBoundingClientRect();
    return [-20, 0, 20].every((dy) => [-20, 0, 20].every((dx) =>
      el.contains(document.elementFromPoint(x + width / 2 + dx, y + height / 2 + dy))));
  }), "Clipped or overlapping touch target " + control);
}

async function openShelves(p) {
  for (const title of ["Snoozed", "Settled"]) {
    await p.locator(".sb-shelf-header", { hasText: title }).click();
  }
  await settle(p);
  assert((await p.locator(".sb-list").boundingBox()).height >= 120, "No usable space for sessions");
  if (await p.evaluate(() => matchMedia("(pointer: coarse)").matches)) {
    await checkHitArea(p.locator("#sb-settled .sb-more").first());
  }
}

async function drawer(browser, width, height, inspect) {
  const p = await demo(browser, width, height);
  const show = button(p, "Show sidebar");
  await show.click();
  await focused(button(p, "Project: all projects"));
  const view = button(p, "View options");
  await view.click();
  await p.getByRole("menu").waitFor();
  await inspect(p, "sidebar-view-" + width);
  await p.keyboard.press("Escape");
  await focused(view);
  const list = p.getByRole("tree", { name: "Sessions" });
  await checkHitArea(list.locator(".sb-more").first());
  const sides = list.locator(".sb-rollup").first();
  await checkHitArea(sides);
  await sides.tap();
  assert.equal(await sides.getAttribute("aria-expanded"), "true");
  await checkHitArea(list.locator(".sb-row-side .sb-more").first());
  await sides.tap();
  await checkHitArea(list.locator("a.sb-pr").first());
  await openShelves(p);
  const footer = button(p, "Exit demo");
  await footer.scrollIntoViewIfNeeded();
  await inView(footer);
  await p.keyboard.press("Escape");
  await focused(show);
  await p.close();
}

async function smallScreens(browser, inspect) {
  const p = await demo(browser, 390, 366, relay);
  await inView(button(p, "Stop"));
  const steer = button(p, "Steer").first();
  await steer.scrollIntoViewIfNeeded();
  await inView(steer);
  const input = p.getByRole("textbox", { name: "Message" });
  await input.fill("/");
  const active = p.locator(".cmp-popup [aria-selected=true]");
  await active.waitFor();
  await inView(active);
  await input.press("ArrowUp");
  await inView(active);
  await inspect(p, "slash");
  await input.press(browser.browserType() === webkit ? "Alt+Shift+Tab" : "Shift+Tab");
  const list = p.getByRole("listbox", { name: "Commands and skills" });
  await focused(list);
  await p.keyboard.press("ArrowDown");
  await inView(active);
  assert.equal(await list.getAttribute("aria-activedescendant"), await active.getAttribute("id"));
  await p.keyboard.press("Escape");
  await focused(input);
  assert.equal(await input.inputValue(), "/");
  await list.waitFor({ state: "hidden" });
  await input.fill("@");
  await active.waitFor();
  await inspect(p, "mention");
  await input.press("Tab");
  await focused(input);
  assert((await input.inputValue()).length > 1, "Tab should complete the mention");
  await input.fill("Long draft. ".repeat(400));
  await inView(p.locator(".cmp-send"));
  await inspect(p, "long-draft");
  await p.locator(".cmp-model").click();
  const model = p.locator(".mp-search-input");
  await focused(model);
  assert(await p.locator("dialog:modal").count(), "The phone picker must block touches behind it");
  await inspect(p, "model");
  await model.fill("orchid");
  assert.equal(await model.getAttribute("aria-expanded"), "false");
  await inspect(p, "model-empty");
  await button(p, "Clear model search").click();
  await focused(model);
  await model.press("Escape");
  await focused(p.locator(".cmp-model"));
  await p.locator("input[type=file]").first().setInputFiles(Array.from({ length: 5 }, (_, i) => ({
    name: "Note " + i + ".txt", mimeType: "text/plain", buffer: Buffer.from("test"),
  })));
  await inView(p.locator(".cmp-send"));
  await inspect(p, "attachments");
  await button(p, "Edit").first().click();
  await inspect(p, "edit-queued");
  await p.close();

  const q = await demo(browser, 320, 366, approval, "demoFail=answer", false, 1);
  const next = button(q, "Next");
  assert(await next.isDisabled());
  await q.getByRole("button", { name: /^Token bucket/ }).click();
  assert(await next.isEnabled());
  await inView(next);
  await inspect(q, "question-picked");
  await next.click();
  await inView(next);
  await inspect(q, "question-second");
  const answer = q.getByRole("textbox", { name: "Your own answer" });
  const redis = q.getByRole("button", { name: /^Redis/ });
  // Focus the override immediately after choosing, in one turn of the event loop.
  await redis.evaluate((button) => {
    button.focus();
    button.click();
    document.querySelector(".cmp-question-input").focus();
  });
  await q.waitForTimeout(350); // past the 220 ms single-choice timer
  await focused(answer);
  assert.equal(await q.locator(".cmp-question-count").textContent(), "2/3");
  await answer.fill("Keep it local.");
  await redis.click();
  await q.waitForTimeout(350);
  await inView(q.getByText("Your text replaces the selected option."));
  await inView(button(q, "Clear answer"));
  await inView(next);
  await inspect(q, "question-override");
  await button(q, "Clear answer").click();
  await focused(answer);
  assert.equal(await answer.inputValue(), "");
  assert.equal(await redis.getAttribute("aria-pressed"), "true");
  await next.click();
  await button(q, "429 with Retry-After").click();
  await answer.fill("Include a retry hint.");
  const submit = button(q, "Submit");
  await submit.click();
  const failure = q.getByRole("alert").filter({ hasText: /disconnected/ });
  await failure.waitFor();
  await inView(failure);
  await inView(answer);
  await inView(submit);
  assert.equal(await q.locator(".cmp-question-count").textContent(), "3/3");
  assert.equal(await answer.inputValue(), "Include a retry hint.");
  assert.equal(await q.locator('.cmp-option[aria-pressed="true"]').count(), 1);
  await inspect(q, "question-retry");
  await button(q, "Back").click();
  assert.equal(await redis.getAttribute("aria-pressed"), "true");
  await redis.click();
  await submit.waitFor();
  assert.equal(await answer.inputValue(), "Include a retry hint.");
  await q.close();

  // Confirm the agent actually receives the override and the other pages' picks.
  const completed = await demo(browser, 1250, 720, approval);
  await completed.getByRole("button", { name: /^Token bucket/ }).click();
  await button(completed, "Next").click();
  await completed.getByRole("textbox", { name: "Your own answer" }).fill("Keep it local.");
  await completed.getByRole("button", { name: /^Redis/ }).click();
  await button(completed, "Next").click();
  await button(completed, "429 with Retry-After").click();
  await button(completed, "503").click();
  await button(completed, "Submit").click();
  await completed.getByText(/Token bucket per API key, Keep it local\., 429 with Retry-After, 503/).first().waitFor();
  await completed.close();

  const gate = await demo(browser, 320, 300, "/", "demoWorkspace=several");
  await inspect(gate, "workspace-short");
  for (const name of ["Fennel Labs", "Use a different account"]) {
    const action = button(gate, name);
    await action.scrollIntoViewIfNeeded();
    await inView(action);
  }
  await gate.close();

  const message = await demo(browser, 390, 844, failed);
  const copy = await button(message, "Copy message").nth(1).boundingBox();
  const fold = await message.locator(".tr-fold-head").nth(1).boundingBox();
  assert(copy.width >= 44 && copy.height >= 44 && copy.y >= fold.y + fold.height, "Copy overlaps the transcript toggle");
  await message.close();
}

async function smoke(browser, inspect) {
  await searchAndDialogs(browser, inspect);
  await drawer(browser, 390, 499, inspect);
  await drawer(browser, 820, 1180, inspect);
  await smallScreens(browser, inspect);
}

// The matrix adds light and dark states that are hard to reach in one session.
// Each row has a fresh browser context, so no search, drafts or preferences leak.
const states = [
  ["mobile-new", 390, 844],
  ["mobile-drawer", 390, 844, "/", "", "drawer"],
  ["mobile-open-shelves", 390, 844, "/", "", "shelves"],
  ["mobile-keyboard", 390, 499, "/", "", "drawer"],
  ["mobile-small", 320, 568, "/", "", "drawer"],
  ["landscape", 844, 390, "/", "", "drawer"],
  ["mobile-offline", 390, 844, "/", "demoConn=offline", "drawer"],
  ["tablet-drawer", 820, 1180, "/", "", "drawer", true],
  ["short", 1280, 590],
  ["short-expanded", 1280, 590, "/", "", "shelves"],
  ["desktop-expanded", 1366, 768, "/", "", "shelves"],
  ["desktop-light", 1280, 800, "/", "", "", true],
  ...["offline", "none", "unreachable"].map((state) => [state, 1280, 800, "/", "demoConn=" + state]),
  ["new-portrait", 320, 640],
  ["new-landscape", 844, 390],
  ["new-offline-phone", 320, 568, "/", "demoConn=offline"],
  ["account", 1280, 800, "/settings/account"],
  ["appearance", 375, 750, "/settings/appearance"],
  ["settings", 320, 568, "/settings/notifications"],
  ["computers", 1440, 900, "/computers"],
  ["computers-portrait", 320, 568, "/computers", "demoProvider=reconnect"],
  ["computers-none", 390, 844, "/computers", "demoProvider=none"],
  ["hive", 1280, 800, "/hive"],
  ["hive-mobile", 390, 844, "/hive"],
  ["hive-dialog", 1440, 900, "/", "", "hive"],
  ["hive-short", 1120, 510, "/", "", "hive"],
  ["narrow-dialog", 320, 568, "/", "", "hive"],
  ["locked", 390, 844, "/", "demoLock=pending"],
  ["workspace", 390, 844, "/", "demoWorkspace=several"],
  ["signed-out", 320, 568, "/", "signed-out"],
  ["needs", 1440, 900, approval],
  ["needs-phone", 320, 568, approval],
  ["approval-light", 390, 844, approval, "", "", true],
  ["relay-phone", 390, 844, relay],
  ["relay-short", 844, 390, relay],
  ["failed", 1280, 800, failed],
  ["failed-phone", 390, 844, failed],
  ["pr", 1280, 800, "/s/a4e8b6f0-done-pr"],
  ["missing", 390, 844, "/s/missing"],
  ["account-new", 320, 568, "/", "demoWorkspace=none", "", true],
  ["account-wait", 320, 568, "/", "demoLock=waiting", "", true],
  ["account-off", 320, 568, "/settings/account", "demoLock=off", "", true],
  ["reconnecting", 320, 568, "/", "demoConn=reconnecting", "", true],
  ["offline-session", 320, 568, relay, "demoConn=offline", "", true],
  ["providers", 320, 568, "/computers", "demoProvider=several", "", true],
  ["busy-computers", 320, 568, "/computers", "demoSandbox=busy&demoUse=max", "", true],
  ["integrations", 320, 568, "/settings/integrations", "", "", true],
  ["session-create-error", 320, 568, "/", "demoFail=create", "create", true],
  ["message-send-error", 320, 568, failed, "demoFail=send", "send", true],
  ["touch-projects", 320, 568, "/", "", "projects", true],
];

// Wait past the lazy component's loading screen before testing the actual tools.
async function surfaces(browser, inspect) {
  for (const [width, height, light] of [[1280, 790, false], [360, 640, false], [1366, 800, true], [390, 740, true]]) {
    for (const title of ["Servers", "Terminal", "Files", "Sandbox", "Changes", "History", "Pull request", "Side chat"]) {
      const p = await demo(browser, width, height, title === "Pull request" ? "/s/a4e8b6f0-done-pr" : relay, "", light);
      await button(p, "Show right pane").click();
      await p.locator(".rp-launcher-row", { hasText: title }).click();
      const panel = p.getByRole("tabpanel");
      await panel.locator(".rp-panel").first().waitFor();
      await panel.locator(".spinner").first().waitFor({ state: "hidden" });
      if (title === "Terminal") await panel.locator(".xterm-rows").getByText(/Last login/).first().waitFor();
      if (title === "Changes") await panel.locator(".rp-word").first().waitFor();
      await inspect(p, "pane-" + width + "-" + title.toLowerCase().replace(" ", "-"));
      // Only give code and diffs their own Tab stop while lines overflow.
      const lines = p.locator(".rp-file-body:visible, .md-code pre:visible");
      for (const line of await lines.all()) {
        assert(await line.evaluate((el) => (el.tabIndex === 0) === (el.scrollWidth > el.clientWidth)));
      }
      if (title === "Changes") {
        const diff = panel.locator('.rp-file-body[tabindex="0"]').first();
        await diff.press("ArrowRight");
        assert(await diff.evaluate((el) => el.scrollLeft > 0), "Right must reveal the rest of the line");
        await diff.press("ArrowLeft");
        assert.equal(await diff.evaluate((el) => el.scrollLeft), 0);
      }
      await p.close();
    }
  }
}

async function matrix(browser) {
  const name = browser.browserType().name();
  const axe = require("axe-core");
  const dir = fileURLToPath(new URL("../../target/ux-audit/" + name + "/", import.meta.url));
  await mkdir(dir, { recursive: true });
  const errors = [];
  let count = 0;
  const inspect = async (p, state) => {
    await settle(p);
    await p.screenshot({ path: dir + state + ".png", animations: "disabled", caret: "hide" });
    if (!await p.evaluate(() => Boolean(window.axe))) await p.addScriptTag({ content: axe.source });
    const violations = await p.evaluate(async () => {
      const values = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"];
      const result = await window.axe.run(document, { runOnly: { type: "tag", values } });
      return result.violations.map(({ id, nodes }) => ({ id, targets: nodes.map((node) => node.target) }));
    });
    if (violations.length) errors.push({ state, violations });
    count++;
  };
  await smoke(browser, inspect);
  await surfaces(browser, inspect);
  for (const [state, w, h, path, query, action, light] of states) {
    const p = await demo(browser, w, h, path, query, light);
    if (["drawer", "shelves", "hive", "projects"].includes(action) && w < 1024) await button(p, "Show sidebar").click();
    if (action === "shelves") await openShelves(p);
    if (action === "hive" || action === "projects") await button(p, "New bug in the Hive").click();
    if (action === "projects") {
      await button(p, "Projects Choose a project").click();
      assert((await p.getByRole("menuitemradio").first().boundingBox()).height >= 44);
    }
    if (action === "create" || action === "send") {
      const input = p.getByRole("textbox", { name: "Message" });
      const draft = "An unsent demo draft";
      await input.fill(draft);
      await p.locator(".cmp-send").first().click();
      if (action === "create") {
        await p.getByText(/Couldn’t start the session/).first().waitFor();
        assert.equal(await input.inputValue(), draft);
      } else {
        await p.getByText(draft, { exact: true }).first().waitFor();
        await inView(button(p, "Retry").last());
      }
    }
    await inspect(p, state);
    await p.close();
  }
  await writeFile(dir + "violations.json", JSON.stringify(errors, null, 2));
  assert.deepEqual(errors, [], "See " + dir + "violations.json");
  console.log(name, count, "states passed axe " + axe.version);
}

// Unlike the demo, this follows the sign-in redirect and loads the sidebar over
// the app server's normal content security policy, with two local mock engines.
async function localRig(browser) {
  const { HALTERIO_RIG_APP_URL: site, HALTERIO_RIG_EDGE_URL: edge } = process.env;
  assert.match(site ?? "", /^http:\/\/localhost:\d+$/, "Load the local URLs with scripts/web/dev-rig.sh env");
  assert.match(edge ?? "", /^http:\/\/127\.0\.0\.1:\d+$/);
  const desktop = { width: 1250, height: 770 };
  const p = await browser.newPage({ viewport: desktop, serviceWorkers: "block", reducedMotion: "reduce" });
  const errors = [];
  p.setDefaultTimeout(15_000);
  p.on("pageerror", (e) => errors.push(e.message));
  await p.exposeFunction("recordBlockedDirective", (directive) => errors.push(directive));
  await p.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (event) => window.recordBlockedDirective(event.effectiveDirective));
  });
  await p.route("**/*", (route) => new URL(route.request().url()).origin === site ? route.continue() : route.abort());
  await p.routeWebSocket("**/*", (socket) => {
    if (new URL(socket.url()).origin === edge.replace(/^http:/, "ws:")) socket.connectToServer();
    else socket.close();
  });
  const response = await p.goto(site);
  assert(response.headers()["content-security-policy"]);
  await button(p, "Sign in").click();
  const computers = p.locator(".sb-nav-row", { hasText: "Computers" }).getByText("2", { exact: true });
  await computers.waitFor();
  const search = p.getByRole("searchbox", { name: "Search sessions" });
  const recover = async () => {
    await search.fill("ux-check-" + Date.now());
    await button(p, "Show all sessions").click();
    assert.equal(await search.inputValue(), "");
    assert(await search.evaluate((el) => document.activeElement === el));
  };
  await recover();
  await p.setViewportSize({ width: 390, height: 499 });
  const show = button(p, "Show sidebar");
  await show.click();
  await recover();
  await p.keyboard.press("Escape");
  await show.waitFor();
  await p.setViewportSize(desktop);
  await p.reload();
  await computers.waitFor();
  await search.fill("check-reload");
  await search.press("Escape");
  assert.equal(await search.inputValue(), "");
  await settle(p);
  if (process.argv.includes("--questions")) {
    // Both computers share the same sidebar. Each answer must go to the
    // session on the host that asked, including after switching at phone width.
    const first = await localQuestions(p, edge, "a");
    await button(p, "Show sidebar").click();
    const second = await localQuestions(p, edge, "b");
    await p.reload();
    await checkReply(p, second);
    await button(p, "Show sidebar").click();
    await p.locator('a[href="/s/' + first.chatId + '"]').first().click();
    await checkReply(p, first);
  }
  assert.deepEqual(errors, []);
  await p.close();
}

// Opt in separately. The mock agent is hidden from the normal picker. Seed the
// two-question turn on the scratch host, then use the browser for every answer.
async function localQuestions(p, edge, computer) {
  const { ipcClient, loadManifest } = await import("./rig-lib.mjs");
  const { HALTERIO_RIG_MANIFEST: path, HALTERIO_RIG_DIR: dir } = process.env;
  assert(path && dir, "Load the local rig environment first");
  const rig = loadManifest(path);
  assert.equal(rig.edgeUrl, edge);
  assert.equal(rig.rigDir, dir);
  const engine = rig.engines[computer === "a" ? 0 : 1];
  assert.equal(engine.workspaceScope, "development");
  assert.equal(engine.project, resolve(dir, "engine-" + computer + "/project"));
  const host = await ipcClient(engine);
  const chatId = crypto.randomUUID();
  try {
    assert.equal((await host.call("EngineInfo")).deviceId, engine.deviceId);
    const config = { harness: "mock", model: null, reasoning: null, sandbox: "workspace-write" };
    await host.call("Mutate", { op: "createChat", chatId, spaceId: engine.spaceId, config });
    const request = { ...config, prompt: "Check web answers on " + computer, cwd: engine.project, autoApprove: false, resume: null };
    await host.call("QueueCommand", { chatId, command: { kind: "run", messageId: crypto.randomUUID(), request } });
  } finally {
    host.close();
  }
  await p.locator('a[href="/s/' + chatId + '"]').first().click();
  const panel = p.locator(".cmp-question");
  const answer = panel.getByRole("textbox", { name: "Your own answer" });
  const typed = computer === "a" ? "Coalesce updates for one frame" : "Keep the existing schedule";
  await answer.fill(typed);
  await button(panel, "Poll the doc host every 120ms").click();
  await p.waitForTimeout(350);
  await panel.getByText("Your text replaces the selected option.").waitFor();
  await button(panel, "Next").click();
  await button(panel, "Unit tests").click();
  await button(panel, "Golden screenshots").click();
  await button(panel, "Back").click();
  assert.equal(await answer.inputValue(), typed);
  await button(panel, "Next").click();
  assert.equal(await panel.getByRole("button", { pressed: true }).count(), 2);
  await p.setViewportSize({ width: 390, height: 395 });
  const submit = button(panel, "Submit");
  await inView(submit);
  await submit.click();
  await checkReply(p, { chatId, typed });
  await panel.waitFor({ state: "hidden" });
  return { chatId, typed };
}

async function checkReply(p, { chatId, typed }) {
  await p.waitForURL((url) => url.pathname === "/s/" + chatId);
  const transcript = p.getByRole("region", { name: "Session transcript" });
  await transcript.getByText("Locked in: " + typed, { exact: false }).first().waitFor();
  await transcript.getByText(/Proceeding with the plan/).first().waitFor();
  const reply = (await transcript.innerText()).replace(/\s+/g, " ");
  assert(reply.includes("Locked in: " + typed + ", Unit tests, Golden screenshots."));
}

const rig = process.argv.includes("--rig");
if (!rig) await access(dist + "index.html");
for (const engine of [chromium, webkit, firefox]) {
  const browser = await engine.launch();
  try {
    if (rig) await localRig(browser);
    else if (process.argv.includes("--matrix")) await matrix(browser);
    else await smoke(browser, async () => {});
    console.log(engine.name(), browser.version(), rig ? "local rig" : "demo", "interactions passed");
  } finally {
    await browser.close();
  }
}
