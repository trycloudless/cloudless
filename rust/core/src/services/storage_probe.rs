//! Storage connection test (UX-SETUP-03): proves write, read and delete access with
//! a real round trip, instead of claiming "write access confirmed" after only
//! checking whether some key exists.

use api_types::remote_storage::{ConnectionProbeReport, ConnectionProbeStep};
use tracing::{info, warn};
use uuid::Uuid;

use crate::{model::app_error::AppError, model::file::ObjectKey, ports::storage::StoragePort};

/// Size of the random test object. Small enough to be instant on any connection.
const PROBE_OBJECT_LEN: usize = 32;

/// Which step a failure happened in, to word the message for the user.
#[derive(Debug, Clone, Copy)]
enum ProbeAction {
    Write,
    Read,
    Delete,
}

impl ProbeAction {
    /// The verb used in user-facing messages ("write", "read", "delete").
    fn verb(self) -> &'static str {
        match self {
            ProbeAction::Write => "write",
            ProbeAction::Read => "read",
            ProbeAction::Delete => "delete",
        }
    }
}

/// Key of a fresh test object: `.cloudless/connection-test/<uuid v7>`. Unique per
/// run, so two concurrent tests never read each other's object.
fn probe_key() -> ObjectKey {
    ObjectKey::new(format!(".cloudless/connection-test/{}", Uuid::now_v7()))
}

/// Turns a storage error into a message that is safe to show: it names the step
/// and a likely cause, never the raw provider error (which can contain endpoints,
/// request ids or key material). The raw error is logged instead.
fn user_message(action: ProbeAction, error: &AppError) -> String {
    let verb = action.verb();
    warn!(step = verb, error = %error, "Storage connection test step failed");
    match error {
        AppError::PermissionDenied { .. } | AppError::AuthTokenExpired { .. } => format!(
            "Access denied: these credentials are not allowed to {verb} files in this storage."
        ),
        AppError::NotFound { .. } => {
            format!("Could not {verb} the test file: the bucket or folder was not found.")
        }
        AppError::Network { .. } => format!(
            "Could not reach the storage service to {verb} the test file. Check the endpoint and your connection."
        ),
        AppError::Validation { .. }
        | AppError::Internal { .. }
        | AppError::Conflict { .. }
        | AppError::LimitReached { .. }
        | AppError::Integrity { .. } => {
            format!("The storage service did not let us {verb} the test file.")
        }
    }
}

