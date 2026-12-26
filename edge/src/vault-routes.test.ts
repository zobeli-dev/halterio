import { describe, expect, it } from "vitest";
import { githubGrantAllowed } from "./vault-routes";

describe("githubGrantAllowed", () => {
  it("binds a Cloud session machine to its own chat's repository", () => {
    const machine = { vaultScoped: false, computer: false, ownRepo: "acme/app" };
    expect(githubGrantAllowed({ ...machine, repo: "acme/app" })).toBe(true);
    expect(githubGrantAllowed({ ...machine, repo: "ACME/App" })).toBe(true);
    expect(githubGrantAllowed({ ...machine, repo: "acme/other" })).toBe(false);
    expect(githubGrantAllowed({ ...machine, ownRepo: undefined, repo: "acme/app" })).toBe(false);
    expect(githubGrantAllowed({ ...machine, repo: undefined })).toBe(false);
  });

  it("lets a Cloud computer's vault identity ask for any one repository", () => {
    const computer = { vaultScoped: true, computer: true, ownRepo: undefined };
    expect(githubGrantAllowed({ ...computer, repo: "acme/app" })).toBe(true);
    expect(githubGrantAllowed({ ...computer, repo: "someone/else" })).toBe(true);
    expect(githubGrantAllowed({ ...computer, repo: "acme" })).toBe(false);
    expect(githubGrantAllowed({ ...computer, repo: "acme/app/extra" })).toBe(false);
    expect(githubGrantAllowed({ ...computer, repo: 7 })).toBe(false);
  });

  it("refuses a vault-scoped token that isn't a Cloud computer's", () => {
    expect(githubGrantAllowed({ vaultScoped: true, computer: false, ownRepo: "acme/app", repo: "acme/app" })).toBe(false);
  });
});
