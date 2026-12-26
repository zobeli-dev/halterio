//! IM42: a text pass between the recognizer and the composer. Parakeet can't
//! be biased toward hot words, so the person's vocabulary is applied to what
//! it heard instead: each entry is a term plus the spellings it tends to come
//! out as. Filler words (um, uh, …) can be dropped too.
//!
//! Composer dictation only: Annotate keeps its narration's raw words and
//! times. Pure functions; the composer captures [`Rules`] when dictation
//! starts and runs [`Rules::apply`] on each result.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// `dictationCleanup` in `ui-settings.json`. Local to this computer, never
/// synced: the per-project lists are keyed by
/// [`halterio_proto::view::project_key`], so they follow a repository across
/// its clones and worktrees (and work for a project on another device, whose
/// files this computer can't read).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DictationCleanup {
    /// Drop [`FILLERS`] (English) from dictated text. Off by default.
    pub remove_fillers: bool,
    /// Terms for every project.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vocabulary: Vec<VocabularyTerm>,
    /// Terms for one project, by project key.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub project_vocabulary: BTreeMap<String, Vec<VocabularyTerm>>,
}

impl DictationCleanup {
    /// Moves the list stored under an old key to the project's current one,
    /// for each `(old, new)` in `moved`. A project is keyed by its space id
    /// until the engine stamps a repository identity on it (the first
    /// commit, a Cloud project aligned to a clone); its terms follow. A term
    /// the new list already has stays as it is there. `true` when anything
    /// moved.
    pub fn adopt_moved(&mut self, moved: &[(String, String)]) -> bool {
        let mut changed = false;
        for (old, new) in moved {
            if old == new {
                continue;
            }
            let Some(terms) = self.project_vocabulary.remove(old) else {
                continue;
            };
            changed = true;
            let list = self.project_vocabulary.entry(new.clone()).or_default();
            for term in terms {
                if !list.iter().any(|t| t.term.eq_ignore_ascii_case(&term.term)) {
                    list.push(term);
                }
            }
            if list.is_empty() {
                self.project_vocabulary.remove(new);
            }
        }
        changed
    }
}

/// A word or name as it should be written, and how dictation tends to hear
/// it. The term itself always matches too, so an entry with no `heard_as`
/// only fixes the casing ("github" → "GitHub").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VocabularyTerm {
    pub term: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub heard_as: Vec<String>,
}

impl VocabularyTerm {
    /// From the editor's two fields: the term and a comma-separated list of
    /// spellings. `None` when the term is blank.
    pub fn parse(term: &str, heard_as: &str) -> Option<Self> {
        let term = term.trim();
        if words(term).is_empty() {
            return None;
        }
        let mut heard: Vec<String> = Vec::new();
        for spelling in heard_as.split(',').map(str::trim) {
            if !words(spelling).is_empty()
                && !spelling.eq_ignore_ascii_case(term)
                && !heard.iter().any(|h| h.eq_ignore_ascii_case(spelling))
            {
                heard.push(spelling.to_owned());
            }
        }
        Some(Self {
            term: term.to_owned(),
            heard_as: heard,
        })
    }
}

/// The filler words [`DictationCleanup::remove_fillers`] drops. English only:
/// "um" and "er" are words in German.
pub const FILLERS: [&str; 5] = ["um", "uh", "er", "erm", "hmm"];

/// What one dictation applies, captured when it starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    remove_fillers: bool,
    /// Project terms first, so they win a tie with a personal one.
    terms: Vec<VocabularyTerm>,
}

impl Rules {
    pub fn new(settings: &DictationCleanup, project: Option<&str>) -> Self {
        let mut terms: Vec<VocabularyTerm> = project
            .and_then(|key| settings.project_vocabulary.get(key))
            .cloned()
            .unwrap_or_default();
        terms.extend(settings.vocabulary.iter().cloned());
        terms.retain(|t| !words(&t.term).is_empty());
        Self {
            remove_fillers: settings.remove_fillers,
            terms,
        }
    }

    /// The cleaned text. A result with no letters or digits left is empty,
    /// which the composer treats as no speech: the draft stays as it was.
    pub fn apply(&self, text: &str) -> String {
        if self.terms.is_empty() && !self.remove_fillers {
            return text.to_owned();
        }
        let mut out = self.replace_terms(text);
        if self.remove_fillers {
            out = self.remove_fillers(&out);
        }
        if !out.chars().any(char::is_alphanumeric) {
            out.clear();
        }
        out
    }

