//! Output paths under `--out`.
//!
//! File names come from the decrypted index, which comes from untrusted
//! storage. Every name goes through these rules before anything is written:
//!
//! 1. `\` becomes `/`, the backed-up source folder is removed from the front
//!    (whole path components only), then a Windows drive (`C:`) or `\\?\`
//!    prefix and leading slashes are removed.
//! 2. The result must pass
//!    [`cloudless_core::domain::restore_path::validate_relative_restore_path`]
//!    (no `..`, `.`, empty segments or NUL). Traversal is refused, not repaired.
//! 3. Device and folder names are sanitised into single path components and
//!    made unique (case-insensitively) with a short id suffix.
//! 4. [`DestinationPlanner`] creates each folder itself and refuses to pass
//!    through a symbolic link or a non-folder, so nothing is written outside
//!    `--out`, even through links that already exist inside it.
//! 5. An existing file is never overwritten: ` (1)`, ` (2)`, ... is added
//!    before the extension. Names that differ only in case also get a suffix,
//!    so the result is the same on case-sensitive and case-insensitive disks.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

use cloudless_core::domain::restore_path::validate_relative_restore_path;
use uuid::Uuid;

/// Most ` (n)` suffixes tried before giving up on a name.
const MAX_SUFFIX: u32 = 10_000;

/// Why a file has no safe output path.
#[derive(Debug, thiserror::Error)]
pub enum PathError {
    /// The decrypted name escapes its folder (`..`), is empty or has a NUL.
    /// The message does not repeat the name; the caller prints it once.
    #[error("unsafe path in the index (refused)")]
    Unsafe,
    /// A folder on the way is a symbolic link or a file.
    #[error("{0} is a link or a file, not a folder; refusing to write through it")]
    NotAFolder(PathBuf),
    /// No free name was found.
    #[error("no free file name found")]
    NoFreeName,
    /// File system error.
    #[error("{0}")]
    Io(#[from] io::Error),
}

/// Replaces `\` with `/` and removes a `\\?\` long-path prefix.
fn normalise_separators(path: &str) -> String {
    let path = path.replace('\\', "/");
    match path.strip_prefix("//?/") {
        Some(rest) => rest.to_string(),
        None => path,
    }
}

/// Removes a leading `X:` drive prefix.
fn strip_drive(path: &str) -> &str {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &path[2..]
    } else {
        path
    }
}

/// True when `path` looks like a Windows path (`C:/...` after normalising).
fn has_drive(path: &str) -> bool {
    strip_drive(path).len() != path.len()
}

/// Removes `source_dir` from the front of `name` if it is a whole-component
/// prefix (`/a/b` is a prefix of `/a/b/c` but not of `/a/bc`). Windows paths
/// compare case-insensitively.
fn strip_source_dir<'a>(name: &'a str, source_dir: &str) -> &'a str {
    let dir = source_dir.trim_end_matches('/');
    if dir.is_empty() {
        return name;
    }
    let matches = if has_drive(dir) {
        name.len() > dir.len()
            && name.is_char_boundary(dir.len())
            && name[..dir.len()].eq_ignore_ascii_case(dir)
    } else {
        name.starts_with(dir)
    };
    if matches && name[dir.len()..].starts_with('/') {
        &name[dir.len()..]
    } else {
        name
    }
}

/// The path of a file relative to its backed-up folder, normalised to `/`
/// and checked. `source_dir` is `None` when the folder could not be decrypted.
pub fn relative_restore_path(name: &str, source_dir: Option<&str>) -> Result<String, PathError> {
    let name = normalise_separators(name);
    let source = source_dir.map(normalise_separators);
    let relative = match &source {
        Some(dir) => strip_source_dir(&name, dir),
        None => name.as_str(),
    };
    let relative = strip_drive(relative).trim_start_matches('/');
    // Collapse `a//b` (a harmless artefact of some paths) before validating.
    let collapsed = relative
        .split('/')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    validate_relative_restore_path(&collapsed).map_err(|_| PathError::Unsafe)?;
    Ok(collapsed)
}

/// Windows device names that cannot be file names on Windows.
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Makes `name` safe as one path component on every platform: separators,
/// `<>:"|?*` and control characters become `_`, leading and trailing spaces
/// and dots are removed, Windows device names get a `_` prefix. An empty
/// result becomes `fallback`.
pub fn sanitize_component(name: &str, fallback: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = replaced.trim_matches(|c: char| c == ' ' || c == '.');
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
        return format!("_{trimmed}");
    }
    trimmed.to_string()
}

