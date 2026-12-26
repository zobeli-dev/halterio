import { describe, expect, test } from "bun:test";
import { stubIcons } from "../test/icon-stub";
stubIcons();
import { renderToStaticMarkup } from "react-dom/server";
const { BackendProvider } = await import("../../app/backend-context");
import { createDemoBackend } from "../../lib/backend/demo";
import type { DemoProviderState } from "../../lib/backend/demo/providers";
import type { DemoUseState } from "../../lib/backend/demo/use";
const { ProviderSection } = await import("./ProviderSection");
const { CloudSection } = await import("./CloudSection");
const { UseSection } = await import("./UseSection");

const html = (provider?: DemoProviderState, use?: DemoUseState) => {
  const backend = createDemoBackend({ speed: 0, provider, use });
  // As its list answers: two sandboxes beside the running Cloud computer.
  backend.sandbox.list.subscribe(() => {});
  const out = renderToStaticMarkup(
    <BackendProvider backend={backend}>
      <ProviderSection />
      <CloudSection homeName={undefined} picture={{ agents: new Map(), others: [], summary: undefined, list: undefined }} />
      <UseSection />
    </BackendProvider>,
  );
  backend.dispose();
  return out;
};

describe("the Cloud provider card", () => {
  test("an edge from before cloud providers: no card", () => {
    expect(html("old")).not.toContain("Cloud provider");
  });

  test("a server that offers no provider: Cloud isn't available, and nothing invites to connect", () => {
    const t = html("unoffered");
    expect(t).toContain("Cloud isn’t available for this account yet.");
    expect(t).not.toContain("Cloud provider");
    expect(t).not.toContain("Connect");
  });

  test("nothing connected: every provider, and your own server", () => {
    const t = html("none");
    for (const name of ["Boat", "Fly.io Sprites", "Freestyle", "Railway", "Daytona", "Your own server"]) expect(t).toContain(name);
  });

  test("which one new machines go to is asked only when there is a choice", () => {
    expect(html()).not.toContain("New sandboxes");
    expect(html("several")).toContain("New sandboxes");
  });
});

describe("how agents use Cloud", () => {
  test("as many as they need, with the edge's defaults", () => {
    const t = html();
    for (const said of ["As many as they need", "From 8 machines", "After 30 minutes", "After 15 minutes", "After 7 days"]) expect(t).toContain(said);
    expect(t).not.toContain("machines are running");
    expect(t).toContain("You have 1.");
  });

  test("an edge from before the setting, or nothing connected: no section", () => {
    expect(html(undefined, "old")).toContain("1 of 4 in use.");
    for (const t of [html(undefined, "old"), html("old"), html("none"), html("unoffered")]) expect(t).not.toContain("How agents use Cloud");
  });
});
