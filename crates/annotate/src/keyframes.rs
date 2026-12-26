//! Choosing the keyframes an agent sees, and the words each one owns.
//!
//! After Scrawl's rules (docs/keyframes-and-text.md there), simplified:
//! keyframes are cut only on real events — marks, clicks and settled screen
//! changes — never on speech alone. Marks are never dropped; marks drawn on
//! one screen share a keyframe. A budget keeps the image count (and so the
//! agent's reading cost) down: 6 up to 40 s, one more per 20 s, at most 12.
use std::ops::Range;

use serde::Serialize;

use crate::{Click, Sample, Stroke, Word};

/// Marks further apart than this start a new keyframe even on one screen.
const GROUP_SPAN_MS: u64 = 20_000;
const GROUP_MAX_STROKES: usize = 12;
/// Two samples count as the same screen below this difference.
const SAME_SCREEN: f32 = 0.05;
/// A change this large from the last scene counts as a new scene…
const SCENE_CHANGE: f32 = 0.10;
/// …once it has settled: the next sample is this far off or nearly the same.
const SETTLED_MS: u64 = 900;
const SETTLED_DIFFERENCE: f32 = 0.02;
/// Marks alone may raise the budget to this.
const MAX_WITH_MARKS: usize = 16;
/// A keyframe's text starts at the clause in progress if it began this soon
/// before the keyframe's moment.
const CLAUSE_LOOKBACK_MS: u64 = 3_000;
const CLAUSE_PAUSE_MS: u64 = 1_200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    Start,
    Mark,
    Click,
    Change,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Keyframe {
    /// 1-based, in time order.
    pub number: usize,
    /// The moment it stands for.
    pub at_ms: u64,
    /// Index into the recording's samples.
    pub sample: usize,
    pub reason: Reason,
    /// Indexes into the recording's strokes drawn on this keyframe.
    pub strokes: Vec<usize>,
    /// Indexes into the recording's clicks shown on this keyframe.
    pub clicks: Vec<usize>,
    /// Indexes into the words said over this keyframe.
    pub words: Range<usize>,
    /// Where its stretch of the recording starts (its text's start).
    pub from_ms: u64,
}

/// How many keyframes a recording this long gets (before marks).
pub fn budget(duration_ms: u64) -> usize {
    let seconds = duration_ms.div_ceil(1000);
    if seconds <= 40 {
        6
    } else {
        (6 + (seconds - 40).div_ceil(20) as usize).min(12)
    }
}

/// The sample showing the screen at `ms`: the last one taken at or before it.
pub fn sample_at(samples: &[Sample], ms: u64) -> usize {
    samples.iter().rposition(|s| s.at_ms <= ms).unwrap_or(0)
}

fn same_screen(samples: &[Sample], a: usize, b: usize) -> bool {
    a == b || samples[a].grid.difference(&samples[b].grid) < SAME_SCREEN
}

#[derive(Debug, Clone)]
struct Candidate {
    at_ms: u64,
    sample: usize,
    reason: Reason,
    strokes: Vec<usize>,
    clicks: Vec<usize>,
}

pub fn select(
    samples: &[Sample],
    strokes: &[Stroke],
    clicks: &[Click],
    words: &[Word],
    duration_ms: u64,
) -> Vec<Keyframe> {
    if samples.is_empty() {
        return Vec::new();
    }
    let marks = mark_groups(samples, strokes, clicks);
    let remaining = budget(duration_ms).saturating_sub(marks.len());

    let mut others: Vec<Candidate> = clicks
        .iter()
        .enumerate()
        .map(|(i, click)| Candidate {
            at_ms: click.at_ms,
            sample: sample_at(samples, click.at_ms),
            reason: Reason::Click,
            strokes: vec![],
            clicks: vec![i],
        })
        .collect();
    others.extend(scene_changes(samples));
    others.sort_by_key(|c| c.at_ms);

    let mut chosen = marks;
    // The opening screen, unless a mark or click already shows it.
    let first_event = chosen
        .iter()
        .chain(&others)
        .map(|c| c.at_ms)
        .min()
        .unwrap_or(u64::MAX);
    let opening_shown = chosen
        .iter()
        .chain(&others)
        .any(|c| same_screen(samples, c.sample, 0) && c.at_ms < 5_000);
    let mut remaining = remaining;
    if remaining > 0 && (first_event > 2_000 || !opening_shown) {
        chosen.push(Candidate {
            at_ms: 0,
            sample: 0,
            reason: Reason::Start,
            strokes: vec![],
            clicks: vec![],
        });
        remaining -= 1;
    }
    chosen.extend(spread(others, remaining, &chosen));
    chosen.sort_by_key(|c| c.at_ms);
    let chosen = merge_same_screens(samples, chosen);
    with_words(chosen, words, duration_ms)
}

