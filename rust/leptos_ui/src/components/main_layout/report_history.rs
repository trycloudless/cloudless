//! Words that explain a backup run against the folder's history (HIST-1).
//!
//! A run only backs up new or changed files: a second run after a cancel skips
//! everything the first run already stored. Without saying so, "314 files" on
//! the second report reads as 170 files lost. These helpers build the plain
//! sentences for the folder cards, the report detail and the reports list.
//! All of them are pure so every branch is unit-tested without a browser.

use api_types::backup_job::BackupJobSummary;
use uuid::Uuid;

/// Tooltip of a finished run's Files cell (and the column header) in
/// Backup > Backup reports: the number is what this run handled, not the folder size.
pub const REPORT_FILES_TITLE: &str =
    "Files this run handled. Files already backed up and unchanged are skipped.";

/// "N files protected" on a folder card, from the local index count.
///
/// `None` (show nothing) when the count is unknown or zero: a folder that was
/// never backed up has nothing to claim, and a failed lookup must not show 0.
pub fn protected_files_label(count: Option<u64>) -> Option<String> {
    match count {
        None | Some(0) => None,
        Some(1) => Some("1 file protected".to_string()),
        Some(n) => Some(format!("{n} files protected")),
    }
}

/// What the report knows about one backup run, for [`run_history_sentence`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunHistoryInput<'a> {
    /// The job's raw status (`completed`, `failed`, ...).
    pub status: &'a str,
    /// The user stopped this run (REP-1: `failed` + the cancel message).
    pub cancelled: bool,
    /// Files this run backed up (completed files).
    pub files_backed_up: u64,
    /// Files of the folder protected now, from the local index; `None` when the
    /// lookup failed or has not answered yet.
    pub protected_now: Option<u64>,
    /// This job is the newest job of its folder. The "already backed up" number
    /// is only right for the newest run: an older run is followed by runs that
    /// changed the protected count since.
    pub is_newest_of_config: bool,
}

/// "file" or "files".
fn files_word(n: u64) -> &'static str {
    if n == 1 { "file" } else { "files" }
}

/// The plain sentence under a finished report's summary, or `None` when there
/// is nothing true to add.
///
/// - Stopped run: "Stopped after 170 files. The next run continues with the rest."
///   (needs no protected count, so it shows for any stopped run).
/// - Newest finished run of the folder that skipped files: "This run backed up
///   314 new or changed files. 170 other files were already backed up and
///   unchanged." Skipped = protected now - files of this run.
/// - Anything else (running, failed, first run, older run, unknown or
///   inconsistent count): `None`, so the report never shows a wrong number.
pub fn run_history_sentence(input: RunHistoryInput<'_>) -> Option<String> {
    if input.cancelled {
        let n = input.files_backed_up;
        return Some(if n == 0 {
            "Stopped before any file was backed up. The next run starts again.".to_string()
        } else {
            format!(
                "Stopped after {n} {}. The next run continues with the rest.",
                files_word(n)
            )
        });
    }
    // Only a run that finished normally; a failed run has its own message.
    if !matches!(input.status, "completed" | "completed_with_errors") || !input.is_newest_of_config
    {
        return None;
    }
    let protected = input.protected_now?;
    // More files in this run than protected now means the index changed since
    // (files removed, index rebuilt): the difference would be wrong, say nothing.
    let already = protected.checked_sub(input.files_backed_up)?;
    if already == 0 {
        // First run, or every file changed: the run's number is the whole folder.
        return None;
    }
    let n = input.files_backed_up;
    let already_part = if already == 1 {
        "1 other file was already backed up and unchanged.".to_string()
    } else {
        format!("{already} other files were already backed up and unchanged.")
    };
    Some(if n == 0 {
        let all = if already == 1 {
            "The 1 file was already backed up and unchanged.".to_string()
        } else {
            format!("All {already} files were already backed up and unchanged.")
        };
        format!("This run found no new or changed files. {all}")
    } else {
        format!(
            "This run backed up {n} new or changed {}. {already_part}",
            files_word(n)
        )
    })
}