/// Writes 32 random bytes to a fresh test key, reads them back and compares, then
/// deletes the object, reporting each step separately.
///
/// - If the write fails, read and delete are `NotRun` (there is nothing to read or
///   delete).
/// - If the read fails or returns different bytes, delete is still attempted so the
///   test object is not left behind.
///
/// Never returns an error: every failure is a step result the UI can show.
pub async fn probe_storage_connection(storage: &dyn StoragePort) -> ConnectionProbeReport {
    let key = probe_key();
    let payload: [u8; PROBE_OBJECT_LEN] = rand::random();
    info!(key = %key.as_str(), "Running storage connection test");

    if let Err(e) = storage.put(&key, payload.to_vec()).await {
        return ConnectionProbeReport {
            write: ConnectionProbeStep::Failed {
                message: user_message(ProbeAction::Write, &e),
            },
            read: ConnectionProbeStep::NotRun,
            delete: ConnectionProbeStep::NotRun,
        };
    }

    let read = match storage.get(&key).await {
        Ok(data) if data == payload => ConnectionProbeStep::Passed,
        Ok(data) => {
            warn!(
                expected_len = PROBE_OBJECT_LEN,
                got_len = data.len(),
                "Storage connection test read back different bytes"
            );
            ConnectionProbeStep::Failed {
                message: "The test file read back did not match what was written.".to_string(),
            }
        }
        Err(e) => ConnectionProbeStep::Failed {
            message: user_message(ProbeAction::Read, &e),
        },
    };

    let delete = match storage.delete(&key).await {
        Ok(()) => ConnectionProbeStep::Passed,
        Err(e) => ConnectionProbeStep::Failed {
            message: user_message(ProbeAction::Delete, &e),
        },
    };

    let report = ConnectionProbeReport {
        write: ConnectionProbeStep::Passed,
        read,
        delete,
    };
    info!(
        can_back_up = report.can_back_up(),
        delete_failed = report.delete_failed(),
        "Storage connection test finished"
    );
    report
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;
    use crate::model::base::AppResult;

    /// In-memory storage whose individual operations can be made to misbehave.
    #[derive(Default)]
    struct MockStorage {
        objects: Mutex<HashMap<String, Vec<u8>>>,
        /// Fail `put` with PermissionDenied.
        fail_put: bool,
        /// Return these bytes from `get` instead of what was stored.
        corrupt_get: Option<Vec<u8>>,
        /// Fail `delete` with PermissionDenied.
        fail_delete: bool,
        /// Every call made, in order, e.g. "put", "get", "delete".
        calls: Mutex<Vec<&'static str>>,
    }

    /// The error a provider returns when the credentials lack a permission.
    fn denied() -> AppError {
        AppError::PermissionDenied {
            message: "AccessDenied for arn:aws:iam::123:user/secret-user".to_string(),
            source: None,
        }
    }

    #[async_trait]
    impl StoragePort for MockStorage {
        async fn put(&self, key: &ObjectKey, data: Vec<u8>) -> AppResult<()> {
            self.calls.lock().unwrap().push("put");
            if self.fail_put {
                return Err(denied());
            }
            self.objects
                .lock()
                .unwrap()
                .insert(key.as_str().to_string(), data);
            Ok(())
        }
        async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
            self.calls.lock().unwrap().push("get");
            if let Some(bytes) = &self.corrupt_get {
                return Ok(bytes.clone());
            }
            self.objects
                .lock()
                .unwrap()
                .get(key.as_str())
                .cloned()
                .ok_or(AppError::NotFound {
                    message: "missing".to_string(),
                    source: None,
                })
        }
        async fn delete(&self, key: &ObjectKey) -> AppResult<()> {
            self.calls.lock().unwrap().push("delete");
            if self.fail_delete {
                return Err(denied());
            }
            self.objects.lock().unwrap().remove(key.as_str());
            Ok(())
        }
        async fn list(&self, _prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
            Ok(vec![])
        }
        async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
            Ok(self.objects.lock().unwrap().contains_key(key.as_str()))
        }
    }

    /// Healthy storage: all three steps pass and the test object is gone afterwards.
    #[tokio::test]
    async fn all_steps_pass_and_object_is_removed() {
        let storage = MockStorage::default();
        let report = probe_storage_connection(&storage).await;

        assert_eq!(report.write, ConnectionProbeStep::Passed);
        assert_eq!(report.read, ConnectionProbeStep::Passed);
        assert_eq!(report.delete, ConnectionProbeStep::Passed);
        assert!(report.can_back_up());
        assert!(storage.objects.lock().unwrap().is_empty());
    }

    /// Storage returns different bytes: read fails (so backups are blocked), but
    /// delete is still attempted so the test object is cleaned up.
    #[tokio::test]
    async fn read_mismatch_fails_read_and_still_deletes() {
        let storage = MockStorage {
            corrupt_get: Some(vec![0; PROBE_OBJECT_LEN]),
            ..Default::default()
        };
        let report = probe_storage_connection(&storage).await;

        assert_eq!(report.write, ConnectionProbeStep::Passed);
        assert!(matches!(report.read, ConnectionProbeStep::Failed { .. }));
        assert_eq!(report.delete, ConnectionProbeStep::Passed);
        assert!(!report.can_back_up());
        assert_eq!(*storage.calls.lock().unwrap(), vec!["put", "get", "delete"]);
    }

    /// Credentials that can write and read but not delete: delete fails, backups
    /// are still allowed (clean-up just won't free space), and the message does
    /// not echo the provider's raw error (which named an IAM user here).
    #[tokio::test]
    async fn delete_failure_still_allows_backups_with_safe_message() {
        let storage = MockStorage {
            fail_delete: true,
            ..Default::default()
        };
        let report = probe_storage_connection(&storage).await;

        assert!(report.can_back_up());
        assert!(report.delete_failed());
        let ConnectionProbeStep::Failed { message } = &report.delete else {
            panic!("delete should have failed: {report:?}");
        };
        assert!(message.contains("delete"), "names the step: {message}");
        assert!(!message.contains("secret-user"), "no raw provider error");
    }

    /// Write denied: read and delete are not attempted at all.
    #[tokio::test]
    async fn write_failure_skips_read_and_delete() {
        let storage = MockStorage {
            fail_put: true,
            ..Default::default()
        };
        let report = probe_storage_connection(&storage).await;

        assert!(matches!(report.write, ConnectionProbeStep::Failed { .. }));
        assert_eq!(report.read, ConnectionProbeStep::NotRun);
        assert_eq!(report.delete, ConnectionProbeStep::NotRun);
        assert_eq!(*storage.calls.lock().unwrap(), vec!["put"]);
    }

    /// Each run uses a new key under the reserved prefix.
    #[test]
    fn probe_keys_are_unique_and_prefixed() {
        let a = probe_key();
        let b = probe_key();
        assert!(a.as_str().starts_with(".cloudless/connection-test/"));
        assert_ne!(a.as_str(), b.as_str());
    }
}
