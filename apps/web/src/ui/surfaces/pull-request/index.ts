// Pull request: the session's pull request (PullRequest.tsx).

import { lazy } from "react";
import { useSessionView } from "../../../app/hooks";
import { registerSurface } from "../registered";
import { gitSurface } from "../rules";
import { AVAILABLE } from "../types";

registerSurface({
  id: "pullRequest",
  label: "Pull request",
  icon: "pull-request",
  shortcut: "P",
  // A session that has a pull request can always show it.
  availability: (context) => (context.kind === "session" && (context.session?.pullRequest || context.session?.pullRequestUrl) ? AVAILABLE : gitSurface(context)),
  component: lazy(() => import("./PullRequest")),
  useTab(context, params) {
    const view = useSessionView(context.kind === "session" ? context.chatId : undefined);
    // The pull request picked in this tab, when the session has several (WA15).
    const picked = typeof params.url === "string" ? view?.pullRequestLinks?.find((l) => l.url === params.url)?.summary : undefined;
    const pr = picked ?? view?.pullRequest;
    return pr ? { hint: `#${pr.number}`, description: `Pull request #${pr.number}: ${pr.title}` } : {};
  },
});
