//! Custom project icons (Settings → Projects): a glyph from the bundled set in
//! a chosen tone, or an image copied into Halterio's data directory.
//!
//! Device-local, like the rest of the viewport's look, and keyed by project
//! ([`halterio_proto::view::project_key`]) so every checkout of a repository
//! wears the same icon. Kept in `project-icons.json` beside
//! `ui-settings.json`, with the copied images under `project-icons/`. A
//! project without a choice keeps the automatic artwork: the repository's own
//! favicon, else its monogram.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use gpui::{App, Global};
use serde::{Deserialize, Serialize};

use crate::icons;

const FILE_NAME: &str = "project-icons.json";
const IMAGE_DIR: &str = "project-icons";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ProjectIconChoice {
    /// A [`GLYPHS`] entry. `tone` indexes the monogram palette; `None` keeps
    /// the project's own hashed tone.
    #[serde(rename_all = "camelCase")]
    Glyph {
        glyph: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<usize>,
    },
    /// A managed copy under `project-icons/`; `name` is the picked file's.
    #[serde(rename_all = "camelCase")]
    Image { path: PathBuf, name: String },
}

pub struct Glyph {
    pub id: &'static str,
    pub path: &'static str,
    pub label: &'static str,
}

/// The pickable glyphs, in grid order. Ids are persisted: rename the label,
/// never the id.
pub const GLYPHS: &[Glyph] = &[
    Glyph {
        id: "folder",
        path: icons::FOLDER,
        label: "Folder",
    },
    Glyph {
        id: "home",
        path: icons::HOME,
        label: "Home",
    },
    Glyph {
        id: "terminal",
        path: icons::TERMINAL,
        label: "Terminal",
    },
    Glyph {
        id: "file-code",
        path: icons::FILE_CODE,
        label: "Code",
    },
    Glyph {
        id: "globe",
        path: icons::GLOBE,
        label: "Web",
    },
    Glyph {
        id: "monitor",
        path: icons::MONITOR,
        label: "Desktop",
    },
    Glyph {
        id: "laptop",
        path: icons::LAPTOP,
        label: "Laptop",
    },
    Glyph {
        id: "smartphone",
        path: icons::SMARTPHONE,
        label: "Mobile",
    },
    Glyph {
        id: "cloud",
        path: icons::CLOUD,
        label: "Cloud",
    },
    Glyph {
        id: "server",
        path: icons::REMOTE_SERVER,
        label: "Server",
    },
    Glyph {
        id: "hard-drive",
        path: icons::HARD_DRIVE,
        label: "Storage",
    },
    Glyph {
        id: "file-data",
        path: icons::FILE_DATA,
        label: "Data",
    },
    Glyph {
        id: "bot",
        path: icons::BOT,
        label: "Bot",
    },
    Glyph {
        id: "magic",
        path: icons::MAGIC_STICK_3,
        label: "Magic",
    },
    Glyph {
        id: "bolt",
        path: icons::FAST_TIER,
        label: "Bolt",
    },
    Glyph {
        id: "gauge",
        path: icons::GAUGE,
        label: "Gauge",
    },
    Glyph {
        id: "build",
        path: icons::ACTION_BUILD,
        label: "Build",
    },
    Glyph {
        id: "debug",
        path: icons::ACTION_DEBUG,
        label: "Debug",
    },
    Glyph {
        id: "test",
        path: icons::ACTION_TEST,
        label: "Test",
    },
    Glyph {
        id: "tuning",
        path: icons::TUNING,
        label: "Tuning",
    },
    Glyph {
        id: "settings",
        path: icons::SETTINGS,
        label: "Settings",
    },
    Glyph {
        id: "widget",
        path: icons::WIDGET,
        label: "Widgets",
    },
    Glyph {
        id: "git-branch",
        path: icons::GIT_BRANCH,
        label: "Branch",
    },
    Glyph {
        id: "github",
        path: icons::GITHUB_MARK,
        label: "GitHub",
    },
    Glyph {
        id: "document",
        path: icons::DOCUMENT,
        label: "Document",
    },
    Glyph {
        id: "markdown",
        path: icons::FILE_MARKDOWN,
        label: "Docs",
    },
    Glyph {
        id: "checklist",
        path: icons::CHECKLIST,
        label: "Checklist",
    },
    Glyph {
        id: "calendar",
        path: icons::CALENDAR,
        label: "Calendar",
    },
    Glyph {
        id: "chat",
        path: icons::CHAT_ROUND_LINE,
        label: "Chat",
    },
    Glyph {
        id: "bell",
        path: icons::BELL,
        label: "Bell",
    },
    Glyph {
        id: "gallery",
        path: icons::GALLERY,
        label: "Gallery",
    },
    Glyph {
        id: "palette",
        path: icons::PALETTE_SEARCH,
        label: "Design",
    },
    Glyph {
        id: "microphone",
        path: icons::MICROPHONE,
        label: "Audio",
    },
    Glyph {
        id: "keyboard",
        path: icons::KEYBOARD,
        label: "Keyboard",
    },
    Glyph {
        id: "key",
        path: icons::KEY_MINIMALISTIC,
        label: "Key",
    },
    Glyph {
        id: "wallet",
        path: icons::WALLET,
        label: "Wallet",
    },
    Glyph {
        id: "tag",
        path: icons::TAG,
        label: "Tag",
    },
    Glyph {
        id: "star",
        path: icons::STAR,
        label: "Star",
    },
    Glyph {
        id: "pin",
        path: icons::PIN,
        label: "Pin",
    },
    Glyph {
        id: "sun",
        path: icons::SUN,
        label: "Sun",
    },
    Glyph {
        id: "moon",
        path: icons::MOON,
        label: "Moon",
    },
    Glyph {
        id: "halterio",
        path: icons::HALTERIO_LOGO,
        label: "Halterio",
    },
];

