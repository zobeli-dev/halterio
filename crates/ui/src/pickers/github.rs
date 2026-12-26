//! The project picker's "GitHub" section: repositories the Halterio GitHub
//! App reaches that no project covers yet, so a Cloud chat can start on one
//! without a checkout anywhere. Picking one makes a repository-only project
//! for the draft: Run on is a Cloud computer (the other computers show why
//! not), branches are GitHub's, and the send names the repository
//! (`createChat {cloud, githubRepo}`), which the computer clones. After that
//! first clone the computer has a real project for it, which covers the row.
//!
//! Without GitHub connected the section is one row that opens
//! Settings → Cloud.

use super::*;
use halterio_proto::GithubRepo;

/// The most rows the section lists; search finds the rest.
const MAX_ROWS: usize = 8;
const SECTION_LABEL: &str = "GitHub";

/// What the section shows.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum GithubSection {
    Hidden,
    /// GitHub isn't connected: one row to connect it.
    Connect,
    Repos(Vec<GithubRepo>),
}

impl GithubSection {
    /// Keyboard rows it adds after the projects.
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Hidden => 0,
            Self::Connect => 1,
            Self::Repos(repos) => repos.len(),
        }
    }
}

/// `repos` no project in `spaces` covers (same GitHub repository, any
/// case), newest push first, matching `query`. Pure.
pub(crate) fn uncovered_repos(
    repos: &[GithubRepo],
    spaces: &[Space],
    query: &str,
) -> Vec<GithubRepo> {
    let mut open: Vec<GithubRepo> = repos
        .iter()
        .filter(|repo| {
            !spaces.iter().any(|space| {
                space
                    .github_repo
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case(&repo.full_name))
            })
        })
        .cloned()
        .collect();
    open.sort_by(|a, b| {
        b.pushed_at
            .cmp(&a.pushed_at)
            .then_with(|| a.full_name.cmp(&b.full_name))
    });
    let query = query.trim();
    if query.is_empty() {
        open.truncate(MAX_ROWS);
        return open;
    }
    let names: Vec<&str> = open.iter().map(|repo| repo.full_name.as_str()).collect();
    popover::filter_indices(query, &names)
        .into_iter()
        .take(MAX_ROWS)
        .map(|ix| open[ix].clone())
        .collect()
}

/// Fixtures: `HALTERIO_FIXTURE_GITHUB_PICK=<owner/name>` boots the new chat
/// on that repository from Cloud's list (captures can't click).
pub(super) fn fixture_pick(state: &AppState) -> Option<GithubRepo> {
    let name = std::env::var("HALTERIO_FIXTURE_GITHUB_PICK").ok()?;
    state
        .cloud_repos
        .as_ref()?
        .iter()
        .find(|repo| repo.full_name.eq_ignore_ascii_case(&name))
        .cloned()
}

/// Why a computer other than a Cloud computer can't run a GitHub-only pick.
pub(super) fn only_on_github(repo: &str) -> String {
    format!("{repo} is only on GitHub. Run it on a Cloud computer.")
}

impl Pickers {
    /// The section for the open picker: shown while Cloud is on and there
    /// is a Cloud computer to run on.
    pub(super) fn github_section(&self, cx: &App) -> GithubSection {
        let state = self.state.read(cx);
        if self.title.is_some() || !state.cloud_enabled() || !state.has_cloud_computers() {
            return GithubSection::Hidden;
        }
        if state
            .cloud_repos_error
            .as_deref()
            .and_then(crate::cloud::github_not_connected)
            .is_some()
        {
            return GithubSection::Connect;
        }
        let Some(repos) = &state.cloud_repos else {
            return GithubSection::Hidden;
        };
        let query = self.search.read(cx).text().to_string();
        match uncovered_repos(repos, &state.spaces, &query) {
            rows if rows.is_empty() => GithubSection::Hidden,
            rows => GithubSection::Repos(rows),
        }
    }

    /// The repository picked as the draft's project, `owner/name`.
    pub fn github_repo_name(&self) -> Option<String> {
        self.github_pick.as_ref().map(|repo| repo.full_name.clone())
    }

