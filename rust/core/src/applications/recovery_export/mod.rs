//! Writes the encrypted recovery index of each storage into that storage, so
//! files can be restored with the recovery key alone, without the CloudLess
//! server (format: `domain::recovery_index`, `docs/recovery-format.md`).
//!
//! - [`application`]: the writer ([`application::export_storage`]), the setting,
//!   the status and [`application::remove_recovery_data`].
//! - [`env`]: the [`env::RecoveryExportEnv`] the writer needs. It is separate
//!   from `BackupEnv`: backups never depend on the export.
//! - [`state`]: what this device remembers per storage, and single-flight.
//! - [`triggers`]: pure helpers deciding which storages to export when.
//!
//! The index is a derived, write-only copy. PostgreSQL stays the source of
//! truth; the writer reads slot roots only to choose which slot to overwrite.

pub mod application;
pub mod env;
pub mod state;
pub mod triggers;

#[cfg(test)]
mod tests;
