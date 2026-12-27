/**
 * What deleting an account does at WorkOS (docs/design/account-deletion.md):
 * leave every workspace, delete the ones nobody else is in, and delete the
 * user last. Every step can run again: what is gone already is done.
 */
import { WorkOsAuthFailed } from "./workos";

const API = "https://api.workos.com";
const PAGE = 100;

interface Membership {
  readonly id: string;
  readonly user_id: string;
  readonly organization_id: string;
  readonly status: "active" | "inactive" | "pending";
  readonly role?: { readonly slug?: string };
  readonly created_at?: string;
}

const call = async (apiKey: string, method: string, path: string, body?: unknown): Promise<Response> =>
  fetch(`${API}${path}`, {
    method,
    headers: { authorization: `Bearer ${apiKey}`, ...(body === undefined ? {} : { "content-type": "application/json" }) },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    signal: AbortSignal.timeout(20_000)
  });

const refused = (what: string, res: Response): never => {
  throw new WorkOsAuthFailed(`${what}: HTTP ${res.status}`);
};

/** When the sign-in `sid` of `userId` began; undefined when WorkOS has none
 * by that id. A copied token can't change this, unlike the token's own times:
 * only signing in makes a new sign-in. */
export const signInBegan = async (apiKey: string, userId: string, sid: string): Promise<number | undefined> => {
  const res = await call(apiKey, "GET", `/user_management/users/${encodeURIComponent(userId)}/sessions?limit=${PAGE}&order=desc`);
  if (!res.ok) return refused("reading the sign-ins", res);
  const { data } = (await res.json()) as { data: { id: string; created_at: string }[] };
  const began = Date.parse(data.find((session) => session.id === sid)?.created_at ?? "");
  return Number.isNaN(began) ? undefined : began;
};

/** Every membership `filter` matches, invitations included. */
const memberships = async (apiKey: string, filter: { user_id: string } | { organization_id: string }): Promise<Membership[]> => {
  const all: Membership[] = [];
  let after: string | undefined;
  do {
    const params = new URLSearchParams({ ...filter, limit: String(PAGE), order: "asc", ...(after ? { after } : {}) });
    for (const status of ["active", "inactive", "pending"]) params.append("statuses", status);
    const res = await call(apiKey, "GET", `/user_management/organization_memberships?${params}`);
    if (!res.ok) return refused("reading the memberships", res);
    const page = (await res.json()) as { data: Membership[]; list_metadata?: { after?: string | null } };
    all.push(...page.data);
    after = page.list_metadata?.after ?? undefined;
  } while (after);
  return all;
};

/** The workspaces `userId` is in. */
export const workspacesOf = async (apiKey: string, userId: string): Promise<string[]> =>
  [...new Set((await memberships(apiKey, { user_id: userId })).map((m) => m.organization_id))];

const isAdmin = (m: Membership): boolean => m.role?.slug === "admin";

/** Take `userId` out of `orgId`. Nobody else in it: it is deleted. Its only
 * admin: whoever has been in it longest becomes one first. An invitation
 * nobody has accepted doesn't count as somebody. */
export const leaveWorkspace = async (apiKey: string, userId: string, orgId: string): Promise<"left" | "deleted"> => {
  const all = await memberships(apiKey, { organization_id: orgId });
  const mine = all.filter((m) => m.user_id === userId);
  const others = all.filter((m) => m.user_id !== userId && m.status !== "pending");
  if (others.length === 0) {
    const res = await call(apiKey, "DELETE", `/organizations/${encodeURIComponent(orgId)}`);
    if (!res.ok && res.status !== 404) refused("deleting a workspace", res);
    return "deleted";
  }
  const active = others.filter((m) => m.status === "active");
  if (mine.some(isAdmin) && !active.some(isAdmin) && active.length > 0) {
    const next = active.reduce((a, b) => ((b.created_at ?? "") < (a.created_at ?? "") ? b : a));
    const res = await call(apiKey, "PUT", `/user_management/organization_memberships/${encodeURIComponent(next.id)}`, { role_slug: "admin" });
    if (!res.ok) refused("handing a workspace over", res);
  }
  for (const m of mine) {
    const res = await call(apiKey, "DELETE", `/user_management/organization_memberships/${encodeURIComponent(m.id)}`);
    // 422: a company directory manages it; it goes with the user.
    if (!res.ok && res.status !== 404 && res.status !== 422) refused("leaving a workspace", res);
  }
  return "left";
};

/** Delete the user: their email, name, passwords and sign-ins at WorkOS. */
export const deleteUser = async (apiKey: string, userId: string): Promise<void> => {
  const res = await call(apiKey, "DELETE", `/user_management/users/${encodeURIComponent(userId)}`);
  if (!res.ok && res.status !== 404) refused("deleting the user", res);
};