/// Sanitises one segment of a file's relative path for the host platform.
/// On Unix only `/` and NUL are illegal and both are already refused, so the
/// name is kept byte for byte; on Windows the full rules apply.
fn host_segment(segment: &str) -> String {
    if cfg!(windows) {
        sanitize_component(segment, "_")
    } else {
        segment.to_string()
    }
}

/// Last eight hex characters of an id: the random part of a v7 UUID.
fn short_id(id: Uuid) -> String {
    let simple = id.simple().to_string();
    simple[simple.len() - 8..].to_string()
}

/// Gives every `(id, label)` a sanitised, unique folder name. Labels that clash
/// (case-insensitively, after sanitising) all get ` (<short id>)` appended.
pub fn unique_names(items: &[(Uuid, String)], fallback: &str) -> HashMap<Uuid, String> {
    let sanitized: Vec<(Uuid, String)> = items
        .iter()
        .map(|(id, label)| (*id, sanitize_component(label, fallback)))
        .collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (_, name) in &sanitized {
        *counts.entry(name.to_lowercase()).or_default() += 1;
    }
    sanitized
        .into_iter()
        .map(|(id, name)| {
            if counts.get(&name.to_lowercase()).copied().unwrap_or(0) > 1 {
                (id, format!("{name} ({})", short_id(id)))
            } else {
                (id, name)
            }
        })
        .collect()
}

/// `report.pdf` + ` (v2)` → `report (v2).pdf`; `.bashrc` → `.bashrc (v2)`;
/// `archive.tar.gz` → `archive.tar (v2).gz`.
pub fn with_suffix(file_name: &str, suffix: &str) -> String {
    match file_name.rfind('.') {
        Some(dot) if dot > 0 => format!("{}{suffix}{}", &file_name[..dot], &file_name[dot..]),
        _ => format!("{file_name}{suffix}"),
    }
}

/// Chooses and prepares output paths under one root.
#[derive(Debug)]
pub struct DestinationPlanner {
    root: PathBuf,
    /// Lowercased paths already handed out in this run.
    used: HashSet<String>,
}

impl DestinationPlanner {
    /// Creates `out` if needed and resolves it. Links in `out` itself are the
    /// user's choice; links below it are refused by [`Self::plan`].
    pub fn new(out: &Path) -> io::Result<Self> {
        fs::create_dir_all(out)?;
        let root = fs::canonicalize(out)?;
        if !fs::metadata(&root)?.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, "not a folder"));
        }
        Ok(Self {
            root,
            used: HashSet::new(),
        })
    }

    /// The resolved output root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns a new, free path for `folders/relative` (with `version_suffix`
    /// such as ` (v2)` added to the file name), after creating its folders.
    ///
    /// `folders` are already-sanitised components (device, config). The file
    /// does not exist yet; neither does its `.cloudless.tmp` sibling.
    pub fn plan(
        &mut self,
        folders: &[&str],
        relative: &str,
        version_suffix: Option<&str>,
    ) -> Result<PathBuf, PathError> {
        validate_relative_restore_path(relative).map_err(|_| PathError::Unsafe)?;
        let mut segments: Vec<String> = folders.iter().map(|f| f.to_string()).collect();
        segments.extend(relative.split('/').map(host_segment));
        let Some(file_name) = segments.pop() else {
            return Err(PathError::Unsafe);
        };
        if segments
            .iter()
            .chain([&file_name])
            .any(|s| s.is_empty() || s == "." || s == "..")
        {
            return Err(PathError::Unsafe);
        }
        let parent = self.ensure_folders(&segments)?;
        let base = match version_suffix {
            Some(suffix) => with_suffix(&file_name, suffix),
            None => file_name,
        };
        for n in 0..=MAX_SUFFIX {
            let candidate_name = if n == 0 {
                base.clone()
            } else {
                with_suffix(&base, &format!(" ({n})"))
            };
            let candidate = parent.join(&candidate_name);
            let key = candidate.to_string_lossy().to_lowercase();
            if self.used.contains(&key)
                || occupied(&candidate)?
                || occupied(&temp_sibling(&candidate))?
            {
                continue;
            }
            self.used.insert(key);
            return Ok(candidate);
        }
        Err(PathError::NoFreeName)
    }

    /// Creates `segments` below the root one at a time, refusing links and files.
    fn ensure_folders(&self, segments: &[String]) -> Result<PathBuf, PathError> {
        let mut current = self.root.clone();
        for segment in segments {
            current.push(segment);
            match fs::symlink_metadata(&current) {
                Ok(meta) if meta.file_type().is_dir() => {}
                Ok(_) => return Err(PathError::NotAFolder(current)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => match fs::create_dir(&current) {
                    Ok(()) => {}
                    // Created meanwhile: check it again rather than trusting it.
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        let meta = fs::symlink_metadata(&current)?;
                        if !meta.file_type().is_dir() {
                            return Err(PathError::NotAFolder(current));
                        }
                    }
                    Err(e) => return Err(e.into()),
                },
                Err(e) => return Err(e.into()),
            }
        }
        Ok(current)
    }
}

