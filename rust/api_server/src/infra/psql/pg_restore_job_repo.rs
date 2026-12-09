use api_types::restore_job::{
    AbandonStaleRestoreJobsRequest, AbandonStaleRestoreJobsResponse, CompleteRestoreJobFileRequest,
    CompleteRestoreJobRequest, CreateRestoreJobFileRequest, CreateRestoreJobFileResponse,
    CreateRestoreJobRequest, CreateRestoreJobResponse, GetLatestRestoreJobResponse,
    GetRestoreJobDetailResponse, GetResumableRestoreJobRequest, GetResumableRestoreJobResponse,
    ListRestoreJobsRequest, ListRestoreJobsResponse, RestoreJobDetail, RestoreJobFileSummary,
    RestoreJobSummary, ResumableRestoreJob, ResumableRestoreJobFile, ResumeRestoreJobRequest,
    ResumeRestoreJobResponse,
};
use async_trait::async_trait;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    core::{CoreError, CoreResult, ports::RestoreJobRepo},
    infra::psql::{map_sqlx_error, require_affected, require_row},
};

#[derive(Clone)]
pub struct PgRestoreJobRepo {
    pub pool: PgPool,
}

impl PgRestoreJobRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Loads the files of a restore job that still need restoring (not completed and
    /// not skipped), with the file version id and number needed to restore them.
    async fn pending_files(&self, job_id: Uuid) -> CoreResult<Vec<ResumableRestoreJobFile>> {
        let rows = sqlx::query!(
            r#"
            SELECT f.id, f.remote_file_version_id, v.version, f.encrypted_name, f.name_nonce,
                   f.original_size
            FROM restore_job_files f
            JOIN remote_file_versions v ON v.id = f.remote_file_version_id
            WHERE f.job_id = $1 AND f.status NOT IN ('completed', 'skipped')
            ORDER BY f.blind_index ASC
            "#,
            job_id,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        Ok(rows
            .into_iter()
            .map(|f| ResumableRestoreJobFile {
                id: f.id,
                remote_file_version_id: f.remote_file_version_id,
                version: f.version,
                encrypted_name: f.encrypted_name,
                name_nonce: f.name_nonce,
                original_size: f.original_size,
            })
            .collect())
    }
}

#[async_trait]
impl RestoreJobRepo for PgRestoreJobRepo {
    /// Creates a 'running' restore job. The backup config must be the caller's,
    /// otherwise nothing is written and NotFound is returned (like the other job
    /// writes). A destination storage that isn't the caller's is Forbidden.
    async fn create_job(
        &self,
        user_id: Uuid,
        req: CreateRestoreJobRequest,
    ) -> CoreResult<CreateRestoreJobResponse> {
        let id = Uuid::now_v7();
        let overwrite_str = match req.overwrite_behavior {
            api_types::restore_job::OverwriteBehavior::Overwrite => "overwrite",
            api_types::restore_job::OverwriteBehavior::KeepBoth => "keep_both",
            api_types::restore_job::OverwriteBehavior::SkipIfExists => "skip_if_exists",
        };

        if let Some(storage_id) = req.destination_storage_id {
            let owns_storage = sqlx::query_scalar!(
                r#"SELECT EXISTS(SELECT 1 FROM remote_storages WHERE id = $1 AND user_id = $2) as "exists!""#,
                storage_id,
                user_id,
            )
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

            if !owns_storage {
                return Err(CoreError::forbidden(
                    "destination storage does not belong to the authenticated user",
                ));
            }
        }

        // Insert only if the backup config belongs to the caller. No filter on the
        // config's device being retired: restoring a replaced computer's backups, or
        // another of the user's devices, must keep working.
        let result = sqlx::query!(
            r#"
            INSERT INTO restore_jobs (
                id, user_id, backup_config_id, overwrite_behavior,
                destination_type, destination_storage_id, destination_prefix,
                status, started_at, device_id
            )
            SELECT $1, $2, $3, $4, $5, $6, $7, 'running', $8, $9
            WHERE EXISTS (SELECT 1 FROM backup_config WHERE id = $3 AND user_id = $2)
            "#,
            id,
            user_id,
            req.backup_config_id,
            overwrite_str,
            req.destination_type,
            req.destination_storage_id,
            req.destination_prefix,
            req.started_at,
            req.device_id,
        )
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        require_affected(result.rows_affected(), "backup config")?;

        Ok(CreateRestoreJobResponse { id })
    }

    /// Registers a 'pending' file on a restore job. Both the job and the file version
    /// must be the caller's, otherwise nothing is written and NotFound is returned.
    async fn create_job_file(
        &self,
        user_id: Uuid,
        req: CreateRestoreJobFileRequest,
    ) -> CoreResult<CreateRestoreJobFileResponse> {
        let id = Uuid::now_v7();

        // Insert only if both the job and the file version belong to the caller. The
        // version may come from any of the caller's devices or backup configs.
        let result = sqlx::query!(
            r#"
            INSERT INTO restore_job_files (id, job_id, remote_file_version_id, encrypted_name, name_nonce, blind_index, original_size, status)
            SELECT $1, $2, $3, $4, $5, $6, $7, 'pending'
            WHERE EXISTS (SELECT 1 FROM restore_jobs WHERE id = $2 AND user_id = $8)
              AND EXISTS (SELECT 1 FROM remote_file_versions WHERE id = $3 AND user_id = $8)
            "#,
            id,
            req.job_id,
            req.remote_file_version_id,
            req.encrypted_name,
            req.name_nonce,
            req.blind_index,
            req.original_size,
            user_id,
        )
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        require_affected(result.rows_affected(), "restore job or file version")?;

        Ok(CreateRestoreJobFileResponse { id })
    }

    async fn complete_job_file(
        &self,
        user_id: Uuid,
        req: CompleteRestoreJobFileRequest,
    ) -> CoreResult<()> {
        let result = sqlx::query!(
            r#"
            UPDATE restore_job_files
            SET restored_size = $2,
                total_chunks = $3,
                chunks_completed = $3,
                status = $4,
                destination_path = $5,
                error_message = $6
            WHERE id = $1
              AND job_id IN (SELECT id FROM restore_jobs WHERE user_id = $7)
            "#,
            req.id,
            req.restored_size,
            req.total_chunks,
            req.status,
            req.destination_path,
            req.error_message,
            user_id,
        )
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        require_affected(result.rows_affected(), "restore job file")?;

        Ok(())
    }

    async fn complete_job(&self, user_id: Uuid, req: CompleteRestoreJobRequest) -> CoreResult<()> {
        let result = sqlx::query!(
            r#"
            UPDATE restore_jobs
            SET status = $2,
                error_message = $3,
                completed_at = NOW(),
                total_files = (SELECT COUNT(*) FROM restore_job_files WHERE job_id = $1)::INTEGER,
                total_files_succeeded = (SELECT COUNT(*) FROM restore_job_files WHERE job_id = $1 AND status IN ('completed', 'skipped'))::INTEGER,
                total_files_failed = (SELECT COUNT(*) FROM restore_job_files WHERE job_id = $1 AND status = 'failed')::INTEGER,
                original_bytes = (SELECT COALESCE(SUM(original_size), 0) FROM restore_job_files WHERE job_id = $1),
                restored_bytes = (SELECT COALESCE(SUM(restored_size), 0) FROM restore_job_files WHERE job_id = $1)
            WHERE id = $1 AND user_id = $4
            "#,
            req.id,
            req.status,
            req.error_message,
            user_id,
        )
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        require_affected(result.rows_affected(), "restore job")?;

        Ok(())
    }

    async fn list_jobs(
        &self,
        user_id: Uuid,
        req: ListRestoreJobsRequest,
    ) -> CoreResult<ListRestoreJobsResponse> {
        let offset = (req.page - 1) * req.page_size;

        let rows = sqlx::query!(
            r#"
            SELECT id, backup_config_id, overwrite_behavior,
                   destination_type, destination_storage_id, destination_prefix,
                   status,
                   total_files, original_bytes, restored_bytes, started_at, completed_at
            FROM restore_jobs
            WHERE user_id = $1
            ORDER BY started_at DESC
            LIMIT $2 OFFSET $3
            "#,
            user_id,
            req.page_size,
            offset,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        let total_count = sqlx::query_scalar!(
            r#"SELECT COUNT(*) as "count!" FROM restore_jobs WHERE user_id = $1"#,
            user_id,
        )
        .fetch_one(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        let jobs = rows
            .into_iter()
            .map(|r| RestoreJobSummary {
                id: r.id,
                backup_config_id: r.backup_config_id,
                overwrite_behavior: r.overwrite_behavior,
                destination_type: r.destination_type,
                destination_storage_id: r.destination_storage_id,
                destination_prefix: r.destination_prefix,
                status: r.status,
                total_files: r.total_files,
                original_bytes: r.original_bytes,
                restored_bytes: r.restored_bytes,
                started_at: r.started_at,
                completed_at: r.completed_at,
            })
            .collect();

        Ok(ListRestoreJobsResponse { jobs, total_count })
    }

    async fn get_job_detail(
        &self,
        user_id: Uuid,
        job_id: Uuid,
    ) -> CoreResult<GetRestoreJobDetailResponse> {
        let row = sqlx::query!(
            r#"
            SELECT id, backup_config_id, overwrite_behavior,
                   destination_type, destination_storage_id, destination_prefix,
                   status,
                   total_files, total_files_succeeded, total_files_failed,
                   original_bytes, restored_bytes, error_message, started_at, completed_at
            FROM restore_jobs
            WHERE id = $1 AND user_id = $2
            "#,
            job_id,
            user_id,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        let row = require_row(row, "restore job")?;

        let file_rows = sqlx::query!(
            r#"
            SELECT id, encrypted_name, name_nonce, blind_index, destination_path, original_size, restored_size,
                   total_chunks, chunks_completed, status, error_message
            FROM restore_job_files
            WHERE job_id = $1
            ORDER BY blind_index ASC
            "#,
            job_id,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        let files = file_rows
            .into_iter()
            .map(|f| RestoreJobFileSummary {
                id: f.id,
                encrypted_name: f.encrypted_name,
                name_nonce: f.name_nonce,
                blind_index: f.blind_index,
                destination_path: f.destination_path,
                original_size: f.original_size,
                restored_size: f.restored_size,
                total_chunks: f.total_chunks,
                chunks_completed: f.chunks_completed,
                status: f.status,
                error_message: f.error_message,
            })
            .collect();

        Ok(GetRestoreJobDetailResponse {
            job: RestoreJobDetail {
                id: row.id,
                backup_config_id: row.backup_config_id,
                overwrite_behavior: row.overwrite_behavior,
                destination_type: row.destination_type,
                destination_storage_id: row.destination_storage_id,
                destination_prefix: row.destination_prefix,
                status: row.status,
                total_files: row.total_files,
                total_files_succeeded: row.total_files_succeeded,
                total_files_failed: row.total_files_failed,
                original_bytes: row.original_bytes,
                restored_bytes: row.restored_bytes,
                error_message: row.error_message,
                started_at: row.started_at,
                completed_at: row.completed_at,
                files,
            },
        })
    }

    async fn get_latest_job(&self, user_id: Uuid) -> CoreResult<GetLatestRestoreJobResponse> {
        let row = sqlx::query!(
            r#"
            SELECT id, backup_config_id, overwrite_behavior,
                   destination_type, destination_storage_id, destination_prefix,
                   status,
                   total_files, original_bytes, restored_bytes, started_at, completed_at
            FROM restore_jobs
            WHERE user_id = $1
            ORDER BY started_at DESC
            LIMIT 1
            "#,
            user_id,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        let job = row.map(|r| RestoreJobSummary {
            id: r.id,
            backup_config_id: r.backup_config_id,
            overwrite_behavior: r.overwrite_behavior,
            destination_type: r.destination_type,
            destination_storage_id: r.destination_storage_id,
            destination_prefix: r.destination_prefix,
            status: r.status,
            total_files: r.total_files,
            original_bytes: r.original_bytes,
            restored_bytes: r.restored_bytes,
            started_at: r.started_at,
            completed_at: r.completed_at,
        });

        Ok(GetLatestRestoreJobResponse { job })
    }

    /// Finds this device's most recent interrupted restore job and its pending files.
    /// Legacy jobs without a device (created before device scoping) also match.
    async fn get_resumable_job(
        &self,
        user_id: Uuid,
        req: GetResumableRestoreJobRequest,
    ) -> CoreResult<GetResumableRestoreJobResponse> {
        let job_row = sqlx::query!(
            r#"
            SELECT id, backup_config_id, overwrite_behavior,
                   destination_type, destination_storage_id, destination_prefix,
                   status,
                   total_files, original_bytes, restored_bytes, started_at, completed_at
            FROM restore_jobs
            WHERE user_id = $1 AND status = 'interrupted'
              AND (device_id = $2 OR device_id IS NULL)
            ORDER BY started_at DESC
            LIMIT 1
            "#,
            user_id,
            req.device_id,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        let Some(r) = job_row else {
            return Ok(GetResumableRestoreJobResponse { job: None });
        };

        let job = RestoreJobSummary {
            id: r.id,
            backup_config_id: r.backup_config_id,
            overwrite_behavior: r.overwrite_behavior,
            destination_type: r.destination_type,
            destination_storage_id: r.destination_storage_id,
            destination_prefix: r.destination_prefix,
            status: r.status,
            total_files: r.total_files,
            original_bytes: r.original_bytes,
            restored_bytes: r.restored_bytes,
            started_at: r.started_at,
            completed_at: r.completed_at,
        };
        let pending_files = self.pending_files(job.id).await?;

        Ok(GetResumableRestoreJobResponse {
            job: Some(ResumableRestoreJob { job, pending_files }),
        })
    }

    /// Moves this device's 'running' restore jobs to 'interrupted'. Only safe at app
    /// start, when no restore can be live in this device's process.
    async fn abandon_stale_jobs(
        &self,
        user_id: Uuid,
        req: AbandonStaleRestoreJobsRequest,
    ) -> CoreResult<AbandonStaleRestoreJobsResponse> {
        let result = sqlx::query!(
            r#"
            UPDATE restore_jobs
            SET status = 'interrupted',
                error_message = 'Restore was interrupted (app closed or connection lost)'
            WHERE user_id = $1 AND status = 'running'
              AND (device_id = $2 OR device_id IS NULL)
            "#,
            user_id,
            req.device_id,
        )
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        Ok(AbandonStaleRestoreJobsResponse {
            count: u32::try_from(result.rows_affected()).unwrap_or(u32::MAX),
        })
    }

    /// Claims an interrupted job: interrupted → running in one UPDATE, so two resume
    /// attempts can't both win. A legacy job without a device is adopted by the
    /// resuming device (the composite FK checks the device is the user's).
    async fn resume_job(
        &self,
        user_id: Uuid,
        req: ResumeRestoreJobRequest,
    ) -> CoreResult<ResumeRestoreJobResponse> {
        let row = sqlx::query!(
            r#"
            UPDATE restore_jobs
            SET status = 'running',
                error_message = NULL,
                completed_at = NULL,
                device_id = COALESCE(device_id, $3)
            WHERE id = $1 AND user_id = $2 AND status = 'interrupted'
              AND (device_id = $3 OR device_id IS NULL)
            RETURNING id, backup_config_id, overwrite_behavior,
                      destination_type, destination_storage_id, destination_prefix,
                      status,
                      total_files, original_bytes, restored_bytes, started_at, completed_at
            "#,
            req.id,
            user_id,
            req.device_id,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx_error)?
        .ok_or_else(|| {
            CoreError::conflict(
                "restore job is not interrupted on this device (already resumed, finished or not found)",
            )
        })?;

        let job = RestoreJobSummary {
            id: row.id,
            backup_config_id: row.backup_config_id,
            overwrite_behavior: row.overwrite_behavior,
            destination_type: row.destination_type,
            destination_storage_id: row.destination_storage_id,
            destination_prefix: row.destination_prefix,
            status: row.status,
            total_files: row.total_files,
            original_bytes: row.original_bytes,
            restored_bytes: row.restored_bytes,
            started_at: row.started_at,
            completed_at: row.completed_at,
        };
        let pending_files = self.pending_files(job.id).await?;

        Ok(ResumeRestoreJobResponse {
            job: ResumableRestoreJob { job, pending_files },
        })
    }
}
