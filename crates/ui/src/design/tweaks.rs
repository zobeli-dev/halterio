//! `@tweak` variables (docs/design/design-canvas.md §1): CSS custom
//! properties a design declares in a top-level `:root` rule of one of its
//! own `<style>` blocks, each with a trailing comment saying how to tweak it:
//!
//! ```css
//! :root {
//!   --radius: 12px;     /* @tweak 0 32 1 */
//!   --scale: 1.25;      /* @tweak 1 2 */
//!   --accent: #6d5efc;  /* @tweak color */
//! }
//! ```
//!
//! `@tweak <min> <max> [step]` is a number whose unit (`px`, `rem`, `em`,
//! `%`, none, …) comes from the current value; without a step it moves by 1,
//! or by a hundredth of the range when the bounds or the value have
//! decimals. `@tweak color` (or `colour`) is a colour. Malformed comments,
//! numbers whose value isn't a number, `:root` rules inside at-rules and
//! linked stylesheets are ignored. Writing a value back changes only that
//! declaration's value text.

use std::ops::Range;

#[derive(Debug, Clone, PartialEq)]
pub enum TweakKind {
    Number {
        min: f64,
        max: f64,
        step: f64,
        unit: String,
    },
    Color,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tweak {
    /// `--radius`.
    pub name: String,
    /// The value as written, e.g. `12px`.
    pub value: String,
    pub kind: TweakKind,
    /// Where `value` sits in the HTML source.
    pub range: Range<usize>,
}

impl Tweak {
    /// The number in a numeric tweak's current value.
    pub fn number(&self) -> Option<f64> {
        match &self.kind {
            TweakKind::Number { .. } => split_number(&self.value).map(|(n, _)| n),
            TweakKind::Color => None,
        }
    }

    /// `value` (a slider position) snapped to the step, clamped, with the
    /// unit: what goes into the page and the file.
    pub fn format(&self, value: f64) -> Option<String> {
        let TweakKind::Number {
            min,
            max,
            step,
            unit,
        } = &self.kind
        else {
            return None;
        };
        Some(format_number(
            snap(value, *min, *max, *step),
            *step,
            *min,
            unit,
        ))
    }