pub fn glyph(id: &str) -> Option<&'static Glyph> {
    GLYPHS.iter().find(|glyph| glyph.id == id)
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredChoices {
    #[serde(default)]
    projects: HashMap<String, ProjectIconChoice>,
}

struct Store {
    data_dir: PathBuf,
    choices: HashMap<String, ProjectIconChoice>,
}

impl Global for Store {}

/// Load `{data_dir}/project-icons.json`; a missing or corrupt file reads as
/// no choices.
pub fn init(data_dir: impl Into<PathBuf>, cx: &mut App) {
    let data_dir = data_dir.into();
    let choices = std::fs::read_to_string(data_dir.join(FILE_NAME))
        .ok()
        .and_then(|text| {
            serde_json::from_str::<StoredChoices>(&text)
                .inspect_err(|error| tracing::warn!(%error, "project-icons.json corrupt; ignoring"))
                .ok()
        })
        .unwrap_or_default()
        .projects;
    cx.set_global(Store { data_dir, choices });
}

/// The icon chosen for `project_key`, if any.
pub fn choice(project_key: &str, cx: &App) -> Option<ProjectIconChoice> {
    cx.try_global::<Store>()?.choices.get(project_key).cloned()
}

pub fn set_glyph(
    project_key: &str,
    glyph: &str,
    tone: Option<usize>,
    cx: &mut App,
) -> Result<(), String> {
    commit(
        project_key,
        Some(ProjectIconChoice::Glyph {
            glyph: glyph.into(),
            tone,
        }),
        cx,
    )
}

/// Copy `source` into the data directory and use it. The bytes must decode
/// as the sidebar would draw them (PNG, JPEG, ICO, WebP, GIF or SVG).
pub fn set_image(project_key: &str, source: &Path, cx: &mut App) -> Result<(), String> {
    let data_dir = data_dir(cx)?;
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".into());
    let bytes = read_bounded(source)
        .map_err(|_| format!("Couldn’t read {name}. Check the file and try again."))?;
    decode(source, bytes.clone()).ok_or_else(|| {
        format!("{name} isn’t an image Halterio can show. Choose a PNG, JPEG, ICO, WebP or SVG.")
    })?;
    let dir = data_dir.join(IMAGE_DIR);
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    // A fresh name per pick: the image cache keys by path.
    let destination = dir.join(format!("{}.{extension}", uuid::Uuid::new_v4()));
    let temporary = destination.with_extension(format!("{extension}.tmp"));
    std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(&temporary, &bytes))
        .and_then(|_| std::fs::rename(&temporary, &destination))
        .map_err(|_| {
            let _ = std::fs::remove_file(&temporary);
            "Couldn’t save the image. Check folder permissions and try again.".to_string()
        })?;
    let result = commit(
        project_key,
        Some(ProjectIconChoice::Image {
            path: destination.clone(),
            name,
        }),
        cx,
    );
    if result.is_err() {
        let _ = std::fs::remove_file(&destination);
    }
    result
}

