//! Read-only storage over the downloaded folders, and chunk checks.
//!
//! [`RecoveryDirStorage`] implements the app's `StoragePort` so the restore
//! code of `cloudless_core` (`restore_file`) can read chunks from local files.
//! It can only read: put, delete and list refuse, so no code path of the tool
//! can change the downloaded backup.
//!
//! [`check_chunk`] reads one chunk the way a restore does (decrypt, decompress,
//! check the chunk id) and is used by `verify` and to pick among ` (n)`
//! duplicate copies before a restore.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use api_types::chunk::ChunkStorageMeta;
use async_trait::async_trait;
use cloudless_core::{
    domain::{chunk_codec::ChunkCodec, recovery_index::IndexChunk},
    model::{app_error::AppError, base::AppResult, file::ObjectKey},
    ports::{Compressor, storage::StoragePort},
};

/// The object name of a chunk: the last `/` segment of its storage key.
pub fn chunk_object_name(chunk: &IndexChunk) -> &str {
    let ChunkStorageMeta::ObjectStore(meta) = &chunk.storage_meta;
    meta.key.rsplit('/').next().unwrap_or(meta.key.as_str())
}

/// Read-only `StoragePort` over a fixed map of object name → local file.
///
/// Keys are looked up by their last `/` segment, because the download may
/// have lost or renamed the `{user_id}/` folder.
#[derive(Debug, Clone, Default)]
pub struct RecoveryDirStorage {
    objects: Arc<HashMap<String, PathBuf>>,
}

impl RecoveryDirStorage {
    /// Builds the storage from resolved object names.
    pub fn new(objects: HashMap<String, PathBuf>) -> Self {
        Self {
            objects: Arc::new(objects),
        }
    }

    /// The local file for `key`, if known.
    fn path_for(&self, key: &ObjectKey) -> Option<&Path> {
        let name = key.as_str().rsplit('/').next()?;
        self.objects.get(name).map(PathBuf::as_path)
    }

    /// The error every write operation returns.
    fn read_only() -> AppError {
        AppError::PermissionDenied {
            message: "the recovery folder is read-only for cloudless-recover".to_string(),
            source: None,
        }
    }
}

#[async_trait]
impl StoragePort for RecoveryDirStorage {
    /// Refused: the tool never writes to the backup.
    async fn put(&self, _key: &ObjectKey, _data: Vec<u8>) -> AppResult<()> {
        Err(Self::read_only())
    }

    /// Reads the object's file. A name that was not found in the folders is
    /// `NotFound` (a missing chunk), never an empty object.
    async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
        let Some(path) = self.path_for(key) else {
            return Err(AppError::NotFound {
                message: "chunk object is not in the downloaded folders".to_string(),
                source: None,
            });
        };
        tokio::fs::read(path).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                AppError::NotFound {
                    message: "chunk object file disappeared".to_string(),
                    source: Some(Box::new(e)),
                }
            } else {
                AppError::Internal {
                    message: format!("cannot read chunk object file: {e}"),
                    source: Some(Box::new(e)),
                }
            }
        })
    }

    /// Refused: the tool never deletes from the backup.
    async fn delete(&self, _key: &ObjectKey) -> AppResult<()> {
        Err(Self::read_only())
    }

    /// Refused: the tool works from the index, never from listings.
    async fn list(&self, _prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
        Err(AppError::PermissionDenied {
            message: "cloudless-recover does not list storage; it reads the index".to_string(),
            source: None,
        })
    }

    /// True when the object's file is known and still exists.
    async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
        match self.path_for(key) {
            Some(path) => Ok(tokio::fs::try_exists(path).await?),
            None => Ok(false),
        }
    }
}

/// The result of reading one chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChunkCheck {
    /// The chunk at this path decrypted and matched its id.
    Ok(PathBuf),
    /// No file with the chunk's name was found.
    Missing,
    /// Files were found but none decrypted and matched; the reason of the last.
    Corrupt(String),
}

/// Reads `chunk` from each candidate in turn and returns the first that
/// decrypts, decompresses and matches its id.
///
/// Uses the same [`ChunkCodec::read`] rule as the app's restore.
pub fn check_chunk(
    codec: &ChunkCodec,
    compressor: &dyn Compressor,
    candidates: &[&Path],
    chunk: &IndexChunk,
) -> ChunkCheck {
    let ChunkStorageMeta::ObjectStore(meta) = &chunk.storage_meta;
    let mut reason = None;
    for path in candidates {
        let object = match std::fs::read(path) {
            Ok(object) => object,
            Err(e) => {
                reason = Some(format!("cannot be read: {e}"));
                continue;
            }
        };
        match codec.read(compressor, &object, &chunk.hash, meta.encryption.as_ref()) {
            Ok(read) if read.plaintext.len() as u64 == chunk.size => {
                return ChunkCheck::Ok(path.to_path_buf());
            }
            Ok(read) => {
                reason = Some(format!(
                    "has {} bytes, the index says {}",
                    read.plaintext.len(),
                    chunk.size
                ));
            }
            Err(e) => reason = Some(e.to_string()),
        }
    }
    match reason {
        None => ChunkCheck::Missing,
        Some(reason) => ChunkCheck::Corrupt(reason),
    }
}

