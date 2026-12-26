// Git in the demo's checkouts (WA15): what a commit or a discard leaves behind, and each
// checkout's history, so the Changes pane, its tab count and History stay in step after
// an action. One per demo backend; `getDiff` and `diffStat` read it, and the `commit` API
// (./apis/commit.ts) writes it.

import type { CheckoutDiff, CheckoutDiffStat } from "../../model/types";
import { createStore, type ReadableStore } from "../../store";
import type { HistoryCommit } from "../apis/commit";
import { S } from "./data";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;

/** A small working tree for a session that has no pull request yet, so "Commit and open PR" opens one. */
const CLAP_PATCH = `diff --git a/src/cli.rs b/src/cli.rs
index 2c41e0a..7f9b3d2 100644
--- a/src/cli.rs
+++ b/src/cli.rs
@@ -1,9 +1,10 @@
-use clap::{App, Arg};
+use clap::{Arg, Command};

-pub fn app() -> App<'static> {
-    App::new("kestrel")
+pub fn app() -> Command {
+    Command::new("kestrel")
         .version(env!("CARGO_PKG_VERSION"))
-        .arg(Arg::with_name("config").short("c").takes_value(true))
+        .arg(Arg::new("config").short('c').num_args(1))
+        .arg(Arg::new("verbose").short('v').action(clap::ArgAction::Count))
 }

 pub fn run() {
`;

interface Landed {
  commit: HistoryCommit;
  diff: CheckoutDiff;
}

export interface DemoGit {
  /** Bumps on every change, for stores that derive from it. */
  readonly version: ReadableStore<number>;
  /** The working tree a session's checkout has now; undefined = the demo's fixture. */
  workingTree(chatId: string, now: number): CheckoutDiff | undefined;
  /** Its `diffStat`; undefined = the demo's fixture, null = clean. */
  stat(chatId: string): CheckoutDiffStat | null | undefined;
  /** Record a commit of `tree` on `branch`; returns its sha. */
  commit(chatId: string, tree: CheckoutDiff, message: string, branch: string | null, now: number): string;
  /** Make the working tree clean. */
  discard(chatId: string): void;
  /** The checkout's commits, newest first. */
  history(chatId: string, branch: string | null): HistoryCommit[];
  /** One commit's own changes, for the Commit view. */
  commitDiff(chatId: string, sha: string, now: number): CheckoutDiff;
}

const EMPTY_CHECKSUM = "d41d8cd98f00b204e9800998ecf8427e";

