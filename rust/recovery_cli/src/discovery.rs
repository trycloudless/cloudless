//! Finding recovery objects and chunks in the downloaded folders.
//!
//! A download rarely looks like the storage it came from: web downloads split
//! large folders into several zip files, nest them in extra folders, and rename
//! clashing files to `name (1)`. Discovery therefore ignores the folder layout
//! and maps object *names* to every file that could hold them:
//!
//! - `recovery-key-v1` (the key file),
//! - `recovery-v1-{storage_id}-{slot}-root` and `-{nnn}` (the index),
//! - 64 lowercase hex characters (chunk objects).
//!
//! A name with a ` (n)` suffix is a candidate for the name without it. Callers
//! try the candidates in order until one authenticates or decodes, so a stale
//! or foreign copy is never used just because it was found first.
//!
//! The walk has a bounded depth and never follows symbolic links, so it cannot
//! loop or leave the given folders.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
};

use cloudless_core::domain::recovery_index::{KEYFILE_NAME, RecoveryObjectName};
use uuid::Uuid;

use crate::error::FatalError;

/// Deepest folder level searched below each `--from` folder.
pub const MAX_DEPTH: usize = 16;

/// What a file name refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectClass {
    /// `recovery-key-v1`.
    Keyfile,
    /// A recovery index root or part; the canonical object name.
    Index(String),
    /// A chunk object; its canonical 64-hex name.
    Chunk(String),
}

/// One file that may hold an object.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Candidate {
    /// `true` for a ` (n)` copy: exact names are tried first.
    duplicate: bool,
    path: PathBuf,
}

/// Everything found in the `--from` folders.
#[derive(Debug, Default)]
pub struct Discovery {
    keyfiles: Vec<Candidate>,
    index: BTreeMap<String, Vec<Candidate>>,
    chunks: BTreeMap<String, Vec<Candidate>>,
    /// Symbolic links seen and not followed.
    pub symlinks_skipped: usize,
    /// Folders below [`MAX_DEPTH`] that were not searched.
    pub too_deep: usize,
    /// Sub-folders that could not be read.
    pub unreadable: usize,
}

/// Strips a download-duplicate suffix: `name (1)` → (`name`, true). Also
/// accepts `name(1)`. Returns the name unchanged (and `false`) otherwise.
pub fn strip_duplicate_suffix(name: &str) -> (&str, bool) {
    let Some(without_paren) = name.strip_suffix(')') else {
        return (name, false);
    };
    let Some(open) = without_paren.rfind('(') else {
        return (name, false);
    };
    let digits = &without_paren[open + 1..];
    if digits.is_empty() || digits.len() > 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return (name, false);
    }
    let base = without_paren[..open]
        .strip_suffix(' ')
        .unwrap_or(&without_paren[..open]);
    if base.is_empty() {
        return (name, false);
    }
    (base, true)
}

