//! Keeps the index from rotting: reads the Settings pages' source and checks
//! every `widgets::row_title` against [`super::index`], and every indexed
//! entry against the rows its page draws.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::index::{DYNAMIC_ROWS, NOT_SETTINGS, SOURCES, Source, Titles};
use super::{Anchor, entries};
use crate::shell::SettingsSection;

const INDEX: &str = "crates/ui/src/settings_search/index.rs";

fn key(page: SettingsSection) -> String {
    format!("{page:?}")
}

fn src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// `src/`-relative path with forward slashes.
fn rel(path: &Path) -> String {
    path.strip_prefix(src_dir())
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The end (exclusive) of the string literal starting at `start` (a `"`).
fn string_end(src: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < src.len() {
        match src[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    src.len()
}

/// The text of a string literal, escapes resolved (`\n`, `\u{..}`, `\"`, and
/// a line continuation's newline plus leading whitespace).
fn unescape(literal: &str) -> String {
    let inner = &literal[1..literal.len() - 1];
    let mut out = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\n') => {
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
            }
            Some('u') => {
                let code: String = chars
                    .by_ref()
                    .skip_while(|c| *c == '{')
                    .take_while(|c| *c != '}')
                    .collect();
                out.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Every string literal in `text`.
fn literals(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let end = string_end(bytes, i);
            out.push(unescape(&text[i..end]));
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

/// The top-level, comma-separated items between `open` (an opening bracket)
/// and its match, each trimmed; and the index just past the match.
fn split_group(src: &str, open: usize) -> (Vec<String>, usize) {
    let bytes = src.as_bytes();
    let mut depth = 0usize;
    let mut items = Vec::new();
    let mut start = open + 1;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i = string_end(bytes, i);
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    items.push(src[start..i].trim().to_owned());
                    if items.last().is_some_and(String::is_empty) {
                        items.pop();
                    }
                    return (items, i + 1);
                }
            }
            b',' if depth == 1 => {
                items.push(src[start..i].trim().to_owned());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    (items, bytes.len())
}

/// Whitespace runs collapsed to one space: how [`DYNAMIC_ROWS`] writes an
/// argument.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn line_of(src: &str, at: usize) -> usize {
    src[..at].matches('\n').count() + 1
}

fn in_comment(src: &str, at: usize) -> bool {
    let line_start = src[..at].rfind('\n').map_or(0, |i| i + 1);
    src[line_start..at].contains("//")
}

/// Each call of `name(` that isn't part of a longer name or its definition:
/// (offset of the name, offset of the `(`).
fn calls(src: &str, name: &str) -> Vec<(usize, usize)> {
    let needle = format!("{name}(");
    let bytes = src.as_bytes();
    src.match_indices(&needle)
        .map(|(at, _)| at)
        .filter(|&at| at == 0 || !is_ident(bytes[at - 1]))
        .filter(|&at| !src[..at].trim_end().ends_with("fn"))
        .filter(|&at| !in_comment(src, at))
        .map(|at| (at, at + name.len()))
        .collect()
}

/// The name of the `fn` that `at` is in (the last one declared before it).
fn enclosing_fn(src: &str, at: usize) -> String {
    let before = &src[..at];
    let bytes = before.as_bytes();
    let mut search = before.len();
    while let Some(ix) = before[..search].rfind("fn ") {
        if ix == 0 || !is_ident(bytes[ix - 1]) {
            return before[ix + 3..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
        }
        search = ix;
    }
    String::new()
}

/// The body of `fn name`, braces included (the first one declared).
fn fn_body<'a>(src: &'a str, name: &str) -> &'a str {
    let at = src
        .match_indices(&format!("fn {name}"))
        .map(|(at, _)| at)
        .find(|&at| {
            let after = src.as_bytes()[at + 3 + name.len()];
            !is_ident(after)
        })
        .unwrap_or_else(|| panic!("no fn {name}"));
    let open = at + src[at..].find('{').unwrap();
    let (_, end) = split_group(src, open);
    &src[open..end]
}

/// Field `field` of each tuple that is an element of an array literal in
/// `body`.
fn tuple_fields(body: &str, field: usize) -> Vec<String> {
    let bytes = body.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => i = string_end(bytes, i),
            b'[' => {
                let (items, _) = split_group(body, i);
                for item in items.iter().filter(|item| item.starts_with('(')) {
                    let (fields, _) = split_group(item, 0);
                    if let Some(text) = fields.get(field) {
                        out.extend(literals(text));
                    }
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    out
}

fn const_value(src: &str, name: &str) -> Option<String> {
    let at = src.find(&format!("const {name}: &str"))?;
    let start = at + src[at..].find('"')?;
    let end = string_end(src.as_bytes(), start);
    Some(unescape(&src[start..end]))
}

#[derive(Debug, Default)]
struct Scan {
    /// Row titles each page draws: title → where.
    rows: BTreeMap<String, BTreeMap<String, String>>,
    /// Section labels each page draws.
    sections: BTreeMap<String, BTreeSet<String>>,
    used_dynamic: BTreeSet<(String, String, String)>,
    problems: Vec<String>,
}

fn scan() -> Scan {
    let mut files = Vec::new();
    rust_files(&src_dir(), &mut files);
    files.sort();
    let mut out = Scan::default();
    for path in files {
        let file = rel(&path);
        if file == "settings/widgets.rs" || file.starts_with("settings_search/") {
            continue;
        }
        let src = std::fs::read_to_string(&path).unwrap();
        let row_calls = calls(&src, "row_title");
        if row_calls.is_empty() {
            continue;
        }
        let Some((_, source)) = SOURCES.iter().find(|(f, _)| *f == file) else {
            out.problems.push(format!(
                "crates/ui/src/{file} draws rows with `widgets::row_title` but Settings search \
                 doesn't know the file. Add it to SOURCES in {INDEX}:\n    \
                 (\"{file}\", Source::Page(Page::<the Settings page it draws on>)),\n\
                 or `Source::NotSettings` when it isn't part of Settings."
            ));
            continue;
        };
        let Source::Page(page) = *source else {
            continue;
        };
        let add = |title: String, line: usize, out: &mut Scan| {
            out.rows
                .entry(key(page))
                .or_default()
                .entry(title)
                .or_insert(format!("crates/ui/src/{file}:{line}"));
        };
        for (at, open) in row_calls {
            let (args, _) = split_group(&src, open);
            let arg = args.get(1).cloned().unwrap_or_default();
            let line = line_of(&src, at);
            if arg.starts_with('"') {
                add(literals(&arg).remove(0), line, &mut out);
                continue;
            }
            if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
                match const_value(&src, &arg) {
                    Some(title) => add(title, line, &mut out),
                    None => out.problems.push(format!(
                        "crates/ui/src/{file}:{line}: row title `{arg}` isn’t a `const &str` in that file"
                    )),
                }
                continue;
            }
            let function = enclosing_fn(&src, at);
            let written = collapse(&arg);
            let Some((_, _, _, titles)) = DYNAMIC_ROWS
                .iter()
                .find(|(f, func, a, _)| *f == file && *func == function && *a == written)
            else {
                out.problems.push(format!(
                    "crates/ui/src/{file}:{line} (fn {function}) draws a row whose title isn’t a \
                     string literal, so Settings search can’t read it. Pass the title as a \
                     literal, or add to DYNAMIC_ROWS in {INDEX}:\n    \
                     (\"{file}\", \"{function}\", {written:?}, Titles::…),\n\
                     with `Titles::Calls {{ callee, arg }}` when a helper passes it on, or \
                     `Titles::Data` when the rows are names from data (devices, accounts)."
                ));
                continue;
            };
            out.used_dynamic
                .insert((file.clone(), function.clone(), written.clone()));
            match *titles {
                Titles::Calls { callee, arg } => {
                    for (call_at, call_open) in calls(&src, callee) {
                        let (call_args, _) = split_group(&src, call_open);
                        for title in call_args.get(arg).map(|a| literals(a)).unwrap_or_default() {
                            add(title, line_of(&src, call_at), &mut out);
                        }
                    }
                }
                Titles::Tuples { field } => {
                    for title in tuple_fields(fn_body(&src, &function), field) {
                        add(title, line, &mut out);
                    }
                }
                Titles::Listed(titles) => {
                    for title in titles {
                        add((*title).to_owned(), line, &mut out);
                    }
                }
                Titles::Shortcuts => {
                    for entry in super::index::shortcut_entries() {
                        out.rows
                            .entry(key(SettingsSection::Shortcuts))
                            .or_default()
                            .insert(
                                entry.title.to_owned(),
                                format!("crates/ui/src/{file}:{line}"),
                            );
                    }
                }
                Titles::Data => {}
            }
        }
        for name in ["section", "section_label"] {
            for (_, open) in calls(&src, name) {
                let (args, _) = split_group(&src, open);
                for arg in args.iter().take(2) {
                    if arg.starts_with('"') {
                        out.sections
                            .entry(key(page))
                            .or_default()
                            .extend(literals(arg).into_iter().take(1));
                    }
                }
            }
        }
    }
    out
}

#[test]
fn every_settings_row_is_indexed() {
    let scan = scan();
    let mut problems = scan.problems.clone();
    for (page_key, rows) in &scan.rows {
        let page = SettingsSection::ALL
            .into_iter()
            .chain([SettingsSection::Agents])
            .find(|page| key(*page) == *page_key)
            .unwrap();
        for (title, at) in rows {
            let file = at
                .trim_start_matches("crates/ui/src/")
                .rsplit_once(':')
                .unwrap()
                .0;
            let indexed = entries()
                .iter()
                .any(|e| e.page == page && e.title == title && e.anchor == Anchor::Row);
            let ignored = NOT_SETTINGS
                .iter()
                .any(|(f, t, _)| *f == file && t == title);
            if !indexed && !ignored {
                problems.push(format!(
                    "Settings → {label} draws a row titled {title:?} ({at}) that Settings search \
                     doesn’t index. Add it to ENTRIES in {INDEX}, with that page’s rows:\n    \
                     row(Page::{page:?}, {title:?}, \"<what it does, one sentence>\", &[\"<other words people would search for>\"]),\n\
                     If it isn’t a setting (a step of a flow, an empty state), add \
                     (\"{file}\", {title:?}, \"<why>\") to NOT_SETTINGS there instead.",
                    label = page.label(),
                ));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "\n\n{}\n\n{} problem(s)\n",
        problems.join("\n\n"),
        problems.len()
    );
}

#[test]
fn every_entry_jumps_to_something_its_page_draws() {
    let scan = scan();
    let mut problems = Vec::new();
    for entry in entries() {
        let found = match entry.anchor {
            Anchor::Row => scan
                .rows
                .get(&key(entry.page))
                .is_some_and(|rows| rows.contains_key(entry.title)),
            Anchor::Section => scan
                .sections
                .get(&key(entry.page))
                .is_some_and(|sections| sections.contains(entry.title)),
        };
        if !found {
            problems.push(format!(
                "{INDEX}: {:?} {:?} isn’t drawn on Settings → {} (as a {}). Fix the title or the \
                 page, or remove the entry if the row is gone.",
                entry.anchor,
                entry.title,
                entry.page.label(),
                match entry.anchor {
                    Anchor::Row => "`widgets::row_title`",
                    Anchor::Section => "`widgets::section` label",
                }
            ));
        }
    }
    let mut seen = BTreeSet::new();
    for entry in entries() {
        if !seen.insert((key(entry.page), entry.title)) {
            problems.push(format!(
                "{INDEX}: {:?} is indexed twice on {}",
                entry.title,
                entry.page.label()
            ));
        }
    }
    assert!(problems.is_empty(), "\n\n{}\n", problems.join("\n\n"));
}

#[test]
fn the_registries_name_only_what_exists() {
    let scan = scan();
    let mut problems = Vec::new();
    for (file, _) in SOURCES {
        if !src_dir().join(file).exists() {
            problems.push(format!("{INDEX}: SOURCES names {file}, which is gone"));
        }
    }
    for (file, function, arg, _) in DYNAMIC_ROWS {
        if !scan.used_dynamic.contains(&(
            (*file).to_owned(),
            (*function).to_owned(),
            (*arg).to_owned(),
        )) {
            problems.push(format!(
                "{INDEX}: DYNAMIC_ROWS names `row_title(_, {arg})` in fn {function} of {file}, \
                 which no longer exists"
            ));
        }
    }
    for (file, title, _) in NOT_SETTINGS {
        let page = SOURCES.iter().find_map(|(f, source)| match source {
            Source::Page(page) if f == file => Some(*page),
            _ => None,
        });
        let drawn = page
            .and_then(|page| scan.rows.get(&key(page)))
            .is_some_and(|rows| rows.contains_key(*title));
        if !drawn {
            problems.push(format!(
                "{INDEX}: NOT_SETTINGS names {title:?} in {file}, which no longer draws it"
            ));
        }
    }
    assert!(problems.is_empty(), "\n\n{}\n", problems.join("\n\n"));
}

#[test]
fn the_parser_reads_literals_helpers_and_tuples() {
    assert_eq!(
        literals(
            r#"x("a \"b\"", "This computer\u{2019}s key", "one \
                    two")"#
        ),
        vec!["a \"b\"", "This computer’s key", "one two"]
    );
    let src = "fn f() { row(&theme, \"T\", g(1, 2), \"D\"); card_row(x, \"no\"); }";
    let found: Vec<_> = calls(src, "row")
        .into_iter()
        .map(|(_, open)| split_group(src, open).0)
        .collect();
    assert_eq!(found, vec![vec!["&theme", "\"T\"", "g(1, 2)", "\"D\""]]);
    let body = "{ let rows = [(true, \"A\", \"x\"), (false, \"B\", \"y\")]; }";
    assert_eq!(tuple_fields(body, 1), vec!["A", "B"]);
    assert_eq!(enclosing_fn("fn outer() { let x = 1; ", 20), "outer");
}
