//! `list`: devices > backed-up folders > files, with version, size, time and
//! state. Reads only the index; chunks are not opened.

use crate::{
    args::ListArgs,
    catalog::{FilePick, Selection},
    commands::{Terminal, format_time, open_backup, version_suffix},
    error::FatalError,
    exit::ExitStatus,
    output::format_bytes,
};

/// Lists the selected versions. Files whose name cannot be decrypted or is
/// unsafe are shown as failures (exit 1), as a restore would fail them.
pub(super) fn run(args: &ListArgs, term: &mut Terminal<'_>) -> Result<ExitStatus, FatalError> {
    let backup = open_backup(&args.source, term)?;
    let catalog = &backup.catalog;
    let selection = Selection::from(args.selection);
    let style = term.style;
    let mut failures = backup.storage_failures;
    let mut shown = 0usize;
    let mut bin_only = 0usize;
    let mut current_device = None;
    let mut current_config = None;

    for file in &catalog.files {
        let picked = match crate::catalog::pick(&file.versions, selection) {
            FilePick::Versions(picked) => picked,
            FilePick::BinOnly => {
                bin_only += 1;
                continue;
            }
        };
        if current_device != Some(file.device_id) {
            current_device = Some(file.device_id);
            current_config = None;
            let (label, platform) = catalog
                .devices
                .get(&file.device_id)
                .map(|d| (d.label.as_str(), d.platform.as_str()))
                .unwrap_or(("unknown device", "?"));
            writeln!(term.out)?;
            writeln!(
                term.out,
                "{}",
                style.heading(&format!("Device: {label} ({platform})"))
            )?;
        }
        if current_config != Some(file.config_id) {
            current_config = Some(file.config_id);
            let config = catalog.configs.get(&file.config_id);
            let label = config.map(|c| c.label.as_str()).unwrap_or("unknown folder");
            let source = config
                .and_then(|c| c.source_dir.as_deref())
                .unwrap_or("source folder unknown");
            writeln!(
                term.out,
                "  {}",
                style.heading(&format!("Folder: {label} ({source})"))
            )?;
        }
        let name = file.display_name();
        if let Err(reason) = &file.relative {
            failures += 1;
            writeln!(term.out, "    {} {name}: {reason}", style.fail("FAIL"))?;
            continue;
        }
        for p in picked {
            shown += 1;
            let suffix = if p.latest {
                String::new()
            } else {
                version_suffix(p.version.version)
            };
            let state = match p.version.state {
                cloudless_core::domain::recovery_index::VersionState::Active => style.ok("active"),
                cloudless_core::domain::recovery_index::VersionState::Bin => style.warn("bin"),
            };
            writeln!(
                term.out,
                "    {name}{suffix}  v{}  {}  {}  {state}",
                p.version.version,
                format_bytes(p.version.size),
                format_time(p.version.modified_at),
            )?;
        }
    }

    writeln!(term.out)?;
    writeln!(term.out, "{shown} version(s) listed.")?;
    if bin_only > 0 {
        writeln!(
            term.out,
            "{bin_only} file(s) are only in the bin and were not listed (add --include-bin)."
        )?;
    }
    if failures > 0 {
        writeln!(
            term.out,
            "{} {failures} item(s) failed.",
            style.fail("FAIL")
        )?;
    }
    Ok(ExitStatus::from_failures(failures))
}