/// True for a chunk object name: exactly 64 lowercase hex characters.
pub fn is_chunk_name(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Classifies a file name. Returns the class and whether the name was a
/// ` (n)` duplicate. `HOW-TO-RECOVER.txt` and unrelated files give `None`.
pub fn classify(file_name: &str) -> Option<(ObjectClass, bool)> {
    let (base, duplicate) = strip_duplicate_suffix(file_name);
    if base == KEYFILE_NAME {
        return Some((ObjectClass::Keyfile, duplicate));
    }
    if is_chunk_name(base) {
        return Some((ObjectClass::Chunk(base.to_string()), duplicate));
    }
    match RecoveryObjectName::parse(base)? {
        RecoveryObjectName::Root { .. } | RecoveryObjectName::Part { .. } => {
            Some((ObjectClass::Index(base.to_string()), duplicate))
        }
        RecoveryObjectName::Keyfile | RecoveryObjectName::HowTo => None,
    }
}

impl Discovery {
    /// Walks every folder in `dirs`. A `--from` folder that is missing or not
    /// a folder is a fatal error; unreadable sub-folders are counted and skipped.
    pub fn scan(dirs: &[PathBuf]) -> Result<Self, FatalError> {
        let mut discovery = Discovery::default();
        let mut visited: HashSet<PathBuf> = HashSet::new();
        let mut seen_files: HashSet<PathBuf> = HashSet::new();
        for dir in dirs {
            let folder_error = |source| FatalError::Folder {
                path: dir.clone(),
                source,
            };
            // The folder the user named may itself be a link; only links found
            // inside it are not followed.
            let root = fs::canonicalize(dir).map_err(folder_error)?;
            let meta = fs::metadata(&root).map_err(folder_error)?;
            if !meta.is_dir() {
                return Err(folder_error(std::io::Error::new(
                    std::io::ErrorKind::NotADirectory,
                    "not a folder",
                )));
            }
            let entries = fs::read_dir(&root).map_err(folder_error)?;
            if visited.insert(root.clone()) {
                discovery.walk_entries(entries, 0, &mut visited, &mut seen_files);
            }
        }
        discovery.sort_candidates();
        Ok(discovery)
    }

    /// Visits the entries of one folder at `depth` (0 = a `--from` folder).
    fn walk_entries(
        &mut self,
        entries: fs::ReadDir,
        depth: usize,
        visited: &mut HashSet<PathBuf>,
        seen_files: &mut HashSet<PathBuf>,
    ) {
        for entry in entries {
            let Ok(entry) = entry else {
                self.unreadable += 1;
                continue;
            };
            // `DirEntry::file_type` does not follow links.
            let Ok(file_type) = entry.file_type() else {
                self.unreadable += 1;
                continue;
            };
            let path = entry.path();
            if file_type.is_symlink() {
                self.symlinks_skipped += 1;
            } else if file_type.is_dir() {
                if depth + 1 > MAX_DEPTH {
                    self.too_deep += 1;
                } else if visited.insert(path.clone()) {
                    match fs::read_dir(&path) {
                        Ok(children) => self.walk_entries(children, depth + 1, visited, seen_files),
                        Err(_) => self.unreadable += 1,
                    }
                }
            } else if file_type.is_file() && seen_files.insert(path.clone()) {
                self.add_file(&entry.file_name(), path);
            }
        }
    }

    /// Records one regular file under the object name it may hold.
    fn add_file(&mut self, file_name: &std::ffi::OsStr, path: PathBuf) {
        let Some(name) = file_name.to_str() else {
            return;
        };
        let Some((class, duplicate)) = classify(name) else {
            return;
        };
        let candidate = Candidate { duplicate, path };
        match class {
            ObjectClass::Keyfile => self.keyfiles.push(candidate),
            ObjectClass::Index(name) => self.index.entry(name).or_default().push(candidate),
            ObjectClass::Chunk(name) => self.chunks.entry(name).or_default().push(candidate),
        }
    }

    /// Orders candidates: exact names before ` (n)` copies, then by path, so
    /// runs are deterministic.
    fn sort_candidates(&mut self) {
        self.keyfiles.sort();
        for list in self.index.values_mut().chain(self.chunks.values_mut()) {
            list.sort();
        }
    }

    /// Moves candidates inside a folder named after `user_id` to the front
    /// (stable), so with several accounts in one download the account's own
    /// copies are tried first.
    pub fn prefer_user(&mut self, user_id: Uuid) {
        let name = user_id.as_hyphenated().to_string();
        let in_user_folder = |c: &Candidate| {
            c.path
                .parent()
                .into_iter()
                .flat_map(Path::components)
                .any(|part| part.as_os_str() == name.as_str())
        };
        let reorder = |list: &mut Vec<Candidate>| list.sort_by_key(|c| !in_user_folder(c));
        reorder(&mut self.keyfiles);
        for list in self.index.values_mut().chain(self.chunks.values_mut()) {
            reorder(list);
        }
    }

    /// True when nothing at all was recognised.
    pub fn is_empty(&self) -> bool {
        self.keyfiles.is_empty() && self.index.is_empty() && self.chunks.is_empty()
    }

    /// Every file that may be `recovery-key-v1`, in try order.
    pub fn keyfiles(&self) -> Vec<&Path> {
        self.keyfiles.iter().map(|c| c.path.as_path()).collect()
    }

    /// Every file that may hold the index object `name`, in try order.
    pub fn index_candidates(&self, name: &str) -> Vec<&Path> {
        Self::paths(self.index.get(name))
    }

    /// Every file that may hold the chunk object `name`, in try order.
    pub fn chunk_candidates(&self, name: &str) -> Vec<&Path> {
        Self::paths(self.chunks.get(name))
    }

    /// Number of distinct chunk names found.
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Storage ids that have at least one index object.
    pub fn storage_ids(&self) -> BTreeSet<Uuid> {
        self.index
            .keys()
            .filter_map(|name| match RecoveryObjectName::parse(name) {
                Some(RecoveryObjectName::Root { storage_id, .. })
                | Some(RecoveryObjectName::Part { storage_id, .. }) => Some(storage_id),
                _ => None,
            })
            .collect()
    }

    /// Paths of a candidate list.
    fn paths(list: Option<&Vec<Candidate>>) -> Vec<&Path> {
        list.map(|l| l.iter().map(|c| c.path.as_path()).collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORAGE: &str = "0193a5b0-7c00-7000-8000-0000000000a1";
    const CHUNK: &str = "ec63a2a186208375886a9579831148aab0d2ebe843ee5e840b82d74a437093f2";

    /// Writes `contents` at `dir/rel`, creating parent folders.
    fn put(dir: &Path, rel: &str, contents: &[u8]) -> PathBuf {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, contents).expect("write");
        path
    }

    /// `name (1)` and `name(12)` are duplicates of `name`; other parentheses are not.
    #[test]
    fn strips_download_duplicate_suffixes() {
        assert_eq!(strip_duplicate_suffix("abc (1)"), ("abc", true));
        assert_eq!(strip_duplicate_suffix("abc(12)"), ("abc", true));
        assert_eq!(strip_duplicate_suffix("abc"), ("abc", false));
        assert_eq!(strip_duplicate_suffix("abc (x)"), ("abc (x)", false));
        assert_eq!(strip_duplicate_suffix("(1)"), ("(1)", false));
        assert_eq!(
            strip_duplicate_suffix("abc (12345)"),
            ("abc (12345)", false)
        );
    }

    /// The recognised names, their duplicates, and what is ignored.
    #[test]
    fn classifies_names() {
        let root = format!("recovery-v1-{STORAGE}-0-root");
        let part = format!("recovery-v1-{STORAGE}-2-007");
        assert_eq!(
            classify("recovery-key-v1"),
            Some((ObjectClass::Keyfile, false))
        );
        assert_eq!(
            classify("recovery-key-v1 (2)"),
            Some((ObjectClass::Keyfile, true))
        );
        assert_eq!(
            classify(&root),
            Some((ObjectClass::Index(root.clone()), false))
        );
        assert_eq!(
            classify(&format!("{part} (1)")),
            Some((ObjectClass::Index(part.clone()), true))
        );
        assert_eq!(
            classify(CHUNK),
            Some((ObjectClass::Chunk(CHUNK.into()), false))
        );
        // Uppercase hex, short names, HOW-TO and unrelated files are ignored.
        assert_eq!(classify(&CHUNK.to_uppercase()), None);
        assert_eq!(classify(&CHUNK[1..]), None);
        assert_eq!(classify("HOW-TO-RECOVER.txt"), None);
        assert_eq!(classify("desktop.ini"), None);
    }

    /// A download split into two folders, one nested several levels deep, is
    /// found as one set of objects; duplicates sort after exact names.
    #[test]
    fn finds_objects_in_split_and_nested_folders() {
        let a = tempfile::tempdir().expect("tempdir");
        let b = tempfile::tempdir().expect("tempdir");
        put(a.path(), "user/recovery-key-v1", b"k");
        put(a.path(), &format!("user/{CHUNK} (1)"), b"dup");
        put(b.path(), &format!("x/y/z/{CHUNK}"), b"orig");
        put(b.path(), &format!("x/recovery-v1-{STORAGE}-1-root"), b"r");

        let d = Discovery::scan(&[a.path().into(), b.path().into()]).expect("scan");
        assert_eq!(d.keyfiles().len(), 1);
        let chunks = d.chunk_candidates(CHUNK);
        assert_eq!(chunks.len(), 2);
        assert!(chunks[0].ends_with(CHUNK), "exact name first: {chunks:?}");
        assert_eq!(
            d.storage_ids().into_iter().collect::<Vec<_>>(),
            vec![Uuid::parse_str(STORAGE).expect("uuid")]
        );
    }

    /// The same folder given twice (or a folder and its sub-folder) does not
    /// produce duplicate candidates.
    #[test]
    fn overlapping_from_folders_are_scanned_once() {
        let a = tempfile::tempdir().expect("tempdir");
        put(a.path(), &format!("sub/{CHUNK}"), b"c");
        let d = Discovery::scan(&[a.path().into(), a.path().join("sub"), a.path().into()])
            .expect("scan");
        assert_eq!(d.chunk_candidates(CHUNK).len(), 1);
    }

    /// A symlink loop inside the folder ends the walk normally, and a link to
    /// a folder outside is not followed.
    #[cfg(unix)]
    #[test]
    fn does_not_follow_symlinks() {
        let a = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("tempdir");
        put(outside.path(), CHUNK, b"outside");
        put(a.path(), "inner/recovery-key-v1", b"k");
        std::os::unix::fs::symlink(a.path(), a.path().join("inner/loop")).expect("symlink");
        std::os::unix::fs::symlink(outside.path(), a.path().join("escape")).expect("symlink");

        let d = Discovery::scan(&[a.path().into()]).expect("scan");
        assert_eq!(d.keyfiles().len(), 1);
        assert!(
            d.chunk_candidates(CHUNK).is_empty(),
            "outside chunk not found"
        );
        assert_eq!(d.symlinks_skipped, 2);
    }

    /// Folders deeper than [`MAX_DEPTH`] are counted, not searched.
    #[test]
    fn depth_is_bounded() {
        let a = tempfile::tempdir().expect("tempdir");
        let deep = (0..=MAX_DEPTH)
            .map(|i| format!("d{i}"))
            .collect::<Vec<_>>()
            .join("/");
        put(a.path(), &format!("{deep}/{CHUNK}"), b"c");
        let d = Discovery::scan(&[a.path().into()]).expect("scan");
        assert!(d.chunk_candidates(CHUNK).is_empty());
        assert_eq!(d.too_deep, 1);
    }

    /// A missing folder and a file given as `--from` are fatal folder errors.
    #[test]
    fn missing_or_file_from_is_fatal() {
        let a = tempfile::tempdir().expect("tempdir");
        let file = put(a.path(), "file.txt", b"x");
        assert!(matches!(
            Discovery::scan(&[a.path().join("missing")]),
            Err(FatalError::Folder { .. })
        ));
        assert!(matches!(
            Discovery::scan(&[file]),
            Err(FatalError::Folder { .. })
        ));
    }

    /// An empty folder is scanned fine and reports nothing found.
    #[test]
    fn empty_folder_is_empty() {
        let a = tempfile::tempdir().expect("tempdir");
        let d = Discovery::scan(&[a.path().into()]).expect("scan");
        assert!(d.is_empty());
    }

    /// Copies inside a folder named after the account come first.
    #[test]
    fn prefers_the_accounts_own_folder() {
        let a = tempfile::tempdir().expect("tempdir");
        let user = Uuid::now_v7();
        put(a.path(), &format!("aaa-other/{CHUNK}"), b"other");
        put(a.path(), &format!("{user}/{CHUNK}"), b"mine");
        let mut d = Discovery::scan(&[a.path().into()]).expect("scan");
        d.prefer_user(user);
        let first = d.chunk_candidates(CHUNK)[0].to_path_buf();
        assert_eq!(fs::read(first).expect("read"), b"mine");
    }
}
