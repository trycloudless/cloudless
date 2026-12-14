use std::path::{Path, PathBuf};

use async_trait::async_trait;
use tracing::{debug, instrument, trace};

use crate::model::app_error::AppError;
use crate::model::base::AppResult;
use crate::model::file::ObjectKey;
use crate::ports::storage::StoragePort;

/// Storage adapter that reads and writes chunk data to the local filesystem.
///
/// Each [`ObjectKey`] maps to a file at `root_dir/{key}`. Parent directories
/// are created automatically on `put`. This adapter is used for local/USB/NAS
/// backup targets (desktop only).
#[derive(Debug)]
pub struct LocalFsStorageAdaptor {
    root_dir: PathBuf,
}

impl LocalFsStorageAdaptor {
    /// Creates a new adapter rooted at the given directory.
    ///
    /// Returns an error if `root_dir` does not exist or is not a directory.
    pub fn new(root_dir: &str) -> AppResult<Self> {
        let path = PathBuf::from(root_dir);
        if !path.exists() {
            return Err(AppError::NotFound {
                message: format!("storage directory does not exist: {}", root_dir),
                source: None,
            });
        }
        if !path.is_dir() {
            return Err(AppError::Internal {
                message: format!("storage path is not a directory: {}", root_dir),
                source: None,
            });
        }
        Ok(Self { root_dir: path })
    }

    /// Resolves an [`ObjectKey`] to an absolute file path under the root directory.
    fn resolve_path(&self, key: &ObjectKey) -> PathBuf {
        self.root_dir.join(key.as_str())
    }

    /// Decides whether an object that `remove_file` reported as missing is truly
    /// gone (so delete can succeed) or the storage is just not reachable.
    ///
    /// Missing counts as deleted only when the storage root is still a directory
    /// and the object's own folder (e.g. `root/{user_id}/`) exists. A drive that
    /// was unplugged usually removes the root (macOS `/Volumes/...`); an unmounted
    /// mount point usually leaves an empty root without the object's folder. Both
    /// are failures, never "already deleted", so GC does not record chunks as
    /// removed while they still sit on a disconnected drive.
    async fn missing_object_is_deleted(&self, path: &Path) -> AppResult<()> {
        if !is_directory(&self.root_dir).await {
            return Err(AppError::NotFound {
                message: format!(
                    "storage folder is missing or not mounted: {}",
                    self.root_dir.display()
                ),
                source: None,
            });
        }
        let parent_present = match path.parent() {
            Some(parent) => is_directory(parent).await,
            None => false,
        };
        if !parent_present {
            return Err(AppError::NotFound {
                message: format!(
                    "folder for {} is missing in storage {}; the drive may not be mounted",
                    path.display(),
                    self.root_dir.display()
                ),
                source: None,
            });
        }
        debug!("object already deleted");
        Ok(())
    }
}

/// Whether `path` is an existing directory. Any error reading it (not found,
/// permission denied, disconnected drive) counts as "no".
async fn is_directory(path: &Path) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|metadata| metadata.is_dir())
}

