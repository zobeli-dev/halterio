// Halterio is free and sells nothing: no price, credit or plan of Halterio's on any page, in
// what crawlers read, or in the scripts. A plan may be named only when it's an agent's.
//   cd site && bun test

import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";

const ROOT = path.resolve(import.meta.dir, "..");
const read = (file: string) => readFileSync(path.join(ROOT, file), "utf8");
const inPublic = readdirSync(path.join(ROOT, "public")).map((f) => `public/${f}`);
const PAGES = inPublic.filter((f) => f.endsWith(".html"));
const TEXTS = [...PAGES, "public/llms.txt", "public/account.js", "public/delete-account.js", "public/app.js", "account.ts", "delete-account.ts", "server.ts", "og/og.html", "og/og-wings.html"];

const SELLING: RegExp[] = [
  /(?:[$€£]\s?\d|US\$|\bUSD\s?\d|\d\s?(?:¢|USD\b|dollars?\b))/i,
  /\b(?:a|per|each) month\b|\/\s?month\b|\bmonthly\b/i,
  /\bcredits?\b/i,
  /\b(?:machine|cloud|extra|more|buy|your|month’s) hours\b/i,
  /\bstripe\b|\bbilling portal\b|\bmanage billing\b|\/api\/(?:checkout|portal)\b/i,
  /\bsubscri(?:be|ption)\b/i,
  /[?&]plan=|\b(?:choose|upgrade to|halterio) (?:base|pro|max)\b/i,
];

// The agents' own plans, the only ones the site talks about.
const AGENT_PLANS = [
  /your (?:own|existing) (?:agent )?plans?\b/gi,
  /\bCLIs and plans you already have\b/gi,
  /\bwatch (?:each )?plan(?:’s)? usage\b/gi,
  /\bhow much of each plan is left\b/gi,
  /\bUsage meters per plan\b/gi,
  /\bWhen a plan's usage limit stops an agent\b/gi,
  /\byour Cursor plan\b/gi,
];

const offences = (text: string): string[] => {
  const rest = AGENT_PLANS.reduce((t, ok) => t.replace(ok, ""), text);
  return [...SELLING, /\bplans?\b/i].flatMap((bad) => {
    const at = rest.search(bad);
    return at < 0 ? [] : [rest.slice(Math.max(0, at - 40), at + 40).replace(/\s+/g, " ")];
  });
};

/** Every value of `key` in a JSON-LD graph. */
const valuesOf = (node: unknown, key: string): unknown[] => {
  if (Array.isArray(node)) return node.flatMap((n) => valuesOf(n, key));
  if (typeof node !== "object" || node === null) return [];
  return Object.entries(node).flatMap(([k, v]) => (k === key ? [v] : valuesOf(v, key)));
};

describe("Halterio is free", () => {
  for (const file of TEXTS) {
    test(`${file} sells nothing`, () => expect(offences(read(file))).toEqual([]));
  }

  test("what it used to say would fail", () => {
    for (const old of ["from $20 a month", "Pro $50/month", "Every plan includes one.", "250 machine hours", "Your plan’s hours", "You’re out of credits.", "Choose Base", "/account?plan=pro", "Subscribe to Pro"]) {
      expect(offences(old)).not.toEqual([]);
    }
    expect(offences("signed in to your own plans. It shows how much of each plan is left")).toEqual([]);
  });

  test("every offer in the structured data costs 0", () => {
    const prices = PAGES.flatMap((file) =>
      [...read(file).matchAll(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/g)].flatMap((m) => valuesOf(JSON.parse(m[1]!), "price")),
    );
    expect(prices.length).toBeGreaterThan(0);
    expect(new Set(prices)).toEqual(new Set(["0"]));
  });
});
