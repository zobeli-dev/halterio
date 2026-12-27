import type { Env } from "../env";
import { cloudAccountName } from "./policy";

/** One person's Cloud in one workspace; undefined where there is no Cloud. */
export const cloudAccountStub = (env: Pick<Env, "CLOUD_ACCOUNTS">, orgId: string, userId: string) =>
  env.CLOUD_ACCOUNTS?.get(env.CLOUD_ACCOUNTS.idFromName(cloudAccountName(orgId, userId)));