/// Strokes grouped by screen: a group closes at a click, past 20 s, past 12
/// strokes, or when the screen under the next stroke changed.
fn mark_groups(samples: &[Sample], strokes: &[Stroke], clicks: &[Click]) -> Vec<Candidate> {
    let mut order: Vec<usize> = (0..strokes.len()).collect();
    order.sort_by_key(|&i| strokes[i].start_ms);
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for i in order {
        let stroke = &strokes[i];
        let joins = groups.last().is_some_and(|group| {
            let first = &strokes[group[0]];
            let last = &strokes[*group.last().unwrap()];
            let clicked_between = clicks
                .iter()
                .any(|c| c.at_ms > last.end_ms && c.at_ms < stroke.start_ms);
            !clicked_between
                && stroke.start_ms.saturating_sub(first.start_ms) <= GROUP_SPAN_MS
                && group.len() < GROUP_MAX_STROKES
                && same_screen(
                    samples,
                    sample_at(samples, last.end_ms),
                    sample_at(samples, stroke.start_ms),
                )
        });
        if joins {
            groups.last_mut().unwrap().push(i);
        } else {
            groups.push(vec![i]);
        }
    }
    // Too many groups: merge the pair closest in time.
    while groups.len() > MAX_WITH_MARKS {
        let at = (0..groups.len() - 1)
            .min_by_key(|&g| {
                strokes[groups[g + 1][0]].start_ms
                    - strokes[*groups[g].last().unwrap()]
                        .end_ms
                        .min(strokes[groups[g + 1][0]].start_ms)
            })
            .unwrap();
        let next = groups.remove(at + 1);
        groups[at].extend(next);
    }
    groups
        .into_iter()
        .map(|group| {
            let first = &strokes[group[0]];
            let last_end = group
                .iter()
                .map(|&i| strokes[i].end_ms)
                .max()
                .unwrap_or(first.end_ms);
            Candidate {
                at_ms: first.start_ms,
                // The sample taken right after the last stroke shows the
                // screen under the ink (the overlay is left out of samples).
                sample: sample_at(samples, last_end + 250),
                reason: Reason::Mark,
                strokes: group,
                clicks: vec![],
            }
        })
        .collect()
}

/// Samples where the screen changed a lot since the last scene and then
/// held still.
fn scene_changes(samples: &[Sample]) -> Vec<Candidate> {
    let mut out = Vec::new();
    let mut scene = 0;
    for i in 1..samples.len() {
        if samples[scene].grid.difference(&samples[i].grid) < SCENE_CHANGE {
            continue;
        }
        let settled = match samples.get(i + 1) {
            None => true,
            Some(next) => {
                next.at_ms.saturating_sub(samples[i].at_ms) >= SETTLED_MS
                    || samples[i].grid.difference(&next.grid) < SETTLED_DIFFERENCE
            }
        };
        if settled {
            out.push(Candidate {
                at_ms: samples[i].at_ms,
                sample: i,
                reason: Reason::Change,
                strokes: vec![],
                clicks: vec![],
            });
            scene = i;
        }
    }
    out
}

/// Up to `count` of `candidates`, spread over time away from `taken`; clicks
/// count as further away than screen changes, so they win ties.
fn spread(mut candidates: Vec<Candidate>, count: usize, taken: &[Candidate]) -> Vec<Candidate> {
    if candidates.len() <= count {
        return candidates;
    }
    let mut times: Vec<u64> = taken.iter().map(|c| c.at_ms).collect();
    let mut out = Vec::new();
    while out.len() < count && !candidates.is_empty() {
        let score = |c: &Candidate| {
            let gap = times
                .iter()
                .map(|t| t.abs_diff(c.at_ms))
                .min()
                .unwrap_or(u64::MAX / 4);
            if c.reason == Reason::Click {
                gap.saturating_mul(3) / 2
            } else {
                gap
            }
        };
        let best = (0..candidates.len())
            .max_by_key(|&i| score(&candidates[i]))
            .unwrap();
        let pick = candidates.remove(best);
        times.push(pick.at_ms);
        out.push(pick);
    }
    out
}