    fn replace_terms(&self, text: &str) -> String {
        if self.terms.is_empty() {
            return text.to_owned();
        }
        let patterns: Vec<(Vec<Token<'_>>, &str)> = self
            .terms
            .iter()
            .flat_map(|t| {
                std::iter::once(t.term.as_str())
                    .chain(t.heard_as.iter().map(String::as_str))
                    .map(move |p| (tokens(p), t.term.as_str()))
            })
            .map(|(mut tokens, term)| {
                trim_separators(&mut tokens);
                (tokens, term)
            })
            .filter(|(tokens, _)| !tokens.is_empty())
            .collect();
        let toks = tokens(text);
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        while i < toks.len() {
            if toks[i].word {
                // Longest match; the first listed wins a tie.
                let mut best: Option<(usize, &str)> = None;
                for (pattern, term) in &patterns {
                    if best.is_some_and(|(len, _)| len >= pattern.len()) {
                        continue;
                    }
                    if matches_at(&toks, i, pattern) {
                        best = Some((pattern.len(), term));
                    }
                }
                if let Some((len, term)) = best {
                    out.push_str(term);
                    i += len;
                    continue;
                }
            }
            out.push_str(toks[i].text);
            i += 1;
        }
        out
    }

    fn remove_fillers(&self, text: &str) -> String {
        let toks = tokens(text);
        let mut out = String::with_capacity(text.len());
        let mut capitalize = false;
        let mut removed = false;
        // Text of the separator after a removed filler, as it is left.
        let mut carry: Option<&str> = None;
        for (i, tok) in toks.iter().enumerate() {
            let text = match carry.take() {
                Some(rest) if !tok.word => rest,
                _ => tok.text,
            };
            if !tok.word {
                out.push_str(text);
                continue;
            }
            let joined = |t: Option<&Token<'_>>| {
                t.is_some_and(|t| !t.word && matches!(t.text, "-" | "'" | "’"))
            };
            let filler = FILLERS.iter().any(|f| f.eq_ignore_ascii_case(tok.text))
                && !joined(i.checked_sub(1).and_then(|p| toks.get(p)))
                && !joined(toks.get(i + 1))
                && !self.is_term(tok.text);
            if !filler {
                if std::mem::take(&mut capitalize) {
                    let mut chars = tok.text.chars();
                    if let Some(first) = chars.next() {
                        out.extend(first.to_uppercase());
                        out.push_str(chars.as_str());
                    }
                } else {
                    out.push_str(tok.text);
                }
                continue;
            }
            removed = true;
            let before = out.trim_end();
            let sentence_start = before.is_empty() || before.ends_with(['.', '?', '!']);
            capitalize |= sentence_start && tok.text.starts_with(char::is_uppercase);
            let next = toks.get(i + 1).filter(|t| !t.word).map_or("", |t| t.text);
            let rest = strip_pause(next, sentence_start);
            let last = toks[i + 1..].iter().all(|t| !t.word);
            if last || rest.starts_with(['.', '?', '!']) {
                // "We should um." → "We should."; "that's it, um" → "that's it"
                let kept = out.trim_end_matches(|c: char| c.is_whitespace() || c == ',');
                out.truncate(kept.len());
            }
            carry = Some(rest);
        }
        if removed { out.trim().to_owned() } else { out }
    }

    fn is_term(&self, word: &str) -> bool {
        self.terms.iter().any(|t| t.term.eq_ignore_ascii_case(word))
    }
}

/// Drops the pause that follows a filler ("uh, ", "um… ", "er - "). A
/// sentence that began with the filler loses its full stop too.
fn strip_pause(mut s: &str, sentence_start: bool) -> &str {
    loop {
        if let Some(rest) = s.strip_prefix("...") {
            s = rest;
            continue;
        }
        let Some(c) = s.chars().next() else {
            return s;
        };
        let pause = c.is_whitespace()
            || matches!(c, ',' | '…' | '-' | '–' | '—')
            || (sentence_start && matches!(c, '.' | '?' | '!'));
        if !pause {
            return s;
        }
        s = &s[c.len_utf8()..];
    }
}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    word: bool,
    text: &'a str,
}

