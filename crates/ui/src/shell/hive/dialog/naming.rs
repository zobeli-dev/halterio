//! The name a new bug starts with (H18, docs/design/hive.md §4): the
//! template's, else the first words of what the person typed. It follows
//! what they pick and type until they edit it, and is theirs from then on.

/// How much of a sentence makes a name.
const WORDS: usize = 5;
const CHARS: usize = 36;

/// Words a name doesn't end with.
const SMALL: [&str; 16] = [
    "a", "an", "and", "at", "by", "for", "from", "in", "my", "of", "on", "or", "our", "the", "to",
    "with",
];

/// The first words of `typed`, up to its first pause, with a capital.
pub(super) fn name_from(typed: &str) -> String {
    let mut words: Vec<&str> = Vec::new();
    let mut length = 0;
    for raw in typed.split_whitespace() {
        let word = raw.trim_matches(|c: char| !c.is_alphanumeric());
        length += word.chars().count() + usize::from(!words.is_empty());
        if words.len() == WORDS || (length > CHARS && !words.is_empty()) {
            break;
        }
        if !word.is_empty() {
            words.push(word);
        }
        if raw.ends_with(['.', ',', ';', ':', '!', '?', ')']) && !words.is_empty() {
            break;
        }
    }
    while words.len() > 1 && SMALL.contains(&words[words.len() - 1].to_lowercase().as_str()) {
        words.pop();
    }
    let name: String = words.join(" ").chars().take(CHARS).collect();
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `name`, or "name 2" and on when a bug in `taken` has it.
pub(super) fn free_name(name: &str, taken: &[String]) -> String {
    let is_taken = |name: &str| {
        taken
            .iter()
            .any(|other| other.trim().to_lowercase() == name.to_lowercase())
    };
    if name.is_empty() || !is_taken(name) {
        return name.to_owned();
    }
    (2..)
        .map(|n| format!("{name} {n}"))
        .find(|name| !is_taken(name))
        .unwrap_or_else(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_the_first_words_up_to_a_pause() {
        for (typed, name) in [
            ("", ""),
            ("  … ", ""),
            ("keep the checkout green", "Keep the checkout green"),
            ("watch CI, and tell me what broke", "Watch CI"),
            (
                "look after the docs of the api and the site",
                "Look after the docs",
            ),
            ("Fix cart.ts. Then the rest", "Fix cart.ts"),
            ("the", "The"),
            ("élan vital", "Élan vital"),
        ] {
            assert_eq!(name_from(typed), name, "{typed:?}");
        }
        assert_eq!(name_from(&"x".repeat(80)).chars().count(), CHARS);
    }

    #[test]
    fn a_name_a_bug_has_gets_a_number() {
        let taken = ["QA tester".to_owned(), "qa tester 2".to_owned()];
        assert_eq!(free_name("QA tester", &taken), "QA tester 3");
        assert_eq!(free_name("Docs", &taken), "Docs");
        assert_eq!(free_name("", &["".to_owned()]), "");
    }
}
