import { afterEach, describe, expect, it, vi } from "vitest";
import { admin, member, workos, type World } from "../test/workos-fake";
import { deleteUser, leaveWorkspace, settleWorkspace, workspacesOf } from "./workos-delete";

afterEach(() => vi.unstubAllGlobals());

describe("the workspaces of someone who leaves", () => {
  it("are all found, past the first page, and what they were there", async () => {
    workos({ members: [member("m1", "u", "a", admin), member("m2", "u", "b"), member("m3", "u", "c", { status: "inactive" }), member("m5", "u", "e", { status: "pending" }), member("m4", "other", "d")] });
    expect(await workspacesOf("sk", "u")).toEqual([
      { orgId: "a", invited: false },
      { orgId: "b", invited: false },
      { orgId: "c", invited: false },
      { orgId: "e", invited: true }
    ]);
  });

  it("are none once the user is deleted, and unknown when the list only fails", async () => {
    const list = { "GET /user_management/organization_memberships": () => new Response("{}", { status: 404 }) };
    workos({ members: [], gone: ["u"] }, list);
    expect(await workspacesOf("sk", "u")).toEqual([]);
    workos({ members: [] }, list);
    await expect(workspacesOf("sk", "u")).rejects.toThrow("HTTP 404");
    workos({ members: [], gone: ["u"] }, { "GET /user_management/organization_memberships": () => new Response("{}", { status: 500 }) });
    await expect(workspacesOf("sk", "u")).rejects.toThrow("HTTP 500");
  });

  it("are handed to whoever has been there longest, by their only admin", async () => {
    const calls = workos({
      members: [
        member("m1", "u", "a", { ...admin, created_at: "2026-01-01T00:00:00Z" }),
        member("m2", "new", "a", { created_at: "2026-03-01T00:00:00Z" }),
        member("m3", "gone", "a", { status: "inactive", created_at: "2026-01-02T00:00:00Z" }),
        member("m4", "old", "a", { created_at: "2026-02-01T00:00:00Z" })
      ]
    });
    await leaveWorkspace("sk", "u", "a");
    await settleWorkspace("sk", "u", "a");
    expect(calls).toEqual(['PUT /user_management/organization_memberships/m4 {"role_slug":"admin"}', "DELETE /user_management/organization_memberships/m1"]);
  });

  it("keep their roles where another admin stays", async () => {
    for (const role of [admin, {}]) {
      const calls = workos({ members: [member("m1", "u", "a", role), member("m2", "x", "a"), member("m3", "y", "a", admin)] });
      await leaveWorkspace("sk", "u", "a");
      await settleWorkspace("sk", "u", "a");
      expect(calls).toEqual(["DELETE /user_management/organization_memberships/m1"]);
    }
  });

  it("have an admin still when both of theirs leave at once", async () => {
    const world = { members: [member("m1", "u", "a", admin), member("m2", "v", "a", admin), member("m3", "x", "a")] };
    workos(world);
    // Each sees the other there, and leaves.
    await Promise.all([leaveWorkspace("sk", "u", "a"), leaveWorkspace("sk", "v", "a")]);
    expect(world.members).toEqual([member("m3", "x", "a")]);
    await Promise.all([settleWorkspace("sk", "u", "a"), settleWorkspace("sk", "v", "a")]);
    expect(world.members).toEqual([member("m3", "x", "a", admin)]);
  });

  it("have an admin still when the only one hands it to somebody who leaves as well", async () => {
    const world = { members: [member("m1", "u", "a", { ...admin, created_at: "1" }), member("m2", "v", "a", { created_at: "2" }), member("m3", "x", "a", { created_at: "3" })] };
    // v isn't an admin when they look, and one a moment later.
    workos(world, {
      "DELETE /user_management/organization_memberships/m2": () => {
        expect(world.members.find((m) => m.id === "m2")!.role).toEqual({ slug: "member" });
        world.members = world.members.map((m) => (m.id === "m2" ? { ...m, ...admin } : m)).filter((m) => m.id !== "m1");
        return undefined;
      }
    });
    await leaveWorkspace("sk", "v", "a");
    expect(world.members.map((m) => [m.id, m.role!.slug])).toEqual([["m3", "member"]]);
    await settleWorkspace("sk", "v", "a");
    expect(world.members.map((m) => [m.id, m.role!.slug])).toEqual([["m3", "admin"]]);
  });

  it("are handed on by somebody who was made an admin while they were leaving", async () => {
    const world = { members: [member("m2", "v", "a", { ...admin, created_at: "2" }), member("m3", "x", "a", { created_at: "3" })] };
    const calls = workos(world);
    // Whatever they were when they asked to go: it is read now.
    await leaveWorkspace("sk", "v", "a");
    expect(calls).toEqual(['PUT /user_management/organization_memberships/m3 {"role_slug":"admin"}', "DELETE /user_management/organization_memberships/m2"]);
  });

  it("aren't left before the new admin is one", async () => {
    const world = { members: [member("m1", "u", "a", admin), member("m2", "x", "a")] };
    const calls = workos(world, { "PUT /user_management/organization_memberships/m2": () => Response.json(member("m2", "x", "a")) });
    await expect(leaveWorkspace("sk", "u", "a")).rejects.toThrow("no admin");
    expect(calls).toEqual(['PUT /user_management/organization_memberships/m2 {"role_slug":"admin"}']);
  });
});

