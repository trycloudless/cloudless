//! Settings and small helpers for the desktop/mobile app log.
//!
//! The log file (`CloudLess.log` in the platform log directory, for example
//! `~/Library/Logs/com.cloudless.app/` on macOS) is what users send for support,
//! so it must keep a long backup session and must not carry personal data.
//! See `docs/engineering/desktop-app-logging.md`.

use std::time::{Duration, Instant};

use tauri_plugin_log::RotationStrategy;

/// Size at which the active log file is rotated (archived), in bytes.
///
/// The plugin default is 40 KB with `KeepOne`, which deletes the whole file when
/// it is full: one backed-up file writes about 2 KB, so the log only held the
/// last 15-20 files of a backup session. 5 MB holds thousands of files.
pub const LOG_MAX_FILE_SIZE_BYTES: u128 = 5_000_000;

/// Number of rotated (archived) log files kept next to the active one.
///
/// Rotated files are named `CloudLess_<YYYY-MM-DD_HH-MM-SS>.log`; the oldest is
/// deleted when a sixth would be created. Must be at least 1: the plugin
/// computes `keep - 1` when it rotates.
pub const LOG_ROTATED_FILES_KEPT: usize = 5;

// KeepSome(0) would underflow inside the plugin (it keeps `n - 1` on rotation).
const _: () = assert!(LOG_ROTATED_FILES_KEPT >= 1);

/// Upper bound for the disk space the app log may use, in bytes (30 MiB).
///
/// The plugin rotates before a write would push the active file past
/// [`LOG_MAX_FILE_SIZE_BYTES`], so the worst case is
/// `LOG_MAX_FILE_SIZE_BYTES * (LOG_ROTATED_FILES_KEPT + 1)`.
pub const LOG_DISK_BUDGET_BYTES: u128 = 30 * 1024 * 1024;

/// A Tauri command taking longer than this is logged at WARN instead of DEBUG.
pub const SLOW_COMMAND_THRESHOLD: Duration = Duration::from_millis(1000);

/// The rotation strategy for the app log: keep [`LOG_ROTATED_FILES_KEPT`]
/// archived files (never `KeepOne`, which deletes history on rotation).
pub fn log_rotation_strategy() -> RotationStrategy {
    RotationStrategy::KeepSome(LOG_ROTATED_FILES_KEPT)
}

/// Worst-case disk use of the app log: every kept file plus the active one at
/// the maximum size.
pub fn log_worst_case_disk_bytes() -> u128 {
    // usize -> u128 never truncates.
    LOG_MAX_FILE_SIZE_BYTES * (LOG_ROTATED_FILES_KEPT as u128 + 1)
}

/// Masks an email address for the log (`alice@example.com` -> `a***@example.com`).
/// One helper for the whole app: see [`cloudless_core::model::log_redaction`].
pub use cloudless_core::model::log_redaction::mask_email;

/// Whole milliseconds in a duration, saturating. Shared with the backup timings.
pub use cloudless_core::model::timing::duration_millis as elapsed_millis;

/// Whether a command that took `elapsed` is slow enough to log at WARN.
pub fn is_slow_command(elapsed: Duration) -> bool {
    elapsed > SLOW_COMMAND_THRESHOLD
}

/// Logs how long a Tauri command took when it is dropped (the command's future
/// finished, returned an error or was cancelled).
///
/// Tauri 2 has no hook around async commands, and the app has no tracing
/// subscriber that could time `#[tracing::instrument]` spans, so the commands
/// behind slow screens create one of these first thing:
/// `let _timer = CommandTimer::start("list_backup_jobs");`.
/// Only the command name is logged, never its arguments.
pub struct CommandTimer {
    name: &'static str,
    started: Instant,
}

impl CommandTimer {
    /// Starts timing the command `name`.
    pub fn start(name: &'static str) -> Self {
        Self {
            name,
            started: Instant::now(),
        }
    }
}

impl Drop for CommandTimer {
    /// Writes one line: DEBUG normally, WARN above [`SLOW_COMMAND_THRESHOLD`].
    fn drop(&mut self) {
        let elapsed = self.started.elapsed();
        let elapsed_ms = elapsed_millis(elapsed);
        if is_slow_command(elapsed) {
            tracing::warn!(command = self.name, elapsed_ms, "Slow command");
        } else {
            tracing::debug!(command = self.name, elapsed_ms, "Command finished");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The log must fit a fixed disk budget even when every file is full:
    /// 6 files (5 rotated + the active one) of 5 MB each.
    #[test]
    fn worst_case_log_disk_use_stays_under_30_mib() {
        assert_eq!(log_worst_case_disk_bytes(), 30_000_000);
        assert!(
            log_worst_case_disk_bytes() < LOG_DISK_BUDGET_BYTES,
            "{} bytes is over the {} byte budget",
            log_worst_case_disk_bytes(),
            LOG_DISK_BUDGET_BYTES
        );
    }

    /// KeepOne deletes the whole log when it rotates (the bug this fixes), and
    /// KeepSome(0) would underflow inside the plugin. Only KeepSome(n >= 1) is valid.
    #[test]
    fn rotation_keeps_history_and_is_not_keep_one() {
        match log_rotation_strategy() {
            RotationStrategy::KeepSome(kept) => {
                assert!(kept >= 1, "at least one rotated file must be kept");
                assert_eq!(kept, LOG_ROTATED_FILES_KEPT);
            }
            other => panic!("expected KeepSome, got {other:?}"),
        }
    }

    /// The new size is far above the plugin default of 40 KB that lost history.
    #[test]
    fn max_file_size_is_megabytes_not_the_plugin_default() {
        const { assert!(LOG_MAX_FILE_SIZE_BYTES >= 1_000_000) };
    }

    /// Exactly 1000 ms is not slow; anything above is.
    #[test]
    fn slow_command_threshold_is_strictly_above_one_second() {
        assert!(!is_slow_command(Duration::from_millis(1000)));
        assert!(is_slow_command(Duration::from_millis(1001)));
        assert!(!is_slow_command(Duration::from_millis(5)));
    }
}
