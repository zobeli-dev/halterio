// Where a pull request hand-off can start a new session (WA15), as the desktop finds it
// (crates/ui/src/pull_request_handoff.rs `matching_checkout`): a project checkout on the
// session's computer whose remote is the pull request's repository. Registry repository
// ids group checkouts but are not GitHub identities, so the computer reads the remote.

export interface PullRequestHandoffApi {
  /**
   * The GitHub repository (`owner/name`) of the project checkout at `cwd` on `deviceId`
   * when it is `repository` (case aside), else null. Only a project or session checkout
   * on that computer is read. RPC: `GetChangeRequestRepository {cwd, repository}` (host).
   */
  checkoutRepository(deviceId: string, cwd: string, repository: string): Promise<string | null>;
}
