//! The media scan after a restore on Android: restored files in shared
//! storage are handed to the system media scanner (device plugin
//! `scanMediaFiles`) so Gallery and Google Photos list them.
//!
//! Called by the restore relay once the restore ends, never by the backup
//! engine. Best effort: any failure is logged at debug level and the
//! restore result stays as it is. Logs carry counts only, never file names.
//! The restored paths come from the job's recorded destination paths
//! (PostgreSQL), decrypted with the metadata key; only files that exist on
//! this phone under `/storage/...` are scanned.

// Desktop builds compile the pure helpers (for the host tests) but never
// call them.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use api_types::restore_job::{DecryptedRestoreJobDetailResponse, RestoreJobSummary};
use uuid::Uuid;

/// Which job a finished restore relay scans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestoreJobRef {
    /// A new restore of this folder: its job is the account's latest restore
    /// job when that job is for the same folder (the start command does not
    /// get the job id back).
    LatestFor(Uuid),
    /// A resumed restore: the job id is known.
    Job(Uuid),
}

/// The latest job's id when it is the restore of `config_id` that just ran.
pub(crate) fn latest_job_for(job: Option<&RestoreJobSummary>, config_id: Uuid) -> Option<Uuid> {
    job.filter(|j| j.backup_config_id == config_id)
        .map(|j| j.id)
}

/// The paths the job wrote: completed files with a recorded destination.
/// Skipped and failed files are left out (nothing new was written there).
pub(crate) fn restored_paths(detail: &DecryptedRestoreJobDetailResponse) -> Vec<String> {
    detail
        .job
        .files
        .iter()
        .filter(|f| f.status == "completed")
        .filter_map(|f| f.destination_path.clone())
        .collect()
}

/// The scan batches for `paths`: shared storage only, each once, batched
/// (plugin rule), and only files that exist on this phone, so a job of
/// another device (or a file removed since) is never scanned.
pub(crate) fn scan_batches(paths: &[String], exists: impl Fn(&str) -> bool) -> Vec<Vec<String>> {
    let present: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|p| tauri_plugin_cloudless_device::is_shared_storage_path(p) && exists(p))
        .collect();
    tauri_plugin_cloudless_device::media_scan_batches(&present)
}

/// Scans the files the restore wrote. Best effort: never fails, logs counts
/// only.
#[cfg(target_os = "android")]
pub(crate) async fn scan_restored_media(app: &tauri::AppHandle, job: RestoreJobRef) {
    use tauri::Manager;
    let paths = match restored_job_paths(app, job).await {
        Some(paths) => paths,
        None => return,
    };
    // Existence checks touch the disk: run them off the async thread.
    let batches = match tokio::task::spawn_blocking(move || {
        scan_batches(&paths, |p| std::path::Path::new(p).is_file())
    })
    .await
    {
        Ok(batches) => batches,
        Err(_) => {
            tracing::debug!("Media scan skipped: the file check did not finish");
            return;
        }
    };
    if batches.is_empty() {
        tracing::debug!("Media scan: nothing in shared storage to scan");
        return;
    }
    let device = app.state::<crate::device_actions::Device>().inner().clone();
    let batch_count = batches.len();
    let mut total = api_types::phone_media::MediaScanResponse::default();
    let mut failed_batches = 0usize;
    for batch in batches {
        let size = u32::try_from(batch.len()).unwrap_or(u32::MAX);
        let device = device.clone();
        match tokio::task::spawn_blocking(move || device.scan_media_files(batch)).await {
            Ok(Ok(reply)) => total = total.plus(reply),
            _ => {
                failed_batches += 1;
                total = total.plus(api_types::phone_media::MediaScanResponse {
                    scanned: 0,
                    failed: size,
                });
            }
        }
    }
    tracing::debug!(
        batches = batch_count,
        failed_batches,
        scanned = total.scanned,
        not_scanned = total.failed,
        "Media scan after restore finished"
    );
}

