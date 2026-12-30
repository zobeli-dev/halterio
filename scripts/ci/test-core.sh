#!/usr/bin/env bash
# The Linux Rust tests that used to run as separate `cargo test` invocations in
# session-sync-regressions, cursor-compatibility and preview-tests, as ONE
# build and ONE nextest run (separate invocations recompiled the same
# dependency graph with different feature sets).
#
# Same coverage as the old invocations:
#   halterio-harness  every test binary (cursor-compatibility ran `-p halterio-harness`
#                  plus `--test pi_rpc` with native-fixture; native-fixture only
#                  adds the pi_rpc fixture binaries, so it is on for the whole build)
#   halterio-preview  every test binary (preview-tests)
#   halterio-doc      lib + attachments_roundtrip (cursor-compatibility)
#   halterio-sync, halterio-update   lib only (session-sync-regressions)
#   halterio-proto    lib (pure state machines such as auto-fix CI, IM4)
#   halterio-remote   lib + every test binary (Direct Link codec and handshakes)
#   halterio-engine   lib + the integration tests named below. Engine has many other
#                  integration binaries (live agents etc.) that no workflow ran, so
#                  they are listed instead of globbed to avoid compiling them.
#                  `remote_link` is Direct Link end to end (RC1f); `orchestration_waits`
#                  is a side chat whose first Run is rejected, through the MCP waits;
#                  `parent_wake`, `side_chats`, `cloud_side_chats` and `cloud_delegates`
#                  are the rest of Phase 7's side chats (reports, forks, Cloud children).
#                  `run_retention` bounds the engine memory a deleted chat's run keeps.
#                  `goals` is a session's persistent goal (IM3) turn after turn.
#                  `chat_waiting` is the agent's `waiting_on` line: set, done, Dismiss.
#                  `session_trash` is Recently deleted: delete, restore, Delete now.
#                  `worktree_env` is IM17: .worktreeinclude, project variables, teardown.
#                  `turn_retry` is IM20: retries after provider errors, the start timeout.
#                  `send_later` holds a scheduled message until its time (IM14).
#                  `hive` is what the bug dialog sends: an empty named session in the Hive.
#                  `hive_wake` is a bug woken by its crew's pull request news and by a schedule (H4).
#                  `hive_pause` is a paused bug: its crew's report held, then one message on resume (H11).
#                  `hive_schedule` is H8: the editor's timer for a bug saves, lists, runs in its session and switches.
#                  `hive_threads` is a bug's other conversation, leading from its home (H13).
#                  `hive_fresh` is a lead past 100k tokens starting a fresh session with its home, not compacting.
#                  `hive_template` is H7: a templated bug's home is seeded and its timer proposed, paused, once.
#                  `skills_manager` is IM37: a skill from Git installed for every agent, nothing run.
#                  `remote_worktree_on_run` is a side chat's worktree made on another device (Mesh M5).
#                  `subagent_controls` stops one of the agent's own subagents, sparing the turn.
#                  `question_fork` is IM40: a session waiting on a question, forked to try another answer.
#                  `notify_hook` is IM38: the hook runs locally and is refused over the relay.
#                  `storage` is Settings → Storage (IM25): sizes, and a cleanup that keeps dirty worktrees.
#                  `project_copy` copies a project and its ignored files to a paired computer (T14).
#                  `chat_continuation` is a session that goes on on another computer: paired, account, Cloud, and every refusal.
#                  `connectors` is IM9: a connector reaches every session but where it is off.
#                  `message_index` is IM5: a finished turn's text found by SearchMessages, backfill, purge.
#                  `hive_edit` is a bug's rules edited by hand (WriteHiveFile) and the lead's notice.
#                  `hive_upkeep` is H14: a bug's notes tidied at night without a turn, and a look-around timer.
#                  `automation_webhook` is H15: an outside call reaches a bug as data, never as instructions.
#                  `hive_outcome` is H20: the two approvals, a forged row, the week's turns, a restart.
#                  `hive_ask` is H22: a bug's question answered once by another bug's turn, and the refusals.
#                  `run_recovery` is what a restart picks back up; `boot_hold` is the boots that
#                  pick nothing up: a copied folder, `--no-resume`, Local opened again.
#                  `local_import` is Local’s work beside the synced workspace: found, imported, put away.
#                  `agent_dialogs` is `ask_with_dialog`: an answer starts the next turn, a restart keeps it open, and the refusals.
#                  `idle_git` counts the git processes of an idle engine: plain folders, an unchanged checkout.
#   halterio-customize, halterio-visual   lib + `reference`. The customization API's
#                  contract (crates/customize/src/api.rs): a pull request that
#                  removes or renames anything a customization can use fails here.
# nextest does not run doctests; these crates have none (their doc comments
# contain no Rust code blocks).
# Extra arguments are passed to nextest (the nightly job adds `--cargo-profile release-tests`).
# `--print-packages` prints the tested packages and exits: the pull-request
# job gives them to scripts/ci/affected.py to see whether a change reaches them.
set -euo pipefail
cd "$(dirname "$0")/../.."

packages=(halterio-harness halterio-engine halterio-sync halterio-update halterio-doc halterio-preview halterio-remote halterio-proto halterio-customize halterio-visual)
if [ "${1:-}" = --print-packages ]; then
  printf '%s\n' "${packages[@]}"
  exit 0
fi

selection=()
for p in "${packages[@]}"; do
  selection+=(-p "$p")
done

tests=()
for f in crates/harness/tests/*.rs crates/preview/tests/*.rs crates/remote/tests/*.rs; do
  tests+=(--test "$(basename "$f" .rs)")
done
for t in reference session_publication restart_resume codex_subagents local_profiles message_queue pi_resume attachments_roundtrip osc7501 remote_link orchestration_waits parent_wake side_chats cloud_side_chats cloud_delegates run_retention goals chat_waiting session_trash worktree_env turn_retry send_later hive hive_wake hive_pause hive_schedule hive_threads hive_fresh hive_template remote_worktree_on_run subagent_controls question_fork notify_hook storage skills_manager project_copy chat_continuation connectors message_index hive_edit hive_upkeep automation_webhook hive_proposal hive_outcome hive_ask agent_dialogs idle_git run_recovery boot_hold local_import; do
  tests+=(--test "$t")
done

exec cargo nextest run --config-file scripts/ci/nextest.toml --locked --no-fail-fast \
  "${selection[@]}" \
  --features halterio-harness/native-fixture \
  --lib --bins "${tests[@]}" "$@"
