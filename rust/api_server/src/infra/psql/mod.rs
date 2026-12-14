use sha2::{Digest, Sha256};

use crate::core::{CoreError, CoreResult};

pub mod pg_auth_repo;
pub mod pg_backup_config_repo;
pub mod pg_backup_job_repo;
pub mod pg_blog_repo;
pub mod pg_chunk_repo;
pub mod pg_dashboard_repo;
pub mod pg_email_template_repo;
pub mod pg_encrypted_dek_repo;
pub mod pg_gc_repo;
pub mod pg_local_device_repo;
pub mod pg_password_reset_token_repo;
pub mod pg_policy_repo;
pub mod pg_recovery_export_repo;
pub mod pg_refresh_token_repo;
pub mod pg_remote_file_version;
pub mod pg_remote_storage_repo;
pub mod pg_restore_job_repo;
pub mod pg_security_event_repo;
pub mod pg_user_repo;
pub mod pg_verification_code_repo;
pub mod user_role_type;

pub fn map_sqlx_error(error: sqlx::Error) -> CoreError {
    CoreError::database(error)
}

/// Turns "the UPDATE/INSERT matched no row" into NotFound.
///
/// Why: job and job-file writes are filtered by the authenticated user, so a zero
/// row count means the id doesn't exist *or belongs to someone else*. Both fail the
/// same way (the caller can't tell which), and loudly: a silent success would hide
/// lost progress or a write aimed at another user's row.
pub fn require_affected(rows_affected: u64, what: &str) -> CoreResult<()> {
    if rows_affected == 0 {
        Err(CoreError::not_found(format!("{what} not found")))
    } else {
        Ok(())
    }
}

/// Turns the result of a `fetch_optional` into the row, or NotFound when there is none.
///
/// Why: `fetch_one` reports "no row" as `sqlx::Error::RowNotFound`, which
/// `map_sqlx_error` turns into a database error (HTTP 500). For lookups by a
/// caller-supplied id, no row is an expected outcome and must be a 404. Queries
/// filtered by the authenticated user also return no row for another user's id, so
/// "does not exist" and "not yours" fail the same way and the caller can't tell which.
pub fn require_row<T>(row: Option<T>, what: &str) -> CoreResult<T> {
    row.ok_or_else(|| CoreError::not_found(format!("{what} not found")))
}

/// Maps a foreign-key violation on a `*_owned_by_user` composite FK to
/// CoreError::Forbidden: the caller supplied a foreign id that exists but
/// belongs to a different user — an authz failure, not an infra error.
pub fn map_ownership_violation(error: sqlx::Error) -> CoreError {
    if let sqlx::Error::Database(db_err) = &error
        && db_err
            .constraint()
            .is_some_and(|c| c.ends_with("_owned_by_user"))
    {
        return CoreError::forbidden(
            "one or more referenced resources do not belong to this account",
        );
    }
    map_sqlx_error(error)
}

/// SHA-256 of the canonical JSON encoding of `value`, used to detect whether a
/// repeated idempotency key was sent with a semantically different request body.
/// serde_json serializes struct fields in declaration order deterministically,
/// so identical requests always produce identical bytes here.
pub fn fingerprint_request<T: serde::Serialize>(value: &T) -> CoreResult<Vec<u8>> {
    let bytes = serde_json::to_vec(value).map_err(|e| {
        CoreError::internal_with_source(
            "Failed to serialize request for idempotency fingerprint",
            e,
        )
    })?;
    Ok(Sha256::digest(&bytes).to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A write that matched a row succeeds.
    #[test]
    fn require_affected_ok_when_a_row_matched() {
        assert!(require_affected(1, "restore job").is_ok());
    }

    /// A write that matched nothing (unknown id, or another user's job) is NotFound,
    /// never a silent success.
    #[test]
    fn require_affected_not_found_when_nothing_matched() {
        let err = require_affected(0, "restore job file").expect_err("must fail");
        assert!(matches!(err, CoreError::NotFound { .. }), "got {err:?}");
        assert!(err.to_string().contains("restore job file not found"));
    }

    /// A lookup that found its row hands the row back unchanged.
    #[test]
    fn require_row_returns_the_row_when_present() {
        let row = require_row(Some(42_u32), "backup config").expect("row is present");
        assert_eq!(row, 42);
    }

    /// A lookup that found nothing (unknown id, or another user's id when the query
    /// is filtered by user) is NotFound naming the resource, never a database error
    /// (which would be answered with HTTP 500).
    #[test]
    fn require_row_not_found_when_absent() {
        let err = require_row(None::<u32>, "backup config").expect_err("must fail");
        assert!(matches!(err, CoreError::NotFound { .. }), "got {err:?}");
        assert!(err.to_string().contains("backup config not found"));
    }
}
