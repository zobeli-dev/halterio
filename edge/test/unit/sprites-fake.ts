/**
 * An in-memory Fly.io Sprites API, as its OpenAPI file and docs describe it
 * (see src/cloud/providers/sprites.ts): organizations by token, unique names,
 * NDJSON answers, addresses that wake a stopped Sprite when they are public.
 */
import type { ProviderFetch } from "../../src/cloud/providers/http";

type Auth = "sprite" | "public";

interface Service {
  endpoint: { port: number; protocol: string };
}

export interface FakeSprite {
  id: string;
  name: string;
  status: "running" | "warm" | "suspended" | "cold" | "deleting" | "error";
  labels: string[];
  config: Record<string, unknown>;
  /** What the running machine booted with: a new size waits for a boot. */
  booted: Record<string, unknown>;
  services: Record<string, Service>;
  auth: Auth;
  serviceAuth: Record<string, { auth: Auth }>;
  boots: number;
  backend: string;
}

export interface FakeSpritesCall {
  readonly method: string;
  /** Without `/v1`. */
  readonly path: string;
  readonly body: Record<string, unknown> | undefined;
  readonly headers: Headers;
}

const json = (status: number, body: unknown, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json", ...headers } });
const ndjson = (...lines: unknown[]) =>
  new Response(lines.map((line) => `${JSON.stringify(line)}\n`).join(""), { headers: { "content-type": "application/x-ndjson" } });
export const spritesError = (status: number, code: string, message = `${code} happened`, headers: Record<string, string> = {}) =>
  json(status, { error: { code, message, details: {}, request_id: "req_1" } }, headers);
const streamError = (code: string, message = `${code} happened`) =>
  ndjson({ type: "sprite_status", status: "working" }, { type: "error", error: { code, message, details: {}, request_id: null } });

export class FakeSprites {
  readonly calls: FakeSpritesCall[] = [];
  readonly orgs = new Map<string, Map<string, FakeSprite>>();
  /** Answers instead of the API when it returns something. */
  before: (call: FakeSpritesCall) => Response | undefined = () => undefined;
  /** What `exec` answers with, line by line. */
  run: (command: string) => unknown[] = () => [{ type: "exec", exit_status: 0, stdout: "", stderr: "", truncated: false }];
  backend = "sprites_2";
  private next = 0;

  constructor(private readonly tokens: Record<string, string>) {
    for (const org of Object.values(tokens)) this.orgs.set(org, new Map());
  }

  readonly fetch: ProviderFetch = async (input, init = {}) => {
    const url = new URL(input);
    const headers = new Headers(init.headers);
    const call = {
      method: init.method ?? "GET",
      path: `${url.pathname.replace(/^\/v1/, "")}${url.search}`,
      body: init.body ? (JSON.parse(init.body as string) as Record<string, unknown>) : undefined,
      headers
    };
    this.calls.push(call);
    if (headers.get("sprites-api-version") !== "2026-12-01") return spritesError(409, "unsupported_on_sprites_2");
    const org = this.tokens[(headers.get("authorization") ?? "").replace(/^Bearer /, "")];
    if (!org) return json(401, { error: "authentication failed" });
    return this.before(call) ?? this.answer(org, call, url);
  };

  /** Someone opens a public address: true when it answers without a token.
   * It wakes a stopped Sprite. */
  visit(address: string): boolean {
    for (const [org, sprites] of this.orgs) {
      for (const sprite of sprites.values()) {
        const view = this.view(org, sprite);
        const service = view.url === address ? "http" : Object.keys(view.services).find((name) => view.services[name]!.public_url === address);
        if (!service || (service === "http" ? sprite.auth : sprite.serviceAuth[service]?.auth) !== "public") continue;
        this.boot(sprite);
        return true;
      }
    }
    return false;
  }

  only(org: string): FakeSprite {
    return [...this.orgs.get(org)!.values()][0]!;
  }

  private boot(sprite: FakeSprite) {
    if (sprite.status === "running") return;
    sprite.status = "running";
    sprite.booted = { ...sprite.config };
    sprite.boots++;
  }

  private view(org: string, sprite: FakeSprite) {
    return {
      id: sprite.id,
      name: sprite.name,
      organization: org,
      status: sprite.status,
      labels: sprite.labels,
      config: sprite.config,
      backend: sprite.backend,
      created_at_ms: 1_766_400_000_000,
      url: `https://${sprite.name}-${org.slice(0, 3)}9z.sprites.app/`,
      url_settings: { auth: sprite.auth, services: sprite.serviceAuth },
      services: Object.fromEntries(
        Object.entries(sprite.services).map(([name, service]) => [
          name,
          { ...service, public_url: `https://${name}--${sprite.name}--default--${org}.sprites.app` }
        ])
      )
    };
  }

  private answer(org: string, { method, path, body = {} }: FakeSpritesCall, url: URL): Response {
    const sprites = this.orgs.get(org)!;
    if (path === "/tokens/self") return json(200, { format: "macaroon", id: "tok_1", max_child_ttl: 0, caveats: [], expires_at: null });
    if (url.pathname === "/v1/sprites") {
      if (method === "GET") {
        const named = [...sprites.values()].filter((s) => s.name.startsWith(url.searchParams.get("prefix") ?? ""));
        return json(200, { sprites: named.map((s) => this.view(org, s)), name: org, org: { name: org }, has_more: false, next_continuation_token: null });
      }
      return this.create(org, body);
    }
    const [name = "", ...rest] = path.replace("/sprites/", "").split("/");
    const sprite = sprites.get(decodeURIComponent(name));
    if (!sprite) return spritesError(404, "not_found", "Sprite not found");
    const action = rest.join("/");
    if (method === "GET" && !action) {
      const view = this.view(org, sprite);
      // It keeps answering for a moment after the delete.
      if (sprite.status === "deleting") sprites.delete(sprite.name);
      return json(200, view);
    }
    if (method === "DELETE" && !action) {
      sprite.status = "deleting";
      return new Response(null, { status: 204 });
    }
    if (method === "PUT" && !action) return this.update(org, sprite, body);
    if (method === "PUT" && rest[0] === "services") {
      sprite.services[rest[1]!] = { endpoint: body.endpoint as Service["endpoint"] };
      this.boot(sprite);
      return ndjson({ type: "sprite", name: sprite.name, ref: `default/${sprite.name}` });
    }
    if (method === "POST" && action === "exec") {
      this.boot(sprite);
      return ndjson({ type: "exec_status", status: "running" }, ...this.run(body.command as string));
    }
    if (method === "POST" && action === "stop") {
      if (sprite.status === "running" || body.cold === true) sprite.status = body.cold === true ? "cold" : "warm";
      return ndjson({ type: "sprite_status", status: "stopping" }, { type: "sprite_stopped" });
    }
    if (method === "POST" && action === "start") {
      if (sprite.status === "running" && body.cold === true) return streamError("already_running");
      this.boot(sprite);
      return ndjson({ type: "sprite_status", status: "booting" }, { type: "vm" });
    }
    return spritesError(404, "not_found");
  }

  private create(org: string, body: Record<string, unknown>): Response {
    const sprites = this.orgs.get(org)!;
    const name = body.name as string;
    if (!/^[a-z0-9][a-z0-9_.-]{0,63}$/.test(name) || name.includes("--")) return json(400, { errors: { name: ["is invalid"] } });
    const taken = sprites.get(name);
    if (taken) return taken.status === "deleting" ? json(409, { error: "being deleted", code: "name_being_deleted", retryable: true }) : spritesError(409, "already_exists");
    const sprite: FakeSprite = {
      id: `sprite-${String(++this.next).padStart(8, "0")}`,
      name,
      status: "cold",
      labels: (body.labels as string[]) ?? [],
      config: { ...(body.config as Record<string, unknown>) },
      booted: {},
      services: { http: { endpoint: { port: 8080, protocol: "http" } }, ...(body.services as Record<string, Service>) },
      auth: (body.url_settings as { auth?: Auth } | undefined)?.auth ?? "sprite",
      serviceAuth: {},
      boots: 0,
      backend: this.backend
    };
    sprites.set(name, sprite);
    if (body.start !== false) this.boot(sprite);
    return json(201, this.view(org, sprite));
  }

  private update(org: string, sprite: FakeSprite, body: Record<string, unknown>): Response {
    const settings = body.url_settings as { auth?: Auth; services?: Record<string, { auth: Auth }> } | undefined;
    if (settings) {
      if (Object.keys(body).length > 1) return spritesError(400, "invalid_url_settings");
      for (const name of Object.keys(settings.services ?? {})) {
        if (!sprite.services[name]) return spritesError(404, "service_not_found");
      }
      if (settings.auth) sprite.auth = settings.auth;
      Object.assign(sprite.serviceAuth, settings.services);
      return json(200, this.view(org, sprite));
    }
    const { max_cpus, max_ram_gb, ...now } = body.config as Record<string, unknown>;
    Object.assign(sprite.config, body.config);
    if (sprite.status === "running") Object.assign(sprite.booted, now);
    return ndjson({ type: "sprite", name: sprite.name, ref: `default/${sprite.name}` });
  }
}
