//! The pictures a customization keeps in its folder, for `ui.image`
//! (`ui.image { "art/cat.png", height = 48 }`) and a scene's textures.
//!
//! The window's code has no files: Halterio reads the pictures for it, and
//! only these. A picture is a plain file (never a link) in the folder or
//! one folder down, named in letters, digits, `. - _` and spaces, ending
//! in `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp` or `.svg`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use halterio_visual::Assets;

/// Pictures one customization keeps, at most.
pub const MAX_PICTURES: usize = 32;
/// The largest picture.
pub const MAX_PICTURE_BYTES: u64 = 2 * 1024 * 1024;
/// All of one customization's pictures together.
pub const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
/// What a picture's name ends in.
pub const EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "svg"];

/// One picture as found: its name in `ui.image`, and what tells a new
/// version of it from the old one without reading it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// Relative to the folder, `/`-separated (`art/cat.png`).
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
    /// Seconds since 1970 it was last written.
    pub modified: u64,
}

fn is_picture(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// The pictures in `dir`, sorted by name, within the limits (what's over
/// them is left out, largest names last).
pub fn list(dir: &Path) -> Vec<Picture> {
    let mut found = Vec::new();
    let mut folders = vec![(dir.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let Some(file_name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            let name = format!("{prefix}{file_name}");
            // Never through a link: a picture is a file of the folder's own.
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
            if meta.is_dir() {
                if prefix.is_empty() && !file_name.starts_with('.') && halterio_visual::valid_image_src(&file_name) {
                    folders.push((entry.path(), format!("{file_name}/")));
                }
                continue;
            }
            if !meta.is_file()
                || !is_picture(&file_name)
                || !halterio_visual::valid_image_src(&name)
                || meta.len() == 0
                || meta.len() > MAX_PICTURE_BYTES
            {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_secs());
            found.push(Picture {
                name,
                path: entry.path(),
                bytes: meta.len(),
                modified,
            });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    let mut total = 0;
    found
        .into_iter()
        .take(MAX_PICTURES)
        .take_while(|picture| {
            total += picture.bytes;
            total <= MAX_TOTAL_BYTES
        })
        .collect()
}

/// The pictures in `dir`, read.
pub fn load(dir: &Path) -> Assets {
    let mut files = HashMap::new();
    for picture in list(dir) {
        if let Ok(bytes) = std::fs::read(&picture.path)
            && bytes.len() as u64 <= MAX_PICTURE_BYTES
        {
            files.insert(picture.name, Arc::<[u8]>::from(bytes));
        }
    }
    Assets::new(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_pictures_in_the_folder_and_one_down_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("art/deep")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        for (file, bytes) in [
            ("cat.png", 3usize),
            ("art/Dog 2.JPG", 4),
            ("art/deep/too-deep.png", 3),
            (".hidden/no.png", 3),
            ("init.luau", 3),
            ("empty.png", 0),
            ("notes.txt", 3),
        ] {
            std::fs::write(root.join(file), vec![7u8; bytes]).unwrap();
        }
        std::fs::write(root.join("big.png"), vec![0u8; MAX_PICTURE_BYTES as usize + 1]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hosts", root.join("link.png")).unwrap();

        let names: Vec<String> = list(root).into_iter().map(|p| p.name).collect();
        assert_eq!(names, vec!["art/Dog 2.JPG", "cat.png"]);
        let assets = load(root);
        assert_eq!(assets.get("cat.png").unwrap().len(), 3);
        assert_eq!(assets.get("art/Dog 2.JPG").unwrap().len(), 4);
        assert!(assets.get("link.png").is_none());
        assert!(load(&root.join("missing")).is_empty());
    }

    #[test]
    fn stays_within_the_total() {
        let dir = tempfile::tempdir().unwrap();
        for ix in 0..6 {
            std::fs::write(dir.path().join(format!("p{ix}.png")), vec![0u8; MAX_PICTURE_BYTES as usize]).unwrap();
        }
        let listed = list(dir.path());
        assert_eq!(listed.len(), (MAX_TOTAL_BYTES / MAX_PICTURE_BYTES) as usize);
        assert_eq!(listed[0].name, "p0.png");
    }
}