    /// Where `value` sits on the slider, 0–1.
    pub fn fraction(&self, value: f64) -> f64 {
        match &self.kind {
            TweakKind::Number { min, max, .. } if max > min => {
                ((value - min) / (max - min)).clamp(0.0, 1.0)
            }
            _ => 0.0,
        }
    }
}

/// Every `@tweak` variable in the HTML `source`, first declaration of each
/// name only, in source order.
pub fn parse_tweaks(source: &str) -> Vec<Tweak> {
    let mut tweaks: Vec<Tweak> = Vec::new();
    for block in style_blocks(source) {
        for tweak in tweaks_in_css(&source[block.clone()], block.start) {
            if !tweaks.iter().any(|t| t.name == tweak.name) {
                tweaks.push(tweak);
            }
        }
    }
    tweaks
}

/// `source` with `name`'s value replaced by `value` (only that declaration's
/// value text). `None` when the design no longer declares it as a tweak or
/// the value could break out of the declaration.
pub fn write_tweak(source: &str, name: &str, value: &str) -> Option<String> {
    if !valid_value(value) {
        return None;
    }
    let tweak = parse_tweaks(source).into_iter().find(|t| t.name == name)?;
    let mut out = String::with_capacity(source.len() + value.len());
    out.push_str(&source[..tweak.range.start]);
    out.push_str(value);
    out.push_str(&source[tweak.range.end..]);
    Some(out)
}

/// A value that stays one declaration value: no `;`, braces, comments,
/// line breaks or `<`.
pub fn valid_value(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 200
        && !value.contains(['\n', '\r', ';', '{', '}', '<', '>'])
        && !value.contains("/*")
        && !value.contains("*/")
}

/// A number and its unit: `12px` → (12, "px"), `1.5` → (1.5, "").
pub fn split_number(value: &str) -> Option<(f64, &str)> {
    let value = value.trim();
    let split = value
        .char_indices()
        .find(|(i, c)| !(c.is_ascii_digit() || *c == '.' || (*i == 0 && matches!(c, '-' | '+'))))
        .map(|(i, _)| i)
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(split);
    let number: f64 = number.parse().ok()?;
    let unit_ok = unit.is_empty()
        || unit == "%"
        || (unit.len() <= 6 && unit.chars().all(|c| c.is_ascii_alphabetic()));
    (number.is_finite() && unit_ok).then_some((number, unit))
}

pub fn snap(value: f64, min: f64, max: f64, step: f64) -> f64 {
    let value = if value.is_finite() { value } else { min };
    let snapped = if step > 0.0 {
        min + ((value - min) / step).round() * step
    } else {
        value
    };
    snapped.clamp(min, max)
}

/// Decimals enough for `step` and `min` (at most 4), trailing zeros dropped.
pub fn format_number(value: f64, step: f64, min: f64, unit: &str) -> String {
    let decimals = decimals_of(step).max(decimals_of(min)).min(4);
    let mut text = format!("{value:.decimals$}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if text == "-0" {
        text = "0".into();
    }
    format!("{text}{unit}")
}

fn decimals_of(value: f64) -> usize {
    let text = format!("{:.6}", value.abs());
    let fraction = text.split('.').nth(1).unwrap_or("").trim_end_matches('0');
    fraction.len()
}

/// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa` as RGBA bytes.
pub fn parse_hex(value: &str) -> Option<[u8; 4]> {
    let hex = value.trim().strip_prefix('#')?;
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let digit = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok();
    let pair = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    match hex.len() {
        3 | 4 => Some([
            digit(0)? * 17,
            digit(1)? * 17,
            digit(2)? * 17,
            if hex.len() == 4 { digit(3)? * 17 } else { 255 },
        ]),
        6 | 8 => Some([
            pair(0)?,
            pair(2)?,
            pair(4)?,
            if hex.len() == 8 { pair(6)? } else { 255 },
        ]),
        _ => None,
    }
}

/// The CSS of each `<style>` block (byte ranges of their contents), skipping
/// comments and scripts.
fn style_blocks(source: &str) -> Vec<Range<usize>> {
    let lower = source.to_ascii_lowercase();
    let mut blocks = Vec::new();
    let mut i = 0;
    while let Some(at) = lower[i..].find('<').map(|at| i + at) {
        let rest = &lower[at..];
        if rest.starts_with("<!--") {
            i = rest.find("-->").map_or(source.len(), |end| at + end + 3);
        } else if rest.starts_with("<script") || rest.starts_with("<style") {
            let script = rest.starts_with("<script");
            let after_name = at + if script { 7 } else { 6 };
            let boundary = lower[after_name..]
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || c == '>' || c == '/');
            if !boundary {
                i = after_name;
                continue;
            }
            let Some(open_end) = lower[at..].find('>').map(|end| at + end + 1) else {
                break;
            };
            let close = lower[open_end..]
                .find(if script { "</script" } else { "</style" })
                .map_or(source.len(), |end| open_end + end);
            if !script {
                blocks.push(open_end..close);
            }
            i = close.max(open_end);
        } else {
            i = at + 1;
        }
    }
    blocks
}

/// The tweaks in one stylesheet whose text starts at `offset` in the HTML.
fn tweaks_in_css(css: &str, offset: usize) -> Vec<Tweak> {
    let bytes = css.as_bytes();
    let mut tweaks = Vec::new();
    let mut depth = 0usize;
    let mut prelude_start = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = css[i + 2..]
                    .find("*/")
                    .map_or(css.len(), |end| i + 2 + end + 2);
                continue;
            }
            b'"' | b'\'' => {
                i = skip_string(css, i);
                continue;
            }
            b'{' => {
                if depth == 0 {
                    let prelude = strip_comments(&css[prelude_start..i]);
                    if is_root_selector(&prelude) {
                        let body_end = block_end(css, i + 1);
                        tweaks.extend(tweaks_in_body(css, i + 1, body_end, offset));
                        i = (body_end + 1).min(css.len());
                        prelude_start = i;
                        continue;
                    }
                }
                depth += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    prelude_start = i + 1;
                }
            }
            b';' if depth == 0 => prelude_start = i + 1,
            _ => {}
        }
        i += 1;
    }
    tweaks
}