describe("a workspace nobody is in any more", () => {
  it("is deleted after its invitations, and only then", async () => {
    const world: World = { members: [member("m1", "u", "a", admin), member("m2", "invited", "a", { status: "pending" })], invitations: [{ id: "i1", organization_id: "a", state: "pending" }, { id: "i2", organization_id: "a", state: "expired" }] };
    const calls = workos(world);
    await leaveWorkspace("sk", "u", "a");
    expect(calls).toEqual(["DELETE /user_management/organization_memberships/m1"]);
    await settleWorkspace("sk", "u", "a");
    expect(calls.slice(1)).toEqual(["POST /user_management/invitations/i1/revoke", "DELETE /organizations/a"]);
  });

  it("stays when somebody came in meanwhile", async () => {
    const world: World = { members: [], invitations: [{ id: "i1", organization_id: "a", state: "pending" }] };
    const calls = workos(world, {
      "POST /user_management/invitations/i1/revoke": () => {
        world.members.push(member("m2", "just-in", "a"));
        return new Response("{}", { status: 400 });
      }
    });
    await settleWorkspace("sk", "u", "a");
    expect(calls).toEqual(["POST /user_management/invitations/i1/revoke", 'PUT /user_management/organization_memberships/m2 {"role_slug":"admin"}']);
  });

});

it("goes on when it was done before, and stops on anything else", async () => {
  const calls = workos({ members: [member("m2", "x", "a", admin)] });
  await leaveWorkspace("sk", "u", "a");
  await settleWorkspace("sk", "u", "a");
  expect(calls).toEqual([]);
  const answer = (status: number) => () => new Response("{}", { status });
  workos({ members: [] }, { "DELETE /organizations/a": answer(404) });
  await settleWorkspace("sk", "u", "a");
  workos({ members: [] }, { "GET /user_management/organization_memberships": answer(404) });
  await leaveWorkspace("sk", "u", "a");
  await settleWorkspace("sk", "u", "a");
  workos({ members: [] }, { "DELETE /organizations/a": answer(500) });
  await expect(settleWorkspace("sk", "u", "a")).rejects.toThrow("HTTP 500");
  workos({ members: [] }, { "GET /user_management/organization_memberships": answer(429) });
  await expect(settleWorkspace("sk", "u", "a")).rejects.toThrow("HTTP 429");
  // Managed by a company directory: it goes with the user.
  workos({ members: [member("m1", "u", "a"), member("m2", "x", "a")] }, { "DELETE /user_management/organization_memberships/m1": answer(422) });
  await leaveWorkspace("sk", "u", "a");

  const deleted = workos({ members: [] });
  await deleteUser("sk", "u");
  expect(deleted).toEqual(["DELETE /user_management/users/u"]);
  workos({ members: [] }, { "DELETE /user_management/users/u": answer(404) });
  await deleteUser("sk", "u");
  workos({ members: [] }, { "DELETE /user_management/users/u": answer(503) });
  await expect(deleteUser("sk", "u")).rejects.toThrow("HTTP 503");
});