export function demoGit(t0: number): DemoGit {
  const version = createStore(0);
  const bump = () => version.set(version.get() + 1);
  const clean = new Set<string>();
  const landed = new Map<string, Landed[]>();
  let seq = 0;

  const checkoutOf = (chatId: string) => (chatId === S.clap ? { checkoutId: "co-lone-egret", cwd: "/Users/mara/.halterio/worktrees/lone-egret" } : { checkoutId: `co-${chatId.slice(0, 8)}`, cwd: "/" });

  const extra = (chatId: string, now: number): CheckoutDiff | undefined => {
    if (chatId !== S.clap) return undefined;
    return {
      ...checkoutOf(chatId),
      deviceId: "",
      patch: CLAP_PATCH,
      files: [{ path: "src/cli.rs", status: "modified", additions: 5, deletions: 4, binary: false }],
      additions: 5,
      deletions: 4,
      truncated: false,
      checksum: "c1a9e0b7d3f24a6e8b5c7d9e1f3a5b70",
      updatedAt: new Date(now).toISOString(),
    };
  };

  // A short history every checkout shares, so History has something to show anywhere.
  const base = (branch: string | null): HistoryCommit[] => {
    const at = (ago: number) => new Date(t0 - ago).toISOString();
    const row = (sha: string, subject: string, authorName: string, ago: number, refs: HistoryCommit["refs"] = []): HistoryCommit => ({ sha, parentShas: [], subject, authorName, authoredAt: at(ago), refs });
    const rows = [
      row("9c41f2e07b3d5a6e8f1c2b3a4d5e6f708192a3b4", "feat(audit): add the audit log API", "Mara Lindqvist", 26 * HOUR, branch && branch !== "main" ? [{ kind: "branch", label: branch }] : []),
      row("3f2a9c1e0b7d4f6a8c5e2d1b0a9f8e7d6c5b4a39", "Merge pull request #208 from fennel-labs/fix/retry-jitter", "Mara Lindqvist", 2 * DAY, [{ kind: "branch", label: "main" }, { kind: "remote", label: "origin/main" }]),
      row("e8d7c6b5a4f3e2d1c0b9a8f7e6d5c4b3a2f1e0d9", "fix(sync): add jitter to the retry backoff", "Jonas Berg", 2 * DAY + 3 * HOUR),
      row("7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b", "chore: bump tokio to 1.47", "Mara Lindqvist", 3 * DAY, [{ kind: "tag", label: "v0.4.2" }]),
      row("1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c", "docs: the relay reconnect sequence", "Ines Duarte", 4 * DAY),
      row("5e4d3c2b1a0f9e8d7c6b5a4f3e2d1c0b9a8f7e6d", "feat(ingest): stream batches instead of buffering", "Jonas Berg", 5 * DAY),
      row("0f1e2d3c4b5a69788796a5b4c3d2e1f0a9b8c7d6", "test: cover the empty page of the audit log", "Mara Lindqvist", 6 * DAY),
    ];
    for (let i = 0; i < rows.length; i++) (rows[i] as HistoryCommit).parentShas = rows[i + 1] ? [(rows[i + 1] as HistoryCommit).sha] : [];
    return rows;
  };

  // Each fixture commit's own small change, for the Commit view (hunk counts exact).
  const FIXTURE_DIFFS: Record<string, { path: string; status: "added" | "modified"; additions: number; deletions: number; patch: string }> = {
    "9c41f2e0": {
      path: "src/audit.rs",
      status: "added",
      additions: 5,
      deletions: 0,
      patch: `diff --git a/src/audit.rs b/src/audit.rs
new file mode 100644
index 0000000..4b1c2d3
--- /dev/null
+++ b/src/audit.rs
@@ -0,0 +1,5 @@
+pub struct AuditEntry {
+    pub at: u64,
+    pub actor: String,
+    pub action: String,
+}
`,
    },
    e8d7c6b5: {
      path: "src/sync/retry.rs",
      status: "modified",
      additions: 3,
      deletions: 1,
      patch: `diff --git a/src/sync/retry.rs b/src/sync/retry.rs
index 0d2e4c1..8a7f3b9 100644
--- a/src/sync/retry.rs
+++ b/src/sync/retry.rs
@@ -12,6 +12,8 @@ impl Backoff {
     pub fn next_delay(&mut self) -> Duration {
         let exp = self.base * 2u32.pow(self.attempt.min(6));
         self.attempt += 1;
-        exp.min(self.max)
+        let capped = exp.min(self.max);
+        let jitter = rand::random::<f64>() * 0.2 + 0.9;
+        capped.mul_f64(jitter)
     }
 }
`,
    },
    "7a6b5c4d": {
      path: "Cargo.toml",
      status: "modified",
      additions: 1,
      deletions: 1,
      patch: `diff --git a/Cargo.toml b/Cargo.toml
index 51c0e2a..b7d93f4 100644
--- a/Cargo.toml
+++ b/Cargo.toml
@@ -8,3 +8,3 @@ edition = "2021"
 [dependencies]
-tokio = { version = "1.46", features = ["full"] }
+tokio = { version = "1.47", features = ["full"] }
 serde = { version = "1", features = ["derive"] }
`,
    },
    "1b2c3d4e": {
      path: "docs/relay.md",
      status: "modified",
      additions: 4,
      deletions: 0,
      patch: `diff --git a/docs/relay.md b/docs/relay.md
index 9e8f7a1..2c3d4b5 100644
--- a/docs/relay.md
+++ b/docs/relay.md
@@ -4,2 +4,6 @@ The relay keeps one socket per engine.
 
 ## Reconnecting
+
+A dropped socket waits 1 s, then doubles the wait up to 30 s.
+The engine subscribes again to every stream it had open.
+Calls that were in flight fail with “connection closed”.
`,
    },
    "5e4d3c2b": {
      path: "src/ingest.rs",
      status: "modified",
      additions: 2,
      deletions: 2,
      patch: `diff --git a/src/ingest.rs b/src/ingest.rs
index 3a4b5c6..d7e8f90 100644
--- a/src/ingest.rs
+++ b/src/ingest.rs
@@ -20,5 +20,5 @@ pub async fn ingest(source: Source) -> Result<()> {
-    let rows: Vec<Row> = source.rows().collect().await?;
-    for batch in rows.chunks(500) {
+    let mut batches = source.rows().chunks(500);
+    while let Some(batch) = batches.next().await {
         store.write(batch).await?;
     }
     Ok(())
`,
    },
    "0f1e2d3c": {
      path: "tests/audit.rs",
      status: "modified",
      additions: 6,
      deletions: 0,
      patch: `diff --git a/tests/audit.rs b/tests/audit.rs
index 6f5e4d3..a1b2c3d 100644
--- a/tests/audit.rs
+++ b/tests/audit.rs
@@ -30,3 +30,9 @@ async fn first_page() {
     assert_eq!(page.entries.len(), 50);
 }
 
+#[tokio::test]
+async fn empty_page() {
+    let page = audit_page(&empty_log(), None, 50).await;
+    assert!(page.entries.is_empty() && page.next_cursor.is_none());
+}
+
`,
    },
  };

  return {
    version,
    workingTree(chatId, now) {
      if (clean.has(chatId)) {
        const where = extra(chatId, now) ?? checkoutOf(chatId);
        return { checkoutId: where.checkoutId, cwd: where.cwd, deviceId: "", patch: "", files: [], additions: 0, deletions: 0, truncated: false, checksum: EMPTY_CHECKSUM, updatedAt: new Date(now).toISOString() };
      }
      return extra(chatId, now);
    },
    stat(chatId) {
      if (clean.has(chatId)) return null;
      if (chatId === S.clap) return { checkoutId: "co-lone-egret", deviceId: "", cwd: "/Users/mara/.halterio/worktrees/lone-egret", additions: 5, deletions: 4, files: 1 };
      return undefined;
    },
    commit(chatId, tree, message, branch, now) {
      seq++;
      const sha = Array.from({ length: 40 }, (_, i) => "0123456789abcdef"[(seq * 7 + i * 13 + chatId.length) % 16]).join("");
      const list = landed.get(chatId) ?? [];
      const top = list[0]?.commit.sha ?? base(branch)[0]?.sha;
      const subject = message.trim().split("\n")[0] ?? "";
      list.unshift({ commit: { sha, parentShas: top ? [top] : [], subject, authorName: "Mara Lindqvist", authoredAt: new Date(now).toISOString(), refs: branch ? [{ kind: "branch", label: branch }] : [] }, diff: tree });
      landed.set(chatId, list);
      clean.add(chatId);
      bump();
      return sha;
    },
    discard(chatId) {
      clean.add(chatId);
      bump();
    },
    history(chatId, branch) {
      const mine = (landed.get(chatId) ?? []).map((l) => l.commit);
      const rows = base(branch);
      // The branch label moves to the newest commit.
      if (mine.length > 0 && rows[0]) rows[0] = { ...rows[0], refs: rows[0].refs.filter((r) => r.label !== branch) };
      return [...mine.map((c, i) => (i === 0 ? c : { ...c, refs: [] })), ...rows];
    },
    commitDiff(chatId, sha, now) {
      const mine = landed.get(chatId)?.find((l) => l.commit.sha === sha);
      if (mine) return { ...mine.diff, checksum: sha, updatedAt: new Date(now).toISOString() };
      // The merge commit (and an unknown sha) has no changes of its own.
      const fixture = FIXTURE_DIFFS[sha.slice(0, 8)];
      return {
        ...checkoutOf(chatId),
        deviceId: "",
        patch: fixture?.patch ?? "",
        files: fixture ? [{ path: fixture.path, status: fixture.status, additions: fixture.additions, deletions: fixture.deletions, binary: false }] : [],
        additions: fixture?.additions ?? 0,
        deletions: fixture?.deletions ?? 0,
        truncated: false,
        checksum: sha,
        updatedAt: new Date(now).toISOString(),
      };
    },
  };
}