#[async_trait]
impl StoragePort for LocalFsStorageAdaptor {
    #[instrument(level = "trace", skip(self, data), fields(key = %key.as_str(), size = data.len()))]
    async fn put(&self, key: &ObjectKey, data: Vec<u8>) -> AppResult<()> {
        let path = self.resolve_path(key);
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| AppError::Internal {
                    message: format!("failed to create parent directories for {}", path.display()),
                    source: Some(e.into()),
                })?;
        }
        tokio::fs::write(&path, &data)
            .await
            .map_err(|e| AppError::Internal {
                message: format!("failed to write chunk to {}", path.display()),
                source: Some(e.into()),
            })?;
        trace!("stored {} bytes", data.len());
        Ok(())
    }

    #[instrument(level = "trace", skip(self), fields(key = %key.as_str()))]
    async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
        let path = self.resolve_path(key);
        tokio::fs::read(&path).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                AppError::NotFound {
                    message: format!("chunk not found: {}", path.display()),
                    source: Some(e.into()),
                }
            } else {
                AppError::Internal {
                    message: format!("failed to read chunk from {}", path.display()),
                    source: Some(e.into()),
                }
            }
        })
    }

    /// Deletes the object's file. Idempotent: an object that is already gone
    /// counts as deleted, but only while the storage folder is reachable (see
    /// [`LocalFsStorageAdaptor::missing_object_is_deleted`]).
    #[instrument(level = "trace", skip(self), fields(key = %key.as_str()))]
    async fn delete(&self, key: &ObjectKey) -> AppResult<()> {
        let path = self.resolve_path(key);
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.missing_object_is_deleted(&path).await
            }
            Err(e) => Err(AppError::Internal {
                message: format!("failed to delete chunk at {}", path.display()),
                source: Some(e.into()),
            }),
        }
    }

    #[instrument(level = "trace", skip(self), fields(prefix = %prefix.as_str()))]
    async fn list(&self, prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
        let prefix_path = self.resolve_path(prefix);
        let search_dir = if prefix_path.is_dir() {
            prefix_path
        } else {
            prefix_path.parent().unwrap_or(&self.root_dir).to_path_buf()
        };

        if !search_dir.exists() {
            return Ok(vec![]);
        }

        let prefix_str = prefix.as_str();
        let mut results = Vec::new();
        collect_keys_recursive(&self.root_dir, &search_dir, prefix_str, &mut results).await?;
        Ok(results)
    }

    #[instrument(level = "trace", skip(self), fields(key = %key.as_str()))]
    async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
        let path = self.resolve_path(key);
        Ok(path.exists())
    }
}

