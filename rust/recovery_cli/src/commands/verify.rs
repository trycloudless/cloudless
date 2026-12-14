//! `verify`: reads every chunk of the selected versions the way a restore
//! does (decrypt, decompress, check the id) and counts ok / missing / corrupt.
//! Writes nothing.

use std::collections::HashMap;

use cloudless_core::{adapters::zstd_compressor::ZstdCompressor, domain::chunk_codec::ChunkCodec};

use crate::{
    args::VerifyArgs,
    catalog::{FilePick, Selection, pick},
    commands::{Terminal, file_label, open_backup, version_suffix},
    error::FatalError,
    exit::ExitStatus,
    storage::{ChunkCheck, check_chunk, chunk_object_name},
};

/// Totals over distinct chunks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChunkTotals {
    pub ok: usize,
    pub missing: usize,
    pub corrupt: usize,
}

impl ChunkTotals {
    /// Counts one check result.
    fn add(&mut self, check: &ChunkCheck) {
        match check {
            ChunkCheck::Ok(_) => self.ok += 1,
            ChunkCheck::Missing => self.missing += 1,
            ChunkCheck::Corrupt(_) => self.corrupt += 1,
        }
    }
}

/// Verifies the selected versions. Exit 0 only when every chunk is ok and
/// every file could be checked.
pub(super) fn run(args: &VerifyArgs, term: &mut Terminal<'_>) -> Result<ExitStatus, FatalError> {
    let backup = open_backup(&args.source, term)?;
    let catalog = &backup.catalog;
    let selection = Selection::from(args.selection);
    let style = term.style;
    let codec =
        ChunkCodec::new(&backup.account.dek).map_err(|e| FatalError::Crypto(e.to_string()))?;
    let compressor = ZstdCompressor::new(4);

    // Each distinct chunk is read once: (storage position, chunk position).
    let mut checked: HashMap<(usize, u32), ChunkCheck> = HashMap::new();
    let mut totals = ChunkTotals::default();
    let mut failed_files = backup.storage_failures;
    let mut good_versions = 0usize;

    writeln!(term.out)?;
    for file in &catalog.files {
        let FilePick::Versions(picked) = pick(&file.versions, selection) else {
            continue;
        };
        let label = file_label(catalog, file);
        if let Err(reason) = &file.relative {
            failed_files += 1;
            writeln!(term.out, "{} {label}: {reason}", style.fail("FAIL"))?;
            continue;
        }
        let Some(storage) = catalog.storages.get(file.storage) else {
            failed_files += 1;
            continue;
        };
        for p in picked {
            let (mut missing, mut corrupt) = (0usize, 0usize);
            for chunk_ref in &p.version.chunk_refs {
                let check = checked
                    .entry((file.storage, *chunk_ref))
                    .or_insert_with(|| {
                        let check = match usize::try_from(*chunk_ref)
                            .ok()
                            .and_then(|r| storage.chunks.get(r))
                        {
                            Some(chunk) => {
                                let candidates =
                                    backup.discovery.chunk_candidates(chunk_object_name(chunk));
                                check_chunk(&codec, &compressor, &candidates, chunk)
                            }
                            None => {
                                ChunkCheck::Corrupt("the index references a missing chunk".into())
                            }
                        };
                        totals.add(&check);
                        check
                    });
                match check {
                    ChunkCheck::Ok(_) => {}
                    ChunkCheck::Missing => missing += 1,
                    ChunkCheck::Corrupt(_) => corrupt += 1,
                }
            }
            let suffix = if p.latest {
                String::new()
            } else {
                version_suffix(p.version.version)
            };
            if missing + corrupt == 0 {
                good_versions += 1;
            } else {
                failed_files += 1;
                writeln!(
                    term.out,
                    "{} {label}{suffix}: {missing} chunk(s) missing, {corrupt} corrupt",
                    style.fail("FAIL")
                )?;
            }
        }
    }

    writeln!(term.out)?;
    writeln!(
        term.out,
        "Chunks: {} ok, {} missing, {} corrupt.",
        totals.ok, totals.missing, totals.corrupt
    )?;
    writeln!(
        term.out,
        "Versions: {good_versions} complete, {failed_files} failed."
    )?;
    let status = ExitStatus::from_failures(failed_files + totals.missing + totals.corrupt);
    if status == ExitStatus::Success {
        writeln!(term.out, "{}", style.ok("Everything checked is intact."))?;
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// Each result kind lands in its own counter.
    #[test]
    fn totals_count_each_kind() {
        let mut totals = ChunkTotals::default();
        totals.add(&ChunkCheck::Ok(PathBuf::from("a")));
        totals.add(&ChunkCheck::Missing);
        totals.add(&ChunkCheck::Corrupt("bad".into()));
        totals.add(&ChunkCheck::Ok(PathBuf::from("b")));
        assert_eq!(
            totals,
            ChunkTotals {
                ok: 2,
                missing: 1,
                corrupt: 1
            }
        );
    }
}