/// Whether `job_id` is the newest job of `config_id` in `jobs`, the first page
/// of the reports list (newest first, as the server sends it).
///
/// `None` when the job is not on that page: it is then not known (and most
/// likely not the newest), so the caller shows no history sentence. Any newer
/// job of the folder counts, running or not, because a running job is already
/// changing the protected count.
pub fn is_newest_job_of_config(
    jobs: &[BackupJobSummary],
    config_id: Uuid,
    job_id: Uuid,
) -> Option<bool> {
    let job = jobs.iter().find(|j| j.id == job_id)?;
    let newer_exists = jobs.iter().any(|j| {
        j.backup_config_id == config_id && j.id != job_id && j.started_at > job.started_at
    });
    Some(!newer_exists)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};

    /// A report input with the given numbers for a completed, newest run.
    fn completed(files: u64, protected: Option<u64>) -> RunHistoryInput<'static> {
        RunHistoryInput {
            status: "completed",
            cancelled: false,
            files_backed_up: files,
            protected_now: protected,
            is_newest_of_config: true,
        }
    }

    /// The card shows a count only when it is known and positive, with the
    /// right plural.
    #[test]
    fn protected_label_hides_zero_and_unknown() {
        assert_eq!(protected_files_label(None), None);
        assert_eq!(protected_files_label(Some(0)), None);
        assert_eq!(
            protected_files_label(Some(1)).as_deref(),
            Some("1 file protected")
        );
        assert_eq!(
            protected_files_label(Some(484)).as_deref(),
            Some("484 files protected")
        );
    }

    /// Rohit's case: run 2 stored 314, the folder has 484 protected, so 170
    /// were skipped as unchanged.
    #[test]
    fn resumed_run_names_the_skipped_files() {
        assert_eq!(
            run_history_sentence(completed(314, Some(484))).as_deref(),
            Some(
                "This run backed up 314 new or changed files. 170 other files were already backed up and unchanged."
            )
        );
    }

    /// Singular forms for one new file and one skipped file.
    #[test]
    fn resumed_run_singular_forms() {
        assert_eq!(
            run_history_sentence(completed(1, Some(2))).as_deref(),
            Some(
                "This run backed up 1 new or changed file. 1 other file was already backed up and unchanged."
            )
        );
    }

    /// A first run (everything protected came from this run) adds nothing.
    #[test]
    fn first_run_has_no_sentence() {
        assert_eq!(run_history_sentence(completed(484, Some(484))), None);
    }

    /// A run with no new files says that all files were already backed up.
    #[test]
    fn zero_file_run_says_nothing_changed() {
        assert_eq!(
            run_history_sentence(completed(0, Some(484))).as_deref(),
            Some(
                "This run found no new or changed files. All 484 files were already backed up and unchanged."
            )
        );
        // Zero files and nothing protected: nothing to say.
        assert_eq!(run_history_sentence(completed(0, Some(0))), None);
    }

    /// Unknown protected count (lookup failed or pending): no sentence, never 0.
    #[test]
    fn unknown_protected_count_has_no_sentence() {
        assert_eq!(run_history_sentence(completed(314, None)), None);
    }

    /// More files in the run than protected now (index changed): no sentence
    /// rather than a negative or wrong number.
    #[test]
    fn inconsistent_count_has_no_sentence() {
        assert_eq!(run_history_sentence(completed(10, Some(5))), None);
    }

    /// An older run of the folder has no sentence: later runs changed the count.
    #[test]
    fn older_run_has_no_sentence() {
        let input = RunHistoryInput {
            is_newest_of_config: false,
            ..completed(314, Some(484))
        };
        assert_eq!(run_history_sentence(input), None);
    }

    /// A stopped run says how far it got, whatever the protected count; zero
    /// files and one file read naturally.
    #[test]
    fn cancelled_run_says_where_it_stopped() {
        let stopped = |files| RunHistoryInput {
            status: "failed",
            cancelled: true,
            files_backed_up: files,
            protected_now: None,
            is_newest_of_config: false,
        };
        assert_eq!(
            run_history_sentence(stopped(170)).as_deref(),
            Some("Stopped after 170 files. The next run continues with the rest.")
        );
        assert_eq!(
            run_history_sentence(stopped(1)).as_deref(),
            Some("Stopped after 1 file. The next run continues with the rest.")
        );
        assert_eq!(
            run_history_sentence(stopped(0)).as_deref(),
            Some("Stopped before any file was backed up. The next run starts again.")
        );
    }

    /// Running and really failed runs get no history sentence.
    #[test]
    fn running_and_failed_runs_have_no_sentence() {
        for status in ["running", "in_progress", "queued", "failed", "interrupted"] {
            let input = RunHistoryInput {
                status,
                ..completed(314, Some(484))
            };
            assert_eq!(run_history_sentence(input), None, "status {status}");
        }
        // Completed with errors is a finished run and keeps the sentence.
        let input = RunHistoryInput {
            status: "completed_with_errors",
            ..completed(314, Some(484))
        };
        assert!(run_history_sentence(input).is_some());
    }

    /// A job summary for the newest-job tests.
    fn job(config: Uuid, started_mins_ago: i64) -> BackupJobSummary {
        BackupJobSummary {
            id: Uuid::now_v7(),
            backup_config_id: config,
            status: "completed".to_string(),
            total_files: 1,
            original_bytes: 1,
            uploaded_bytes: 1,
            deduplicated_bytes: 0,
            started_at: Utc::now() - Duration::minutes(started_mins_ago),
            completed_at: None,
        }
    }

    /// Newest of its own folder, regardless of other folders' newer jobs;
    /// unknown when the job is not on the loaded page.
    #[test]
    fn newest_job_is_per_config_and_unknown_off_page() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let other_folder_newer = job(b, 1);
        let a_new = job(a, 5);
        let a_old = job(a, 30);
        let jobs = vec![other_folder_newer, a_new.clone(), a_old.clone()];
        assert_eq!(is_newest_job_of_config(&jobs, a, a_new.id), Some(true));
        assert_eq!(is_newest_job_of_config(&jobs, a, a_old.id), Some(false));
        assert_eq!(is_newest_job_of_config(&jobs, a, Uuid::now_v7()), None);
    }
}
