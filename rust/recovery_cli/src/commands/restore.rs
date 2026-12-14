//! `restore`: writes the selected versions under
//! `<out>/<device>/<folder>/<relative path>` with the app's own restore code
//! (`restore_file` + `LocalFsRestoreFileWriter`) over a read-only
//! [`RecoveryDirStorage`].
//!
//! A file with a missing or damaged chunk fails; there is no fallback to an
//! older version. Nothing is overwritten: a taken name gets ` (n)`.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use api_types::restore_file_info::RestoreChunkInfo;
use cloudless_core::{
    adapters::{
        local_fs_restore_file_writer::LocalFsRestoreFileWriter, zstd_compressor::ZstdCompressor,
    },
    applications::restore::restore_file::restore_file,
    domain::{chunk_codec::ChunkCodec, dek::Dek, recovery_index::IndexChunk},
};
use tokio_util::sync::CancellationToken;

use crate::{
    args::RestoreArgs,
    catalog::{FileEntry, FilePick, Selection, pick},
    commands::{Backup, Terminal, file_label, format_time, open_backup, version_suffix},
    discovery::Discovery,
    error::FatalError,
    exit::ExitStatus,
    output::format_bytes,
    paths::DestinationPlanner,
    storage::{ChunkCheck, RecoveryDirStorage, check_chunk, chunk_object_name},
};

/// What is not carried over by a restore; printed in every summary.
pub(crate) const NOT_RESTORED: &str =
    "Not restored: file permissions, modification times, symbolic links and empty folders.";

/// True when `file` is selected by `--match` (case-insensitive substring of
/// the original path). Without `--match` every file is selected; a file whose
/// name could not be decrypted matches nothing.
pub(crate) fn matches(file: &FileEntry, needle: Option<&str>) -> bool {
    match needle {
        None => true,
        Some(needle) => file
            .name
            .as_deref()
            .is_some_and(|name| name.to_lowercase().contains(&needle.to_lowercase())),
    }
}

/// Maps each chunk of a version to a local file.
///
/// A chunk with no file fails the version (`missing`). With several copies
/// (`name (1)` downloads) the first one that reads correctly is used; with a
/// single copy, `restore_file` itself verifies it.
fn resolve_chunks(
    discovery: &Discovery,
    codec: &ChunkCodec,
    compressor: &ZstdCompressor,
    chunks: &[&IndexChunk],
) -> Result<HashMap<String, PathBuf>, String> {
    let mut objects = HashMap::new();
    let (mut missing, mut corrupt) = (0usize, 0usize);
    for chunk in chunks {
        let name = chunk_object_name(chunk);
        let candidates = discovery.chunk_candidates(name);
        let chosen = match candidates.as_slice() {
            [] => None,
            [only] => Some(only.to_path_buf()),
            several => match check_chunk(codec, compressor, several, chunk) {
                ChunkCheck::Ok(path) => Some(path),
                ChunkCheck::Missing => None,
                ChunkCheck::Corrupt(_) => {
                    corrupt += 1;
                    continue;
                }
            },
        };
        match chosen {
            Some(path) => {
                objects.insert(name.to_string(), path);
            }
            None => missing += 1,
        }
    }
    if missing + corrupt > 0 {
        return Err(format!("{missing} chunk(s) missing, {corrupt} corrupt"));
    }
    Ok(objects)
}

