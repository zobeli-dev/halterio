/**
 * `/vault/{orgId}/…` — the main Worker's HTTP face of the credential vault
 * (docs/design/cloud-device.md, "HTTP contract"). The vault Worker has no
 * routes of its own; this table translates each request into one `VAULT`
 * service-binding RPC carrying the identity WE verified, and maps the
 * vault's `VaultResult` back to an HTTP status + `{error, message}`.
 *
 * Validation here is shape-only (ids, provider names, body types); the vault
 * re-validates everything it acts on. Runner bearers only reach the grant
 * route (runner-policy.ts), and only for their own device.
 *
 * `VAULT_PROVIDERS` and `RETIRED_PROVIDERS` are the values imported from the
 * contract file — it is dependency-free, so no vault code enters this bundle.
 */
import {
  RETIRED_PROVIDERS,
  VAULT_PROVIDERS,
  type GrantRequest,
  type PutCredentialRequest,
  type VaultCaller,
  type VaultProviderId,
  type VaultResult
} from "../vault/src/api";
import type { Verified } from "./auth";
import type { Env } from "./env";
import { json, readJsonBody } from "./http";
import { MAX_NEW_REPOS_PER_DAY, REPO_RE } from "./cloud/computers";
import { CLOUD_DEVICE_PREFIX, cloudAccountName } from "./cloud/policy";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
/** A Cloud device id (`cloud-{uuid}`, logical, session or computer): the only
 * ids a credential is authorized for. The vault mints grants for Cloud
 * devices only, and only the CloudAccount DO enrolls those (C-01). */
const CLOUD_ID_RE = new RegExp(`^${CLOUD_DEVICE_PREFIX}[A-Za-z0-9_-]{1,120}$`);
const KEY_RE = /^[A-Za-z0-9_-]{1,128}$/;
const MAX_BODY_BYTES = 64 * 1024;
const MAX_AUTHORIZED_DEVICES = 64;

const bad = (message: string): Response => json({ error: "bad_request", message }, 400);

/**
 * Whether a runner bearer may get a `github` grant for `repo`. A Cloud
 * session machine: only its own chat's repository (`ownRepo`). A Cloud
 * computer's vault identity (`computer`): one of several, since the person's
 * Cloud chats clone their projects there (HC11). Which ones is the person's
 * to say (`CloudAccount.admitComputerRepo`); the vault mints the token for
 * that one repository, through the person's own App installation, and refuses
 * one it doesn't reach. Pure.
 */
export const githubGrantAllowed = (grant: {
  readonly vaultScoped: boolean;
  readonly computer: boolean;
  readonly ownRepo: string | undefined;
  readonly repo: unknown;
}): boolean => {
  if (typeof grant.repo !== "string" || !REPO_RE.test(grant.repo)) return false;
  if (grant.vaultScoped) return grant.computer;
  return grant.ownRepo !== undefined && grant.repo.toLowerCase() === grant.ownRepo.toLowerCase();
};

const TOO_MANY_REPOS = `This Cloud computer already used ${MAX_NEW_REPOS_PER_DAY} new GitHub repositories in the last day. Ones it had before still work; try a new one tomorrow.`;

const NOT_ALLOWED = (repo: string): string =>
  `Halterio hasn't given this Cloud computer access to ${repo}. Start a Cloud session in that project from an up-to-date Halterio app, or clone it to this computer from there, and it gets access.`;

const isProvider = (value: unknown): value is VaultProviderId =>
  typeof value === "string" && (VAULT_PROVIDERS as readonly string[]).includes(value);

/** A provider the vault no longer holds (subscription logins) or never did. */
const unknownProvider = (value: unknown): Response =>
  typeof value === "string" && (RETIRED_PROVIDERS as readonly string[]).includes(value)
    ? bad(
        "Claude and ChatGPT logins are no longer stored in the vault: sign in on the machine where the agent runs, or store an API key."
      )
    : bad("Unknown provider.");

/** `authorizedDevices`: Cloud device ids only. The apps only ever send the
 * account's logical Cloud device (plus what the list already held, which
 * the CloudAccount DO keeps to Cloud ids as well). */
const deviceList = (value: unknown): string[] | undefined =>
  Array.isArray(value) &&
  value.length <= MAX_AUTHORIZED_DEVICES &&
  value.every((d) => typeof d === "string" && CLOUD_ID_RE.test(d))
    ? (value as string[])
    : undefined;

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** `VaultResult` → HTTP. The vault picks the status; anything outside the
 * error range is a contract bug, answered as a bad gateway. */
export const vaultResponse = <T>(result: VaultResult<T>): Response => {
  if (result.ok) return json(result.value);
  const status = result.status >= 400 && result.status <= 599 ? result.status : 502;
  return json({ error: result.error, message: result.message }, status);
};

