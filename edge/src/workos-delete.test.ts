import { afterEach, describe, expect, it, vi } from "vitest";
import { deleteUser, leaveWorkspace, signInBegan, workspacesOf } from "./workos-delete";

interface Member { id: string; user_id: string; organization_id: string; status: string; role?: { slug: string }; created_at?: string }

/** A small WorkOS: memberships in pages of two, and what was changed. */
const workos = (members: Member[], extra: Record<string, () => Response> = {}) => {
  const calls: string[] = [];
  vi.stubGlobal("fetch", async (input: string, init: RequestInit = {}) => {
    const url = new URL(input);
    const method = init.method ?? "GET";
    const key = `${method} ${url.pathname}`;
    expect(new Headers(init.headers).get("authorization")).toBe("Bearer sk");
    if (extra[key]) return extra[key]();
    if (key === "GET /user_management/organization_memberships") {
      const want = url.searchParams.getAll("statuses");
      const all = members.filter(
        (m) =>
          want.includes(m.status) &&
          (url.searchParams.get("user_id") ?? m.user_id) === m.user_id &&
          (url.searchParams.get("organization_id") ?? m.organization_id) === m.organization_id
      );
      const from = all.findIndex((m) => m.id === url.searchParams.get("after")) + 1;
      const data = all.slice(from, from + 2);
      return Response.json({ data, list_metadata: { before: null, after: from + 2 < all.length ? data.at(-1)!.id : null } });
    }
    calls.push(`${key}${init.body ? ` ${String(init.body)}` : ""}`);
    return new Response(null, { status: 204 });
  });
  return calls;
};
const member = (id: string, user: string, org: string, more: Partial<Member> = {}): Member => ({ id, user_id: user, organization_id: org, status: "active", role: { slug: "member" }, ...more });
const admin = { role: { slug: "admin" } };

afterEach(() => vi.unstubAllGlobals());

describe("leaving a workspace", () => {
  it("lists every workspace, past the first page", async () => {
    workos([member("m1", "u", "a"), member("m2", "u", "b"), member("m3", "u", "c", { status: "inactive" }), member("m4", "other", "d")]);
    expect(await workspacesOf("sk", "u")).toEqual(["a", "b", "c"]);
  });

  it("deletes one nobody else is in, invitations or not", async () => {
    const calls = workos([member("m1", "u", "a", admin), member("m2", "invited", "a", { status: "pending" })]);
    expect(await leaveWorkspace("sk", "u", "a")).toBe("deleted");
    expect(calls).toEqual(["DELETE /organizations/a"]);
  });

  it("hands one it alone administers to whoever has been there longest", async () => {
    const calls = workos([
      member("m1", "u", "a", { ...admin, created_at: "2026-01-01T00:00:00Z" }),
      member("m2", "new", "a", { created_at: "2026-03-01T00:00:00Z" }),
      member("m3", "gone", "a", { status: "inactive", created_at: "2026-01-02T00:00:00Z" }),
      member("m4", "old", "a", { created_at: "2026-02-01T00:00:00Z" })
    ]);
    expect(await leaveWorkspace("sk", "u", "a")).toBe("left");
    expect(calls).toEqual([
      'PUT /user_management/organization_memberships/m4 {"role_slug":"admin"}',
      "DELETE /user_management/organization_memberships/m1"
    ]);
  });

  it("changes nobody's role where another admin stays, or it wasn't one", async () => {
    let calls = workos([member("m1", "u", "a", admin), member("m2", "x", "a"), member("m3", "y", "a", admin)]);
    await leaveWorkspace("sk", "u", "a");
    expect(calls).toEqual(["DELETE /user_management/organization_memberships/m1"]);
    calls = workos([member("m1", "u", "a"), member("m2", "x", "a")]);
    await leaveWorkspace("sk", "u", "a");
    expect(calls).toEqual(["DELETE /user_management/organization_memberships/m1"]);
  });

  it("goes on when it was done before, and stops on anything else", async () => {
    // Its own membership is gone already: the others are left alone.
    const calls = workos([member("m2", "x", "a")]);
    expect(await leaveWorkspace("sk", "u", "a")).toBe("left");
    expect(calls).toEqual([]);
    workos([], { "DELETE /organizations/a": () => new Response("{}", { status: 404 }) });
    expect(await leaveWorkspace("sk", "u", "a")).toBe("deleted");
    workos([], { "DELETE /organizations/a": () => new Response("{}", { status: 500 }) });
    await expect(leaveWorkspace("sk", "u", "a")).rejects.toThrow("HTTP 500");
    workos([], { "GET /user_management/organization_memberships": () => new Response("{}", { status: 429 }) });
    await expect(leaveWorkspace("sk", "u", "a")).rejects.toThrow("HTTP 429");
    // Managed by a company directory: it goes with the user.
    workos([member("m1", "u", "a"), member("m2", "x", "a")], { "DELETE /user_management/organization_memberships/m1": () => new Response("{}", { status: 422 }) });
    expect(await leaveWorkspace("sk", "u", "a")).toBe("left");
  });
});

describe("the user", () => {
  it("is deleted, once", async () => {
    const calls = workos([]);
    await deleteUser("sk", "u");
    expect(calls).toEqual(["DELETE /user_management/users/u"]);
    workos([], { "DELETE /user_management/users/u": () => new Response("{}", { status: 404 }) });
    await deleteUser("sk", "u");
    workos([], { "DELETE /user_management/users/u": () => new Response("{}", { status: 503 }) });
    await expect(deleteUser("sk", "u")).rejects.toThrow("HTTP 503");
  });

  it("says when a sign-in began, and nothing for one it doesn't know", async () => {
    const sessions = () => Response.json({ data: [{ id: "s2", created_at: "2026-12-27T10:00:00Z" }, { id: "s1", created_at: "2026-12-01T10:00:00Z" }] });
    workos([], { "GET /user_management/users/u/sessions": sessions });
    expect(await signInBegan("sk", "u", "s1")).toBe(Date.parse("2026-12-01T10:00:00Z"));
    expect(await signInBegan("sk", "u", "s3")).toBeUndefined();
  });
});
