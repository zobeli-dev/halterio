import { expect, vi } from "vitest";

export interface Member { id: string; user_id: string; organization_id: string; organization_name?: string; status: string; role?: { slug: string }; created_at?: string }
/** `signedInAt`: when whoever has a code last proved who they are, in ms
 * (unless it is now); null: WorkOS doesn't say. `gone`: deleted users. */
export interface World { members: Member[]; codes?: Record<string, string>; signedInAt?: number | null; invitations?: { id: string; organization_id: string; state: string }[]; gone?: string[] }

const token = (claims: object): string => ["{}", JSON.stringify(claims), "s"].map((part) => btoa(part).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "")).join(".");

/** A small WorkOS that keeps its word: lists in pages of two, and what was
 * changed. `extra` answers in place of it. A sign-in code works once. */
export const workos = (world: World, extra: Record<string, () => Response | undefined> = {}) => {
  const calls: string[] = [];
  vi.stubGlobal("fetch", async (input: string, init: RequestInit = {}) => {
    const url = new URL(input);
    const method = init.method ?? "GET";
    const key = `${method} ${url.pathname}`;
    if (key === "POST /user_management/authenticate") {
      const { code } = JSON.parse(String(init.body)) as { code: string };
      const user = world.codes?.[code];
      delete world.codes?.[code];
      const at = world.signedInAt === undefined ? Date.now() : world.signedInAt;
      const access_token = token({ sub: user, ...(at === null ? {} : { auth_time: Math.floor(at / 1000) }) });
      return user === undefined ? Response.json({ error: "invalid_grant" }, { status: 400 }) : Response.json({ user: { id: user, email: "" }, access_token, refresh_token: "r" });
    }
    expect(new Headers(init.headers).get("authorization")).toBe("Bearer sk");
    if (method !== "GET") calls.push(`${key}${init.body ? ` ${String(init.body)}` : ""}`);
    const other = extra[key]?.();
    if (other) return other;
    const org = url.searchParams.get("organization_id");
    const page = <T extends { id: string }>(all: T[]) => {
      const from = all.findIndex((m) => m.id === url.searchParams.get("after")) + 1;
      const data = all.slice(from, from + 2);
      return Response.json({ data, list_metadata: { before: null, after: from + 2 < all.length ? data.at(-1)!.id : null } });
    };
    if (key === "GET /user_management/organization_memberships") {
      const want = url.searchParams.getAll("statuses");
      return page(world.members.filter((m) => want.includes(m.status) && (url.searchParams.get("user_id") ?? m.user_id) === m.user_id && (org ?? m.organization_id) === m.organization_id));
    }
    if (key === "GET /user_management/invitations") return page((world.invitations ?? []).filter((i) => i.organization_id === org));
    const [, , what, id, act] = url.pathname.split("/");
    if (what === "organization_memberships") {
      const m = world.members.find((x) => x.id === id);
      if (!m) return new Response("{}", { status: 404 });
      if (method === "PUT") return Response.json(Object.assign(m, { role: { slug: (JSON.parse(String(init.body)) as { role_slug: string }).role_slug } }));
      world.members = world.members.filter((x) => x !== m);
    }
    if (what === "users") {
      if (world.gone?.includes(id!)) return new Response("{}", { status: 404 });
      if (method === "GET") return Response.json({ id });
      (world.gone ??= []).push(id!);
      world.members = world.members.filter((m) => m.user_id !== id);
    }
    if (what === "invitations" && act === "revoke") world.invitations = (world.invitations ?? []).filter((i) => i.id !== id);
    if (url.pathname.startsWith("/organizations/")) world.members = world.members.filter((m) => m.organization_id !== url.pathname.split("/")[2]);
    return new Response(null, { status: 204 });
  });
  return calls;
};
export const member = (id: string, user: string, org: string, more: Partial<Member> = {}): Member => ({ id, user_id: user, organization_id: org, status: "active", role: { slug: "member" }, ...more });
export const admin = { role: { slug: "admin" } };
