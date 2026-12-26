# New project from scratch (T17)

New project lists folders on a computer and makes one a project, or clones a URL. This adds
the third way in: a fresh, empty folder with its own git repository, and, when asked, a
private GitHub repository for it.

## Flow

1. New project → a computer → a location → a folder (the Folders step). The footer has
   **New project here…** beside **Add <folder>**. A name typed in the search box (not a path
   or a git URL) carries over into the form.
2. The form ("New project") asks for a name and shows the folder it will create
   (`Creates /home/alex/weather-app`). The name becomes one folder name: letters, digits,
   `.`, `_` and `-`; anything else turns into `-`, leading dashes are dropped, and a name
   of only dots and dashes is refused. The same name is the GitHub repository's.
3. **Create a GitHub repository** is off by default. When ticked, **Make it public** appears
   under it, also off: the repository is private unless the person picks public.
4. Create: the computer makes the folder, runs `git init -b main` (no commit, no template)
   and remembers it as a repository; the folder then becomes a project the way a clone
   does. With GitHub ticked it then runs, in the new folder,
   `gh repo create --private|--public --source . --remote origin -- <name>`, as the
   account `gh` is signed in to there (no organization picker).

## The GitHub box

The form asks the computer `GithubCliStatus` when it opens (on demand, nothing at startup):

| Answer | Box |
| --- | --- |
| `ready` (with the login from `gh`'s config when no token is in the environment) | can be ticked; "With the GitHub CLI on <computer>, as <login>." |
| `signedOut` (or `gh auth status` failed or timed out) | off: "Sign in to the GitHub CLI on <computer> first (gh auth login)." |
| `missing` | off: "Install the GitHub CLI (gh) on <computer> to create a repository." |

<computer> is "this computer" for the local one and the other computer's name otherwise.
| refused by the account relay | off, with the relay's reason (Direct Link needed) |
| unknown method (an older engine) | off, and Create is off too: that engine would ignore `parent` and make the folder in its data folder |

The local project is made either way. A GitHub failure after `git init` keeps the folder,
lands in the project, and shows "Couldn’t create the GitHub repository. …" as a toast.
A local failure (a folder of that name already there, a parent that's gone) stays on the
form. Back and Esc wait while the form says Creating…, so the reply always lands.

## RPC

- `CreateRepo {name, parent?, github?: {private}}` → the `Repo` fields plus
  `github?: {url?, error?}` (`halterio_proto::new_project::CreatedRepo`; an older reader
  still reads it as a `Repo`). Without `parent` the folder goes in `{data_dir}/repos` as
  before. `parent` must be an absolute, existing folder; it is canonicalized once (with
  `dunce`, so Windows paths keep their plain form, not `\\?\`) and the
  new folder is made with `create_dir` (never `create_dir_all`), so an existing folder or
  link is never taken over. If `git init` fails the new folder is removed again.
- `GithubCliStatus {}` → `{state: "ready", login?} | {state: "signedOut"} | {state: "missing"}`.
- Both are device-addressable (`targetDeviceId`) and need the `workspace` scope over Direct
  Link, like `CloneRepo`. A forwarded `CreateRepo` waits up to 90 s (`gh repo create` may
  take 60 s).
- The account relay refuses `GithubCliStatus` and any `CreateRepo` with a non-null
  `github` (`repo_create::refuse_over_relay`): `gh` acts as that computer's GitHub
  account. A plain `CreateRepo` with `parent` passes, as `CloneRepo {parent}` does.

## Not in this version

- Cloud computers: a Cloud project is a repository, picked in its own step.
- Organizations as owner, templates, a first commit, a README or a licence.
- The web app and the phones (they have no New project folder browser).

## Code

- `crates/engine/src/repo_create.rs` (+ `repo_create_tests.rs`): name and parent rules,
  the `gh` runner (a small trait so tests script it), status, the relay wrapper.
- `crates/engine/src/repos.rs`: `Repos::create_in(name, parent)`.
- `crates/proto/src/new_project.rs`: wire types, `folder_name`, the relay refusal text.
- `crates/ui/src/shell/new_project_scratch.rs` (+ tests): the form; the footer button is
  in `spaces.rs`.
- Fixture: `new-project-fixture` with `HALTERIO_FIXTURE_NEW_PROJECT=here|ready|public|
  signed-out|missing|relay|outdated|checking|invalid` (feature `project-palette-fixture`).
