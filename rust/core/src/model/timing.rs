//! Step timings written to the app log, so slow backup steps are visible in a
//! support log without a profiler.

use std::time::Duration;

/// Whole milliseconds in `elapsed`, for log fields. Saturates at `u64::MAX`
/// instead of wrapping (that is ~584 million years).
pub fn duration_millis(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

/// Time `backup_file` spent in each step of one file. Sent with
/// [`BackupFileEvent::Completed`](crate::model::base::BackupFileEvent::Completed)
/// and logged once per file by the backup job, next to the steps the job
/// itself times (storage adapter, job file).
///
/// Reading, hashing, compressing and encrypting are not separate fields: reading
/// and hashing fall between the steps (they show in the job's total), and
/// compressing and encrypting a new chunk are part of `upload`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FileBackupTimings {
    /// Server calls for the file version: creating it (and a second one when
    /// the upload moves to a new version) and marking it uploaded and verified.
    pub version: Duration,
    /// Storage work per chunk: the existence check (deduplication), and for a
    /// new chunk compressing, encrypting and uploading it.
    pub upload: Duration,
    /// Server calls per chunk: registering it in its slot (and reading the
    /// registered slots after a conflict), plus the final check that the
    /// version holds exactly the file's chunks.
    pub register: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sub-millisecond parts are dropped, whole seconds convert exactly.
    #[test]
    fn duration_millis_truncates_to_whole_milliseconds() {
        assert_eq!(duration_millis(Duration::from_micros(1500)), 1);
        assert_eq!(duration_millis(Duration::from_secs(2)), 2000);
        assert_eq!(duration_millis(Duration::ZERO), 0);
    }

    /// A duration too large for u64 milliseconds saturates instead of wrapping.
    #[test]
    fn duration_millis_saturates() {
        assert_eq!(duration_millis(Duration::MAX), u64::MAX);
    }

    /// A file with no recorded work reports zero for every step.
    #[test]
    fn default_timings_are_zero() {
        let t = FileBackupTimings::default();
        assert_eq!(t.version + t.upload + t.register, Duration::ZERO);
    }
}