fn is_root_selector(prelude: &str) -> bool {
    let prelude = prelude.trim();
    !prelude.starts_with('@') && prelude.split(',').any(|part| part.trim() == ":root")
}

fn strip_comments(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("/*") {
        out.push_str(&rest[..at]);
        rest = rest[at + 2..]
            .find("*/")
            .map_or("", |end| &rest[at + 2 + end + 2..]);
    }
    out.push_str(rest);
    out
}

fn skip_string(css: &str, start: usize) -> usize {
    let bytes = css.as_bytes();
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b if b == quote || b == b'\n' => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// The index of the `}` closing the block whose body starts at `start`.
fn block_end(css: &str, start: usize) -> usize {
    let bytes = css.as_bytes();
    let mut depth = 0usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = css[i + 2..]
                    .find("*/")
                    .map_or(css.len(), |end| i + 2 + end + 2);
                continue;
            }
            b'"' | b'\'' => {
                i = skip_string(css, i);
                continue;
            }
            b'{' => depth += 1,
            b'}' if depth == 0 => return i,
            b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    css.len()
}

/// One declaration being read: its name, the value's range, and the
/// `@tweak` comment attached to it.
struct Declaration {
    start: usize,
    colon: Option<usize>,
    value_end: Option<usize>,
    tweak: Option<String>,
}

fn tweaks_in_body(css: &str, start: usize, end: usize, offset: usize) -> Vec<Tweak> {
    let bytes = css.as_bytes();
    let mut out = Vec::new();
    let mut current: Option<Declaration> = None;
    let mut finished: Option<Declaration> = None;
    let mut i = start;
    while i < end {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let close = css[i + 2..end].find("*/").map(|e| i + 2 + e);
            let text = &css[i + 2..close.unwrap_or(end)];
            if let Some(declaration) = current.as_mut() {
                // Inside a declaration: the value stops here.
                if declaration.colon.is_some() && declaration.value_end.is_none() {
                    declaration.value_end = Some(i);
                }
                if text.trim_start().starts_with("@tweak") {
                    declaration.tweak = Some(text.to_string());
                }
            } else if let Some(declaration) = finished.as_mut()
                && text.trim_start().starts_with("@tweak")
                && !css[declaration_end(css, declaration, start)..i].contains('\n')
            {
                declaration.tweak = Some(text.to_string());
            }
            i = close.map_or(end, |c| c + 2);
            continue;
        }
        match b {
            b'"' | b'\'' => {
                i = skip_string(css, i).min(end);
                continue;
            }
            b';' => {
                if let Some(mut declaration) = current.take() {
                    if declaration.value_end.is_none() {
                        declaration.value_end = Some(i);
                    }
                    if let Some(previous) = finished.replace(declaration) {
                        out.extend(to_tweak(css, previous, offset));
                    }
                }
            }
            b':' => {
                if let Some(declaration) = current.as_mut()
                    && declaration.colon.is_none()
                {
                    declaration.colon = Some(i);
                }
            }
            b if b.is_ascii_whitespace() => {}
            _ => {
                if current.is_none() {
                    current = Some(Declaration {
                        start: i,
                        colon: None,
                        value_end: None,
                        tweak: None,
                    });
                }
            }
        }
        i += 1;
    }
    if let Some(previous) = finished.take() {
        out.extend(to_tweak(css, previous, offset));
    }
    if let Some(mut declaration) = current.take() {
        if declaration.value_end.is_none() {
            declaration.value_end = Some(end);
        }
        out.extend(to_tweak(css, declaration, offset));
    }
    out
}

/// One past the `;` that ended `declaration` (where a trailing comment may
/// follow on the same line).
fn declaration_end(css: &str, declaration: &Declaration, body_start: usize) -> usize {
    let from = declaration.value_end.unwrap_or(body_start);
    css[from..].find(';').map_or(from, |at| from + at + 1)
}

