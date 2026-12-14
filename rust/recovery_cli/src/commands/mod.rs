//! The three commands and the open flow they share.
//!
//! Every command first finds the objects in the `--from` folders, reads the
//! recovery key, unlocks the account and opens one index per storage
//! ([`open_backup`]). What it prints there (index time, skipped slots,
//! skipped versions) is the same for all three commands.

mod list;
mod restore;
mod verify;

use std::io::{self, Write};

use chrono::{DateTime, Utc};
use cloudless_core::domain::recovery_index::RecoveryIndexBody;
use cloudless_core::domain::recovery_index::Slot;
use zeroize::Zeroizing;

use crate::{
    args::{Cli, Command, SelectionArgs, SourceArgs},
    catalog::{Catalog, FileEntry, Selection},
    discovery::Discovery,
    error::FatalError,
    exit::ExitStatus,
    index::{Account, StorageIndex, open_account, open_storage},
    key::{parse_key, read_key_file},
    output::Style,
};

/// Reads the recovery key from the terminal without echo.
pub type KeyPrompt<'a> = &'a dyn Fn() -> io::Result<Zeroizing<String>>;

/// Where a command writes and how it asks for the key.
pub struct Terminal<'a> {
    /// Results and progress (stdout).
    pub out: &'a mut dyn Write,
    /// Fatal errors (stderr).
    pub err: &'a mut dyn Write,
    pub style: Style,
    /// Used only when `--key-file` is not given.
    pub prompt: KeyPrompt<'a>,
}

/// Runs one command and returns its exit status. Fatal errors are printed to
/// `term.err`; they never contain the key or a decrypted name.
pub fn run(cli: Cli, term: &mut Terminal<'_>) -> ExitStatus {
    let result = match cli.command {
        Command::List(args) => list::run(&args, term),
        Command::Verify(args) => verify::run(&args, term),
        Command::Restore(args) => restore::run(&args, term),
    };
    match result {
        Ok(status) => status,
        Err(error) => {
            let status = ExitStatus::from_fatal(&error);
            // If even stderr is gone there is nowhere left to report to.
            let _ = writeln!(term.err, "{} {error}", term.style.fail("error:"));
            status
        }
    }
}

/// The unlocked backup every command works on.
pub(crate) struct Backup {
    pub account: Account,
    pub discovery: Discovery,
    pub catalog: Catalog,
    /// Storages of this account whose index could not be opened.
    pub storage_failures: usize,
}

impl From<SelectionArgs> for Selection {
    /// The command-line flags as a catalog selection.
    fn from(args: SelectionArgs) -> Self {
        Selection {
            all_versions: args.all_versions,
            include_bin: args.include_bin,
        }
    }
}

/// Formats a time for people, always in UTC so runs are comparable.
pub(crate) fn format_time(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%d %H:%M:%S UTC").to_string()
}

/// The ` (vN)` suffix for an older version.
pub(crate) fn version_suffix(version: u32) -> String {
    format!(" (v{version})")
}

/// How a file is named in result lines: `device/folder/relative path`.
pub(crate) fn file_label(catalog: &Catalog, file: &FileEntry) -> String {
    let (device, config) = catalog.folders_of(file);
    format!("{device}/{config}/{}", file.display_name())
}

/// Reads the key: from `--key-file`, else the hidden prompt.
fn read_secret(
    source: &SourceArgs,
    prompt: KeyPrompt<'_>,
) -> Result<cloudless_core::domain::recovery_key::RecoverySecret, FatalError> {
    match &source.key_file {
        Some(path) => read_key_file(path),
        None => {
            let text = prompt().map_err(|e| FatalError::KeyInput(e.to_string()))?;
            parse_key(&text)
        }
    }
}

