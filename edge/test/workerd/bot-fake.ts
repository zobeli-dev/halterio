/**
 * Fake Linear and GitHub APIs for the Halterio bot's workerd tests (Miniflare
 * outbound, hosts `linear.test` and `github.test`; the bot's API origins
 * point there in vitest.workerd.config.ts). Every call is recorded.
 *
 * Linear: `POST /oauth/token` — a code `app:<org>` gives the app token
 * `lin_app_<org>` (with a refresh token, a day long), `user:<org>:<user>`
 * the person's `lin_user_<org>_<user>`; `POST /graphql` answers the bot's
 * queries (src/bot/linear.ts `LINEAR_QUERIES`) by operation name.
 * GitHub: reactions, comments (made, edited, listed).
 *
 *   GET  https://linear.test/__calls | https://github.test/__calls
 */
import { Response, type Request } from "miniflare";

export interface FakeCall {
  method: string;
  path: string;
  authorization: string;
  body: unknown;
}

const reply = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

const parse = async (request: Request): Promise<unknown> => {
  const text = await request.text();
  if ((request.headers.get("content-type") ?? "").includes("x-www-form-urlencoded")) return Object.fromEntries(new URLSearchParams(text));
  try {
    return text ? JSON.parse(text) : undefined;
  } catch {
    return text;
  }
};

export const createBotFake = () => {
  const linear: FakeCall[] = [];
  const github: FakeCall[] = [];
  let nextComment = 9000;

  const linearApi = async (request: Request, url: URL, body: unknown): Promise<Response> => {
    const auth = request.headers.get("authorization") ?? "";
    if (url.pathname === "/oauth/token") {
      const form = body as Record<string, string>;
      if (form.grant_type === "refresh_token") {
        const org = form.refresh_token?.replace(/^lin_ref_/, "") ?? "x";
        return reply(200, { access_token: `lin_app_${org}`, refresh_token: `lin_ref_${org}`, token_type: "Bearer", expires_in: 86399, scope: "read write" });
      }
      const [kind, org, user] = (form.code ?? "").split(":");
      if (kind === "app") return reply(200, { access_token: `lin_app_${org}`, refresh_token: `lin_ref_${org}`, token_type: "Bearer", expires_in: 86399 });
      if (kind === "user") return reply(200, { access_token: `lin_user_${org}_${user}`, token_type: "Bearer", expires_in: 86399 });
      return reply(400, { error: "invalid_grant" });
    }
    if (url.pathname === "/oauth/revoke") return reply(200, {});
    if (url.pathname !== "/graphql") return reply(404, { error: "no route" });
    const token = auth.replace(/^Bearer /, "");
    if (!token.startsWith("lin_")) return reply(401, { errors: [{ message: "unauthenticated" }] });
    const { query, variables } = body as { query: string; variables: Record<string, unknown> };
    if (query.includes("HalterioViewer")) {
      const app = token.startsWith("lin_app_");
      const [org, user] = token.replace(/^lin_(app|user)_/, "").split("_");
      return reply(200, {
        data: {
          viewer: {
            id: app ? `app-user-${org}` : user,
            name: app ? "Halterio" : `Person ${user}`,
            organization: { id: org, name: `Workspace ${org}`, urlKey: org }
          }
        }
      });
    }
    if (query.includes("HalterioIssue")) {
      return reply(200, {
        data: {
          issue: {
            id: variables.id,
            identifier: "DAN-7",
            title: "Fix the flaky login test",
            description: "It fails one run in ten.",
            url: "https://linear.app/acme/issue/DAN-7",
            team: { key: "DAN", name: "Halterio" },
            comments: {
              nodes: [
                { id: "c-old", body: "Seen on CI too.", user: { name: "Bob" } },
                { id: "cmt-1", body: "@Halterio fix this", user: { name: "Ada" } }
              ]
            }
          }
        }
      });
    }
    if (query.includes("HalterioActivity")) return reply(200, { data: { agentActivityCreate: { success: true } } });
    if (query.includes("HalterioSession")) return reply(200, { data: { agentSessionUpdate: { success: true } } });
    return reply(400, { errors: [{ message: "unknown query" }] });
  };

  const githubApi = (request: Request, url: URL): Response => {
    const path = url.pathname;
    if (request.method === "POST" && /\/(issues|pulls)\/comments\/\d+\/reactions$/.test(path)) return reply(201, { id: 1, content: "eyes" });
    if (request.method === "POST" && /\/issues\/\d+\/comments$/.test(path)) return reply(201, { id: ++nextComment });
    if (request.method === "PATCH" && /\/issues\/comments\/\d+$/.test(path)) return reply(200, { id: Number(path.split("/").pop()) });
    if (request.method === "GET" && /\/issues\/\d+\/comments$/.test(path)) {
      return reply(200, [
        { id: 1, body: "Seen it on main as well.", user: { login: "bob" } },
        { id: 555, body: "@halterio please fix", user: { login: "ada" } }
      ]);
    }
    return reply(404, { message: "Not Found" });
  };

  return async (request: Request): Promise<Response> => {
    const url = new URL(request.url);
    const calls = url.hostname === "linear.test" ? linear : github;
    if (url.pathname === "/__calls") return reply(200, { calls });
    const body = await parse(request);
    calls.push({ method: request.method, path: `${url.pathname}${url.search}`, authorization: request.headers.get("authorization") ?? "", body });
    return url.hostname === "linear.test" ? linearApi(request, url, body) : githubApi(request, url);
  };
};