/// Alternating runs of letters/digits and of everything else.
fn tokens(text: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut word = None;
    for (ix, c) in text.char_indices() {
        let is_word = c.is_alphanumeric();
        if word.is_some_and(|w| w != is_word) {
            out.push(Token {
                word: word.unwrap_or_default(),
                text: &text[start..ix],
            });
            start = ix;
        }
        word = Some(is_word);
    }
    if let Some(word) = word {
        out.push(Token {
            word,
            text: &text[start..],
        });
    }
    out
}

fn words(text: &str) -> Vec<&str> {
    tokens(text)
        .into_iter()
        .filter(|t| t.word)
        .map(|t| t.text)
        .collect()
}

fn trim_separators(tokens: &mut Vec<Token<'_>>) {
    while tokens.last().is_some_and(|t| !t.word) {
        tokens.pop();
    }
    while tokens.first().is_some_and(|t| !t.word) {
        tokens.remove(0);
    }
}

/// `pattern` (starting and ending with a word) matches the tokens at `at`:
/// the same words ignoring case, separated either by whitespace or by the
/// pattern's own separator ("next js" and "next.js" both match "Next.js").
fn matches_at(text: &[Token<'_>], at: usize, pattern: &[Token<'_>]) -> bool {
    if at + pattern.len() > text.len() {
        return false;
    }
    pattern.iter().zip(&text[at..]).all(|(p, t)| {
        if p.word {
            t.word && eq_ignore_case(p.text, t.text)
        } else {
            !t.word && (t.text == p.text || t.text.chars().all(char::is_whitespace))
        }
    })
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(term: &str, heard_as: &[&str]) -> VocabularyTerm {
        VocabularyTerm {
            term: term.into(),
            heard_as: heard_as.iter().map(|s| (*s).into()).collect(),
        }
    }

    fn rules(terms: Vec<VocabularyTerm>, fillers: bool) -> Rules {
        Rules::new(
            &DictationCleanup {
                remove_fillers: fillers,
                vocabulary: terms,
                project_vocabulary: BTreeMap::new(),
            },
            None,
        )
    }

    #[test]
    fn nothing_configured_leaves_text_untouched() {
        let r = Rules::default();
        assert_eq!(
            r.apply("  um, keep  every space "),
            "  um, keep  every space "
        );
    }

    #[test]
    fn vocabulary_matches_whole_words_ignoring_case_and_writes_the_terms_casing() {
        let r = rules(vec![term("Halterio", &["halter io", "alterio"])], false);
        assert_eq!(r.apply("Open halter io now."), "Open Halterio now.");
        assert_eq!(r.apply("ALTERIO, please"), "Halterio, please");
        assert_eq!(r.apply("halterio's tabs"), "Halterio's tabs");
        // Not inside another word.
        assert_eq!(r.apply("salterio alterios"), "salterio alterios");
    }

    #[test]
    fn the_term_alone_fixes_casing_and_dotted_names_match_with_spaces() {
        let r = rules(
            vec![term("GitHub", &[]), term("Next.js", &["next j s"])],
            false,
        );
        assert_eq!(r.apply("push to github"), "push to GitHub");
        assert_eq!(r.apply("a next.js app"), "a Next.js app");
        assert_eq!(r.apply("a next js app"), "a Next.js app");
        assert_eq!(r.apply("a Next J S app"), "a Next.js app");
        // Sentence punctuation between the words is not the term.
        assert_eq!(r.apply("next, js"), "next, js");
    }

    #[test]
    fn longest_match_wins_and_project_terms_win_a_tie() {
        let settings = DictationCleanup {
            remove_fillers: false,
            vocabulary: vec![
                term("Post", &[]),
                term("PostHog", &["post hog"]),
                term("Kube", &["cube"]),
            ],
            project_vocabulary: BTreeMap::from([(
                "repo:x".into(),
                vec![term("Cube.js", &["cube"])],
            )]),
        };
        let personal = Rules::new(&settings, None);
        assert_eq!(personal.apply("post hog and cube"), "PostHog and Kube");
        let project = Rules::new(&settings, Some("repo:x"));
        assert_eq!(project.apply("post hog and cube"), "PostHog and Cube.js");
        assert_eq!(Rules::new(&settings, Some("repo:other")), personal);
    }

    #[test]
    fn a_project_list_follows_the_project_to_its_repository_key() {
        let mut settings = DictationCleanup {
            remove_fillers: false,
            vocabulary: Vec::new(),
            project_vocabulary: BTreeMap::from([
                (
                    "space-1".into(),
                    vec![term("Zui", &["zoo e"]), term("Wings", &[])],
                ),
                ("repo:commit:abc".into(), vec![term("zui", &["zui"])]),
                ("space-2".into(), vec![term("Hive", &[])]),
            ]),
        };
        let moved = vec![
            ("space-1".to_owned(), "repo:commit:abc".to_owned()),
            ("space-3".to_owned(), "repo:commit:def".to_owned()),
        ];
        assert!(settings.adopt_moved(&moved));
        assert_eq!(
            settings.project_vocabulary,
            BTreeMap::from([
                (
                    "repo:commit:abc".into(),
                    // The list already there keeps its own entry for a term.
                    vec![term("zui", &["zui"]), term("Wings", &[])],
                ),
                ("space-2".into(), vec![term("Hive", &[])]),
            ])
        );
        let rules = Rules::new(&settings, Some("repo:commit:abc"));
        assert_eq!(rules.apply("wings"), "Wings");
        // Nothing left to move.
        assert!(!settings.adopt_moved(&moved));
    }

    #[test]
    fn unicode_words_compare_without_case() {
        let r = rules(vec![term("Zürich", &["zurich"])], false);
        assert_eq!(r.apply("ZÜRICH und zurich"), "Zürich und Zürich");
    }

    #[test]
    fn fillers_go_with_their_pause_and_keep_the_sentence_punctuation() {
        let r = rules(Vec::new(), true);
        assert_eq!(r.apply("Um, so the plan is set."), "So the plan is set.");
        assert_eq!(
            r.apply("I think, uh, we should ship."),
            "I think, we should ship."
        );
        assert_eq!(r.apply("So uh we wait"), "So we wait");
        assert_eq!(r.apply("We should um."), "We should.");
        assert_eq!(r.apply("Yes, hmm?"), "Yes?");
        assert_eq!(r.apply("Okay. Erm. Next step"), "Okay. Next step");
        assert_eq!(r.apply("I uh... think so"), "I think so");
        assert_eq!(r.apply("Um uh, let me see"), "Let me see");
        assert_eq!(r.apply("that's it, um"), "that's it");
        assert_eq!(r.apply("Hmm. okay"), "Okay");
    }

    #[test]
    fn fillers_inside_words_compounds_and_terms_stay() {
        let r = rules(vec![term("HMM", &[])], true);
        assert_eq!(
            r.apply("uh-huh, umbrella, summer"),
            "uh-huh, umbrella, summer"
        );
        assert_eq!(r.apply("an hmm model"), "an HMM model");
        assert_eq!(r.apply("I'm er sure"), "I'm sure");
    }

    #[test]
    fn a_result_of_only_fillers_is_empty() {
        let r = rules(Vec::new(), true);
        assert_eq!(r.apply("Um."), "");
        assert_eq!(r.apply("uh, hmm…"), "");
        assert_eq!(r.apply(""), "");
    }

    #[test]
    fn vocabulary_runs_before_fillers_so_a_heard_filler_can_be_a_term() {
        let r = rules(vec![term("Erlang", &["er lang"])], true);
        assert_eq!(
            r.apply("write it in er lang, um, today"),
            "write it in Erlang, today"
        );
    }

    #[test]
    fn parse_reads_the_editor_fields() {
        assert_eq!(VocabularyTerm::parse("  ", "x"), None);
        assert_eq!(VocabularyTerm::parse("--", ""), None);
        assert_eq!(
            VocabularyTerm::parse(" Halterio ", "halter io, , Alterio, alterio, halterio"),
            Some(term("Halterio", &["halter io", "Alterio"]))
        );
    }

    #[test]
    fn settings_round_trip_and_defaults_are_empty() {
        let settings = DictationCleanup {
            remove_fillers: true,
            vocabulary: vec![term("Halterio", &["halter io"])],
            project_vocabulary: BTreeMap::from([(
                "repo:commit:abc".into(),
                vec![term("Zui", &[])],
            )]),
        };
        let json = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            json,
            r#"{"removeFillers":true,"vocabulary":[{"term":"Halterio","heardAs":["halter io"]}],"projectVocabulary":{"repo:commit:abc":[{"term":"Zui"}]}}"#
        );
        assert_eq!(
            serde_json::from_str::<DictationCleanup>(&json).unwrap(),
            settings
        );
        assert_eq!(
            serde_json::from_str::<DictationCleanup>("{}").unwrap(),
            DictationCleanup::default()
        );
    }
}
