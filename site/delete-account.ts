// Deleting the account, for halterio.com/delete-account (docs/design/account-deletion.md).
//
// The edge does it, once it has a sign-in made for this: the page sends the person to
// /auth/sign-in?for=delete, which asks for their password or code again. The callback keeps
// that sign-in's code, unspent, in an encrypted cookie for the last question; the edge trades
// it in and checks that it is the same person.
//
//   GET  /api/delete-account        {signedIn, user, open, machines, confirmed}
//   POST /api/delete-account        {keep, delete}: do it → {id}
//   GET  /api/delete-account/{id}   how far it is, for whoever has the id

import {
  type AccountConfig,
  EdgeError,
  type Session,
  clearCookie,
  clearSession,
  cookieNames,
  edgeCall,
  errorJson,
  json,
  readBody,
  readCookie,
  seal,
  setCookie,
  unseal,
} from "./account";

/** What the callback keeps. WorkOS lets a code live for ten minutes. */
interface Confirmation {
  readonly code: string;
  readonly verifier: string;
}
const CONFIRM_MS = 9 * 60_000;
const PURPOSE = "delete";
const ID_RE = /^[0-9a-f-]{36}$/;
/** The edge asks WorkOS and each Cloud workspace first. */
const EDGE_MS = 40_000;

export const keepConfirmation = async (config: AccountConfig, secret: string, confirmation: Confirmation): Promise<string> =>
  setCookie(config, cookieNames(config).confirmed, await seal(secret, PURPOSE, { ...confirmation, at: Date.now() }), CONFIRM_MS / 1000);

interface Caller {
  sameOrigin(): boolean;
  /** The session, its token good for another minute. */
  session(): Promise<{ session: Session; cookies: string[] } | undefined>;
}

/** Undefined: not one of these routes. */
export const handleDeleteAccount = async (request: Request, path: string, config: AccountConfig, secret: string, caller: Caller): Promise<Response | undefined> => {
  const [, api, what, id, ...rest] = path.split("/");
  if (api !== "api" || what !== "delete-account" || rest.length > 0) return undefined;

  if (id !== undefined) {
    if (request.method !== "GET" || !ID_RE.test(id)) return json({ error: "not_found", message: "Not found." }, 404);
    return edgeCall<unknown>(config, "GET", `/account/deletion/${id}`).then((state) => json(state), errorJson);
  }
  if (request.method !== "GET" && request.method !== "POST") return json({ error: "method_not_allowed", message: "Method not allowed." }, 405);
  if (request.method === "POST" && !caller.sameOrigin()) return json({ error: "forbidden", message: "Cross-site request." }, 403);

  const names = cookieNames(config);
  const forget = clearCookie(config, names.confirmed);
  let signedIn: Awaited<ReturnType<Caller["session"]>>;
  try {
    signedIn = await caller.session();
  } catch (err) {
    if (!(err instanceof EdgeError) || err.status >= 500) return errorJson(err);
    // The sign-in was ended elsewhere.
    return json({ signedIn: false, signInAvailable: true, expired: true }, request.method === "GET" ? 200 : 401, [...clearSession(config), forget]);
  }
  if (!signedIn) return request.method === "GET" ? json({ signedIn: false, signInAvailable: true }) : json({ error: "signed_out", message: "Sign in first." }, 401);

  const { session, cookies } = signedIn;
  const token = session.accessToken;
  const kept = await unseal<Confirmation & { at: number }>(secret, PURPOSE, readCookie(request, names.confirmed));
  const confirmation = kept && Date.now() - kept.at < CONFIRM_MS ? kept : undefined;

  try {
    if (request.method === "GET") {
      const me = { signedIn: true, user: session.user, confirmed: confirmation !== undefined };
      const { machines } = await edgeCall<{ machines: unknown[] }>(config, "GET", "/account/deletion", { token, timeoutMs: EDGE_MS });
      return json({ ...me, open: true, machines }, 200, cookies);
    }
    const body = await readBody(request, 512 * 1024);
    if (!Array.isArray(body?.keep) || !Array.isArray(body.delete)) return json({ error: "bad_request", message: "Say which machines to keep and which to delete." }, 400, cookies);
    if (!confirmation) return json({ error: "sign_in_again", message: "Sign in once more to delete your account." }, 403, [...cookies, forget]);
    const { id: started } = await edgeCall<{ id: string }>(config, "POST", "/account/deletion", {
      token,
      timeoutMs: EDGE_MS,
      body: { confirm: "delete my account", keep: body.keep, delete: body.delete, code: confirmation.code, codeVerifier: confirmation.verifier },
    });
    return json({ id: started }, 200, [...clearSession(config), forget]);
  } catch (err) {
    if (!(err instanceof EdgeError)) return errorJson(err, cookies);
    // This edge doesn't delete accounts yet.
    if (err.status === 404 && request.method === "GET") return json({ signedIn: true, user: session.user, open: false }, 200, cookies);
    // A machine was made since the page asked. (`busy` and `under_way` say what they are.)
    if (err.code === "machines") return json({ error: "machines", message: "Your Cloud machines have changed. Look through them once more.", machines: err.body.machines ?? [] }, 409, cookies);
    if (err.code === "sign_in_again") {
      return json({ error: "sign_in_again", message: `That sign-in has expired or was for another account. Sign in again as ${session.user.email}.` }, 403, [...cookies, forget]);
    }
    if (err.status === 401) return json({ error: "signed_out", message: "Your sign-in has ended. Sign in again." }, 401, [...clearSession(config), forget]);
    return errorJson(err, cookies);
  }
};
