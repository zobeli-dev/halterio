//! Whether a checkout still is what its last capture showed (DAN-150).
//!
//! A capture runs git's diff three times over the whole tree, and it used to
//! run for every write under the checkout (a build in an ignored `target/`)
//! and on every repair tick, mostly to find the same diff. [`look`] asks git
//! once for its status instead and fingerprints everything a capture is made
//! from:
//!
//! - `HEAD`, the branch, and one record per changed path with its modes and
//!   the object ids in `HEAD` and the index, so a move of `HEAD` or an edit of
//!   the index alone shows;
//! - the contents of every changed and untracked file. Never their size and
//!   time: an edit can keep both. A file git calls unchanged is one the diff
//!   would leave out as well, for the same reason;
//! - what a changed submodule has checked out;
//! - git's whole configuration, and the attribute files that reach a changed
//!   path, which decide how a diff is drawn.
//!
//! `None` means it can't tell, and the caller captures as it always did.

use std::collections::BTreeSet;

use super::*;

/// Status output read at most; its records are longer than a capture's.
const MAX_STATUS_BYTES: usize = 8 * 1024 * 1024;
/// What a capture reads of its status. Past it the snapshot is a partial one.
const MAX_V1_BYTES: usize = 2 * 1024 * 1024;
const MAX_CONFIG_BYTES: usize = 1024 * 1024;
/// Changed files read at most, together. More than that and a capture isn't
/// much more work.
const MAX_CONTENT_BYTES: u64 = 64 * 1024 * 1024;
/// Submodules asked for their commit at most.
const MAX_MOVED_SUBMODULES: usize = 8;

/// What a checkout looked like at one moment.
pub(super) struct Look {
    /// Everything a capture is made from.
    pub(super) fingerprint: [u8; 32],
    /// The changed files' times (and inodes). Not part of the fingerprint (a
    /// touched file is no change); they show an edit that was undone between
    /// two looks.
    times: [u8; 32],
    config: Vec<u8>,
    pub(super) head: String,
    pub(super) branch: String,
    /// The status a capture reads (`--porcelain=v1 -z`).
    pub(super) status: Vec<u8>,
    paths: HashSet<String>,
    untracked: HashSet<String>,
}

impl Look {
    /// Whether `snapshot`, captured after this look and before `after`, shows
    /// this state and nothing that came and went in between.
    pub(super) fn explains(&self, snapshot: &DiffSnapshot, after: &Look) -> bool {
        if self.fingerprint != after.fingerprint || self.times != after.times {
            return false;
        }
        // A file edited and put back is in neither look. It would be in one
        // of the capture's three diffs.
        let named = snapshot.files.iter().all(|file| {
            self.paths.contains(&file.path)
                && file
                    .old_path
                    .as_ref()
                    .is_none_or(|old| self.paths.contains(old))
        });
        let drawn = snapshot
            .patch
            .lines()
            .filter(|l| l.starts_with("diff --git "))
            .count();
        // An untracked binary file is listed without a hunk.
        let expected = snapshot
            .files
            .iter()
            .filter(|file| !(file.binary && self.untracked.contains(&file.path)))
            .count();
        named && (snapshot.truncated || drawn == expected)
    }
}

/// One changed or untracked path, and what of it has to be read.
#[derive(Debug, PartialEq, Eq)]
struct Changed {
    path: Vec<u8>,
    untracked: bool,
    /// The file in the tree differs from the index, whose object id the
    /// record has.
    read: bool,
    submodule: bool,
    /// One with another commit checked out than the index names.
    moved_submodule: bool,
}

#[derive(Debug, Default)]
struct Status {
    head: String,
    branch: String,
    v1: Vec<u8>,
    changed: Vec<Changed>,
    paths: HashSet<String>,
    untracked: HashSet<String>,
}