/// Restores one version to `dest` with the app's restore code; any chunk or
/// write error fails the whole file and leaves no partial file.
async fn restore_one(
    storage: RecoveryDirStorage,
    infos: Vec<RestoreChunkInfo>,
    dest: PathBuf,
    dek: Dek,
) -> Result<(), String> {
    let mut rx = restore_file(
        storage,
        LocalFsRestoreFileWriter,
        infos,
        dest,
        dek,
        CancellationToken::new(),
    );
    while let Some(result) = rx.recv().await {
        result.map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Counts for the summary.
#[derive(Debug, Default)]
struct Totals {
    restored: usize,
    failed: usize,
    skipped_bin: usize,
    bytes: u64,
}

/// Restores the selected files into `--out`.
pub(super) fn run(args: &RestoreArgs, term: &mut Terminal<'_>) -> Result<ExitStatus, FatalError> {
    let backup = open_backup(&args.source, term)?;
    let mut planner = DestinationPlanner::new(&args.out).map_err(|source| FatalError::Output {
        path: args.out.clone(),
        source,
    })?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(FatalError::Runtime)?;
    let codec =
        ChunkCodec::new(&backup.account.dek).map_err(|e| FatalError::Crypto(e.to_string()))?;
    let compressor = ZstdCompressor::new(4);
    let selection = Selection::from(args.selection);
    let style = term.style;
    let mut totals = Totals {
        failed: backup.storage_failures,
        ..Totals::default()
    };
    writeln!(term.out, "Restoring into {}", planner.root().display())?;
    writeln!(term.out)?;

    let catalog = &backup.catalog;
    for file in catalog
        .files
        .iter()
        .filter(|f| matches(f, args.match_text.as_deref()))
    {
        let picked = match pick(&file.versions, selection) {
            FilePick::Versions(picked) => picked,
            FilePick::BinOnly => {
                totals.skipped_bin += 1;
                continue;
            }
        };
        let label = file_label(catalog, file);
        for p in picked {
            let suffix = (!p.latest).then(|| version_suffix(p.version.version));
            let shown = format!("{label}{}", suffix.as_deref().unwrap_or(""));
            match restore_version(
                &backup,
                &mut planner,
                &runtime,
                &codec,
                &compressor,
                file,
                p.version,
                suffix.as_deref(),
            ) {
                Ok(dest) => {
                    totals.restored += 1;
                    totals.bytes += p.version.size;
                    writeln!(
                        term.out,
                        "{} {}",
                        style.ok("restored"),
                        relative_to(&dest, planner.root())
                    )?;
                }
                Err(reason) => {
                    totals.failed += 1;
                    writeln!(term.out, "{} {shown}: {reason}", style.fail("FAIL"))?;
                }
            }
        }
    }

    writeln!(term.out)?;
    writeln!(
        term.out,
        "Restored {} file(s) ({}), failed {}, skipped {} (in the bin; add --include-bin).",
        totals.restored,
        format_bytes(totals.bytes),
        totals.failed,
        totals.skipped_bin
    )?;
    for storage in &catalog.storages {
        writeln!(
            term.out,
            "Index of storage {} from {}.",
            storage.storage_id,
            format_time(storage.generated_at)
        )?;
    }
    writeln!(term.out, "{NOT_RESTORED}")?;
    Ok(ExitStatus::from_failures(totals.failed))
}

/// Restores one version of one file and returns where it was written.
#[allow(clippy::too_many_arguments)]
fn restore_version(
    backup: &Backup,
    planner: &mut DestinationPlanner,
    runtime: &tokio::runtime::Runtime,
    codec: &ChunkCodec,
    compressor: &ZstdCompressor,
    file: &FileEntry,
    version: &crate::catalog::VersionEntry,
    suffix: Option<&str>,
) -> Result<PathBuf, String> {
    let catalog = &backup.catalog;
    let relative = file.relative.as_deref().map_err(Clone::clone)?;
    let storage = catalog
        .storages
        .get(file.storage)
        .ok_or("unknown storage")?;
    let infos = catalog.chunk_infos(file, version)?;
    let chunks: Vec<&IndexChunk> = version
        .chunk_refs
        .iter()
        .filter_map(|r| usize::try_from(*r).ok().and_then(|r| storage.chunks.get(r)))
        .collect();
    let objects = resolve_chunks(&backup.discovery, codec, compressor, &chunks)?;
    let (device, config) = catalog.folders_of(file);
    let dest = planner
        .plan(&[&device, &config], relative, suffix)
        .map_err(|e| e.to_string())?;
    runtime.block_on(restore_one(
        RecoveryDirStorage::new(objects),
        infos,
        dest.clone(),
        backup.account.dek.clone(),
    ))?;
    Ok(dest)
}

/// `path` relative to `root` for display, else the full path.
fn relative_to(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    /// A file with the given decrypted name.
    fn file(name: Option<&str>) -> FileEntry {
        FileEntry {
            storage: 0,
            config_id: Uuid::nil(),
            device_id: Uuid::nil(),
            name: name.map(str::to_string),
            relative: Ok("x".into()),
            versions: vec![],
        }
    }

    /// --match is a case-insensitive substring of the original path; an
    /// undecryptable name matches only when there is no --match.
    #[test]
    fn match_is_case_insensitive_substring() {
        let report = file(Some("/home/me/Docs/Report.PDF"));
        assert!(matches(&report, None));
        assert!(matches(&report, Some("report.pdf")));
        assert!(matches(&report, Some("DOCS/rep")));
        assert!(!matches(&report, Some("invoice")));
        assert!(matches(&file(None), None));
        assert!(!matches(&file(None), Some("x")));
    }

    /// Output paths are shown relative to --out.
    #[test]
    fn display_paths_are_relative_to_out() {
        let root = Path::new("/out");
        assert_eq!(relative_to(Path::new("/out/d/c/a.txt"), root), "d/c/a.txt");
        assert_eq!(relative_to(Path::new("/elsewhere"), root), "/elsewhere");
    }

    /// The summary names everything that is not restored.
    #[test]
    fn not_restored_line_lists_the_limits() {
        for word in [
            "permissions",
            "modification times",
            "symbolic links",
            "empty folders",
        ] {
            assert!(NOT_RESTORED.contains(word));
        }
    }
}
