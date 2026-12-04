//! Turning an interrupted restore job (as the server stores it) back into a restore
//! plan the restore pipeline can run.
//!
//! Everything here is pure: the server record goes in, a plan (or a validation error)
//! comes out. Network and disk work stay in `restore_job.rs`. Keeping this pure means
//! the inverse mappings (destination metadata → destination, stored behaviour string →
//! enum) are tested on their own, and a stored value that can't be parsed fails
//! loudly instead of restoring to the wrong place.

use api_types::restore_job::{
    InterruptedRestoreSummary, OverwriteBehavior, RestoreDestination, ResumableRestoreJob,
    ResumableRestoreJobFile,
};
use uuid::Uuid;

use crate::{
    applications::restore::restore_job::RestoreFileSelection,
    domain::metadata_crypto::{EncryptedMetadata, decrypt_file_path},
    model::{app_error::AppError, base::AppResult},
};

/// A file to restore, paired with its `restore_job_files` row, which records its
/// progress.
#[derive(Debug, Clone)]
pub struct RegisteredFile {
    pub selection: RestoreFileSelection,
    pub job_file_id: Uuid,
}

/// Everything needed to resume an interrupted job: its pending files and the
/// destination and overwrite behaviour the user originally chose.
#[derive(Debug, Clone)]
pub struct ResumePlan {
    pub files: Vec<RegisteredFile>,
    pub destination: RestoreDestination,
    pub overwrite_behavior: OverwriteBehavior,
}

/// Builds the resume plan for a claimed job: decrypts each pending file's path and
/// rebuilds the destination and overwrite behaviour from the job record.
pub fn resume_plan(job: &ResumableRestoreJob, metadata_key: &[u8; 32]) -> AppResult<ResumePlan> {
    let destination = restore_destination_from_metadata(
        &job.job.destination_type,
        job.job.destination_storage_id,
        job.job.destination_prefix.as_deref(),
    )?;
    let overwrite_behavior = overwrite_behavior_from_str(&job.job.overwrite_behavior)?;
    let files = job
        .pending_files
        .iter()
        .map(|f| registered_file(f, metadata_key))
        .collect::<AppResult<Vec<_>>>()?;
    Ok(ResumePlan {
        files,
        destination,
        overwrite_behavior,
    })
}

/// Rebuilds one pending file's selection; the path is decrypted with the metadata key
/// (the server only ever holds it encrypted).
fn registered_file(
    file: &ResumableRestoreJobFile,
    metadata_key: &[u8; 32],
) -> AppResult<RegisteredFile> {
    let file_path = decrypt_file_path(
        &EncryptedMetadata {
            encrypted_name: file.encrypted_name.clone(),
            nonce: file.name_nonce.clone(),
            blind_index: vec![],
        },
        metadata_key,
    )?;
    let version = u32::try_from(file.version)
        .map_err(|_| validation(format!("invalid file version {}", file.version)))?;
    Ok(RegisteredFile {
        selection: RestoreFileSelection {
            version_id: file.remote_file_version_id,
            file_path,
            size: file.original_size,
            version,
        },
        job_file_id: file.id,
    })
}

/// Inverse of how a restore stores its destination on the job
/// (`restore_destination_metadata` in `restore_job.rs`).
///
/// Unknown types, or a type missing the field it needs, are errors: guessing would
/// write the user's files somewhere they didn't choose.
pub fn restore_destination_from_metadata(
    destination_type: &str,
    destination_storage_id: Option<Uuid>,
    destination_prefix: Option<&str>,
) -> AppResult<RestoreDestination> {
    match destination_type {
        "original_path" => Ok(RestoreDestination::OriginalPath),
        "download_folder" => Ok(RestoreDestination::DownloadFolder),
        "custom_path" => destination_prefix
            .filter(|p| !p.is_empty())
            .map(|p| RestoreDestination::CustomPath(p.to_string()))
            .ok_or_else(|| validation("custom_path restore job has no path".to_string())),
        "configured_storage" => destination_storage_id
            .map(|storage_id| RestoreDestination::RemoteStorage { storage_id })
            .ok_or_else(|| validation("configured_storage restore job has no storage".to_string())),
        other => Err(validation(format!("unknown restore destination '{other}'"))),
    }
}

/// Inverse of how the server stores the overwrite behaviour ("overwrite",
/// "keep_both", "skip_if_exists").
pub fn overwrite_behavior_from_str(value: &str) -> AppResult<OverwriteBehavior> {
    match value {
        "overwrite" => Ok(OverwriteBehavior::Overwrite),
        "keep_both" => Ok(OverwriteBehavior::KeepBoth),
        "skip_if_exists" => Ok(OverwriteBehavior::SkipIfExists),
        other => Err(validation(format!("unknown overwrite behavior '{other}'"))),
    }
}

/// What the "Resume interrupted restore?" prompt shows: counts, no paths, so it can be
/// built without decrypting anything.
pub fn interrupted_restore_summary(job: &ResumableRestoreJob) -> InterruptedRestoreSummary {
    InterruptedRestoreSummary {
        job_id: job.job.id,
        backup_config_id: job.job.backup_config_id,
        destination_type: job.job.destination_type.clone(),
        destination_prefix: job.job.destination_prefix.clone(),
        pending_files: job.pending_files.len(),
        pending_bytes: job.pending_files.iter().map(|f| f.original_size).sum(),
        started_at: job.job.started_at,
    }
}

/// Shorthand for a validation error with no source.
fn validation(message: String) -> AppError {
    AppError::Validation {
        message,
        source: None,
    }
}

#[cfg(test)]
mod tests {
    use api_types::restore_job::RestoreJobSummary;
    use chrono::Utc;

    use super::*;
    use crate::domain::metadata_crypto::encrypt_file_path;