/// `--porcelain=v2 --branch -z`. `None` for a record this doesn't know.
fn parse(bytes: &[u8]) -> Option<Status> {
    let mut status = Status::default();
    let lossy = |path: &[u8]| String::from_utf8_lossy(path).into_owned();
    let mut records = bytes.split(|b| *b == 0).filter(|record| !record.is_empty());
    while let Some(record) = records.next() {
        let (kind, rest) = (record[0], record.get(2..)?);
        // Fields before the path.
        let fields = match kind {
            b'#' => {
                let line = std::str::from_utf8(rest).ok()?;
                if let Some(oid) = line.strip_prefix("branch.oid ") {
                    status.head = if oid == "(initial)" { "" } else { oid }.into();
                } else if let Some(head) = line.strip_prefix("branch.head ") {
                    status.branch = if head == "(detached)" { "HEAD" } else { head }.into();
                }
                continue;
            }
            b'?' => {
                status.v1.extend_from_slice(b"?? ");
                status.v1.extend_from_slice(rest);
                status.v1.push(0);
                status.paths.insert(lossy(rest));
                status.untracked.insert(lossy(rest));
                status.changed.push(Changed {
                    path: rest.to_vec(),
                    untracked: true,
                    read: true,
                    submodule: false,
                    moved_submodule: false,
                });
                continue;
            }
            b'1' => 7,
            b'2' => 8,
            b'u' => 9,
            _ => return None,
        };
        let mut parts = rest.splitn(fields + 1, |b| *b == b' ');
        let (xy, submodule) = (parts.next()?, parts.next()?);
        let path = parts.nth(fields - 2)?;
        if xy.len() != 2 || path.is_empty() {
            return None;
        }
        status.v1.extend(
            xy.iter()
                .map(|code| if *code == b'.' { b' ' } else { *code }),
        );
        status.v1.push(b' ');
        status.v1.extend_from_slice(path);
        status.v1.push(0);
        status.paths.insert(lossy(path));
        if kind == b'2' {
            let old = records.next()?;
            status.v1.extend_from_slice(old);
            status.v1.push(0);
            status.paths.insert(lossy(old));
        }
        let is_submodule = submodule.starts_with(b"S");
        status.changed.push(Changed {
            path: path.to_vec(),
            untracked: false,
            read: !is_submodule && xy[1] != b'.',
            submodule: is_submodule,
            moved_submodule: is_submodule && submodule.get(1) == Some(&b'C'),
        });
    }
    (!status.branch.is_empty()).then_some(status)
}

/// See the module. `config` is an earlier look's, to compare with that one
/// without asking git for it again.
pub(super) async fn look(root: &Path, git_dir: &Path, config: Option<&[u8]>) -> Option<Look> {
    let output = capture_git(
        root,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "--no-ahead-behind",
            "-z",
            "--untracked-files=all",
        ],
        MAX_STATUS_BYTES,
    )
    .await
    .ok()
    .filter(|output| !output.truncated)?
    .stdout;
    let status = parse(&output)?;
    if status.v1.len() > MAX_V1_BYTES {
        return None;
    }
    let config = match config {
        Some(config) => config.to_vec(),
        None => {
            capture_git(root, &["config", "--list", "-z"], MAX_CONFIG_BYTES)
                .await
                .ok()
                .filter(|config| !config.truncated)?
                .stdout
        }
    };

    // What changed inside a submodule can be drawn, too, and the status only
    // says that something did.
    if status.changed.iter().any(|c| c.submodule) && draws_inside_submodules(&config) {
        return None;
    }

    let mut fingerprint = Sha256::new();
    // Branch headers carry more than a capture shows (the upstream).
    for part in [status.head.as_bytes(), status.branch.as_bytes(), &config] {
        add(&mut fingerprint, part);
    }
    for record in output.split(|b| *b == 0).filter(|r| !r.starts_with(b"#")) {
        add(&mut fingerprint, record);
    }
    let moved: Vec<&Changed> = status
        .changed
        .iter()
        .filter(|c| c.moved_submodule)
        .collect();
    if moved.len() > MAX_MOVED_SUBMODULES {
        return None;
    }
    for submodule in moved {
        let commit = capture_git(
            &root.join(PathBuf::from(path_argument(&submodule.path))),
            &["rev-parse", "--verify", "HEAD"],
            256,
        )
        .await
        .ok()?;
        add(&mut fingerprint, &commit.stdout);
    }

    let mut attributes = shared_attribute_files(root, git_dir, &config).await?;
    let root = root.to_path_buf();
    let changed = status.changed;
    let (fingerprint, times) = tokio::task::spawn_blocking(move || {
        attributes.extend(attribute_files(&root, &changed));
        for file in &attributes {
            match std::fs::read(file) {
                Ok(bytes) => add(&mut fingerprint, &bytes),
                Err(err) if missing(&err) => fingerprint.update(b"none"),
                Err(_) => return None,
            }
        }
        let mut times = Sha256::new();
        let mut budget = MAX_CONTENT_BYTES;
        for file in changed.iter().filter(|file| file.read) {
            read_changed(&root, file, &mut fingerprint, &mut times, &mut budget)?;
        }
        Some((fingerprint.finalize().into(), times.finalize().into()))
    })
    .await
    .ok()
    .flatten()?;
    Some(Look {
        fingerprint,
        times,
        config,
        head: status.head,
        branch: status.branch,
        status: status.v1,
        paths: status.paths,
        untracked: status.untracked,
    })
}

/// [`look`] again right after a capture.
pub(super) async fn look_again(root: &Path, git_dir: &Path, before: &Look) -> Option<Look> {
    look(root, git_dir, Some(&before.config)).await
}