/// Back to the automatic icon.
pub fn reset(project_key: &str, cx: &mut App) -> Result<(), String> {
    commit(project_key, None, cx)
}

/// Persist first, then retire a replaced managed image, then repaint: a
/// failed write leaves both disk and memory as they were.
fn commit(project_key: &str, next: Option<ProjectIconChoice>, cx: &mut App) -> Result<(), String> {
    let data_dir = data_dir(cx)?;
    let store = cx.global::<Store>();
    let mut choices = store.choices.clone();
    let previous = match next {
        Some(next) => choices.insert(project_key.to_string(), next),
        None => choices.remove(project_key),
    };
    save(&data_dir, &choices).map_err(|_| {
        "Couldn’t save the icon. Check folder permissions and try again.".to_string()
    })?;
    if let Some(ProjectIconChoice::Image { path, .. }) = previous
        && path.starts_with(data_dir.join(IMAGE_DIR))
        && !choices.values().any(|choice| {
            matches!(choice, ProjectIconChoice::Image { path: other, .. } if *other == path)
        })
    {
        let _ = std::fs::remove_file(path);
    }
    cx.global_mut::<Store>().choices = choices;
    cx.refresh_windows();
    Ok(())
}

fn data_dir(cx: &App) -> Result<PathBuf, String> {
    cx.try_global::<Store>()
        .map(|store| store.data_dir.clone())
        .ok_or_else(|| "Couldn’t save the icon. Restart Halterio and try again.".to_string())
}

/// Atomic write (temp file + rename), as `ui-settings.json` is written.
fn save(data_dir: &Path, choices: &HashMap<String, ProjectIconChoice>) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(FILE_NAME);
    let temporary = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(&StoredChoices {
        projects: choices.clone(),
    })
    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    std::fs::write(&temporary, json)?;
    std::fs::rename(&temporary, &path)
}

fn read_bounded(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(halterio_proto::MAX_WORKSPACE_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > halterio_proto::MAX_WORKSPACE_IMAGE_BYTES {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

fn decode(path: &Path, bytes: Vec<u8>) -> Option<crate::image_media::MediaImage> {
    let svg = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
    crate::image_media::decode_project_icon(if svg { "image/svg+xml" } else { "image/png" }, bytes)
        .ok()
}

/// Read and decode a chosen image for the sidebar; off the render thread.
pub(crate) fn load_image(path: &Path) -> Option<crate::image_media::MediaImage> {
    decode(path, read_bounded(path).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn choices_persist_and_reset_retires_the_copied_image(cx: &mut gpui::TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("logo.png");
        image::RgbaImage::new(8, 8).save(&source).unwrap();
        let data = temp.path().join("data");
        cx.update(|cx| {
            init(&data, cx);
            set_glyph("repo:a", "terminal", Some(3), cx).unwrap();
            set_image("repo:b", &source, cx).unwrap();
        });
        let copied = match cx.update(|cx| choice("repo:b", cx)) {
            Some(ProjectIconChoice::Image { path, name }) => {
                assert_eq!(name, "logo.png");
                path
            }
            other => panic!("expected an image, got {other:?}"),
        };
        assert!(copied.starts_with(data.join(IMAGE_DIR)) && copied.is_file());
        assert!(load_image(&copied).is_some());

        // A fresh load reads the same choices back.
        cx.update(|cx| {
            init(&data, cx);
            assert_eq!(
                choice("repo:a", cx),
                Some(ProjectIconChoice::Glyph {
                    glyph: "terminal".into(),
                    tone: Some(3)
                })
            );
            reset("repo:b", cx).unwrap();
            assert_eq!(choice("repo:b", cx), None);
        });
        assert!(!copied.exists(), "reset deletes the managed copy");
    }

    #[gpui::test]
    fn a_file_that_does_not_decode_is_refused(cx: &mut gpui::TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("notes.png");
        std::fs::write(&source, b"not an image").unwrap();
        cx.update(|cx| {
            init(temp.path(), cx);
            assert!(set_image("repo:a", &source, cx).is_err());
            assert_eq!(choice("repo:a", cx), None);
        });
        assert!(
            !temp.path().join(IMAGE_DIR).exists() || {
                std::fs::read_dir(temp.path().join(IMAGE_DIR))
                    .unwrap()
                    .next()
                    .is_none()
            }
        );
    }

    #[test]
    fn glyph_ids_are_unique() {
        let mut ids: Vec<_> = GLYPHS.iter().map(|glyph| glyph.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), GLYPHS.len());
    }
}
