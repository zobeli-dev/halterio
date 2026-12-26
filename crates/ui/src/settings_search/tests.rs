use super::*;

fn everywhere() -> Visibility {
    Visibility {
        cloud_offered: true,
        mac: true,
        windows: true,
    }
}

/// `(page, [titles])` per group, for readable asserts.
fn titles(hits: &[PageHits]) -> Vec<(SettingsSection, Vec<&'static str>)> {
    hits.iter()
        .map(|hits| {
            (
                hits.page,
                hits.entries.iter().map(|ix| entries()[*ix].title).collect(),
            )
        })
        .collect()
}

fn first_title(query: &str) -> &'static str {
    let hits = search(query, everywhere());
    entries()[hits[0].entries[0]].title
}

#[test]
fn word_order_and_partial_words_match() {
    assert_eq!(first_title("word wrap"), "Word wrap");
    assert_eq!(first_title("wrap word"), "Word wrap");
    assert_eq!(first_title("wor wra"), "Word wrap");
    assert_eq!(first_title("WORD   Wrap"), "Word wrap");
    assert_eq!(first_title("reduce mot"), "Reduce motion");
}

#[test]
fn descriptions_and_keywords_match() {
    // Only the description says "LaTeX"; only a keyword says "dark mode".
    assert_eq!(first_title("latex"), "Render math");
    assert_eq!(first_title("dark mode"), "Color scheme");
    assert_eq!(first_title("caffeinate"), "Keep this computer awake");
    // Curly and straight apostrophes are the same word.
    assert_eq!(first_title("computer's key"), "This computer’s key");
}

#[test]
fn every_word_must_match() {
    assert!(search("word wrap zebra", everywhere()).is_empty());
    assert!(search("   ", everywhere()).is_empty());
}

#[test]
fn a_title_match_ranks_above_a_description_match() {
    let hits = search("autosave", everywhere());
    assert_eq!(hits[0].page, SettingsSection::Files);
    assert_eq!(
        titles(&hits)[0].1,
        vec!["Autosave", "Autosave delay"],
        "the exact title first"
    );
}

#[test]
fn page_names_find_the_page_without_listing_every_row() {
    let hits = search("about", everywhere());
    assert_eq!(hits[0].page, SettingsSection::About);
    assert!(hits[0].page_matched);
    // "about" is no row's own word there, so the page comes alone…
    assert!(hits[0].entries.is_empty(), "{:?}", titles(&hits));
    // …and a page word narrows a row search to that page.
    let hits = search("notifications sound", everywhere());
    assert_eq!(hits[0].page, SettingsSection::Notifications);
    assert!(titles(&hits)[0].1.contains(&"Session sounds"));
    // "Providers" is the Harnesses page's label.
    assert!(search("providers", everywhere())[0].page_matched);
}

#[test]
fn results_are_grouped_by_page() {
    // "Shortcut" rows exist on Voice and Annotate, plus Settings → Shortcuts.
    let hits = search("shortcut", everywhere());
    let pages: Vec<_> = hits.iter().map(|h| h.page).collect();
    for page in [
        SettingsSection::Voice,
        SettingsSection::Annotate,
        SettingsSection::Shortcuts,
    ] {
        assert_eq!(pages.iter().filter(|p| **p == page).count(), 1, "{pages:?}");
    }
    for group in &hits {
        assert!(
            group
                .entries
                .iter()
                .all(|ix| entries()[*ix].page == group.page)
        );
    }
}

#[test]
fn hidden_pages_and_rows_dont_appear() {
    let signed_out_mac = Visibility {
        cloud_offered: false,
        mac: true,
        windows: false,
    };
    // Cloud needs an edge that has it for the account, as in the sidebar.
    for query in ["cloud", "billing", "github"] {
        let hits = search(query, signed_out_mac);
        assert!(
            hits.iter().all(|h| h.page != SettingsSection::Cloud),
            "{query}: {:?}",
            titles(&hits)
        );
    }
    // Where people look for what Cloud costs.
    assert!(
        search("billing", everywhere())
            .iter()
            .any(|h| h.page == SettingsSection::Cloud)
    );
    // WSL is Windows-only; the Dock bounce is macOS-only.
    assert!(search("wsl distro", signed_out_mac).is_empty());
    assert_eq!(first_title("wsl distro"), "WSL");
    let windows = Visibility {
        cloud_offered: false,
        mac: false,
        windows: true,
    };
    assert!(search("bounce", windows).is_empty());
    assert_eq!(search("bounce", signed_out_mac).len(), 1);
    // The legacy Accounts route is never a result of its own.
    assert!(
        search("accounts", everywhere())
            .iter()
            .all(|h| h.page != SettingsSection::Agents)
    );
}

#[test]
fn shortcuts_are_indexed_on_their_page() {
    let hits = search("toggle terminal", everywhere());
    assert_eq!(hits[0].page, SettingsSection::Shortcuts);
    // The dictation shortcut is drawn on Voice, not Shortcuts.
    assert!(
        entries()
            .iter()
            .filter(|e| e.page == SettingsSection::Shortcuts)
            .all(|e| e.title != crate::settings::ShortcutId::ToggleDictation.label())
    );
}

#[test]
fn the_palette_gets_the_best_rows() {
    let top = top_entries("wrap", everywhere(), 3);
    assert_eq!(entries()[top[0]].title, "Word wrap");
    assert!(top.len() <= 3);
    assert!(top_entries("", everywhere(), 3).is_empty());
}
