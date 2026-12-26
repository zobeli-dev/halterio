# Skills manager (IM37)

Settings → Skills installs a skill once for every agent on a computer. Built
2026-11-20; the code is `crates/engine/src/skills_manager.rs` (engine) and
`crates/ui/src/settings/skills.rs` (page), with the fixture
`crates/ui/examples/skills-fixture.rs`.

## Where a skill goes

Every agent Halterio runs lists `.agents/skills` among its skill roots
(`project_dirs` in `crates/harness/src/skills.rs`), and the global roots are
those folders under the home folder. So "for every agent" is one folder:
`~/.agents/skills/<name>/`, holding `SKILL.md` and whatever else the skill
brings. Halterio's composer finds it for all nine agents, and a file-backed
skill reaches any agent as a path it reads
(`halterio_proto::invocation::harness_prompt`).

Whether each agent's own CLI also finds `~/.agents/skills` by itself, outside
Halterio's picker (for example when the model picks a skill on its own), is up
to that CLI. Claude Code's own folder is `~/.claude/skills`, so there the skill
may work only through Halterio's picker. This was not checked against
installed, signed-in CLIs.

## What the page shows

- **Install a skill**: one field for a folder (`~/skills/review`, a full
  path) or a Git address (`https://`, `ssh://`, `git@host:path`), and an
  optional subfolder inside the repository. "Look at it" fetches it and shows
  its `SKILL.md`, the file count and size, the commit, the files an agent
  could run, and how many links or special files stay behind. Install (or
  Update, when this page installed a skill with that name from the same
  source) is the second click. A skill this page installed under that name
  from another source (another repository, subfolder or folder) is not
  replaced: the preview says to remove it first.
- **Installed skills**: every skill the agents see outside a project, from all
  their global roots, with the agents that see it ("Every agent" when all nine
  do) and its folder. Skills this page installed say "Installed here" and the
  source, and offer Update and Remove (Remove asks again). Other skills are
  read-only, with Show in folder on this computer.
- A computer picker when the account has more than one computer, as on the
  terminal shell card. Phones and Cloud computers are not offered.

The page reads the list once per visit; nothing polls.

## RPCs

| Method | Params | Answer | Direct Link scope | Account relay |
| --- | --- | --- | --- | --- |
| `ListGlobalSkills` | — | `SkillsSnapshot` | observe | allowed |
| `PreviewSkill` | `{source}` | `SkillPreview` | admin | refused |
| `InstallSkill` | `{source, expectedCommit?}` | `SkillsSnapshot` | admin | refused |
| `UpdateSkill` | `{name, source?, expectedCommit?}` | `SkillsSnapshot` | admin | refused |
| `RemoveSkill` | `{name}` | `SkillsSnapshot` | admin | refused |

All five are forwardable (`targetDeviceId`). Fetching reads any folder or runs
Git and installing writes into the home folder, so the changes travel only
over Direct Link: the engine refuses them both when it would forward one over
the relay (`rpc.rs`) and when the relay delivers one (`relay_service`).
`source` is `{kind: "folder", path}` or `{kind: "git", url, subfolder?}`.
`UpdateSkill` refuses a `source` other than the one in the marker, so an
update installs what was previewed. The three that fetch get a 150-second
forward deadline, longer than the two-minute clone.

## Safety

A skill is text and scripts from somewhere else. Nothing in it runs while it
is fetched or installed:

- Git clones with `core.hooksPath` set to an empty folder, `--template=` (no
  template hooks), `--depth 1`, `--no-recurse-submodules`,
  `core.symlinks=false` (a link is checked out as a file naming its target),
  `core.fsmonitor=false`, the LFS filters off, no terminal prompt and
  `ssh -o BatchMode=yes` (unless the person's Git config sets
  `core.sshCommand`, which the environment variable would override). `GIT_ALLOW_PROTOCOL=https:ssh:file` and
  `protocol.ext.allow=never` keep out remote helpers; the address is checked
  first (no leading `-`, no `::`, no plain `http://`, no password in it and no
  user part in an `https://` one, since a token there would be stored in the
  marker, listed and logged) and passed after `--`.
  The clone stops after two minutes.
- Only regular files are copied, never following a symlink; `.git` stays
  behind; a source that holds another `SKILL.md` below its top folder is
  refused, since discovery would make it a second skill nobody was shown;
  at most 1,000 files, 20 MB and 12 folders deep. Copied files get
  `0644`, or `0755` when they were executable (never setuid).
- The folder name is the skill's name and must be 1–64 ASCII letters, digits,
  `-`, `_` and `.`, start with a letter or digit, not end with a dot and not
  be a Windows device name. The same check guards Update and Remove. A
  subfolder must stay inside the repository (no `..`, no root, checked again
  after resolving it).
- The person reads `SKILL.md` first. An install or update from Git names the
  commit the person saw (`expectedCommit`) and fails when the repository moved
  since, or when what is fetched has no commit at all.
- A copy is staged next to `~/.agents/skills` (in
  `~/.agents/.halterio-skills-staging`, which no agent reads) and renamed into
  place, so no agent sees half a skill. Update swaps the folder the same way
  and puts the old one back if the swap fails.
- Only a folder with Halterio's marker, `.halterio-skill.json` (source,
  time, commit), is updated or removed. A name taken by any other folder, in
  any letter case, is refused.

## Not in v1

No catalogue or marketplace, no automatic updates, no per-agent install, no
project-scoped install, and no install on a Cloud computer (it is reached over
the relay).

## A bug's playbooks

A bug's playbooks (H17, [hive.md](hive.md) §5) use the same `SKILL.md` format
but are not installed: they live in the bug's home, `playbooks/<name>/SKILL.md`,
and reach its crew through the briefs its lead sends, on any computer. They
never go into a skill root and never show in the composer's skill picker. A
person can install one as a skill for every agent on a computer here, with the
local folder `{home}/playbooks/<name>`. That makes a copy: later edits by the
lead don't follow it.