/// Recursively walks `dir` and collects all file keys matching `prefix`.
async fn collect_keys_recursive(
    root: &Path,
    dir: &Path,
    prefix: &str,
    results: &mut Vec<ObjectKey>,
) -> AppResult<()> {
    let mut entries = tokio::fs::read_dir(dir)
        .await
        .map_err(|e| AppError::Internal {
            message: format!("failed to read directory {}", dir.display()),
            source: Some(e.into()),
        })?;

    while let Some(entry) = entries.next_entry().await.map_err(|e| AppError::Internal {
        message: format!("failed to read directory entry in {}", dir.display()),
        source: Some(e.into()),
    })? {
        let path = entry.path();
        if path.is_dir() {
            Box::pin(collect_keys_recursive(root, &path, prefix, results)).await?;
        } else if let Ok(relative) = path.strip_prefix(root) {
            let key = relative.to_string_lossy().to_string();
            if key.starts_with(prefix) {
                results.push(ObjectKey::new(key));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn setup() -> (TempDir, LocalFsStorageAdaptor) {
        let dir = TempDir::new().unwrap();
        let adaptor = LocalFsStorageAdaptor::new(dir.path().to_str().unwrap()).unwrap();
        (dir, adaptor)
    }

    #[tokio::test]
    async fn test_put_and_get() {
        let (_dir, adaptor) = setup();
        let key = ObjectKey::new("chunk-abc123".to_string());
        let data = b"hello world".to_vec();

        adaptor.put(&key, data.clone()).await.unwrap();
        let result = adaptor.get(&key).await.unwrap();

        assert_eq!(result, data);
    }

    #[tokio::test]
    async fn test_exists_true_false() {
        let (_dir, adaptor) = setup();
        let key = ObjectKey::new("chunk-exists-test".to_string());

        assert!(!adaptor.exists(&key).await.unwrap());

        adaptor.put(&key, b"data".to_vec()).await.unwrap();

        assert!(adaptor.exists(&key).await.unwrap());
    }

    #[tokio::test]
    async fn test_delete() {
        let (_dir, adaptor) = setup();
        let key = ObjectKey::new("chunk-delete-test".to_string());

        adaptor.put(&key, b"data".to_vec()).await.unwrap();
        assert!(adaptor.exists(&key).await.unwrap());

        adaptor.delete(&key).await.unwrap();
        assert!(!adaptor.exists(&key).await.unwrap());
    }

    /// An object deleted earlier (e.g. by a GC run whose confirm failed) is
    /// already gone: deleting it again succeeds, since its folder is still there.
    #[tokio::test]
    async fn delete_of_already_missing_object_succeeds() {
        let (_dir, adaptor) = setup();
        let key = ObjectKey::new("user-1/chunk-a".to_string());
        adaptor.put(&key, b"data".to_vec()).await.unwrap();
        adaptor.delete(&key).await.unwrap();

        // Second delete: file is gone, `user-1/` remains.
        adaptor.delete(&key).await.unwrap();
        // A never-written object in the same folder is also "already deleted".
        adaptor
            .delete(&ObjectKey::new("user-1/never-written".to_string()))
            .await
            .unwrap();
    }

    /// The storage folder disappeared (drive unplugged): a missing object must
    /// be a failure, not "already deleted", or GC would forget chunks that still
    /// sit on the drive.
    #[tokio::test]
    async fn delete_when_storage_root_is_gone_fails() {
        let (dir, adaptor) = setup();
        let key = ObjectKey::new("user-1/chunk-a".to_string());
        adaptor.put(&key, b"data".to_vec()).await.unwrap();
        std::fs::remove_dir_all(dir.path()).unwrap();

        let err = adaptor.delete(&key).await.unwrap_err();
        assert!(matches!(err, AppError::NotFound { .. }), "got {err:?}");
        assert!(err.to_string().contains("missing or not mounted"));
    }

    /// An unmounted mount point is an empty folder: the root exists but the
    /// object's folder does not. That is a failure too.
    #[tokio::test]
    async fn delete_when_object_folder_is_missing_fails() {
        let (_dir, adaptor) = setup();
        let err = adaptor
            .delete(&ObjectKey::new("user-1/chunk-a".to_string()))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound { .. }), "got {err:?}");
        assert!(err.to_string().contains("may not be mounted"));
    }

    /// A real delete error (here: the key names a directory) is still an error.
    #[tokio::test]
    async fn delete_of_directory_fails() {
        let (dir, adaptor) = setup();
        std::fs::create_dir_all(dir.path().join("user-1/chunk-a")).unwrap();
        let err = adaptor
            .delete(&ObjectKey::new("user-1/chunk-a".to_string()))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Internal { .. }), "got {err:?}");
    }

    #[tokio::test]
    async fn test_get_nonexistent_returns_error() {
        let (_dir, adaptor) = setup();
        let key = ObjectKey::new("does-not-exist".to_string());

        let result = adaptor.get(&key).await;
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), AppError::NotFound { .. }));
    }

    #[tokio::test]
    async fn test_put_creates_parent_dirs() {
        let (_dir, adaptor) = setup();
        let key = ObjectKey::new("subdir/nested/chunk-nested".to_string());
        let data = b"nested data".to_vec();

        adaptor.put(&key, data.clone()).await.unwrap();
        let result = adaptor.get(&key).await.unwrap();

        assert_eq!(result, data);
    }

    #[tokio::test]
    async fn test_list_with_prefix() {
        let (_dir, adaptor) = setup();

        // Put some keys with different prefixes
        adaptor
            .put(&ObjectKey::new("chunks/aaa".to_string()), b"a".to_vec())
            .await
            .unwrap();
        adaptor
            .put(&ObjectKey::new("chunks/bbb".to_string()), b"b".to_vec())
            .await
            .unwrap();
        adaptor
            .put(&ObjectKey::new("other/ccc".to_string()), b"c".to_vec())
            .await
            .unwrap();

        let listed = adaptor
            .list(&ObjectKey::new("chunks/".to_string()))
            .await
            .unwrap();

        assert_eq!(listed.len(), 2);
        let keys: Vec<&str> = listed.iter().map(|k| k.as_str()).collect();
        assert!(keys.contains(&"chunks/aaa"));
        assert!(keys.contains(&"chunks/bbb"));
    }

    #[tokio::test]
    async fn test_new_nonexistent_dir_returns_error() {
        let result = LocalFsStorageAdaptor::new("/tmp/nonexistent-cloudless-test-dir-12345");
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), AppError::NotFound { .. }));
    }

    #[tokio::test]
    async fn test_large_data_roundtrip() {
        let (_dir, adaptor) = setup();
        let key = ObjectKey::new("large-chunk".to_string());
        // 4 MiB of data (matches CloudLess chunk size)
        let data: Vec<u8> = (0..4 * 1024 * 1024).map(|i| (i % 256) as u8).collect();

        adaptor.put(&key, data.clone()).await.unwrap();
        let result = adaptor.get(&key).await.unwrap();

        assert_eq!(result.len(), data.len());
        assert_eq!(result, data);
    }
}
