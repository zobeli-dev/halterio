/**
 * What deleting an account does at WorkOS (docs/design/account-deletion.md):
 * leave every workspace, delete the user, then delete the workspaces nobody
 * is left in. Every step can run again: what is gone already is done.
 *
 * WorkOS has no transactions, and several people may leave one workspace at
 * the same time, handing it to each other. So each reads anew who is in it
 * right before they leave, and looks once more after ([`settleWorkspace`]):
 * whoever is last sees how it really ended up.
 */
import { WorkOsAuthFailed } from "./workos";

const API = "https://api.workos.com";
const PAGE = 100;

interface Membership {
  readonly id: string;
  readonly user_id: string;
  readonly organization_id: string;
  readonly organization_name?: string | null;
  readonly status: "active" | "inactive" | "pending";
  readonly role?: { readonly slug?: string };
  readonly roles?: readonly { readonly slug?: string }[];
  readonly created_at?: string;
}

/** WorkOS said no. */
class Refused extends WorkOsAuthFailed {
  constructor(what: string, readonly status: number) {
    super(`${what}: HTTP ${status}`);
  }
}

/** A workspace of the person's who is leaving. */
export interface LeavingWorkspace {
  readonly orgId: string;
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
  throw new Refused(what, res.status);
};

/** What a list of somebody or something that is gone answers. */
const isGone = (e: unknown): boolean => e instanceof Refused && (e.status === 404 || e.status === 422);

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

const userGone = async (apiKey: string, userId: string): Promise<boolean> => (await call(apiKey, "GET", `/user_management/users/${encodeURIComponent(userId)}`)).status === 404;

/** The workspaces `userId` is in, or invited to. None for a user who is
 * deleted already: the work was started over. */
export const workspacesOf = async (apiKey: string, userId: string): Promise<(LeavingWorkspace & { readonly name?: string })[]> => {
  const mine = await memberships(apiKey, { user_id: userId }).catch(async (e: unknown) => {
    if (isGone(e) && (await userGone(apiKey, userId))) return [];
    throw e;
  });
  return [...new Set(mine.map((m) => m.organization_id))].map((orgId) => {
    const here = mine.filter((m) => m.organization_id === orgId);
    const name = here[0]?.organization_name;
    return { orgId, invited: here.every((m) => m.status === "pending"), ...(name ? { name } : {}) };
  });
};

/** Everybody in `orgId`, `userId` apart. Undefined: there is no such
 * workspace any more. An invitation nobody has accepted isn't somebody. */
const peopleIn = async (apiKey: string, userId: string, orgId: string): Promise<{ mine: Membership[]; others: Membership[] } | undefined> => {
  const all = await memberships(apiKey, { organization_id: orgId }).catch((e: unknown) => {
    if (isGone(e)) return undefined;
    throw e;
  });
  return all && { mine: all.filter((m) => m.user_id === userId), others: all.filter((m) => m.user_id !== userId && m.status !== "pending") };
};

/** With no admin among `others`: whoever has been there longest is one now. */
const handOver = async (apiKey: string, others: readonly Membership[]): Promise<void> => {
  const active = others.filter((m) => m.status === "active");
  if (active.length === 0 || active.some(isAdmin)) return;
  const next = active.reduce((a, b) => ((b.created_at ?? "") < (a.created_at ?? "") ? b : a));
  const res = await call(apiKey, "PUT", `/user_management/organization_memberships/${encodeURIComponent(next.id)}`, { role_slug: "admin" });
  if (!res.ok) refused("handing a workspace over", res);
  if (!isAdmin((await res.json()) as Membership)) throw new WorkOsAuthFailed("handing a workspace over: it has no admin still");
};

/** Take `userId` out of a workspace. Its only admin hands it over first,
 * whoever made them one and however lately. */
export const leaveWorkspace = async (apiKey: string, userId: string, orgId: string): Promise<void> => {
  const { mine, others } = (await peopleIn(apiKey, userId, orgId)) ?? { mine: [], others: [] };
  if (mine.some((m) => m.status === "active" && isAdmin(m))) await handOver(apiKey, others);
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

/** After `userId`, who was in `orgId`, left it and is deleted: a workspace
 * nobody is in goes. One without an admin gets one, whatever `userId` was:
 * somebody else who left may just have made them one. */
export const settleWorkspace = async (apiKey: string, userId: string, orgId: string): Promise<void> => {
  let others = (await peopleIn(apiKey, userId, orgId))?.others;
  if (others?.length === 0) {
    await withdrawInvitations(apiKey, orgId);
    others = (await peopleIn(apiKey, userId, orgId))?.others;
    if (others?.length === 0) {
      const res = await call(apiKey, "DELETE", `/organizations/${encodeURIComponent(orgId)}`);
      if (!res.ok && res.status !== 404) refused("deleting a workspace", res);
      return;
    }
  }
  if (others) await handOver(apiKey, others);
};

/** Delete the user: their email, name, passwords and sign-ins at WorkOS. */
export const deleteUser = async (apiKey: string, userId: string): Promise<void> => {
  const res = await call(apiKey, "DELETE", `/user_management/users/${encodeURIComponent(userId)}`);
  if (!res.ok && res.status !== 404) refused("deleting the user", res);
};
