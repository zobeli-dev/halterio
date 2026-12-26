//! A bug's proposal of another bug (docs/design/hive.md §7): the card's
//! "Review and create…" opens New bug filled in with the proposal's name,
//! face, purpose and projects. The dialog's Create makes the bug, as any new
//! bug is made; opening it sends nothing.

use super::dialog::{Mode, Pick, fresh_species};
use super::*;
use halterio_doc::hive_proposal::Proposal;
use halterio_proto::view::project_key;

/// What the dialog opens with: the proposal's projects this view knows, as
/// picks (one per project, whichever checkout was named), then its GitHub
/// repositories; the ids it doesn't know, kept apart.
pub(super) fn proposal_picks(state: &AppState, proposal: &Proposal) -> (Vec<Pick>, Vec<String>) {
    let (mut picks, mut kept) = (Vec::new(), Vec::new());
    for space_id in &proposal.space_ids {
        match state.space_row(space_id) {
            Some(space) => {
                let pick = Pick::Project(project_key(space));
                if !picks.contains(&pick) {
                    picks.push(pick);
                }
            }
            None => kept.push(space_id.clone()),
        }
    }
    // Only a Cloud computer starts in a repository: with no cloud provider
    // connected the menu offers none (`repo_rows`), and a repository pick
    // would leave Create dimmed with no reason given.
    if state.cloud_ready() {
        picks.extend(proposal.github_repos.iter().cloned().map(Pick::Repo));
    }
    (picks, kept)
}

impl Shell {
    /// New bug, filled in from `proposal`. Nothing is sent until Create.
    pub(in crate::shell) fn open_proposed_bug(
        &mut self,
        proposal: &Proposal,
        cx: &mut Context<Self>,
    ) {
        let (species, picks, kept) = {
            let state = self.state.read(cx);
            let species = proposal
                .species
                .as_deref()
                .filter(|name| Species::ALL.iter().any(|species| species.as_str() == *name))
                .map(Species::parse)
                .unwrap_or_else(|| fresh_species(state));
            let (picks, kept) = proposal_picks(state, proposal);
            (species, picks, kept)
        };
        self.open_bug_dialog(
            Mode::New,
            species,
            proposal.name.clone(),
            proposal.purpose.clone().unwrap_or_default(),
            picks,
            kept,
            cx,
        );
    }

    /// Fixture hook: New bug, filled in from `proposal`, as its card's
    /// button opens it.
    pub fn fixture_open_proposed_bug(&mut self, proposal: Proposal, cx: &mut Context<Self>) {
        self.open_proposed_bug(&proposal, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{shell, turn_cloud_on};
    use super::*;
    use gpui::TestAppContext;

    fn proposal() -> Proposal {
        Proposal::validate(
            "Release notes",
            Some("Writes the release notes every Friday"),
            Some("moth"),
            &["api".into(), "api".into(), "elsewhere".into()],
            &["acme/site".into()],
        )
        .unwrap()
    }

    #[gpui::test]
    fn a_proposal_maps_to_the_dialogs_picks(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        window
            .update(cx, |shell, _, cx| {
                // Cloud off: no computer here starts in a repository, so the
                // dialog opens without one rather than with a dead Create.
                let (picks, kept) = proposal_picks(shell.state.read(cx), &proposal());
                assert_eq!(picks, [Pick::Project("api".into())]);
                assert_eq!(kept, ["elsewhere"]);

                turn_cloud_on(shell, cx);
                let (picks, kept) = proposal_picks(shell.state.read(cx), &proposal());
                assert_eq!(
                    picks,
                    [Pick::Project("api".into()), Pick::Repo("acme/site".into())]
                );
                assert_eq!(kept, ["elsewhere"]);
            })
            .unwrap();
    }

    /// The card's button opens New bug filled in; nothing reaches the engine
    /// until Create, which makes the bug as any new bug is made.
    #[gpui::test]
    fn reviewing_a_proposal_sends_nothing_until_create(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        let (out, mut server_in) = tokio::sync::mpsc::channel::<String>(16);
        let (_server_out, inbound) = tokio::sync::mpsc::channel::<String>(16);
        // The `Mutate` ops that reached the engine.
        let mut sent = move || {
            let mut found = Vec::new();
            while let Ok(frame) = server_in.try_recv() {
                for line in frame.lines().filter(|line| !line.trim().is_empty()) {
                    let frame: serde_json::Value = serde_json::from_str(line).unwrap();
                    if frame["method"] == halterio_rpc::methods::MUTATE {
                        found.push(frame["params"]["op"].clone());
                    }
                }
            }
            found
        };
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.set_test_engine(crate::state::EngineHandle::from_test_client(
                        halterio_rpc::RpcClient::new(out, inbound),
                    ));
                });
                turn_cloud_on(shell, cx);
                shell.open_proposed_bug(&proposal(), cx);
                assert_eq!(
                    shell.bug_dialog_name_new(cx),
                    Some(("Release notes".to_owned(), true))
                );
                assert_eq!(
                    shell.bug_dialog_purpose(cx).as_deref(),
                    Some("Writes the release notes every Friday")
                );
                let (species, picks, multiple) = shell.bug_dialog_picks().unwrap();
                assert_eq!(species, Species::Moth);
                assert_eq!(
                    picks,
                    [Pick::Project("api".into()), Pick::Repo("acme/site".into())]
                );
                assert!(multiple, "two picks: the boxes show");
            })
            .unwrap();
        cx.run_until_parked();
        assert!(sent().is_empty(), "opening the dialog sends nothing");

        // An unknown face: the dialog picks one no bug wears (b is a Bee).
        window
            .update(cx, |shell, _, cx| {
                shell.close_hive_overlay(cx);
                let mut plain =
                    Proposal::validate("Docs", None, None, &["web".into()], &[]).unwrap();
                plain.species = Some("unicorn".into());
                shell.open_proposed_bug(&plain, cx);
                assert_eq!(shell.bug_dialog_picks().unwrap().0, Species::Ant);
                assert_eq!(shell.bug_dialog_purpose(cx).as_deref(), Some(""));
                shell.submit_bug_dialog_named("Docs", cx);
            })
            .unwrap();
        cx.run_until_parked();
        let ops = sent();
        assert_eq!(
            ops.first(),
            Some(&serde_json::json!("createChat")),
            "{ops:?}"
        );
    }
}