/** Handle a `/vault/*` route; undefined means "not a vault route". */
export const handleVaultRoute = async (
  request: Request,
  env: Pick<Env, "VAULT" | "CLOUD_ACCOUNTS">,
  auth: Verified,
  url: URL
): Promise<Response | undefined> => {
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "vault") return undefined;
  const orgId = parts[1];
  if (!orgId || !ID_RE.test(orgId)) return json({ error: "not_found" }, 404);
  if (auth.orgId !== orgId) return json({ error: "forbidden", message: "Wrong organization." }, 403);
  const vault = env.VAULT;
  if (!vault) {
    return json({ error: "unavailable", message: "The credential vault is not configured." }, 503);
  }
  const caller: VaultCaller = {
    userId: auth.userId,
    orgId,
    kind: auth.kind,
    ...(auth.deviceId ? { deviceId: auth.deviceId } : {})
  };
  const method = request.method;
  const rest = parts.slice(2);

  const body = async (): Promise<Record<string, unknown> | Response> => {
    const parsed = await readJsonBody(request, MAX_BODY_BYTES);
    if (parsed === undefined) return bad("Body must be a JSON object.");
    return isObject(parsed) ? parsed : bad("Body must be a JSON object.");
  };

  const call = async <T>(run: () => Promise<VaultResult<T>>): Promise<Response> => {
    try {
      return vaultResponse(await run());
    } catch (e) {
      console.error("vault rpc failed", String(e));
      return json({ error: "unavailable", message: "The credential vault is unavailable." }, 503);
    }
  };

  // GET /vault/{orgId}
  if (rest.length === 0 && method === "GET") return call(() => vault.status(caller));

  // /vault/{orgId}/credentials/{provider}
  if (rest[0] === "credentials" && rest.length === 2) {
    const provider = rest[1];
    if (!isProvider(provider)) return unknownProvider(provider);
    if (method === "PUT") {
      const b = await body();
      if (b instanceof Response) return b;
      const authorizedDevices = deviceList(b.authorizedDevices);
      if (!isObject(b.material) || !authorizedDevices) {
        return bad("Expected {material, authorizedDevices: Cloud device ids}.");
      }
      const req = { material: b.material, authorizedDevices } as unknown as PutCredentialRequest;
      return call(() => vault.putCredential(caller, provider, req));
    }
    if (method === "PATCH") {
      const b = await body();
      if (b instanceof Response) return b;
      const authorizedDevices = deviceList(b.authorizedDevices);
      if (!authorizedDevices) return bad("Expected {authorizedDevices: Cloud device ids}.");
      return call(() => vault.authorize(caller, provider, authorizedDevices));
    }
    if (method === "DELETE") return call(() => vault.disconnect(caller, provider));
  }

  // /vault/{orgId}/accounts/{provider}[/{slot}] — a provider's stored
  // logins: list, pick the active one, forget one.
  if (rest[0] === "accounts" && rest.length >= 2) {
    const provider = rest[1];
    if (!isProvider(provider)) return unknownProvider(provider);
    const list = <T>(run: () => Promise<VaultResult<T>>) =>
      call(async () => {
        const result = await run();
        return result.ok ? { ok: true as const, value: { accounts: result.value } } : result;
      });
    if (rest.length === 2 && method === "GET") return list(() => vault.accounts(caller, provider));
    if (rest.length === 3 && rest[2] === "active" && method === "POST") {
      const b = await body();
      if (b instanceof Response) return b;
      const slot = b.slot;
      if (slot !== null && (typeof slot !== "string" || !ID_RE.test(slot))) return bad("Expected {slot: id | null}.");
      return list(() => vault.activateAccount(caller, provider, slot));
    }
    const slot = rest[2];
    if (slot === undefined || !ID_RE.test(slot)) return bad("Bad account id.");
    if (rest.length === 3 && method === "DELETE") return list(() => vault.forgetAccount(caller, provider, slot));
  }

  // No device enrolls over HTTP. Cloud devices are enrolled by their
  // CloudAccount DO (a one-time code, the runner's key); the laptop route
  // that used to be here had no client and let one user token enroll a key
  // of its choosing (C-01).

  // POST /vault/{orgId}/devices/{deviceId}/revoke
  if (rest[0] === "devices" && rest[2] === "revoke" && rest.length === 3 && method === "POST") {
    const deviceId = rest[1]!;
    if (!ID_RE.test(deviceId)) return bad("Bad deviceId.");
    return call(() => vault.revokeDevice(caller, deviceId));
  }

  // POST /vault/{orgId}/disable {disabled}
  if (rest[0] === "disable" && rest.length === 1 && method === "POST") {
    const b = await body();
    if (b instanceof Response) return b;
    if (typeof b.disabled !== "boolean") return bad("Expected {disabled: boolean}.");
    const disabled = b.disabled;
    return call(() => vault.setDisabled(caller, disabled));
  }

  // POST /vault/{orgId}/grant — runners only, for their own Cloud device. A
  // user token draws no secrets (C-01); the vault refuses one as well.
  if (rest[0] === "grant" && rest.length === 1 && method === "POST") {
    const b = await body();
    if (b instanceof Response) return b;
    const { provider, deviceId, ts, sig, repo, repoSig } = b;
    if (!isProvider(provider)) return unknownProvider(provider);
    if (typeof deviceId !== "string" || !ID_RE.test(deviceId)) return bad("Bad deviceId.");
    if (typeof ts !== "number" || !Number.isSafeInteger(ts)) return bad("Bad ts.");
    if (typeof sig !== "string" || !KEY_RE.test(sig)) return bad("Bad sig.");
    // `github` grants name the repository (owner/name) the vault mints an
    // installation token for; the vault validates it.
    if (repo !== undefined && (typeof repo !== "string" || repo.length > 200)) return bad("Bad repo.");
    if (repoSig !== undefined && (typeof repoSig !== "string" || !KEY_RE.test(repoSig))) return bad("Bad repoSig.");
    if (auth.kind !== "runner") {
      return json({ error: "forbidden", message: "Vault grants are only for Cloud devices." }, 403);
    }
    if (deviceId !== auth.deviceId) {
      return json({ error: "forbidden", message: "A runner may only request grants for itself." }, 403);
    }
    // A Cloud machine's GitHub access is its own chat's repository, nothing
    // else the user's GitHub reaches. A Cloud computer's is per repository
    // (`githubGrantAllowed`).
    let undo: (() => Promise<void>) | undefined;
    if (provider === "github") {
      const account =
        env.CLOUD_ACCOUNTS && auth.orgId
          ? env.CLOUD_ACCOUNTS.get(env.CLOUD_ACCOUNTS.idFromName(cloudAccountName(auth.orgId, auth.userId)))
          : undefined;
      const caller = { orgId: auth.orgId, userId: auth.userId };
      const vaultScoped = auth.scope === "vault";
      const allowed = githubGrantAllowed({
        vaultScoped,
        computer: vaultScoped && account ? await account.isComputerVaultDevice(caller, deviceId) : false,
        ownRepo: !vaultScoped && account ? await account.repoOfDevice(caller, deviceId) : undefined,
        repo
      });
      if (!allowed) {
        return json(
          {
            error: "forbidden",
            message: vaultScoped
              ? "Only a Cloud computer's own identity gets GitHub access this way."
              : "A Cloud machine may only get GitHub access to its own chat's repository."
          },
          403
        );
      }
      // C-02: a computer gets the repositories the person's apps asked it to
      // work on, not ones it names itself.
      if (vaultScoped && account && typeof repo === "string") {
        const admitted = await account.admitComputerRepo(caller, deviceId, repo);
        if (admitted === "not_allowed") {
          return json({ error: "repository_not_allowed", message: NOT_ALLOWED(repo) }, 403);
        }
        if (admitted === "too_many") {
          return json({ error: "too_many_repositories", message: TOO_MANY_REPOS }, 429);
        }
        if (admitted === "new") undo = () => account.dropComputerRepo(caller, deviceId, repo);
      }
    }
    const req: GrantRequest = { provider, deviceId, ts, sig, ...(repo !== undefined ? { repo } : {}), ...(repoSig !== undefined ? { repoSig } : {}) };
    const answer = await call(() => vault.grant(caller, req));
    if (undo && !answer.ok) await undo();
    return answer;
  }

  // GET /vault/{orgId}/github/repos?q= — the repositories the user's GitHub
  // connection can see, for picking a Cloud project. The vault calls GitHub
  // itself; the token never leaves it. Runners are refused by runner-policy.
  if (rest[0] === "github" && rest[1] === "repos" && rest.length === 2 && method === "GET") {
    const query = url.searchParams.get("q") ?? undefined;
    if (query !== undefined && query.length > 200) return bad("Query too long.");
    return call(async () => {
      const result = await vault.githubRepos(caller, query);
      return result.ok ? { ok: true as const, value: { repos: result.value } } : result;
    });
  }

  // GET /vault/{orgId}/github/branches?repo=owner/name — branch names for
  // the branch a new Cloud session starts from. Runners are refused by
  // runner-policy.
  if (rest[0] === "github" && rest[1] === "branches" && rest.length === 2 && method === "GET") {
    const repo = url.searchParams.get("repo");
    if (!repo || repo.length > 200) return bad("Expected ?repo=owner/name.");
    return call(async () => {
      const result = await vault.githubBranches(caller, repo);
      return result.ok ? { ok: true as const, value: { branches: result.value } } : result;
    });
  }

  // GitHub device flow: start, then poll by flow id.
  if (rest[0] === "github" && rest[1] === "device" && method === "POST") {
    if (rest.length === 2) {
      const b = await body();
      if (b instanceof Response) return b;
      const authorizedDevices = deviceList(b.authorizedDevices);
      if (!authorizedDevices) return bad("Expected {authorizedDevices: Cloud device ids}.");
      return call(() => vault.githubDeviceStart(caller, authorizedDevices));
    }
    if (rest.length === 3) {
      const flowId = rest[2]!;
      if (!ID_RE.test(flowId)) return bad("Bad flowId.");
      return call(() => vault.githubDevicePoll(caller, flowId));
    }
  }

  return json({ error: "not_found" }, 404);
};