#[cfg(test)]
mod tests {
    use api_types::chunk::ChunkObjectStoreMeta;
    use cloudless_core::{
        adapters::zstd_compressor::ZstdCompressor,
        domain::{
            chunk_format_v2::{ChunkIdScheme, seal_chunk_v2},
            dek::Dek,
        },
    };

    use super::*;

    /// Seals `plaintext` as a v2 chunk; returns the index entry and object bytes.
    fn v2_chunk(codec: &ChunkCodec, plaintext: &[u8]) -> (IndexChunk, Vec<u8>) {
        let compressor = ZstdCompressor::new(4);
        let id = codec.v2_keys().chunk_id(plaintext);
        let compressed = compressor.compress(plaintext).expect("compress");
        let object = seal_chunk_v2(codec.v2_keys(), ChunkIdScheme::HmacSha256, &id, &compressed)
            .expect("seal");
        let name = hex::encode(id);
        let chunk = IndexChunk {
            hash: id.to_vec(),
            size: plaintext.len() as u64,
            storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                key: format!("user/{name}"),
                hash: name,
                encryption: None,
            }),
        };
        (chunk, object)
    }

    /// Put, delete and list refuse; nothing is written to the folder.
    #[tokio::test]
    async fn writes_are_refused() {
        let storage = RecoveryDirStorage::default();
        let key = ObjectKey::new("u/x".into());
        assert!(matches!(
            storage.put(&key, vec![1]).await,
            Err(AppError::PermissionDenied { .. })
        ));
        assert!(storage.delete(&key).await.is_err());
        assert!(storage.list(&key).await.is_err());
    }

    /// Get finds an object by its last key segment; an unknown name is
    /// NotFound and `exists` is false.
    #[tokio::test]
    async fn get_reads_by_object_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("abc");
        std::fs::write(&file, b"data").expect("write");
        let storage = RecoveryDirStorage::new(HashMap::from([("abc".to_string(), file)]));
        let key = ObjectKey::new("any-user-folder/abc".into());
        assert_eq!(storage.get(&key).await.expect("get"), b"data");
        assert!(storage.exists(&key).await.expect("exists"));
        let missing = ObjectKey::new("u/zzz".into());
        assert!(matches!(
            storage.get(&missing).await,
            Err(AppError::NotFound { .. })
        ));
        assert!(!storage.exists(&missing).await.expect("exists"));
    }

    /// A good chunk is Ok; a damaged first copy is skipped for a good ` (1)`
    /// copy; no copy is Missing; only bad copies are Corrupt.
    #[test]
    fn check_chunk_tries_each_candidate() {
        let dek = Dek::generate().expect("dek");
        let codec = ChunkCodec::new(&dek).expect("codec");
        let compressor = ZstdCompressor::new(4);
        let (chunk, object) = v2_chunk(&codec, b"hello chunk");
        let dir = tempfile::tempdir().expect("tempdir");
        let bad = dir.path().join("bad");
        let good = dir.path().join("good");
        std::fs::write(&bad, b"CLv2 not really").expect("write");
        std::fs::write(&good, &object).expect("write");

        assert_eq!(
            check_chunk(&codec, &compressor, &[good.as_path()], &chunk),
            ChunkCheck::Ok(good.clone())
        );
        assert_eq!(
            check_chunk(
                &codec,
                &compressor,
                &[bad.as_path(), good.as_path()],
                &chunk
            ),
            ChunkCheck::Ok(good.clone())
        );
        assert_eq!(
            check_chunk(&codec, &compressor, &[], &chunk),
            ChunkCheck::Missing
        );
        assert!(matches!(
            check_chunk(&codec, &compressor, &[bad.as_path()], &chunk),
            ChunkCheck::Corrupt(_)
        ));
    }

    /// A chunk sealed with another account's key is Corrupt, never Ok.
    #[test]
    fn chunk_of_another_key_is_corrupt() {
        let ours = ChunkCodec::new(&Dek::generate().expect("dek")).expect("codec");
        let theirs = ChunkCodec::new(&Dek::generate().expect("dek")).expect("codec");
        let (chunk, object) = v2_chunk(&theirs, b"secret");
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("x");
        std::fs::write(&path, object).expect("write");
        assert!(matches!(
            check_chunk(&ours, &ZstdCompressor::new(4), &[path.as_path()], &chunk),
            ChunkCheck::Corrupt(_)
        ));
    }

    /// The object name is the last segment of the storage key.
    #[test]
    fn object_name_is_the_last_key_segment() {
        let codec = ChunkCodec::new(&Dek::generate().expect("dek")).expect("codec");
        let (chunk, _) = v2_chunk(&codec, b"x");
        let ChunkStorageMeta::ObjectStore(meta) = &chunk.storage_meta;
        assert_eq!(chunk_object_name(&chunk), meta.hash);
    }
}