    const METADATA_KEY: [u8; 32] = [7; 32];
    const INDEX_KEY: [u8; 32] = [9; 32];

    /// A job record as the server returns it for an interrupted restore.
    fn job(
        destination_type: &str,
        behavior: &str,
        files: Vec<ResumableRestoreJobFile>,
    ) -> ResumableRestoreJob {
        ResumableRestoreJob {
            job: RestoreJobSummary {
                id: Uuid::now_v7(),
                backup_config_id: Uuid::now_v7(),
                overwrite_behavior: behavior.to_string(),
                destination_type: destination_type.to_string(),
                destination_storage_id: None,
                destination_prefix: None,
                status: "running".to_string(),
                total_files: files.len() as i32,
                original_bytes: 0,
                restored_bytes: 0,
                started_at: Utc::now(),
                completed_at: None,
            },
            pending_files: files,
        }
    }

    /// A pending file whose path is really encrypted with `METADATA_KEY`.
    fn pending(path: &str, size: i64, version: i32) -> ResumableRestoreJobFile {
        let enc = encrypt_file_path(path, &METADATA_KEY, &INDEX_KEY).expect("encrypt");
        ResumableRestoreJobFile {
            id: Uuid::now_v7(),
            remote_file_version_id: Uuid::now_v7(),
            version,
            encrypted_name: enc.encrypted_name,
            name_nonce: enc.nonce,
            original_size: size,
        }
    }

    /// Every destination a restore can store maps back to the same destination.
    #[test]
    fn destination_round_trips_every_variant() {
        let storage_id = Uuid::now_v7();
        assert_eq!(
            restore_destination_from_metadata("original_path", None, None).expect("ok"),
            RestoreDestination::OriginalPath
        );
        assert_eq!(
            restore_destination_from_metadata("download_folder", None, None).expect("ok"),
            RestoreDestination::DownloadFolder
        );
        assert_eq!(
            restore_destination_from_metadata("custom_path", None, Some("/r/out")).expect("ok"),
            RestoreDestination::CustomPath("/r/out".to_string())
        );
        // The prefix stored for remote storage is derived, so it is ignored here.
        assert_eq!(
            restore_destination_from_metadata(
                "configured_storage",
                Some(storage_id),
                Some("cloudless-restored/u")
            )
            .expect("ok"),
            RestoreDestination::RemoteStorage { storage_id }
        );
    }

    /// Incomplete or unknown destinations fail instead of guessing a location.
    #[test]
    fn destination_rejects_incomplete_or_unknown_metadata() {
        assert!(restore_destination_from_metadata("custom_path", None, None).is_err());
        assert!(restore_destination_from_metadata("custom_path", None, Some("")).is_err());
        assert!(restore_destination_from_metadata("configured_storage", None, None).is_err());
        assert!(restore_destination_from_metadata("ftp", None, None).is_err());
    }

    /// The three stored behaviour strings parse; anything else is an error.
    #[test]
    fn overwrite_behavior_parses_stored_strings_only() {
        assert_eq!(
            overwrite_behavior_from_str("overwrite").expect("ok"),
            OverwriteBehavior::Overwrite
        );
        assert_eq!(
            overwrite_behavior_from_str("keep_both").expect("ok"),
            OverwriteBehavior::KeepBoth
        );
        assert_eq!(
            overwrite_behavior_from_str("skip_if_exists").expect("ok"),
            OverwriteBehavior::SkipIfExists
        );
        assert!(overwrite_behavior_from_str("SkipIfExists").is_err());
    }

    /// The plan decrypts paths and carries ids, sizes and versions through unchanged.
    #[test]
    fn resume_plan_decrypts_paths_and_keeps_ids() {
        let a = pending("/photos/a.jpg", 10, 1);
        let b = pending("/photos/b.jpg", 20, 3);
        let j = job(
            "original_path",
            "skip_if_exists",
            vec![a.clone(), b.clone()],
        );

        let plan = resume_plan(&j, &METADATA_KEY).expect("plan");

        assert_eq!(plan.destination, RestoreDestination::OriginalPath);
        assert_eq!(plan.overwrite_behavior, OverwriteBehavior::SkipIfExists);
        assert_eq!(plan.files.len(), 2);
        assert_eq!(plan.files[0].selection.file_path, "/photos/a.jpg");
        assert_eq!(plan.files[0].job_file_id, a.id);
        assert_eq!(plan.files[0].selection.version_id, a.remote_file_version_id);
        assert_eq!(plan.files[1].selection.size, 20);
        assert_eq!(plan.files[1].selection.version, 3);
    }

    /// A path encrypted with a different key fails the whole plan (fail loudly, never
    /// restore with a garbled name).
    #[test]
    fn resume_plan_fails_with_wrong_key() {
        let j = job("original_path", "overwrite", vec![pending("/x", 1, 1)]);
        assert!(resume_plan(&j, &[0; 32]).is_err());
    }

    /// A negative stored version is rejected rather than wrapped.
    #[test]
    fn resume_plan_rejects_negative_version() {
        let j = job("original_path", "overwrite", vec![pending("/x", 1, -1)]);
        assert!(resume_plan(&j, &METADATA_KEY).is_err());
    }

    /// The prompt summary counts pending files and bytes.
    #[test]
    fn summary_counts_pending_files_and_bytes() {
        let j = job(
            "download_folder",
            "overwrite",
            vec![pending("/a", 5, 1), pending("/b", 7, 1)],
        );
        let s = interrupted_restore_summary(&j);
        assert_eq!(s.job_id, j.job.id);
        assert_eq!(s.pending_files, 2);
        assert_eq!(s.pending_bytes, 12);
        assert_eq!(s.destination_type, "download_folder");
    }
}