/// Keyframes next to each other showing the same screen become one: marks
/// absorb clicks, and a run of clicks on one screen is one keyframe.
fn merge_same_screens(samples: &[Sample], chosen: Vec<Candidate>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for c in chosen {
        if let Some(last) = out.last_mut() {
            let mergeable = last.reason != Reason::Mark || c.reason != Reason::Mark;
            if mergeable && same_screen(samples, last.sample, c.sample) {
                if c.reason == Reason::Mark {
                    // Keep the mark's sample: it shows the screen under its ink.
                    last.sample = c.sample;
                    last.reason = Reason::Mark;
                }
                last.strokes.extend(c.strokes);
                last.clicks.extend(c.clicks);
                continue;
            }
        }
        out.push(c);
    }
    out
}

fn with_words(chosen: Vec<Candidate>, words: &[Word], duration_ms: u64) -> Vec<Keyframe> {
    let ms = |s: f32| (s.max(0.0) * 1000.0) as u64;
    // Where each keyframe's text starts: its moment, moved back to the start
    // of the clause in progress if that began shortly before.
    let mut starts: Vec<u64> = chosen
        .iter()
        .enumerate()
        .map(|(k, c)| {
            if k == 0 {
                return 0;
            }
            let anchor = c.at_ms;
            let ends_clause = |j: usize| words[j].text.ends_with(['.', ',', '!', '?', ';', ':']);
            // The last word begun by the moment; none, or a finished clause,
            // means no clause is in progress.
            let Some(last) = words.iter().rposition(|w| ms(w.start) <= anchor) else {
                return anchor;
            };
            if ends_clause(last) || anchor.saturating_sub(ms(words[last].end)) >= CLAUSE_PAUSE_MS {
                return anchor;
            }
            (0..=last)
                .rev()
                .take_while(|&j| anchor - ms(words[j].start) <= CLAUSE_LOOKBACK_MS)
                .find(|&j| {
                    j == 0
                        || ends_clause(j - 1)
                        || ms(words[j].start).saturating_sub(ms(words[j - 1].end))
                            >= CLAUSE_PAUSE_MS
                })
                .map_or(anchor, |j| ms(words[j].start))
        })
        .collect();
    // Never before the previous keyframe's start.
    for k in 1..starts.len() {
        starts[k] = starts[k].max(starts[k - 1]);
    }
    let owner = |start_ms: u64| starts.iter().rposition(|&s| s <= start_ms).unwrap_or(0);
    let mut ranges = vec![0..0; chosen.len()];
    for (j, word) in words.iter().enumerate() {
        let k = owner(ms(word.start));
        if ranges[k].is_empty() {
            ranges[k] = j..j + 1;
        } else {
            ranges[k].end = j + 1;
        }
    }
    let _ = duration_ms;
    chosen
        .into_iter()
        .zip(ranges)
        .zip(starts)
        .enumerate()
        .map(|(i, ((c, words), from_ms))| Keyframe {
            number: i + 1,
            at_ms: c.at_ms,
            sample: c.sample,
            reason: c.reason,
            strokes: c.strokes,
            clicks: c.clicks,
            words,
            from_ms,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Grid, Pt};

    fn grid(level: u8) -> Grid {
        Grid(vec![level; Grid::COLUMNS * Grid::ROWS])
    }
    fn sample(at_ms: u64, level: u8) -> Sample {
        Sample {
            at_ms,
            path: format!("{at_ms}.png").into(),
            grid: grid(level),
        }
    }
    fn stroke(start_ms: u64, end_ms: u64) -> Stroke {
        Stroke {
            start_ms,
            end_ms,
            points: vec![Pt::new(0.0, 0.0), Pt::new(50.0, 50.0)],
        }
    }
    fn word(text: &str, start: f32) -> Word {
        Word {
            text: text.into(),
            start,
            end: start + 0.3,
        }
    }

    #[test]
    fn budget_grows_with_length() {
        assert_eq!(budget(10_000), 6);
        assert_eq!(budget(40_000), 6);
        assert_eq!(budget(41_000), 7);
        assert_eq!(budget(80_000), 8);
        assert_eq!(budget(600_000), 12);
    }

    #[test]
    fn a_static_screen_with_speech_is_one_keyframe() {
        let samples = vec![sample(0, 10)];
        let words = vec![word("hello", 0.5), word("there.", 1.0)];
        let k = select(&samples, &[], &[], &words, 10_000);
        assert_eq!(k.len(), 1);
        assert_eq!(k[0].reason, Reason::Start);
        assert_eq!(k[0].words, 0..2);
    }

    #[test]
    fn marks_on_one_screen_share_a_keyframe_and_a_click_splits_them() {
        let samples = vec![sample(0, 10)];
        let strokes = vec![
            stroke(1_000, 1_500),
            stroke(2_000, 2_500),
            stroke(6_000, 6_400),
        ];
        let clicks = vec![Click {
            at_ms: 4_000,
            at: Pt::new(5.0, 5.0),
        }];
        let k = select(&samples, &strokes, &clicks, &[], 10_000);
        // Same screen throughout: the opening, the click and both mark groups
        // collapse into keyframes per mark group.
        let marks: Vec<_> = k.iter().filter(|k| k.reason == Reason::Mark).collect();
        assert_eq!(marks.len(), 2, "{k:#?}");
        assert_eq!(marks[0].strokes, vec![0, 1]);
        assert_eq!(marks[1].strokes, vec![2]);
        assert!(k.iter().any(|k| k.clicks == vec![0]));
    }

    #[test]
    fn settled_screen_changes_become_keyframes_but_flicker_does_not() {
        let samples = vec![
            sample(0, 10),
            sample(3_000, 200), // changes, then holds for 2 s: a scene
            sample(5_000, 200),
            sample(8_000, 90), // changes but keeps changing right away
            sample(8_200, 130),
            sample(8_400, 170),
        ];
        let k = select(&samples, &[], &[], &[], 10_000);
        let changes: Vec<_> = k
            .iter()
            .filter(|k| k.reason == Reason::Change)
            .map(|k| k.at_ms)
            .collect();
        assert!(changes.contains(&3_000), "{k:#?}");
        assert!(!changes.contains(&8_000), "{k:#?}");
    }

    #[test]
    fn marks_are_kept_past_the_budget_and_other_events_are_spread() {
        let mut samples = Vec::new();
        for i in 0..20u64 {
            samples.push(sample(i * 2_000, (i * 12) as u8));
        }
        let strokes: Vec<_> = (0..8u64)
            .map(|i| stroke(i * 4_000 + 100, i * 4_000 + 600))
            .collect();
        let clicks: Vec<_> = (0..20u64)
            .map(|i| Click {
                at_ms: i * 2_000 + 1_000,
                at: Pt::new(1.0, 1.0),
            })
            .collect();
        let k = select(&samples, &strokes, &clicks, &[], 40_000);
        assert_eq!(k.iter().filter(|k| k.reason == Reason::Mark).count(), 8);
        assert!(k.len() <= 8 + 1, "{}", k.len());
        assert!(k.windows(2).all(|w| w[0].at_ms <= w[1].at_ms));
        assert!(k.iter().enumerate().all(|(i, k)| k.number == i + 1));
    }

    #[test]
    fn words_go_to_the_keyframe_they_were_said_over_starting_at_the_clause() {
        let samples = vec![sample(0, 10), sample(5_000, 200)];
        let words = vec![
            word("This", 0.2),
            word("page.", 0.6),
            word("Now", 4.4),
            word("look", 4.8),
            word("here", 5.2),
        ];
        let k = select(&samples, &[], &[], &words, 8_000);
        assert_eq!(k.len(), 2, "{k:#?}");
        assert_eq!(k[0].words, 0..2);
        // "Now look" began before the change at 5 s, after a full stop: the
        // clause moves with it.
        assert_eq!(k[1].words, 2..5);
        assert_eq!(k[1].from_ms, 4_400);
    }
}
