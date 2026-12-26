// Changes: the session's diff (Changes.tsx). The desktop's "Diffs" surface, under the
// name the web app and the composer already use.

import { lazy } from "react";
import { useBackend } from "../../../app/hooks";
import type { CheckoutDiffStat } from "../../../lib/model/types";
import { constantStore, useStore } from "../../../lib/store";
import { registerSurface } from "../registered";
import { gitSurface } from "../rules";

const NO_STAT = constantStore<CheckoutDiffStat | null>(null);

registerSurface({
  id: "changes",
  label: "Changes",
  icon: "list",
  shortcut: "D",
  availability: gitSurface,
  component: lazy(() => import("./Changes")),
  useTab(context) {
    const backend = useBackend();
    const stat = useStore(context.kind === "session" ? backend.session(context.chatId).diffStat : NO_STAT);
    const files = stat?.files ?? 0;
    return files > 0 ? { hint: String(files), description: `Changes, ${files} ${files === 1 ? "file" : "files"}` } : {};
  },
});

// History: the checkout's commits; a commit opens its own changes in the same tab
// (History.tsx). The desktop's History surface, with its Commit scope.
registerSurface({
  id: "history",
  label: "History",
  icon: "git-branch",
  shortcut: "H",
  availability: gitSurface,
  parseParams: (raw) => ({ sha: typeof raw.sha === "string" && /^[0-9a-f]{7,64}$/.test(raw.sha) ? raw.sha : null, subject: typeof raw.subject === "string" ? raw.subject.slice(0, 300) : null }),
  component: lazy(() => import("./History")),
  useTab(_context, params) {
    const sha = typeof params.sha === "string" ? params.sha : undefined;
    const subject = typeof params.subject === "string" ? params.subject : "";
    return sha ? { title: subject || "Commit", hint: sha.slice(0, 7), description: `Commit ${sha.slice(0, 7)}: ${subject}` } : {};
  },
});
