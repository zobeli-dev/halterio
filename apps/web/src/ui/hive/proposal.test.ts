// A bug's proposal of another bug, as crates/ui/src/transcript/hive_proposal.rs words it and
// as the New bug dialog is filled from it; and the part as the transcript reads it.
import { describe, expect, test } from "bun:test";
import { createDemoBackend } from "../../lib/backend/demo";
import { S, SP_KESTREL } from "../../lib/backend/demo/data";
import { normalizePart } from "../../lib/model/transcript";
import type { HiveProposalPart } from "../../lib/model/types";
import { madeBug, placeNames, proposalPrefill, proposer, titleLine, worksIn } from "./proposal";

const part: HiveProposalPart = { kind: "hiveProposal", id: "p", name: "Payments watch", purpose: "Watch the webhooks", species: "firefly", spaceIds: [SP_KESTREL, "gone-1"], githubRepos: ["acme/sdk"] };

describe("a proposed bug (hive_proposal.rs)", () => {
  test("the card's words", () => {
    expect(titleLine("Checkout")).toBe("Checkout proposes a new bug");
    expect(titleLine("  ")).toBe("A new bug for the Hive");
    expect(titleLine(undefined)).toBe("A new bug for the Hive");
    expect(worksIn([])).toBe("No projects picked yet");
    expect(worksIn(["api"])).toBe("Works in api");
    expect(worksIn(["api", "web", "acme/site"])).toBe("Works in api, web and acme/site");
    const ws = createDemoBackend({ speed: 0 }).workspace.get();
    expect(placeNames(ws, part)).toEqual(["kestrel", "a project on another computer", "acme/sdk"]);
    expect(placeNames(ws, { spaceIds: ["a", "b"], githubRepos: [] })).toEqual(["2 projects on other computers"]);
    // From one of Checkout's conversations, the bug's name (H13).
    expect(proposer(ws, S.leadThread)).toBe("Checkout");
    expect(proposer(ws, S.lead)).toBe("Checkout");
  });

  test("the dialog is filled with what this view knows; repositories only with Cloud on", () => {
    const ws = createDemoBackend({ speed: 0 }).workspace.get();
    const off = proposalPrefill(ws, part, false);
    expect(off).toMatchObject({ name: "Payments watch", species: "firefly", purpose: "Watch the webhooks" });
    const key = ws.projects.find((p) => p.spaces.some((s) => s.id === SP_KESTREL))?.key ?? "";
    expect(off.picks).toEqual([{ kind: "project", key }]);
    expect(proposalPrefill(ws, part, true).picks.at(-1)).toEqual({ kind: "repo", name: "acme/sdk" });
    // No species, or one this build doesn't know: the first face no bug wears.
    const fresh = proposalPrefill(ws, { ...part, species: "cicada" }, false).species;
    expect(ws.hive.some((b) => b.species === fresh)).toBe(false);
  });

  test("once a bug of that name joined since, the card opens it", () => {
    const ws = createDemoBackend({ speed: 0 }).workspace.get();
    const checkout = ws.hive.find((b) => b.sessionId === S.lead);
    if (!checkout) throw new Error("no Checkout");
    expect(madeBug(ws, " checkout ", checkout.createdAt)).toBe(S.lead);
    expect(madeBug(ws, "Checkout", checkout.createdAt + 1)).toBeUndefined();
  });

  test("the part is read as text only; one without a name is unknown", () => {
    expect(normalizePart({ kind: "hiveProposal", id: "x", name: "A", spaceIds: ["s", 3], githubRepos: null, extra: "<script>" })).toEqual({ kind: "hiveProposal", id: "x", name: "A", spaceIds: ["s"], githubRepos: [] });
    expect(normalizePart({ kind: "hiveProposal", id: "x", name: " " })).toEqual({ kind: "unknownPart", id: "x", wireKind: "hiveProposal" });
  });
});
