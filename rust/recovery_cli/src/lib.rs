//! `cloudless-recover`: restores CloudLess backups from a downloaded storage
//! folder with the recovery key alone, without the CloudLess server.
//!
//! The tool reads the recovery index (format: `docs/recovery-format.md`) that
//! the desktop app writes next to the chunks, unlocks the account key with the
//! recovery key, and then lists, verifies or restores files. It makes no
//! network calls: every byte comes from the folders given with `--from`.
//!
//! Layout:
//! - [`args`]: the command line.
//! - [`discovery`]: finds the recovery objects and chunks in the folders.
//! - [`key`]: reads the recovery key (key file or hidden prompt).
//! - [`index`]: opens the key file and picks a usable index slot per storage.
//! - [`catalog`]: the decrypted view of devices, folders, files and versions.
//! - [`paths`]: safe output paths under `--out`.
//! - [`storage`]: the read-only [`storage::RecoveryDirStorage`] and chunk checks.
//! - [`commands`]: `list`, `verify` and `restore`.
//! - [`exit`], [`error`], [`output`]: exit codes, fatal errors, terminal styling.
//!
//! Logging: the tool installs no `tracing` subscriber, so nothing reaches a log.
//! Decrypted names appear only on stdout, in the lines the user asked for, and
//! the recovery key and the account key are never printed.

pub mod args;
pub mod catalog;
pub mod commands;
pub mod discovery;
pub mod error;
pub mod exit;
pub mod index;
pub mod key;
pub mod output;
pub mod paths;
pub mod storage;

pub use commands::run;