/// Finds, unlocks and opens the backup, printing what was found.
///
/// Fails (exit 2) when nothing usable exists: no objects, no key file, a wrong
/// key, or no storage index that opens. A storage of this account whose index
/// is damaged is reported and counted in [`Backup::storage_failures`].
pub(crate) fn open_backup(
    source: &SourceArgs,
    term: &mut Terminal<'_>,
) -> Result<Backup, FatalError> {
    let style = term.style;
    let mut discovery = Discovery::scan(&source.from)?;
    if discovery.is_empty() {
        return Err(FatalError::NothingFound);
    }
    writeln!(
        term.out,
        "Searched {} folder(s): {} chunk file(s) found.",
        source.from.len(),
        discovery.chunk_count()
    )?;
    if discovery.symlinks_skipped > 0 {
        writeln!(
            term.out,
            "{} {} symbolic link(s) were not followed.",
            style.warn("note:"),
            discovery.symlinks_skipped
        )?;
    }
    if discovery.too_deep > 0 || discovery.unreadable > 0 {
        writeln!(
            term.out,
            "{} {} folder(s) were too deep and {} could not be read; their files were not used.",
            style.warn("warning:"),
            discovery.too_deep,
            discovery.unreadable
        )?;
    }

    let secret = read_secret(source, term.prompt)?;
    let account = open_account(&discovery, &secret)?;
    drop(secret);
    discovery.prefer_user(account.user_id);

    let storage_ids = discovery.storage_ids();
    if storage_ids.is_empty() {
        return Err(FatalError::NoIndex);
    }
    if storage_ids.len() > 1 {
        writeln!(
            term.out,
            "Found index objects for {} storages; each is opened separately.",
            storage_ids.len()
        )?;
    }

    let mut bodies: Vec<(Slot, RecoveryIndexBody)> = Vec::new();
    let mut storage_failures = 0;
    for storage_id in storage_ids {
        let result = open_storage(&discovery, &account, storage_id);
        match result.index {
            StorageIndex::Opened(opened) => {
                writeln!(
                    term.out,
                    "{} storage {storage_id}: index from {} (slot {})",
                    style.ok("opened"),
                    format_time(opened.body.generated_at),
                    opened.slot
                )?;
                for note in &opened.notes {
                    writeln!(
                        term.out,
                        "  {} slot {}: {}",
                        style.warn("skipped"),
                        note.slot,
                        note.reason
                    )?;
                }
                if opened.body.skipped_versions > 0 {
                    writeln!(
                        term.out,
                        "  {} {} file version(s) were left out of this index when it was written; they cannot be recovered from it.",
                        style.warn("warning:"),
                        opened.body.skipped_versions
                    )?;
                }
                bodies.push((opened.slot, opened.body));
            }
            StorageIndex::Unusable { notes, ours: true } => {
                storage_failures += 1;
                writeln!(
                    term.out,
                    "{} storage {storage_id}: no usable index",
                    style.fail("failed")
                )?;
                for note in &notes {
                    writeln!(term.out, "  slot {}: {}", note.slot, note.reason)?;
                }
            }
            StorageIndex::Unusable { ours: false, .. } => {
                writeln!(
                    term.out,
                    "{} storage {storage_id}: its index does not open with this key (probably another account); ignored",
                    style.warn("note:")
                )?;
            }
        }
    }
    if bodies.is_empty() {
        return Err(FatalError::NoIndex);
    }
    let catalog = Catalog::build(bodies, &account.metadata_key);
    Ok(Backup {
        account,
        discovery,
        catalog,
        storage_failures,
    })
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    /// Times are shown in UTC with seconds.
    #[test]
    fn times_are_utc() {
        let time = Utc
            .with_ymd_and_hms(2026, 3, 4, 5, 6, 7)
            .single()
            .expect("time");
        assert_eq!(format_time(time), "2026-03-04 05:06:07 UTC");
    }

    /// Older versions are suffixed ` (vN)`.
    #[test]
    fn version_suffix_format() {
        assert_eq!(version_suffix(12), " (v12)");
    }

    /// The flags map one to one onto the selection.
    #[test]
    fn selection_from_args() {
        let selection = Selection::from(SelectionArgs {
            all_versions: true,
            include_bin: false,
        });
        assert!(selection.all_versions);
        assert!(!selection.include_bin);
    }

    /// The prompt is used only without --key-file, and a prompt failure is a
    /// key-input error that does not echo anything typed.
    #[test]
    fn prompt_errors_are_key_input_errors() {
        let source = SourceArgs {
            from: vec![],
            key_file: None,
        };
        let failing = || -> io::Result<Zeroizing<String>> { Err(io::Error::other("no terminal")) };
        assert!(matches!(
            read_secret(&source, &failing),
            Err(FatalError::KeyInput(_))
        ));
        let typo = || -> io::Result<Zeroizing<String>> { Ok(Zeroizing::new("CLRK-NOPE".into())) };
        assert!(matches!(
            read_secret(&source, &typo),
            Err(FatalError::InvalidKey)
        ));
    }
}
