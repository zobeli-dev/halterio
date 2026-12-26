//! Word-timed transcripts of long recordings (Annotate's narration).
use std::ops::Range;

/// One recognized word and when it was said, in seconds from the start of
/// the recording.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Word {
    pub text: String,
    pub start: f32,
    pub end: f32,
}

/// Longest piece handed to the model at once. Parakeet's encoder attends over
/// the whole input, so memory grows with length; dictation's one-minute cap
/// is known to work.
const PIECE_SECONDS: usize = 50;
/// A cut is looked for this far into a piece, at its quietest moment.
const SEARCH_FROM_SECONDS: usize = 35;
/// Loudness is measured over windows this long when looking for a cut.
const WINDOW_MS: usize = 200;

/// Ranges of `samples` (at `rate`) covering all of it, each at most
/// [`PIECE_SECONDS`] long, cut at the quietest window in the last part of
/// each piece so a word is rarely split.
pub(crate) fn pieces(samples: &[f32], rate: usize) -> Vec<Range<usize>> {
    let longest = PIECE_SECONDS * rate;
    let window = (WINDOW_MS * rate / 1000).max(1);
    let mut out = Vec::new();
    let mut start = 0;
    while samples.len() - start > longest {
        let from = start + SEARCH_FROM_SECONDS * rate;
        let to = start + longest - window;
        let cut = (from..=to)
            .step_by(window / 2)
            .min_by(|&a, &b| {
                energy(&samples[a..a + window]).total_cmp(&energy(&samples[b..b + window]))
            })
            .map_or(start + longest, |at| at + window / 2);
        out.push(start..cut);
        start = cut;
    }
    if start < samples.len() || out.is_empty() {
        out.push(start..samples.len());
    }
    out
}

fn energy(window: &[f32]) -> f32 {
    window.iter().map(|s| s * s).sum::<f32>()
}

/// Add the model's words (seconds from the piece's start) to `out`, moved by
/// `offset`. Punctuation the model emits as its own word joins the word
/// before it.
pub(crate) fn append(
    out: &mut Vec<Word>,
    tokens: impl IntoIterator<Item = (String, f32, f32)>,
    offset: f32,
) {
    for (text, start, end) in tokens {
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let punctuation = text.chars().all(|c| c.is_ascii_punctuation());
        if punctuation {
            if let Some(last) = out.last_mut() {
                last.text.push_str(text);
                last.end = last.end.max(end + offset);
                continue;
            }
        }
        out.push(Word {
            text: text.to_owned(),
            start: start + offset,
            end: end + offset,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_recordings_are_one_piece() {
        assert_eq!(pieces(&vec![0.1; 16_000 * 10], 16_000), vec![0..160_000]);
        assert_eq!(pieces(&[], 16_000), vec![0..0]);
    }

    #[test]
    fn long_recordings_are_cut_at_the_quietest_moment() {
        let rate = 1_000;
        let mut samples = vec![0.5_f32; rate * 120];
        // Silence at 42 s.
        for s in &mut samples[42 * rate..42 * rate + 300] {
            *s = 0.0;
        }
        let pieces = pieces(&samples, rate);
        assert!(pieces.len() >= 3, "{pieces:?}");
        assert_eq!(pieces[0].start, 0);
        assert!(
            (42 * rate..42 * rate + 300).contains(&pieces[0].end),
            "{pieces:?}"
        );
        for pair in pieces.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
        }
        assert_eq!(pieces.last().unwrap().end, samples.len());
        assert!(pieces.iter().all(|p| p.len() <= PIECE_SECONDS * rate));
    }

    #[test]
    fn punctuation_joins_the_word_before_and_times_are_offset() {
        let mut out = Vec::new();
        append(
            &mut out,
            [
                ("Click".to_owned(), 0.1, 0.4),
                ("here".to_owned(), 0.5, 0.8),
                (".".to_owned(), 0.8, 0.9),
            ],
            10.0,
        );
        assert_eq!(out.len(), 2);
        assert_eq!(out[1].text, "here.");
        assert!((out[0].start - 10.1).abs() < 1e-4);
        assert!((out[1].end - 10.9).abs() < 1e-4);
    }
}
