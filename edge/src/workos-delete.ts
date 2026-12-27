/**
 * What deleting an account does at WorkOS (docs/design/account-deletion.md):
 * leave every workspace, delete the user, then delete the workspaces nobody
 * is left in. Every step can run again: what is gone already is done.
 *
 * WorkOS has no transactions, and two people may leave one workspace at the
 * same time. So each looks once more after they have left ([`settleWorkspace`]):
 * whoever is last sees how it really ended up.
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
  readonly roles?: readonly { readonly slug?: string }[];
  readonly created_at?: string;
}

/** A workspace of the person's who is leaving. */
export interface LeavingWorkspace {
  readonly orgId: string;
  /** Were they an admin of it? */
  readonly admin: boolean;
  /** Only invited, and never in it. */
  readonly invited: boolean;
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

const listed = async <T>(apiKey: string, what: string, path: string, params: URLSearchParams): Promise<T[]> => {
  const all: T[] = [];
  let after: string | undefined;
  params.set("limit", String(PAGE));
  do {
    if (after) params.set("after", after);
    const res = await call(apiKey, "GET", `${path}?${params}`);
    if (!res.ok) return refused(`reading the ${what}`, res);
    const page = (await res.json()) as { data: T[]; list_metadata?: { after?: string | null } };
    all.push(...page.data);
    after = page.list_metadata?.after ?? undefined;
  } while (after);
  return all;
};

/** Every membership `filter` matches, invitations included. */
const memberships = (apiKey: string, filter: { user_id: string } | { organization_id: string }): Promise<Membership[]> => {
  const params = new URLSearchParams({ ...filter, order: "asc" });
  for (const status of ["active", "inactive", "pending"]) params.append("statuses", status);
  return listed(apiKey, "memberships", "/user_management/organization_memberships", params);
};

const isAdmin = (m: Membership): boolean => [m.role, ...(m.roles ?? [])].some((role) => role?.slug === "admin");

/** The workspaces `userId` is in, or invited to. */
export const workspacesOf = async (apiKey: string, userId: string): Promise<LeavingWorkspace[]> => {
  const mine = await memberships(apiKey, { user_id: userId });
  return [...new Set(mine.map((m) => m.organization_id))].map((orgId) => {
    const here = mine.filter((m) => m.organization_id === orgId);
    return { orgId, admin: here.some((m) => m.status === "active" && isAdmin(m)), invited: here.every((m) => m.status === "pending") };
  });
};

/** The others in `orgId`. An invitation nobody has accepted isn't somebody. */
const othersIn = async (apiKey: string, userId: string, orgId: string): Promise<Membership[]> =>
  (await memberships(apiKey, { organization_id: orgId })).filter((m) => m.user_id !== userId && m.status !== "pending");

/** With no admin among `others`: whoever has been there longest is one now. */
const handOver = async (apiKey: string, others: readonly Membership[]): Promise<void> => {
  const active = others.filter((m) => m.status === "active");
  if (active.length === 0 || active.some(isAdmin)) return;
  const next = active.reduce((a, b) => ((b.created_at ?? "") < (a.created_at ?? "") ? b : a));
  const res = await call(apiKey, "PUT", `/user_management/organization_memberships/${encodeURIComponent(next.id)}`, { role_slug: "admin" });
  if (!res.ok) refused("handing a workspace over", res);
  if (!isAdmin((await res.json()) as Membership)) throw new WorkOsAuthFailed("handing a workspace over: it has no admin still");
};

/** Take `userId` out of a workspace. Its only admin hands it over first. */
export const leaveWorkspace = async (apiKey: string, userId: string, { orgId, admin }: LeavingWorkspace): Promise<void> => {
  if (admin) await handOver(apiKey, await othersIn(apiKey, userId, orgId));
  const mine = (await memberships(apiKey, { user_id: userId })).filter((m) => m.organization_id === orgId);
  for (const m of mine) {
    const res = await call(apiKey, "DELETE", `/user_management/organization_memberships/${encodeURIComponent(m.id)}`);
    // 422: a company directory manages it; it goes with the user.
    if (!res.ok && res.status !== 404 && res.status !== 422) refused("leaving a workspace", res);
  }
};

/** Withdraw what could still bring somebody into `orgId`. */
const withdrawInvitations = async (apiKey: string, orgId: string): Promise<void> => {
  const open = (await listed<{ id: string; state?: string }>(apiKey, "invitations", "/user_management/invitations", new URLSearchParams({ organization_id: orgId }))).filter((i) => i.state === "pending");
  for (const { id } of open) {
    const res = await call(apiKey, "POST", `/user_management/invitations/${encodeURIComponent(id)}/revoke`);
    // Accepted or expired meanwhile: the next look says which.
    if (!res.ok && res.status !== 400 && res.status !== 404) refused("withdrawing an invitation", res);
  }
};

/** After `userId` left and is deleted: a workspace nobody is in goes, unless
 * they had only been invited to it. One that lost its last admin meanwhile, to
 * somebody else who left, gets one. */
export const settleWorkspace = async (apiKey: string, userId: string, { orgId, admin, invited }: LeavingWorkspace): Promise<void> => {
  if (invited) return;
  let others = await othersIn(apiKey, userId, orgId).catch((e: unknown) => {
    // It is gone already.
    if (e instanceof WorkOsAuthFailed && /HTTP (404|422)$/.test(e.message)) return undefined;
    throw e;
  });
  if (others?.length === 0) {
    await withdrawInvitations(apiKey, orgId);
    others = await othersIn(apiKey, userId, orgId);
    if (others.length === 0) {
      const res = await call(apiKey, "DELETE", `/organizations/${encodeURIComponent(orgId)}`);
      if (!res.ok && res.status !== 404) refused("deleting a workspace", res);
      return;
    }
  }
  if (admin && others) await handOver(apiKey, others);
};

/** Delete the user: their email, name, passwords and sign-ins at WorkOS. */
export const deleteUser = async (apiKey: string, userId: string): Promise<void> => {
  const res = await call(apiKey, "DELETE", `/user_management/users/${encodeURIComponent(userId)}`);
  if (!res.ok && res.status !== 404) refused("deleting the user", res);
};
