// Pull request hand-offs in the demo (apis/pullRequestHandoff.ts): a demo checkout's
// repository is its project's `githubRepo`.
//
// `?demoFail=` kinds:
//   handoffRepo   the computer can't read its checkouts' remotes

import type { PullRequestHandoffApi } from "../../apis/pullRequestHandoff";
import type { DemoApiDeps } from "./deps";

export function pullRequestHandoff(deps: DemoApiDeps): PullRequestHandoffApi {
  return {
    async checkoutRepository(deviceId, cwd, repository) {
      deps.check("check the project’s repository", "handoffRepo");
      const space = deps.spaces().find((s) => s.deviceId === deviceId && s.path === cwd);
      const repo = space?.githubRepo;
      return deps.later(() => (repo && repo.toLowerCase() === repository.toLowerCase() ? repo : null), 250);
    },
  };
}
