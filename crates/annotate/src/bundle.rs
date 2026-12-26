//! Building the bundle from a finished recording, and cleaning old ones.
//!
//! A bundle is a folder:
//!
//! ```text
//! annotation-20261113-234102/
//!   frames/frame-01.png …   keyframes with their ink, clicks and number
//!   contact-sheet.png       all keyframes on one image
//!   summary.md              each keyframe's [#N · M:SS], events and words
//!   annotate.json           the same as data, plus every stroke and click
//! ```
//!
//! Audio and the screen samples are deleted once the bundle is built.
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use serde::Serialize;

use crate::keyframes::{self, Keyframe};
use crate::recorder::Recording;
use crate::{Click, Display, Stroke, Word, clock, render, summary};

/// Bundle folders start with this; their recording scratch folders with
/// [`WORK_PREFIX`].
pub const PREFIX: &str = "annotation-";
pub const WORK_PREFIX: &str = ".recording-";

#[derive(Debug, Clone)]
pub struct Bundle {
    pub dir: PathBuf,
    /// Keyframe images in order.
    pub frames: Vec<PathBuf>,
    pub contact_sheet: PathBuf,
    /// `summary.md`'s text: the lines and the bundle's file paths.
    pub summary: String,
    /// The message for a chat that gets the frames attached.
    pub prompt: String,
    pub duration_ms: u64,
    /// Why there are no words, when there aren't.
    pub note: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest<'a> {
    version: u32,
    started_at: String,
    duration_ms: u64,
    display: &'a Display,
    keyframes: Vec<ManifestKeyframe<'a>>,
    words: &'a [Word],
    strokes: &'a [Stroke],
    clicks: &'a [Click],
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestKeyframe<'a> {
    #[serde(flatten)]
    keyframe: &'a Keyframe,
    image: String,
    text: &'a str,
}

/// A scratch folder for a new recording under `root`.
pub fn work_dir(root: &Path, now: chrono::DateTime<chrono::Local>) -> PathBuf {
    root.join(format!("{WORK_PREFIX}{}", now.format("%Y%m%d-%H%M%S")))
}

