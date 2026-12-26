//! The text agents read: each keyframe's `[#N · M:SS]`, what happened on it,
//! and the words said over it.
use crate::keyframes::{Keyframe, Reason};
use crate::{Click, Word, clock};

/// What happened over one keyframe, e.g. `drew 2 marks · clicked`.
pub fn events(keyframe: &Keyframe, next_from_ms: Option<u64>, clicks: &[Click]) -> Vec<String> {
    let mut out = Vec::new();
    match keyframe.strokes.len() {
        0 => {}
        1 => out.push("drew a mark".to_owned()),
        n => out.push(format!("drew {n} marks")),
    }
    let end = next_from_ms.unwrap_or(u64::MAX);
    let clicked = clicks
        .iter()
        .filter(|c| c.at_ms >= keyframe.from_ms && c.at_ms < end)
        .count()
        .max(keyframe.clicks.len());
    match clicked {
        0 => {}
        1 => out.push("clicked".to_owned()),
        n => out.push(format!("clicked ×{n}")),
    }
    if out.is_empty() && keyframe.reason == Reason::Change {
        out.push("screen changed".to_owned());
    }
    out
}

/// One line per keyframe.
pub fn lines(keyframes: &[Keyframe], clicks: &[Click], words: &[Word]) -> Vec<String> {
    keyframes
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let next = keyframes.get(i + 1).map(|n| n.from_ms);
            let mut head = format!("[#{} · {}", k.number, clock(k.at_ms));
            for event in events(k, next, clicks) {
                head.push_str(" · ");
                head.push_str(&event);
            }
            head.push(']');
            let said = words[k.words.clone()]
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if said.is_empty() {
                head
            } else {
                format!("{head} {said}")
            }
        })
        .collect()
}

/// The message added to a chat with the keyframes attached.
pub fn prompt(lines: &[String], duration_ms: u64, note: Option<&str>) -> String {
    let count = lines.len();
    let images = if count == 1 {
        "The attached image is its keyframe".to_owned()
    } else {
        format!("The {count} attached images are its keyframes, in order")
    };
    let mut out = format!(
        "Here’s a narrated recording of my screen ({}). {images}, numbered on each image; red lines are what I drew and red rings are where I clicked.\n\n",
        clock(duration_ms)
    );
    out.push_str(&lines.join("\n"));
    if let Some(note) = note {
        out.push_str(&format!("\n\n({note})"));
    }
    out
}

/// `summary.md`: the same lines with the bundle's files, for pasting into
/// agents that read local paths.
pub fn markdown(
    title: &str,
    lines: &[String],
    contact_sheet: &std::path::Path,
    frames_dir: &std::path::Path,
    note: Option<&str>,
) -> String {
    let mut out = format!("# {title}\n\n");
    out.push_str(&format!("Contact sheet: {}\n", contact_sheet.display()));
    out.push_str(&format!(
        "Keyframes: {}/frame-NN.png (NN is the number on each image)\n",
        frames_dir.display()
    ));
    out.push_str("Red lines are what I drew; red rings are where I clicked.\n\n");
    out.push_str(&lines.join("\n"));
    out.push('\n');
    if let Some(note) = note {
        out.push_str(&format!("\n({note})\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pt;

    fn keyframe(
        number: usize,
        at_ms: u64,
        reason: Reason,
        strokes: usize,
        words: std::ops::Range<usize>,
    ) -> Keyframe {
        Keyframe {
            number,
            at_ms,
            sample: 0,
            reason,
            strokes: (0..strokes).collect(),
            clicks: vec![],
            words,
            from_ms: at_ms,
        }
    }

    #[test]
    fn lines_pair_numbers_times_events_and_words() {
        let words = vec![
            Word {
                text: "This".into(),
                start: 0.1,
                end: 0.3,
            },
            Word {
                text: "page.".into(),
                start: 0.4,
                end: 0.8,
            },
            Word {
                text: "Broken.".into(),
                start: 7.2,
                end: 7.6,
            },
        ];
        let keyframes = vec![
            keyframe(1, 0, Reason::Start, 0, 0..2),
            keyframe(2, 7_000, Reason::Mark, 2, 2..3),
            keyframe(3, 12_000, Reason::Change, 0, 3..3),
        ];
        let clicks = vec![Click {
            at_ms: 7_500,
            at: Pt::default(),
        }];
        let lines = lines(&keyframes, &clicks, &words);
        assert_eq!(
            lines,
            vec![
                "[#1 · 0:00] This page.",
                "[#2 · 0:07 · drew 2 marks · clicked] Broken.",
                "[#3 · 0:12 · screen changed]",
            ]
        );
        let prompt = prompt(&lines, 14_000, Some("No narration: microphone off"));
        assert!(
            prompt.starts_with(
                "Here’s a narrated recording of my screen (0:14). The 3 attached images"
            )
        );
        assert!(prompt.ends_with("(No narration: microphone off)"));
    }
}
