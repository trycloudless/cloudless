//! Command-line arguments.
//!
//! The recovery key is deliberately not an argument: it comes from
//! `--key-file` or a hidden prompt (see [`crate::key`]).

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

/// Restore CloudLess backups from a downloaded storage folder, offline, with
/// your recovery key.
#[derive(Debug, Parser)]
#[command(name = "cloudless-recover", version, about, long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

/// The three commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// List the backed-up devices, folders and files.
    List(ListArgs),
    /// Check that every chunk of the selected files is present and intact.
    /// Writes nothing.
    Verify(VerifyArgs),
    /// Restore files into a new folder.
    Restore(RestoreArgs),
}

/// Where the backup is and how to get the key. Shared by every command.
#[derive(Debug, Clone, Args)]
pub struct SourceArgs {
    /// Downloaded storage folder. Repeat it (or give several) when the
    /// download was split into more than one folder.
    #[arg(long = "from", value_name = "DIR", required = true, num_args = 1..)]
    pub from: Vec<PathBuf>,
    /// File holding the recovery key (CLRK-...). Without it the key is asked
    /// for with a hidden prompt.
    #[arg(long = "key-file", value_name = "PATH")]
    pub key_file: Option<PathBuf>,
}

/// Which versions a command works on.
#[derive(Debug, Clone, Copy, Default, Args)]
pub struct SelectionArgs {
    /// Include every stored version, not only the latest.
    #[arg(long = "all-versions")]
    pub all_versions: bool,
    /// Include files that are in the CloudLess bin.
    #[arg(long = "include-bin")]
    pub include_bin: bool,
}

/// `list`.
#[derive(Debug, Clone, Args)]
pub struct ListArgs {
    #[command(flatten)]
    pub source: SourceArgs,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

/// `verify`.
#[derive(Debug, Clone, Args)]
pub struct VerifyArgs {
    #[command(flatten)]
    pub source: SourceArgs,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

/// `restore`.
#[derive(Debug, Clone, Args)]
pub struct RestoreArgs {
    #[command(flatten)]
    pub source: SourceArgs,
    /// Folder to restore into. Created if missing; existing files in it are
    /// never overwritten.
    #[arg(long = "out", value_name = "DIR")]
    pub out: PathBuf,
    /// Restore only files whose original path contains this text (case-insensitive).
    #[arg(long = "match", value_name = "TEXT")]
    pub match_text: Option<String>,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    /// clap's own consistency checks (duplicate flags, bad defaults).
    #[test]
    fn command_definition_is_valid() {
        Cli::command().debug_assert();
    }

    /// `--from` accepts several folders after one flag and repeated flags.
    #[test]
    fn from_accepts_several_folders() {
        let cli = Cli::try_parse_from([
            "cloudless-recover",
            "list",
            "--from",
            "a",
            "b",
            "--from",
            "c",
        ])
        .expect("parses");
        let Command::List(args) = cli.command else {
            panic!("expected list");
        };
        assert_eq!(args.source.from, ["a", "b", "c"].map(PathBuf::from));
        assert!(!args.selection.all_versions);
    }

    /// `restore` needs `--out`; `--match` and the selection flags are optional.
    #[test]
    fn restore_requires_out() {
        assert!(Cli::try_parse_from(["cloudless-recover", "restore", "--from", "a"]).is_err());
        let cli = Cli::try_parse_from([
            "cloudless-recover",
            "restore",
            "--from",
            "a",
            "--out",
            "o",
            "--match",
            "Tax",
            "--all-versions",
            "--include-bin",
        ])
        .expect("parses");
        let Command::Restore(args) = cli.command else {
            panic!("expected restore");
        };
        assert_eq!(args.match_text.as_deref(), Some("Tax"));
        assert!(args.selection.all_versions && args.selection.include_bin);
    }

    /// There is no way to pass the key itself on the command line.
    #[test]
    fn key_is_not_an_argument() {
        for flag in ["--key", "--recovery-key"] {
            assert!(
                Cli::try_parse_from(["cloudless-recover", "list", "--from", "a", flag, "CLRK-X"])
                    .is_err()
            );
        }
    }
}