/// Builds the bundle. `transcribe` turns the narration into timed words
/// (blocking: call this off the UI thread).
pub fn build(
    recording: Recording,
    transcribe: impl FnOnce(Vec<f32>, u32) -> Result<Vec<Word>>,
) -> Result<Bundle> {
    let Recording {
        display,
        started_at,
        duration_ms,
        strokes,
        clicks,
        samples,
        audio,
        audio_error,
        work_dir,
    } = recording;
    anyhow::ensure!(!samples.is_empty(), "The screen wasn’t recorded");

    let (words, note) = match audio {
        Some((audio, rate)) if !audio.is_empty() => match transcribe(audio, rate) {
            Ok(words) if words.is_empty() => (words, Some("No speech was heard".to_owned())),
            Ok(words) => (words, None),
            Err(e) => (Vec::new(), Some(format!("No transcript: {e}"))),
        },
        _ => (
            Vec::new(),
            Some(match audio_error {
                Some(e) => format!("No narration: {e}"),
                None => "No narration was recorded".to_owned(),
            }),
        ),
    };

    let keyframes = keyframes::select(&samples, &strokes, &clicks, &words, duration_ms);
    let frames_dir = work_dir.join("frames");
    std::fs::create_dir_all(&frames_dir)?;
    let mut frames = Vec::new();
    let mut inked = Vec::new();
    for k in &keyframes {
        let shot = render::read_png(&samples[k.sample].path)?;
        let marks: Vec<&Stroke> = k.strokes.iter().map(|&i| &strokes[i]).collect();
        let pressed: Vec<&Click> = k.clicks.iter().map(|&i| &clicks[i]).collect();
        let with_ink = render::ink(&shot, &display, &marks, &pressed)?;
        let boxes = render::marks_boxes(&with_ink, &display, &marks, &pressed);
        let numbered = render::numbered(&with_ink, k.number, 28.0, &boxes)?;
        let path = frames_dir.join(format!("frame-{:02}.png", k.number));
        render::write_png_small(&path, &numbered)?;
        frames.push(path);
        inked.push((k.number, with_ink, boxes));
    }
    let contact_sheet = work_dir.join("contact-sheet.png");
    render::write_png_small(&contact_sheet, &render::contact_sheet(&inked)?)?;
    drop(inked);

    // The scratch folder becomes the bundle; text names the final paths.
    let name = work_dir
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix(WORK_PREFIX))
        .map(|stamp| format!("{PREFIX}{stamp}"))
        .context("unexpected recording folder")?;
    let dir = work_dir.with_file_name(name);
    let rebase = |p: &Path| dir.join(p.strip_prefix(&work_dir).unwrap_or(p));

    let lines = summary::lines(&keyframes, &clicks, &words);
    let title = format!(
        "Annotation · {} · {}",
        started_at.format("%Y-%m-%d %H:%M"),
        clock(duration_ms)
    );
    let summary = summary::markdown(
        &title,
        &lines,
        &rebase(&contact_sheet),
        &rebase(&frames_dir),
        note.as_deref(),
    );
    let prompt = summary::prompt(&lines, duration_ms, note.as_deref());
    std::fs::write(work_dir.join("summary.md"), &summary)?;
    let manifest = Manifest {
        version: 1,
        started_at: started_at.to_rfc3339(),
        duration_ms,
        display: &display,
        keyframes: keyframes
            .iter()
            .zip(&lines)
            .map(|(keyframe, text)| ManifestKeyframe {
                keyframe,
                image: format!("frames/frame-{:02}.png", keyframe.number),
                text,
            })
            .collect(),
        words: &words,
        strokes: &strokes,
        clicks: &clicks,
        note: note.as_deref(),
    };
    std::fs::write(
        work_dir.join("annotate.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    let _ = std::fs::remove_dir_all(work_dir.join("samples"));

    std::fs::rename(&work_dir, &dir).context("Couldn’t save the annotation")?;
    Ok(Bundle {
        frames: frames.iter().map(|p| rebase(p)).collect(),
        contact_sheet: rebase(&contact_sheet),
        summary,
        prompt,
        duration_ms,
        note,
        dir,
    })
}

/// Deletes bundles older than `keep` (`None` keeps them) and scratch folders
/// left by a recording that never finished.
pub fn clean(root: &Path, keep: Option<Duration>) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let age = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .unwrap_or_default();
        let expired = if name.starts_with(PREFIX) {
            keep.is_some_and(|keep| age > keep)
        } else if name.starts_with(WORK_PREFIX) {
            age > Duration::from_secs(6 * 3600)
        } else {
            false
        };
        if expired && std::fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Image;
    use crate::{Grid, Pt, Sample};

    fn shot(dir: &Path, name: &str, level: u8) -> Sample {
        let image = Image {
            width: 400,
            height: 250,
            rgba: [level, level, level, 255].repeat(400 * 250),
        };
        let path = dir.join(name);
        render::write_png(&path, &image).unwrap();
        Sample {
            at_ms: 0,
            path,
            grid: Grid::of(&image.rgba, 400, 250),
        }
    }

    #[test]
    fn a_recording_becomes_a_bundle_with_numbered_frames_and_text() {
        let root = tempfile::tempdir().unwrap();
        let started = chrono::Local::now();
        let work = work_dir(root.path(), started);
        std::fs::create_dir_all(work.join("samples")).unwrap();
        let first = shot(&work.join("samples"), "0000.png", 240);
        let mut second = shot(&work.join("samples"), "0001.png", 30);
        second.at_ms = 4_000;
        let recording = Recording {
            display: Display {
                id: 1,
                origin: Pt::default(),
                width: 200.0,
                height: 125.0,
                scale: 2.0,
            },
            started_at: started,
            duration_ms: 6_000,
            strokes: vec![Stroke {
                start_ms: 1_000,
                end_ms: 1_400,
                points: vec![Pt::new(50.0, 50.0), Pt::new(120.0, 60.0)],
            }],
            clicks: vec![Click {
                at_ms: 5_000,
                at: Pt::new(20.0, 20.0),
            }],
            samples: vec![first, second],
            audio: Some((vec![0.1; 16_000], 16_000)),
            audio_error: None,
            work_dir: work.clone(),
        };
        let bundle = build(recording, |_, _| {
            Ok(vec![
                Word {
                    text: "Look".into(),
                    start: 1.0,
                    end: 1.2,
                },
                Word {
                    text: "here.".into(),
                    start: 1.3,
                    end: 1.6,
                },
            ])
        })
        .unwrap();
        assert!(!work.exists());
        assert!(
            bundle
                .dir
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(PREFIX)
        );
        assert!(bundle.frames.len() >= 2, "{:?}", bundle.frames);
        assert!(bundle.frames.iter().all(|f| f.exists()));
        assert!(bundle.contact_sheet.exists());
        assert!(!bundle.dir.join("samples").exists());
        assert!(bundle.dir.join("annotate.json").exists());
        assert!(
            bundle.prompt.contains("drew a mark] Look here."),
            "{}",
            bundle.prompt
        );
        assert!(bundle.summary.contains(&*bundle.dir.to_string_lossy()));
        let on_disk = std::fs::read_to_string(bundle.dir.join("summary.md")).unwrap();
        assert_eq!(on_disk, bundle.summary);
        assert!(!on_disk.contains(WORK_PREFIX));
        assert_eq!(bundle.note, None);
    }

    #[test]
    fn cleaning_keeps_recent_bundles_and_other_folders() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("annotation-1")).unwrap();
        std::fs::create_dir(root.path().join("notes")).unwrap();
        assert_eq!(clean(root.path(), Some(Duration::from_secs(3600))), 0);
        assert_eq!(clean(root.path(), Some(Duration::ZERO)), 1);
        assert!(root.path().join("notes").exists());
    }
}
