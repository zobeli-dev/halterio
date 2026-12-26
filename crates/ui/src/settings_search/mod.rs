//! Search in Settings (plan task IM18).
//!
//! The index is static ([`index::ENTRIES`] plus the rebindable shortcuts,
//! assembled once on the first query), so opening Settings does no work for
//! it. Settings rows are drawn by hand, so the index is kept honest by a test
//! that reads the pages' source: every `widgets::row_title` must be indexed
//! (`source_tests.rs`). Picking a result opens its page and [`jump`]s to the
//! row: `widgets::row_title` and `widgets::section_label` notice the target
//! while drawing, and the page's scroll rail scrolls to it.

pub mod index;
pub mod jump;
#[cfg(test)]
mod source_tests;
#[cfg(test)]
mod tests;

use std::sync::OnceLock;

use crate::shell::SettingsSection;

/// What a result jumps to on its page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// A row, by its `widgets::row_title` text.
    Row,
    /// A group of rows, by its `widgets::section` / `section_label` text.
    Section,
}

/// Which platforms draw an entry, beyond its page being shown at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    Always,
    MacOs,
    Windows,
}

/// One searchable setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub page: SettingsSection,
    /// The row's title as the page draws it: also what the jump looks for.
    pub title: &'static str,
    pub description: &'static str,
    /// Words people may search for that the row doesn't say.
    pub keywords: &'static [&'static str],
    pub anchor: Anchor,
    pub shown: Shown,
}

/// What decides which pages and rows this user can see now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Visibility {
    /// [`crate::state::AppState::cloud_settings_offered`]: Cloud.
    pub cloud_offered: bool,
    pub mac: bool,
    pub windows: bool,
}

impl Visibility {
    /// This build's platform.
    pub fn here(cloud_offered: bool) -> Self {
        Self {
            cloud_offered,
            mac: cfg!(target_os = "macos"),
            windows: cfg!(windows),
        }
    }

    fn shows_page(self, page: SettingsSection) -> bool {
        page.shown_in_nav(self.cloud_offered)
    }

    fn shows(self, entry: &Entry) -> bool {
        self.shows_page(entry.page)
            && match entry.shown {
                Shown::Always => true,
                Shown::MacOs => self.mac,
                Shown::Windows => self.windows,
            }
    }
}

/// Every entry: the hand-written ones, then one per shortcut on the
/// Shortcuts page. Built on the first query, never on opening Settings.
pub fn entries() -> &'static [Entry] {
    static ALL: OnceLock<Vec<Entry>> = OnceLock::new();
    ALL.get_or_init(|| {
        index::ENTRIES
            .iter()
            .copied()
            .chain(index::shortcut_entries())
            .collect()
    })
}

/// One page's results: the page itself when its name matched, then its rows.
#[derive(Debug, Clone, PartialEq)]
pub struct PageHits {
    pub page: SettingsSection,
    pub page_matched: bool,
    /// Indexes into [`entries`], best first.
    pub entries: Vec<usize>,
}

/// Lowercase words, with apostrophes dropped (`you’re` → `youre`) and other
/// punctuation splitting words.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    for ch in text.chars() {
        if ch == '\'' || ch == '’' || ch == '‘' {
            continue;
        }
        if ch.is_alphanumeric() || ch == '$' || ch == '/' {
            word.extend(ch.to_lowercase());
        } else if !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// How well query word `q` matches `field`: 0 for no word starting with it,
/// `whole` when a word equals it, `part` when one only starts with it.
fn field_score(q: &str, field: &[String], whole: u32, part: u32) -> u32 {
    let mut best = 0;
    for word in field {
        if word == q {
            return whole;
        }
        if word.starts_with(q) {
            best = part;
        }
    }
    best
}

/// An entry's score for `query`: `None` unless every query word matches the
/// entry or its page and at least one matches the entry itself.
fn entry_score(query: &[String], entry: &Entry, page_words: &[String]) -> Option<u32> {
    let title = words(entry.title);
    let description = words(entry.description);
    let keywords: Vec<String> = entry.keywords.iter().flat_map(|k| words(k)).collect();
    let mut total = 0;
    let mut on_entry = false;
    for q in query {
        let score = field_score(q, &title, 8, 6)
            .max(field_score(q, &keywords, 5, 4))
            .max(field_score(q, &description, 3, 2));
        if score > 0 {
            on_entry = true;
            total += score;
        } else if field_score(q, page_words, 1, 1) > 0 {
            total += 1;
        } else {
            return None;
        }
    }
    let joined = query.join(" ");
    if words(entry.title).join(" ").starts_with(&joined) {
        total += 4;
    }
    on_entry.then_some(total)
}