/// True when anything (file, folder, link, even a dangling link) is at `path`.
fn occupied(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The temp file the restore writer uses for `dest` (`<dest>.cloudless.tmp`).
fn temp_sibling(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_os_string();
    name.push(".cloudless.tmp");
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The common case: the source folder is removed and the rest kept.
    #[test]
    fn strips_the_source_folder() {
        assert_eq!(
            relative_restore_path("/Users/me/Docs/tax/2025.pdf", Some("/Users/me/Docs")).unwrap(),
            "tax/2025.pdf"
        );
        // Trailing slash on the source folder makes no difference.
        assert_eq!(
            relative_restore_path("/Users/me/Docs/a.txt", Some("/Users/me/Docs/")).unwrap(),
            "a.txt"
        );
    }

    /// `/a/b` is not a prefix of `/a/bc/x`: the strip works on whole components.
    #[test]
    fn source_prefix_is_component_aware() {
        assert_eq!(
            relative_restore_path("/a/bc/x.txt", Some("/a/b")).unwrap(),
            "a/bc/x.txt"
        );
    }

    /// Windows names: backslashes, drive letters (any case), `\\?\` prefixes.
    #[test]
    fn handles_windows_paths_and_drive_letters() {
        assert_eq!(
            relative_restore_path(r"C:\Users\me\Docs\tax\a.pdf", Some(r"c:\users\me\Docs"))
                .unwrap(),
            "tax/a.pdf"
        );
        assert_eq!(
            relative_restore_path(r"D:\other\file.txt", Some(r"C:\Users\me")).unwrap(),
            "other/file.txt"
        );
        assert_eq!(
            relative_restore_path(r"\\?\C:\Users\me\x.txt", Some(r"C:\Users\me")).unwrap(),
            "x.txt"
        );
    }

    /// A file outside its source folder is kept under the folder, relative.
    #[test]
    fn absolute_names_become_relative() {
        assert_eq!(
            relative_restore_path("/etc/passwd", Some("/Users/me")).unwrap(),
            "etc/passwd"
        );
        assert_eq!(relative_restore_path("/x//y.txt", None).unwrap(), "x/y.txt");
    }

    /// Traversal in every spelling is refused, not repaired.
    #[test]
    fn refuses_traversal() {
        for name in [
            "../../x",
            "/Users/me/Docs/../../etc/x",
            r"C:\..\x",
            r"..\..\x",
            "/Users/me/Docs/./x",
            "a/\0/b",
            "",
            "/",
            "C:",
        ] {
            assert!(
                matches!(
                    relative_restore_path(name, Some("/Users/me/Docs")),
                    Err(PathError::Unsafe)
                ),
                "{name:?} must be refused"
            );
        }
    }

    /// Device and folder labels become one safe component each.
    #[test]
    fn sanitises_names() {
        assert_eq!(sanitize_component("Work laptop", "device"), "Work laptop");
        assert_eq!(sanitize_component("a/b\\c:d*e?", "device"), "a_b_c_d_e_");
        assert_eq!(sanitize_component("  ..  ", "device"), "device");
        assert_eq!(sanitize_component("..", "config"), "config");
        assert_eq!(sanitize_component("con", "x"), "_con");
        assert_eq!(sanitize_component("NUL.txt", "x"), "_NUL.txt");
        assert_eq!(sanitize_component("tab\there", "x"), "tab_here");
    }

    /// Clashing labels (also by case, also after sanitising) get id suffixes;
    /// unique labels stay as they are.
    #[test]
    fn unique_names_add_id_suffixes_on_collision() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let c = Uuid::now_v7();
        let names = unique_names(
            &[
                (a, "Laptop".into()),
                (b, "laptop".into()),
                (c, "Desktop".into()),
            ],
            "device",
        );
        assert_eq!(names[&c], "Desktop");
        assert_eq!(names[&a], format!("Laptop ({})", short_id(a)));
        assert_eq!(names[&b], format!("laptop ({})", short_id(b)));
        assert_ne!(names[&a].to_lowercase(), names[&b].to_lowercase());
    }

    /// Suffixes go before the extension.
    #[test]
    fn suffix_goes_before_the_extension() {
        assert_eq!(with_suffix("report.pdf", " (v2)"), "report (v2).pdf");
        assert_eq!(with_suffix(".bashrc", " (1)"), ".bashrc (1)");
        assert_eq!(with_suffix("Makefile", " (1)"), "Makefile (1)");
    }

    /// An existing file is never reused; the next free ` (n)` name is chosen.
    #[test]
    fn never_overwrites_existing_files() {
        let out = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(out.path().join("dev/cfg")).expect("mkdir");
        fs::write(out.path().join("dev/cfg/a.txt"), b"keep").expect("write");
        let mut planner = DestinationPlanner::new(out.path()).expect("planner");
        let path = planner.plan(&["dev", "cfg"], "a.txt", None).expect("plan");
        assert_eq!(path.file_name().unwrap(), "a (1).txt");
        assert_eq!(fs::read(out.path().join("dev/cfg/a.txt")).unwrap(), b"keep");
    }

    /// Names that differ only by case get distinct files on every disk.
    #[test]
    fn case_insensitive_collisions_get_a_suffix() {
        let out = tempfile::tempdir().expect("tempdir");
        let mut planner = DestinationPlanner::new(out.path()).expect("planner");
        let first = planner.plan(&["d"], "Readme.md", None).expect("plan");
        let second = planner.plan(&["d"], "README.md", None).expect("plan");
        assert_eq!(first.file_name().unwrap(), "Readme.md");
        assert_eq!(second.file_name().unwrap(), "README (1).md");
    }

    /// Version suffixes are added to the name, then collisions on top.
    #[test]
    fn version_suffix_is_applied() {
        let out = tempfile::tempdir().expect("tempdir");
        let mut planner = DestinationPlanner::new(out.path()).expect("planner");
        let path = planner
            .plan(&["d"], "x/report.pdf", Some(" (v2)"))
            .expect("plan");
        assert!(path.ends_with("d/x/report (v2).pdf"));
        assert!(path.parent().unwrap().is_dir(), "folders are created");
    }

    /// A symbolic link inside `--out` that points outside is never followed.
    #[cfg(unix)]
    #[test]
    fn refuses_to_write_through_symlinks() {
        let out = tempfile::tempdir().expect("tempdir");
        let elsewhere = tempfile::tempdir().expect("tempdir");
        std::os::unix::fs::symlink(elsewhere.path(), out.path().join("dev")).expect("symlink");
        let mut planner = DestinationPlanner::new(out.path()).expect("planner");
        let result = planner.plan(&["dev", "cfg"], "a.txt", None);
        assert!(matches!(result, Err(PathError::NotAFolder(_))));
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    }

    /// A dangling link at the file's own name counts as taken.
    #[cfg(unix)]
    #[test]
    fn dangling_link_at_the_file_name_is_not_reused() {
        let out = tempfile::tempdir().expect("tempdir");
        fs::create_dir(out.path().join("d")).expect("mkdir");
        std::os::unix::fs::symlink("/nonexistent/target", out.path().join("d/a.txt"))
            .expect("symlink");
        let mut planner = DestinationPlanner::new(out.path()).expect("planner");
        let path = planner.plan(&["d"], "a.txt", None).expect("plan");
        assert_eq!(path.file_name().unwrap(), "a (1).txt");
    }

    /// A traversal that reaches the planner directly is refused too.
    #[test]
    fn planner_refuses_unsafe_relative_paths() {
        let out = tempfile::tempdir().expect("tempdir");
        let mut planner = DestinationPlanner::new(out.path()).expect("planner");
        assert!(matches!(
            planner.plan(&["d"], "../x", None),
            Err(PathError::Unsafe)
        ));
        assert!(matches!(
            planner.plan(&[".."], "x", None),
            Err(PathError::Unsafe)
        ));
    }
}
