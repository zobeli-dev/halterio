// `backend.pullRequestHandoff` over the session's computer.

import type { PullRequestHandoffApi } from "../../apis/pullRequestHandoff";
import type { LiveApiDeps } from "./deps";

export function pullRequestHandoff(deps: LiveApiDeps): PullRequestHandoffApi {
  return {
    async checkoutRepository(deviceId, cwd, repository) {
      const reply = await deps.core.hostCall<unknown>(deviceId, "check the project’s repository", "GetChangeRequestRepository", { cwd, repository }, { timeoutMs: 15_000 });
      return typeof reply === "string" && reply ? reply : null;
    },
  };
}