fn page_words(page: SettingsSection) -> Vec<String> {
    let mut out = words(page.label());
    for keyword in index::page_keywords(page) {
        out.extend(words(keyword));
    }
    out
}

/// Results for `query`, grouped by page, the best group first. Empty for a
/// blank query.
pub fn search(query: &str, visibility: Visibility) -> Vec<PageHits> {
    let query = words(query);
    if query.is_empty() {
        return Vec::new();
    }
    let all = entries();
    let mut groups: Vec<(u32, usize, PageHits)> = Vec::new();
    for (order, page) in SettingsSection::ALL.into_iter().enumerate() {
        if !visibility.shows_page(page) {
            continue;
        }
        let page_words = page_words(page);
        let page_matched = query.iter().all(|q| field_score(q, &page_words, 1, 1) > 0);
        let mut hits: Vec<(u32, usize)> = all
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.page == page && visibility.shows(entry))
            .filter_map(|(ix, entry)| entry_score(&query, entry, &page_words).map(|s| (s, ix)))
            .collect();
        if !page_matched && hits.is_empty() {
            continue;
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let best = hits.first().map_or(0, |hit| hit.0).max(if page_matched {
            8 * query.len() as u32 + 4
        } else {
            0
        });
        groups.push((
            best,
            order,
            PageHits {
                page,
                page_matched,
                entries: hits.into_iter().map(|(_, ix)| ix).collect(),
            },
        ));
    }
    groups.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    groups.into_iter().map(|(_, _, hits)| hits).collect()
}

/// The best single settings for the command palette, at most `limit`.
pub fn top_entries(query: &str, visibility: Visibility, limit: usize) -> Vec<usize> {
    let query_words = words(query);
    if query_words.is_empty() {
        return Vec::new();
    }
    let all = entries();
    let mut hits: Vec<(u32, usize)> = all
        .iter()
        .enumerate()
        .filter(|(_, entry)| visibility.shows(entry))
        .filter_map(|(ix, entry)| {
            entry_score(&query_words, entry, &page_words(entry.page)).map(|s| (s, ix))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.into_iter().take(limit).map(|(_, ix)| ix).collect()
}

impl SettingsSection {
    /// The page's icon in the Settings sidebar and in search results.
    pub(crate) fn icon(self) -> &'static str {
        use crate::icons;
        match self {
            SettingsSection::Devices => icons::MONITOR,
            SettingsSection::RemoteAccess => icons::SMARTPHONE,
            SettingsSection::Cloud => icons::CLOUD,
            SettingsSection::Harnesses => icons::WIDGET,
            SettingsSection::Agents => icons::KEY_MINIMALISTIC,
            SettingsSection::Usage => icons::GAUGE,
            SettingsSection::Skills => icons::AUTOMATION_BOOK,
            SettingsSection::Appearance => icons::TUNING,
            SettingsSection::Files => icons::FOLDER,
            SettingsSection::Notifications => icons::BELL,
            SettingsSection::Voice => icons::MICROPHONE,
            SettingsSection::Annotate => icons::PEN_NEW_SQUARE,
            SettingsSection::Shortcuts => icons::KEYBOARD,
            SettingsSection::General => icons::SETTINGS,
            SettingsSection::ComputerUse => icons::LAPTOP,
            SettingsSection::Connectors => icons::AUTOMATION_PLUG,
            SettingsSection::Integrations => icons::LINEAR_MARK,
            SettingsSection::Projects => icons::FOLDER,
            SettingsSection::Archived => icons::ARCHIVE_MINIMALISTIC,
            SettingsSection::RecentlyDeleted => icons::TRASH_BIN_MINIMALISTIC,
            SettingsSection::Storage => icons::HARD_DRIVES,
            SettingsSection::Customizations => icons::MAGIC_STICK_3,
            SettingsSection::About => icons::INFO_CIRCLE,
        }
    }
}
