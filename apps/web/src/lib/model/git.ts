// Git rules shared by the backends and the UI.

/**
 * Branch names Halterio never pushes (`is_default_branch_name`,
 * crates/proto/src/commit_checkout.rs). The host also refuses the push remote's own
 * default branch, which only it can see.
 */
export function isDefaultBranchName(branch: string): boolean {
  const b = branch.trim();
  return b === "main" || b === "master";
}