fn to_tweak(css: &str, declaration: Declaration, offset: usize) -> Option<Tweak> {
    let colon = declaration.colon?;
    let name = css[declaration.start..colon].trim();
    if !name.starts_with("--")
        || name.len() > 102
        || !name[2..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || name.len() == 2
    {
        return None;
    }
    let raw = &css[colon + 1..declaration.value_end?];
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    let value_start = colon + 1 + (raw.len() - raw.trim_start().len());
    let kind = parse_directive(declaration.tweak.as_deref()?, value)?;
    Some(Tweak {
        name: name.to_string(),
        value: value.to_string(),
        kind,
        range: offset + value_start..offset + value_start + value.len(),
    })
}

/// `@tweak <min> <max> [step]` or `@tweak color`, for a declaration whose
/// value is `value`.
fn parse_directive(comment: &str, value: &str) -> Option<TweakKind> {
    let mut words = comment.split_whitespace();
    if words.next()? != "@tweak" {
        return None;
    }
    let args: Vec<&str> = words.collect();
    match args.as_slice() {
        [kind] if kind.eq_ignore_ascii_case("color") || kind.eq_ignore_ascii_case("colour") => {
            Some(TweakKind::Color)
        }
        [min, max] | [min, max, _] => {
            let number = |text: &str| text.parse::<f64>().ok().filter(|n| n.is_finite());
            let (min, max) = (number(min)?, number(max)?);
            if min >= max {
                return None;
            }
            let (current, unit) = split_number(value)?;
            let step = match args.get(2) {
                Some(step) => number(step).filter(|s| *s > 0.0)?,
                None => {
                    let integral = |n: f64| n.fract() == 0.0;
                    if integral(min) && integral(max) && integral(current) {
                        1.0
                    } else {
                        (max - min) / 100.0
                    }
                }
            };
            Some(TweakKind::Number {
                min,
                max,
                step,
                unit: unit.to_string(),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<!doctype html>
<html><head>
<!-- <style>:root { --ghost: 1px; /* @tweak 0 4 */ }</style> -->
<link rel="stylesheet" href="shared.css">
<style>
  /* palette */
  :root {
    --accent: #29483b;     /* @tweak color */
    --radius: 14px;        /* @tweak 0 32 1 */
    --gap: 24px;           /* @tweak 8 64 4 */
    --scale: 1.25;         /* @tweak 1 2 */
    --size: 1.5rem;        /* @tweak 0.5 3 0.25 */
    --width: 60%;          /* @tweak 10 100 */
    --nudge: -2px;         /* @tweak -10 10 */
    --paper: #f5f2eb;
    --bad-range: 4px;      /* @tweak 10 0 */
    --bad-step: 4px;       /* @tweak 0 10 0 */
    --not-number: auto;    /* @tweak 0 10 */
    --typo: 4px;           /* @twea 0 10 */
    --extra: 4px;          /* @tweak 0 10 1 2 */
    --next-line: 4px;
    /* @tweak 0 10 */
    --radius: 99px;        /* @tweak 0 200 */
    --last: 3em /* @tweak 0 9 */
  }
  @media (max-width: 600px) { :root { --gap: 12px; /* @tweak 0 32 */ } }
  .card { --local: 2px; /* @tweak 0 4 */ }
  html, :root { --listed: 5px; /* @tweak 0 10 */ }
</style>
<script>const css = "<style>:root { --js: 1px; /* @tweak 0 4 */ }</style>";</script>
</head></html>"#;

    fn names(tweaks: &[Tweak]) -> Vec<&str> {
        tweaks.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn root_declarations_with_tweak_comments_are_found() {
        let tweaks = parse_tweaks(PAGE);
        assert_eq!(
            names(&tweaks),
            vec![
                "--accent", "--radius", "--gap", "--scale", "--size", "--width", "--nudge",
                "--last", "--listed"
            ]
        );
        for tweak in &tweaks {
            assert_eq!(&PAGE[tweak.range.clone()], tweak.value, "{}", tweak.name);
        }
        assert_eq!(tweaks[0].kind, TweakKind::Color);
        assert_eq!(tweaks[0].value, "#29483b");
    }

    #[test]
    fn units_steps_and_decimals() {
        let tweaks = parse_tweaks(PAGE);
        let kind = |name: &str| tweaks.iter().find(|t| t.name == name).unwrap().kind.clone();
        let number = |min: f64, max: f64, step: f64, unit: &str| TweakKind::Number {
            min,
            max,
            step,
            unit: unit.into(),
        };
        assert_eq!(kind("--radius"), number(0.0, 32.0, 1.0, "px"));
        assert_eq!(kind("--gap"), number(8.0, 64.0, 4.0, "px"));
        // Decimals without a step: a hundredth of the range.
        assert_eq!(kind("--scale"), number(1.0, 2.0, 0.01, ""));
        assert_eq!(kind("--size"), number(0.5, 3.0, 0.25, "rem"));
        assert_eq!(kind("--width"), number(10.0, 100.0, 1.0, "%"));
        assert_eq!(kind("--nudge"), number(-10.0, 10.0, 1.0, "px"));
        assert_eq!(kind("--last"), number(0.0, 9.0, 1.0, "em"));
    }

    #[test]
    fn values_snap_clamp_and_keep_their_unit() {
        let tweaks = parse_tweaks(PAGE);
        let find = |name: &str| tweaks.iter().find(|t| t.name == name).unwrap();
        assert_eq!(find("--gap").format(27.0).as_deref(), Some("28px"));
        assert_eq!(find("--gap").format(500.0).as_deref(), Some("64px"));
        assert_eq!(find("--size").format(1.6).as_deref(), Some("1.5rem"));
        assert_eq!(find("--size").format(1.13).as_deref(), Some("1.25rem"));
        assert_eq!(find("--scale").format(1.333).as_deref(), Some("1.33"));
        assert_eq!(find("--nudge").format(-0.2).as_deref(), Some("0px"));
        assert_eq!(find("--accent").format(1.0), None);
        assert_eq!(find("--size").number(), Some(1.5));
        assert!((find("--gap").fraction(36.0) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn writing_back_changes_only_that_value() {
        let written = write_tweak(PAGE, "--gap", "40px").unwrap();
        assert_eq!(
            written,
            PAGE.replacen(
                "--gap: 24px;           /* @tweak 8 64 4 */",
                "--gap: 40px;           /* @tweak 8 64 4 */",
                1
            )
        );
        // The media query's --gap stays.
        assert!(written.contains("--gap: 12px;"));
        let written = write_tweak(PAGE, "--accent", "#ff8800").unwrap();
        assert!(written.contains("--accent: #ff8800;     /* @tweak color */"));
        let written = write_tweak(PAGE, "--last", "4em").unwrap();
        assert!(written.contains("--last: 4em /* @tweak 0 9 */"));
        // Not a tweak, or a value that would break out of the declaration.
        assert_eq!(write_tweak(PAGE, "--paper", "#fff"), None);
        assert_eq!(write_tweak(PAGE, "--gap", "1px; color: red"), None);
        assert_eq!(write_tweak(PAGE, "--gap", "1px } body {"), None);
    }

    #[test]
    fn colors_parse_as_hex() {
        assert_eq!(parse_hex("#29483b"), Some([0x29, 0x48, 0x3b, 255]));
        assert_eq!(parse_hex("#fff"), Some([255, 255, 255, 255]));
        assert_eq!(parse_hex("#0000ff80"), Some([0, 0, 255, 128]));
        assert_eq!(parse_hex("rgb(1,2,3)"), None);
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#ggg"), None);
    }

    #[test]
    fn numbers_split_from_units() {
        assert_eq!(split_number("12px"), Some((12.0, "px")));
        assert_eq!(split_number("-0.5rem"), Some((-0.5, "rem")));
        assert_eq!(split_number(".5"), Some((0.5, "")));
        assert_eq!(split_number("50%"), Some((50.0, "%")));
        assert_eq!(split_number("auto"), None);
        assert_eq!(split_number("calc(1px + 2px)"), None);
        assert_eq!(split_number("1px 2px"), None);
    }
}