/// `diff.submodule` is set to anything but git's default.
fn draws_inside_submodules(config: &[u8]) -> bool {
    config
        .split(|b| *b == 0)
        .filter_map(|entry| entry.strip_prefix(b"diff.submodule\n"))
        .next_back()
        .is_some_and(|format| format != b"short")
}

/// `part` with its length, so two parts never read as another two.
fn add(hasher: &mut Sha256, part: &[u8]) {
    hasher.update((part.len() as u64).to_le_bytes());
    hasher.update(part);
}

/// Nothing at a path, or below something that is no folder any more.
fn missing(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

/// Add what `file` holds now. Blocking.
fn read_changed(
    root: &Path,
    file: &Changed,
    contents: &mut Sha256,
    times: &mut Sha256,
    budget: &mut u64,
) -> Option<()> {
    let path = root.join(PathBuf::from(path_argument(&file.path)));
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(err) if missing(&err) => {
            contents.update(b"gone");
            return Some(());
        }
        Err(_) => return None,
    };
    add(times, format!("{:?}", metadata.modified().ok()?).as_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        add(
            times,
            format!(
                "{} {} {}",
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec()
            )
            .as_bytes(),
        );
    }
    let kind = metadata.file_type();
    if kind.is_symlink() {
        contents.update(b"link");
        add(
            contents,
            std::fs::read_link(&path)
                .ok()?
                .as_os_str()
                .as_encoded_bytes(),
        );
    } else if kind.is_dir() {
        // A nested repository, which a capture names and never reads.
        contents.update(b"folder");
    } else if !kind.is_file() {
        return None;
    } else if file.untracked && metadata.len() > MAX_PATCH_BYTES as u64 {
        // Named by a capture too, whatever is in it.
        contents.update(b"large");
    } else {
        contents.update(b"file");
        let mut source = std::io::Read::take(std::fs::File::open(&path).ok()?, *budget + 1);
        let read = std::io::copy(&mut source, contents).ok()?;
        contents.update(read.to_le_bytes());
        *budget = budget.checked_sub(read)?;
    }
    Some(())
}

/// Every `.gitattributes` that says something about a changed tracked path,
/// ignored ones too (status doesn't show those).
fn attribute_files(root: &Path, changed: &[Changed]) -> BTreeSet<PathBuf> {
    let mut files = BTreeSet::new();
    for file in changed.iter().filter(|file| !file.untracked) {
        let mut folder = PathBuf::from(path_argument(&file.path));
        while folder.pop() {
            if !files.insert(root.join(&folder).join(".gitattributes")) {
                break; // and everything above it
            }
        }
    }
    files
}

/// The attribute files outside the tree: the repository's, the person's and
/// the system's.
async fn shared_attribute_files(
    root: &Path,
    git_dir: &Path,
    config: &[u8],
) -> Option<BTreeSet<PathBuf>> {
    let mut personal = None;
    for entry in config.split(|b| *b == 0) {
        let entry = String::from_utf8_lossy(entry);
        let Some((key, value)) = entry.split_once('\n') else {
            continue;
        };
        match key {
            "core.attributesfile" => personal = Some(value.to_owned()),
            // The order of a patch comes from a file this doesn't read.
            "diff.orderfile" => return None,
            _ => {}
        }
    }
    let home = crate::repos::home_dir();
    let personal = match personal {
        Some(path) => match path.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            // `~someone/` and `%(prefix)/`.
            None if path.starts_with(['~', '%']) => return None,
            None => root.join(path),
        },
        None => std::env::var_os("XDG_CONFIG_HOME")
            .filter(|dir| !dir.is_empty())
            .map_or_else(|| home.join(".config"), PathBuf::from)
            .join("git/attributes"),
    };
    // A linked worktree shares its repository's.
    let common = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(common) => git_dir.join(common.trim_end_matches(['\n', '\r'])),
        Err(_) => git_dir.to_path_buf(),
    };
    Some(BTreeSet::from([
        common.join("info/attributes"),
        personal,
        system_attributes(root).await,
    ]))
}

/// Where this git looks for the system's attributes, asked once.
async fn system_attributes(root: &Path) -> PathBuf {
    static PATH: tokio::sync::OnceCell<PathBuf> = tokio::sync::OnceCell::const_new();
    PATH.get_or_init(|| async {
        let path = capture_git(root, &["var", "GIT_ATTR_SYSTEM"], 4096).await;
        let path = path.map_or_else(|_| Vec::new(), |path| path.stdout);
        match String::from_utf8_lossy(&path).trim() {
            // Git before 2.42 doesn't say.
            "" => PathBuf::from("/etc/gitattributes"),
            path => PathBuf::from(path),
        }
    })
    .await
    .clone()
}

#[cfg(test)]
mod tests;