    /// Start the draft on `repo`: no project, on a Cloud computer.
    pub(super) fn pick_github(&mut self, repo: GithubRepo, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.auto_selected = true;
            s.select_space(None, cx);
        });
        self.github_pick = Some(repo);
        self.config.branch = None;
        self.refs = Loadable::Idle;
        self.refs_space = None;
        if self.config.checkout != CheckoutKind::Cloud {
            self.switch_cloud(CheckoutKind::Cloud, cx);
        } else {
            self.sync_cloud_target(cx);
            self.ensure_refs(true, cx);
        }
        self.close(cx);
    }

    /// Enter / click on the section's `ix`th row.
    pub(super) fn activate_github_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        match self.github_section(cx) {
            GithubSection::Connect => {
                self.dismiss(cx);
                cx.defer(crate::cloud_providers::open_cloud_settings);
            }
            GithubSection::Repos(repos) => {
                if let Some(repo) = repos.into_iter().nth(ix) {
                    self.pick_github(repo, cx);
                }
            }
            GithubSection::Hidden => {}
        }
    }

    /// The picked repository's branches, from GitHub (`ListCloudBranches`).
    pub(super) fn ensure_github_refs(
        &mut self,
        repo: GithubRepo,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let key = format!(
            "github:{}:{}",
            repo.full_name.to_ascii_lowercase(),
            repo.default_branch
        );
        let fresh = self.refs_space.as_deref() == Some(key.as_str());
        if fresh && matches!(self.refs, Loadable::Loading) {
            return;
        }
        if !force && fresh && !matches!(self.refs, Loadable::Idle) {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        if !(force && fresh && matches!(self.refs, Loadable::Ready(_))) {
            self.refs = Loadable::Loading;
        }
        self.refs_space = Some(key);
        self.refs_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::LIST_CLOUD_BRANCHES,
                    serde_json::json!({
                        "repo": repo.full_name,
                        "defaultBranch": repo.default_branch,
                    }),
                )
                .await;
            this.update(cx, |pickers, cx| {
                pickers.held_ref = None;
                pickers.refs = match result {
                    Ok(value) => match serde_json::from_value::<Vec<RepoRef>>(value) {
                        Ok(refs) => Loadable::Ready(refs),
                        Err(err) => {
                            Loadable::Error(crate::user_error::describe("load the branches", &err))
                        }
                    },
                    Err(err) => {
                        Loadable::Error(crate::user_error::describe("load the branches", &err))
                    }
                };
                if pickers.open_kind() == Some(PickerKind::Branch)
                    && pickers.search.read(cx).text().is_empty()
                {
                    pickers.active = pickers.selected_ref_index(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The section's elements, under the project rows in their list: a
    /// heading, then a row per repository (or the connect row). `first` is
    /// its first row's keyboard index.
    pub(super) fn render_github_section(
        &mut self,
        first: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        let section = self.github_section(cx);
        let active = self.active;
        let picked = self.github_repo_name();
        let icon = |theme: &Theme| {
            popover::picker_icon_slot(
                crate::icons::icon(crate::icons::GITHUB_MARK)
                    .size(px(13.0))
                    .text_color(theme.text_muted)
                    .into_any_element(),
            )
        };
        let rows: Vec<AnyElement> = match section {
            GithubSection::Hidden => return None,
            GithubSection::Connect => vec![
                popover::picker_row(theme, false, active == first, "github-connect".to_string())
                    .id("github-connect")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.activate_github_row(0, cx);
                    }))
                    .child(icon(theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from("Connect GitHub")),
                    )
                    .into_any_element(),
            ],
            GithubSection::Repos(repos) => repos
                .into_iter()
                .enumerate()
                .map(|(ix, repo)| {
                    let selected = picked
                        .as_deref()
                        .is_some_and(|p| p.eq_ignore_ascii_case(&repo.full_name));
                    let name: SharedString = repo.full_name.clone().into();
                    popover::picker_row(
                        theme,
                        selected,
                        active == first + ix,
                        format!("github-row-{ix}"),
                    )
                    .id(("github-row", ix))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.activate_github_row(ix, cx);
                    }))
                    .child(icon(theme))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(repo.private, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .text_size(crate::typography::ui_rems(10.0))
                                .text_color(theme.text_faint)
                                .child(SharedString::from("Private")),
                        )
                    })
                    .into_any_element()
                })
                .collect(),
        };
        let mut section = vec![
            popover::picker_divider().into_any_element(),
            popover::menu_heading(theme, SECTION_LABEL).into_any_element(),
        ];
        section.extend(rows);
        Some(section)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str, pushed_at: i64) -> GithubRepo {
        GithubRepo {
            full_name: name.into(),
            clone_url: format!("https://github.com/{name}.git"),
            default_branch: "main".into(),
            private: true,
            description: None,
            pushed_at,
        }
    }

    fn space(github: Option<&str>) -> Space {
        serde_json::from_value(serde_json::json!({
            "id": "s", "deviceId": "d", "path": "/p", "createdAt": "2026-11-11T00:00:00Z",
            "githubRepo": github,
        }))
        .unwrap()
    }

    #[test]
    fn github_rows_are_the_repositories_no_project_covers_newest_first() {
        let repos = [
            repo("acme/old", 1),
            repo("acme/app", 3),
            repo("acme/site", 2),
        ];
        let names = |rows: Vec<GithubRepo>| -> Vec<String> {
            rows.into_iter().map(|r| r.full_name).collect()
        };
        assert_eq!(
            names(uncovered_repos(
                &repos,
                &[space(Some("ACME/App")), space(None)],
                ""
            )),
            ["acme/site", "acme/old"]
        );
        assert_eq!(names(uncovered_repos(&repos, &[], "site")), ["acme/site"]);
        assert!(uncovered_repos(&repos, &[], "nothing-like-it").is_empty());
        let many: Vec<GithubRepo> = (0..20).map(|i| repo(&format!("acme/r{i}"), i)).collect();
        assert_eq!(uncovered_repos(&many, &[], "").len(), MAX_ROWS);
        assert_eq!(
            only_on_github("acme/site"),
            "acme/site is only on GitHub. Run it on a Cloud computer."
        );
    }
}