/// The destination paths of the job, or `None` (logged) when the job or
/// the key is not available.
#[cfg(target_os = "android")]
async fn restored_job_paths(app: &tauri::AppHandle, job: RestoreJobRef) -> Option<Vec<String>> {
    use api_types::restore_job::GetRestoreJobDetailRequest;
    use cloudless_core::applications::backup::backup_config::decrypt_restore_job_detail;
    use cloudless_core::applications::restore::env::RestoreEnv;
    use cloudless_core::ports::api::restore_job_api_port::RestoreJobApiPort;
    use tauri::Manager;

    let state = app.state::<crate::models::AppState>();
    let api = RestoreEnv::restore_job_api(&*state.env);
    let job_id = match job {
        RestoreJobRef::Job(id) => id,
        RestoreJobRef::LatestFor(config_id) => {
            let latest = api.get_latest_job().await.ok()?;
            let Some(id) = latest_job_for(latest.job.as_ref(), config_id) else {
                tracing::debug!("Media scan skipped: the latest restore is another folder's");
                return None;
            };
            id
        }
    };
    let Ok(detail) = api
        .get_job_detail(GetRestoreJobDetailRequest { id: job_id })
        .await
    else {
        tracing::debug!("Media scan skipped: the restore job could not be read");
        return None;
    };
    let keys = state.derived_keys_cache.read().await.clone();
    let Some(keys) = keys else {
        tracing::debug!("Media scan skipped: the app is locked");
        return None;
    };
    match decrypt_restore_job_detail(detail, &keys.metadata_key) {
        Ok(detail) => Some(restored_paths(&detail)),
        Err(_) => {
            tracing::debug!("Media scan skipped: the restored paths could not be read");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::restore_job::{DecryptedRestoreJobDetail, DecryptedRestoreJobFileSummary};

    /// A job file with `status` and an optional destination.
    fn file(status: &str, dest: Option<&str>) -> DecryptedRestoreJobFileSummary {
        DecryptedRestoreJobFileSummary {
            id: Uuid::now_v7(),
            file_path: "/storage/emulated/0/DCIM/src.jpg".into(),
            destination_path: dest.map(str::to_string),
            original_size: 1,
            restored_size: 1,
            total_chunks: 1,
            chunks_completed: 1,
            status: status.into(),
            error_message: None,
        }
    }

    /// A job detail with `files`, decoded from JSON because this crate has
    /// no direct `chrono` dependency for the timestamps.
    fn detail(files: Vec<DecryptedRestoreJobFileSummary>) -> DecryptedRestoreJobDetailResponse {
        let mut value = serde_json::json!({
            "job": {
                "id": Uuid::now_v7(),
                "backup_config_id": Uuid::now_v7(),
                "overwrite_behavior": "keep_both",
                "destination_type": "original_path",
                "destination_storage_id": null,
                "destination_prefix": null,
                "status": "completed",
                "total_files": 0,
                "total_files_succeeded": 0,
                "total_files_failed": 0,
                "original_bytes": 0,
                "restored_bytes": 0,
                "error_message": null,
                "started_at": "2026-12-24T10:00:00Z",
                "completed_at": null,
                "files": []
            }
        });
        value["job"]["files"] = serde_json::to_value(files).expect("files encode");
        let decoded: DecryptedRestoreJobDetailResponse =
            serde_json::from_value(value).expect("detail decodes");
        let _: &DecryptedRestoreJobDetail = &decoded.job;
        decoded
    }

    /// A latest-job summary for `config_id`.
    fn summary(config_id: Uuid) -> RestoreJobSummary {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::now_v7(),
            "backup_config_id": config_id,
            "overwrite_behavior": "keep_both",
            "destination_type": "original_path",
            "destination_storage_id": null,
            "destination_prefix": null,
            "status": "completed",
            "total_files": 1,
            "original_bytes": 1,
            "restored_bytes": 1,
            "started_at": "2026-12-24T10:00:00Z",
            "completed_at": null
        }))
        .expect("summary decodes")
    }

    /// A new restore scans the account's latest job only when it is this
    /// folder's (the latest could be another folder's restore).
    #[test]
    fn latest_job_must_be_this_folders() {
        let config = Uuid::now_v7();
        let job = summary(config);
        assert_eq!(latest_job_for(Some(&job), config), Some(job.id));
        assert_eq!(latest_job_for(Some(&job), Uuid::now_v7()), None);
        assert_eq!(latest_job_for(None, config), None);
    }

    /// Only completed files with a recorded destination are scanned;
    /// skipped and failed ones wrote nothing new.
    #[test]
    fn only_written_files_are_scanned() {
        let d = detail(vec![
            file("completed", Some("/storage/emulated/0/DCIM/a.jpg")),
            file("skipped", Some("/storage/emulated/0/DCIM/b.jpg")),
            file("failed", Some("/storage/emulated/0/DCIM/c.jpg")),
            file("completed", None),
        ]);
        assert_eq!(restored_paths(&d), vec!["/storage/emulated/0/DCIM/a.jpg"]);
    }

    /// The batches keep shared storage files that exist on this phone; the
    /// app's private folder and missing files are left out.
    #[test]
    fn batches_keep_existing_shared_storage_files() {
        let paths = vec![
            "/storage/emulated/0/DCIM/a.jpg".to_string(),
            "/storage/emulated/0/DCIM/gone.jpg".to_string(),
            "/data/user/0/io.trycloudless.app/files/c.jpg".to_string(),
        ];
        let batches = scan_batches(&paths, |p| !p.ends_with("gone.jpg"));
        assert_eq!(
            batches,
            vec![vec!["/storage/emulated/0/DCIM/a.jpg".to_string()]]
        );
        assert!(scan_batches(&paths, |_| false).is_empty());
    }
}
