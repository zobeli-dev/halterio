// Capture the public site alongside the native product shot from landing-shot-fixture.rs.
// Run with Node and Playwright installed. No network, server or signed-in account needed.
const { chromium } = require("playwright");
const assert = require("node:assert/strict");
const { mkdir, writeFile } = require("node:fs/promises");
const path = require("node:path");

const site = path.resolve(__dirname, "../../../site");
const out = path.resolve(process.argv[2] || "/tmp/halterio-landing-site");

function serveFile(route) {
  const { hostname, pathname } = new URL(route.request().url());
  if (hostname !== "site.test") return route.abort();
  const file = /^\/(public|scripts|og)\//.test(pathname) ? pathname : "/public" + pathname;
  return route.fulfill({ path: path.join(site, file) });
}

async function capture(browser, name, width, height, mobile = false) {
  const page = await browser.newPage({
    viewport: { width, height },
    reducedMotion: "reduce",
    ...(mobile && { isMobile: true, hasTouch: true, userAgent: "Mozilla/5.0 (iPhone) AppleWebKit/605.1.15 Mobile" }),
  });
  await page.route("**/*", serveFile);
  await page.goto("https://site.test/public/index.html");
  await page.locator(".lw-row").first().waitFor();
  await page.evaluate(() => document.fonts.ready);
  await page.screenshot({ path: path.join(out, name + ".png") });
  await page.close();
}

async function captureFlight(browser) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 960 }, reducedMotion: "no-preference" });
  await page.route("**/*", serveFile);
  const start = new Date("2026-01-01T00:00:00Z");
  await page.clock.install({ time: start });
  await page.clock.pauseAt(new Date(start.getTime() + 1000));
  await page.goto("https://site.test/public/index.html");
  await page.evaluate(() => document.fonts.ready);
  const canvas = page.locator(".flight canvas");
  await canvas.waitFor();
  await page.clock.runFor(32);
  const shot = (name) => page.screenshot({
    path: name && path.join(out, "wings-" + name + ".png"),
    clip: { x: 700, y: 80, width: 700, height: 480 },
  });
  const open = await shot("open");
  await page.clock.fastForward(1400);
  const folded = await shot("folded");
  assert(!open.equals(folded), "The wings should move between frames");
  await page.getByRole("button", { name: "Pause wing animation" }).click();
  const paused = await shot();
  await page.clock.fastForward(1400);
  assert(paused.equals(await shot()), "Pausing should freeze the wings");
  await page.getByRole("button", { name: "Play wing animation" }).click();
  await page.clock.runFor(32);
  await page.clock.fastForward(1400);
  assert(!folded.equals(await shot()), "The wings should move after resuming");
  await page.emulateMedia({ reducedMotion: "reduce" });
  await canvas.waitFor({ state: "hidden" });
  await page.close();
}

async function main() {
  await mkdir(out, { recursive: true });
  const browser = await chromium.launch({ channel: "chrome", args: ["--enable-unsafe-swiftshader"] });
  try {
    const card = await browser.newPage();
    await card.route("**/*", serveFile);
    await card.setViewportSize({ width: 1200, height: 630 });
    await card.goto("https://site.test/scripts/flight.html");
    const png = await card.locator("canvas").evaluate((canvas) => canvas.toDataURL());
    await writeFile(path.join(out, "flight.png"), Buffer.from(png.split(",")[1], "base64"));
    await card.goto("https://site.test/og/og-wings.html");
    await card.evaluate(() => document.fonts.ready);
    await card.screenshot({ path: path.join(out, "og-wings.jpg"), quality: 90 });
    await capture(browser, "desktop", 1440, 960);
    await capture(browser, "tablet", 768, 1024);
    await capture(browser, "phone", 390, 844, true);
    await captureFlight(browser);
  } finally {
    await browser.close();
  }
}

main().catch((error) => { console.error(error); process.exitCode = 1; });
