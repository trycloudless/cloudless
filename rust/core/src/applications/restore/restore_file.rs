use std::{path::PathBuf, time::SystemTime};

use api_types::{chunk::ChunkStorageMeta, restore_file_info::RestoreChunkInfo};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info};

use crate::{
    adapters::zstd_compressor::ZstdCompressor,
    domain::{
        chunk_codec::{ChunkCodec, ChunkReadError},
        dek::Dek,
    },
    model::file::ObjectKey,
    model::{app_error::AppError, base::AppResult},
    ports::{RestoreFileWriter, storage::StoragePort},
};

/// Metadata about a restored chunk, sent through the mpsc channel for progress tracking.
#[derive(Debug)]
pub struct RestoreChunkMeta {
    pub index: i32,
    pub size: u32,
}

/// Restores a single file by downloading, decrypting, decompressing, and reassembling its chunks.
///
/// This is the reverse of `backup_file`. For each chunk (ordered by chunk_index):
/// 1. Downloads the chunk object from remote storage using the chunk's storage key.
/// 2. Decrypts it with the legacy or v2 reader (see the read rule in
///    [`crate::domain::chunk_codec`]) and decompresses it with zstd.
/// 3. Verifies the plaintext against the row's chunk id (SHA-256 for legacy
///    chunks, the keyed id for v2). On a mismatch the restore of this file is aborted.
/// 4. Streams `RestoreChunkMeta` back through an mpsc channel for progress tracking.
///
/// Each verified chunk is appended to `<dest>.cloudless.tmp` as soon as it is ready, so
/// memory stays at about one chunk even for multi-GB files. When every chunk is done the
/// temp file is fsynced and renamed onto `dest`; on any failure it is deleted, so a
/// partial file never appears at `dest`.
///
/// Note: integrity is verified per chunk. A full-file hash is not stored
/// in the current metadata schema, so no file-level verification is performed.
///
/// The function spawns a background tokio task and returns a receiver immediately.
///
/// Cancelling `cancel` stops the download at the next chunk boundary (or abandons the
/// chunk in flight) and hands the writer an error, so `<dest>.cloudless.tmp` is deleted
/// and `dest` is left untouched. The returned stream then yields that error and closes
/// only after the writer has finished, so a caller that drains it knows the temp file
/// is already gone.
///
/// The restored file gets the time of the restore as its modified time; use
/// [`restore_file_with_modified_time`] to give it the original file's time.
pub fn restore_file<S, W>(
    storage: S,
    writer: W,
    chunks_info: Vec<RestoreChunkInfo>,
    dest_path: PathBuf,
    dek: Dek,
    cancel: CancellationToken,
) -> mpsc::Receiver<AppResult<RestoreChunkMeta>>
where
    S: StoragePort + 'static,
    W: RestoreFileWriter + 'static,
{
    restore_file_with_modified_time(storage, writer, chunks_info, dest_path, None, dek, cancel)
}

/// [`restore_file`], and when `modified` is `Some` the restored file is given that
/// modified time (the original file's, as recorded at backup) instead of the time of
/// the restore. Setting the time is best effort and never fails the restore (see
/// [`RestoreFileWriter::write_atomically_with_modified_time`]).
#[tracing::instrument(skip(storage, writer, dek, chunks_info, cancel, modified), fields(dest = %dest_path.display(), num_chunks = chunks_info.len()))]
pub fn restore_file_with_modified_time<S, W>(
    storage: S,
    writer: W,
    chunks_info: Vec<RestoreChunkInfo>,
    dest_path: PathBuf,
    modified: Option<SystemTime>,
    dek: Dek,
    cancel: CancellationToken,
) -> mpsc::Receiver<AppResult<RestoreChunkMeta>>
where
    S: StoragePort + 'static,
    W: RestoreFileWriter + 'static,
{
    let (tx, rx) = mpsc::channel(16);

    tokio::spawn(async move {
        let setup = ChunkCodec::new(&dek)
            .and_then(|codec| expected_file_len(&chunks_info).map(|len| (codec, len)));
        let (codec, expected_len) = match setup {
            Ok(v) => v,
            Err(e) => {
                error!(error = %e, "Failed to prepare file restore");
                let _ = tx.send(Err(e)).await;
                return;
            }
        };
        let compressor = ZstdCompressor::new(4);
        info!(num_chunks = chunks_info.len(), dest = %dest_path.display(), "Starting file restore");

        // Small buffer: at most a couple of decrypted chunks are in flight, so memory
        // stays bounded no matter how large the file is.
        let (data_tx, data_rx) = mpsc::channel::<AppResult<Vec<u8>>>(2);

        // Producer: download → decrypt → decompress → verify each chunk, in order,
        // feeding the writer and reporting progress. Stops at the first failure and
        // hands that failure to the writer so it discards the partial file.
        let produce = async {
            // Move the sender in so it is dropped (closing the stream) when this ends.
            let data_tx = data_tx;
            for chunk_info in &chunks_info {
                debug!(chunk_index = chunk_info.chunk_index, "Restoring chunk");
                // Cooperative cancel: checked before each chunk and raced against the
                // chunk in flight. `biased` makes an already-cancelled token win.
                let restored = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        info!("Restore cancelled; discarding the partial file");
                        let _ = data_tx.send(Err(cancelled_error())).await;
                        return;
                    }
                    restored = restore_single_chunk(&storage, &codec, &compressor, chunk_info) => restored,
                };
                match restored {
                    Ok((data, meta)) => {
                        if data_tx.send(Ok(data)).await.is_err() {
                            // Writer already failed; its error is reported below.
                            return;
                        }
                        if tx.send(Ok(meta)).await.is_err() {
                            // Job cancelled: closing the stream early makes the writer's
                            // length check reject the partial file.
                            return;
                        }
                    }
                    Err(e) => {
                        error!(chunk_index = chunk_info.chunk_index, error = %e, "Chunk restore failed");
                        let _ = data_tx.send(Err(e)).await;
                        return;
                    }
                }
            }
        };
        let ((), write_result) = tokio::join!(
            produce,
            writer.write_atomically_with_modified_time(
                dest_path.clone(),
                expected_len,
                modified,
                data_rx
            )
        );

        if let Err(e) = write_result {
            error!(dest = %dest_path.display(), error = %e, "Restored file was not written");
            let _ = tx.send(Err(e)).await;
        }
    });

    rx
}

/// Error handed to the writer when the user cancels, so it deletes the temp file.
/// The restore job knows the cause from its own token; this text is only logged.
fn cancelled_error() -> AppError {
    AppError::Internal {
        message: "Restore cancelled by user".to_string(),
        source: None,
    }
}

/// Sums the plaintext chunk sizes into the exact file length the writer must produce.
///
/// Fails on a negative size rather than guessing: a negative size means corrupted
/// metadata, and restoring with a wrong length would hide that.
fn expected_file_len(chunks: &[RestoreChunkInfo]) -> AppResult<u64> {
    chunks.iter().try_fold(0_u64, |total, chunk| {
        u64::try_from(chunk.size)
            .map(|size| total + size)
            .map_err(|_| AppError::Integrity {
                message: format!(
                    "Chunk {} has a negative size ({})",
                    chunk.chunk_index, chunk.size
                ),
                source: None,
            })
    })
}

/// Downloads one chunk and reads it with [`ChunkCodec::read`], which picks the
/// legacy or v2 reader from the chunk's DB row and object header (see the read
/// rule in [`crate::domain::chunk_codec`]) and checks the plaintext against the
/// row's chunk id.
///
/// Returns the plaintext (for reassembly) and a RestoreChunkMeta for progress
/// tracking. A download failure keeps its own error; anything wrong with the
/// bytes is an [`AppError::Integrity`] naming the chunk.
pub(crate) async fn restore_single_chunk(
    storage: &dyn StoragePort,
    codec: &ChunkCodec,
    compressor: &ZstdCompressor,
    chunk_info: &RestoreChunkInfo,
) -> AppResult<(Vec<u8>, RestoreChunkMeta)> {
    let ChunkStorageMeta::ObjectStore(object_meta) = &chunk_info.storage_meta;
    let storage_key = ObjectKey::new(object_meta.key.clone());

    // Download the object from remote storage.
    let object = storage.get(&storage_key).await?;

    let read = codec
        .read(
            compressor,
            &object,
            &chunk_info.hash,
            object_meta.encryption.as_ref(),
        )
        .map_err(|e| chunk_read_error(chunk_info.chunk_index, e))?;
    debug!(chunk_index = chunk_info.chunk_index, format = ?read.format, "Chunk read and verified");

    let meta = RestoreChunkMeta {
        index: chunk_info.chunk_index,
        size: read.plaintext.len() as u32,
    };

    Ok((read.plaintext, meta))
}

/// Wraps a failure to read one chunk as [`AppError::Integrity`] naming the
/// chunk, keeping the original error as the source for logs.
fn chunk_read_error(chunk_index: i32, source: ChunkReadError) -> AppError {
    AppError::Integrity {
        message: format!("Chunk {chunk_index} {source}"),
        source: Some(Box::new(source)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        adapters::{
            aes_gcm_encryptor::AesGcmEncryptor,
            local_fs_restore_file_writer::{LocalFsRestoreFileWriter, temp_path_for},
            zstd_compressor::ZstdCompressor,
        },
        model::file::ObjectKey,
        ports::{Compressor, Encryptor, storage::StoragePort},
    };
    use api_types::{
        chunk::{ChunkEncryptionMeta, ChunkObjectStoreMeta, ChunkStorageMeta},
        common::EncryptionAlgorithm,
        restore_file_info::RestoreChunkInfo,
    };
    use async_trait::async_trait;
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// In-memory storage mock that returns pre-loaded data by key.
    struct MockStorage {
        data: Mutex<HashMap<String, Vec<u8>>>,
    }

    impl MockStorage {
        fn new() -> Self {
            Self {
                data: Mutex::new(HashMap::new()),
            }
        }

        fn insert(&self, key: &str, value: Vec<u8>) {
            self.data.lock().unwrap().insert(key.to_string(), value);
        }
    }

    #[async_trait]
    impl StoragePort for MockStorage {
        async fn put(&self, _key: &ObjectKey, _data: Vec<u8>) -> AppResult<()> {
            unimplemented!()
        }
        async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
            let data = self.data.lock().unwrap();
            data.get(key.as_str()).cloned().ok_or_else(|| {
                crate::model::app_error::AppError::Internal {
                    message: format!("key not found: {}", key.as_str()),
                    source: None,
                }
            })
        }
        async fn delete(&self, _key: &ObjectKey) -> AppResult<()> {
            unimplemented!()
        }
        async fn list(&self, _prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
            unimplemented!()
        }
        async fn exists(&self, _key: &ObjectKey) -> AppResult<bool> {
            unimplemented!()
        }
    }

    /// Helper: creates a DEK, encrypts and compresses raw data, returns
    /// (ciphertext, nonce, dek) suitable for building RestoreChunkInfo.
    fn prepare_chunk_data(raw_data: &[u8]) -> (Vec<u8>, Vec<u8>, Dek) {
        let dek = Dek::generate().expect("DEK generation should succeed");
        let encryptor = AesGcmEncryptor::new(&dek).expect("encryptor creation should succeed");
        let compressor = ZstdCompressor::new(4);

        let compressed = compressor
            .compress(raw_data)
            .expect("compression should succeed");
        let encrypted = encryptor
            .encrypt(&compressed)
            .expect("encryption should succeed");

        let nonce = encrypted.nonce.clone();
        let ciphertext = encrypted.ciphertext;

        (ciphertext, nonce, dek)
    }

    /// Golden: the restore path reads a legacy chunk object exactly as every
    /// existing backup stores it. The object bytes, the nonce in the DB row, the
    /// object name and the SHA-256 in `chunks.hash` are the fixed fixture values;
    /// the chunk must come back as the fixed plaintext. This must keep passing
    /// unchanged for as long as legacy backups exist.
    #[tokio::test]
    async fn legacy_chunk_object_golden_restores() {
        use crate::test_fixtures::legacy::{
            CHUNK_NONCE, CHUNK_OBJECT_HEX, CHUNK_OBJECT_KEY, CHUNK_PLAINTEXT, CHUNK_SHA256_HEX,
            dek, unhex,
        };

        let storage = MockStorage::new();
        storage.insert(CHUNK_OBJECT_KEY, unhex(CHUNK_OBJECT_HEX));
        let chunk_info = RestoreChunkInfo {
            chunk_id: uuid::Uuid::now_v7(),
            chunk_index: 0,
            hash: unhex(CHUNK_SHA256_HEX),
            size: CHUNK_PLAINTEXT.len() as i64,
            storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                key: CHUNK_OBJECT_KEY.into(),
                hash: CHUNK_SHA256_HEX.into(),
                encryption: Some(ChunkEncryptionMeta {
                    nonce: CHUNK_NONCE.to_vec(),
                    algorithm: EncryptionAlgorithm::Aes256Gcm,
                }),
            }),
        };

        let codec = ChunkCodec::new(&dek()).expect("codec");
        let (plaintext, meta) =
            restore_single_chunk(&storage, &codec, &ZstdCompressor::new(4), &chunk_info)
                .await
                .expect("legacy chunk restores");
        assert_eq!(plaintext, CHUNK_PLAINTEXT);
        assert_eq!(meta.index, 0);
        assert_eq!(meta.size, CHUNK_PLAINTEXT.len() as u32);
    }

    /// Tests that restore_file successfully restores a single-chunk file.
    #[tokio::test]
    async fn test_restore_file_single_chunk_success() {
        let raw_data = b"Hello, Cloudless! This is test data for restore.";
        let (ciphertext, nonce, dek) = prepare_chunk_data(raw_data);

        // Compute expected hash of raw data
        let mut hasher = Sha256::new();
        hasher.update(raw_data);
        let hash: Vec<u8> = hasher.finalize().to_vec();

        let storage = MockStorage::new();
        storage.insert("chunks/test-chunk-1", ciphertext);

        let chunk_info = RestoreChunkInfo {
            chunk_id: uuid::Uuid::now_v7(),
            chunk_index: 0,
            hash,
            size: raw_data.len() as i64,
            storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                key: "chunks/test-chunk-1".into(),
                hash: "unused".into(),
                encryption: Some(ChunkEncryptionMeta {
                    nonce,
                    algorithm: EncryptionAlgorithm::Aes256Gcm,
                }),
            }),
        };

        let dest_dir = tempfile::tempdir().expect("failed to create temp dir");
        let dest_path = dest_dir.path().join("restored_file.txt");

        let mut rx = restore_file(
            storage,
            LocalFsRestoreFileWriter,
            vec![chunk_info],
            dest_path.clone(),
            dek,
            CancellationToken::new(),
        );

        let mut received_metas = Vec::new();
        while let Some(result) = rx.recv().await {
            match result {
                Ok(meta) => received_metas.push(meta),
                Err(e) => panic!("restore_file returned error: {e}"),
            }
        }

        assert_eq!(received_metas.len(), 1);
        assert_eq!(received_metas[0].index, 0);
        assert_eq!(received_metas[0].size, raw_data.len() as u32);

        // Verify file was written correctly
        let restored = tokio::fs::read(&dest_path)
            .await
            .expect("failed to read restored file");
        assert_eq!(restored, raw_data);
    }

    /// Tests that restore_file correctly reassembles a multi-chunk file.
    #[tokio::test]
    async fn test_restore_file_multi_chunk_success() {
        let chunk1_data = b"First chunk of data. ";
        let chunk2_data = b"Second chunk of data.";
        let dek = Dek::generate().expect("DEK generation should succeed");
        let encryptor = AesGcmEncryptor::new(&dek).expect("encryptor creation should succeed");
        let compressor = ZstdCompressor::new(4);

        let storage = MockStorage::new();
        let mut chunks_info = Vec::new();

        for (i, raw) in [chunk1_data.as_slice(), chunk2_data.as_slice()]
            .iter()
            .enumerate()
        {
            let compressed = compressor.compress(raw).expect("compress");
            let encrypted = encryptor.encrypt(&compressed).expect("encrypt");

            let mut hasher = Sha256::new();
            hasher.update(raw);
            let hash: Vec<u8> = hasher.finalize().to_vec();

            let key = format!("chunks/multi-{i}");
            storage.insert(&key, encrypted.ciphertext.clone());

            chunks_info.push(RestoreChunkInfo {
                chunk_id: uuid::Uuid::now_v7(),
                chunk_index: i as i32,
                hash,
                size: raw.len() as i64,
                storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                    key,
                    hash: "unused".into(),
                    encryption: Some(ChunkEncryptionMeta {
                        nonce: encrypted.nonce,
                        algorithm: EncryptionAlgorithm::Aes256Gcm,
                    }),
                }),
            });
        }

        let dest_dir = tempfile::tempdir().expect("failed to create temp dir");
        let dest_path = dest_dir.path().join("multi_chunk_restored.txt");

        let mut rx = restore_file(
            storage,
            LocalFsRestoreFileWriter,
            chunks_info,
            dest_path.clone(),
            dek,
            CancellationToken::new(),
        );

        let mut count = 0;
        while let Some(result) = rx.recv().await {
            result.expect("chunk restore should succeed");
            count += 1;
        }
        assert_eq!(count, 2);

        let restored = tokio::fs::read(&dest_path).await.expect("failed to read");
        let mut expected = Vec::new();
        expected.extend_from_slice(chunk1_data);
        expected.extend_from_slice(chunk2_data);
        assert_eq!(restored, expected);
    }

    /// Tests that restore_file returns an error when storage download fails.
    #[tokio::test]
    async fn test_restore_file_storage_error() {
        let dek = Dek::generate().expect("DEK generation should succeed");
        let storage = MockStorage::new(); // Empty — no data stored

        let chunk_info = RestoreChunkInfo {
            chunk_id: uuid::Uuid::now_v7(),
            chunk_index: 0,
            hash: vec![0u8; 32],
            size: 100,
            storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                key: "chunks/nonexistent".into(),
                hash: "unused".into(),
                encryption: Some(ChunkEncryptionMeta {
                    nonce: vec![0u8; 12],
                    algorithm: EncryptionAlgorithm::Aes256Gcm,
                }),
            }),
        };

        let dest_dir = tempfile::tempdir().expect("failed to create temp dir");
        let dest_path = dest_dir.path().join("should_not_exist.txt");

        let mut rx = restore_file(
            storage,
            LocalFsRestoreFileWriter,
            vec![chunk_info],
            dest_path.clone(),
            dek,
            CancellationToken::new(),
        );

        let result = rx
            .recv()
            .await
            .expect("should receive at least one message");
        assert!(result.is_err(), "Expected error for missing storage key");
        assert!(!dest_path.exists(), "File should not be written on error");
    }

    /// Tests that restore_file detects hash mismatch after decryption.
    #[tokio::test]
    async fn test_restore_file_hash_mismatch() {
        let raw_data = b"Correct data";
        let (ciphertext, nonce, dek) = prepare_chunk_data(raw_data);

        let storage = MockStorage::new();
        storage.insert("chunks/hash-mismatch", ciphertext);

        // Provide wrong hash (all zeros instead of actual SHA-256)
        let chunk_info = RestoreChunkInfo {
            chunk_id: uuid::Uuid::now_v7(),
            chunk_index: 0,
            hash: vec![0u8; 32], // Wrong hash
            size: raw_data.len() as i64,
            storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                key: "chunks/hash-mismatch".into(),
                hash: "unused".into(),
                encryption: Some(ChunkEncryptionMeta {
                    nonce,
                    algorithm: EncryptionAlgorithm::Aes256Gcm,
                }),
            }),
        };

        let dest_dir = tempfile::tempdir().expect("failed to create temp dir");
        let dest_path = dest_dir.path().join("hash_mismatch.txt");

        let mut rx = restore_file(
            storage,
            LocalFsRestoreFileWriter,
            vec![chunk_info],
            dest_path.clone(),
            dek,
            CancellationToken::new(),
        );

        let result = rx.recv().await.expect("should receive a message");
        assert!(result.is_err(), "Expected hash mismatch error");
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("hash mismatch"),
            "Error should mention hash mismatch, got: {err_msg}"
        );
    }

    /// Helper: encrypts each raw chunk with `dek`, stores it in `storage` under
    /// `chunks/{prefix}-{i}`, and returns the matching `RestoreChunkInfo` list in order.
    fn build_chunks(
        storage: &MockStorage,
        dek: &Dek,
        prefix: &str,
        raw_chunks: &[&[u8]],
    ) -> Vec<RestoreChunkInfo> {
        let encryptor = AesGcmEncryptor::new(dek).expect("encryptor creation should succeed");
        let compressor = ZstdCompressor::new(4);
        raw_chunks
            .iter()
            .enumerate()
            .map(|(i, raw)| {
                let compressed = compressor.compress(raw).expect("compress");
                let encrypted = encryptor.encrypt(&compressed).expect("encrypt");
                let key = format!("chunks/{prefix}-{i}");
                storage.insert(&key, encrypted.ciphertext);
                RestoreChunkInfo {
                    chunk_id: uuid::Uuid::now_v7(),
                    chunk_index: i as i32,
                    hash: Sha256::digest(raw).to_vec(),
                    size: raw.len() as i64,
                    storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                        key,
                        hash: "unused".into(),
                        encryption: Some(ChunkEncryptionMeta {
                            nonce: encrypted.nonce,
                            algorithm: EncryptionAlgorithm::Aes256Gcm,
                        }),
                    }),
                }
            })
            .collect()
    }

    /// Drains the receiver and returns (successful chunk count, first error if any).
    async fn drain(
        mut rx: mpsc::Receiver<AppResult<RestoreChunkMeta>>,
    ) -> (usize, Option<crate::model::app_error::AppError>) {
        let mut ok = 0;
        while let Some(result) = rx.recv().await {
            match result {
                Ok(_) => ok += 1,
                Err(e) => return (ok, Some(e)),
            }
        }
        (ok, None)
    }

    /// Expected length is the sum of plaintext chunk sizes; an empty file is 0.
    #[test]
    fn test_expected_file_len_sums_sizes() {
        let storage = MockStorage::new();
        let dek = Dek::generate().expect("DEK generation should succeed");
        let chunks = build_chunks(&storage, &dek, "len", &[b"abc", b"de"]);
        assert_eq!(expected_file_len(&chunks).expect("valid sizes"), 5);
        assert_eq!(expected_file_len(&[]).expect("empty is valid"), 0);
    }

    /// A negative chunk size means corrupted metadata: fail loudly, don't guess.
    #[test]
    fn test_expected_file_len_rejects_negative_size() {
        let storage = MockStorage::new();
        let dek = Dek::generate().expect("DEK generation should succeed");
        let mut chunks = build_chunks(&storage, &dek, "neg", &[b"abc"]);
        chunks[0].size = -1;
        assert!(expected_file_len(&chunks).is_err());
    }

    /// A many-chunk file (realistic 4 MiB-ish chunks scaled down) restores byte-for-byte
    /// and leaves no `.cloudless.tmp` behind. This is the streaming path: chunks are
    /// appended to the temp file one at a time instead of being held in memory.
    #[tokio::test]
    async fn test_restore_file_streams_many_chunks_and_cleans_temp() {
        let dek = Dek::generate().expect("DEK generation should succeed");
        let storage = MockStorage::new();
        // 20 chunks of 64 KiB with distinct content per chunk, so order mistakes show up.
        let raw: Vec<Vec<u8>> = (0..20u8)
            .map(|i| {
                (0..65_536u32)
                    .map(|b| (b as u8).wrapping_mul(31) ^ i)
                    .collect()
            })
            .collect();
        let refs: Vec<&[u8]> = raw.iter().map(|c| c.as_slice()).collect();
        let chunks = build_chunks(&storage, &dek, "many", &refs);

        let dest_dir = tempfile::tempdir().expect("failed to create temp dir");
        let dest_path = dest_dir.path().join("nested/dir/big.bin");

        let (ok, err) = drain(restore_file(
            storage,
            LocalFsRestoreFileWriter,
            chunks,
            dest_path.clone(),
            dek,
            CancellationToken::new(),
        ))
        .await;
        assert!(err.is_none(), "unexpected error: {err:?}");
        assert_eq!(ok, 20);

        let restored = tokio::fs::read(&dest_path)
            .await
            .expect("read restored file");
        assert_eq!(
            restored,
            raw.concat(),
            "restored bytes must match original exactly"
        );
        assert!(
            !temp_path_for(&dest_path).exists(),
            "temp file must be renamed away after a successful restore"
        );
    }

    /// If a later chunk fails after earlier chunks were already written to the temp
    /// file, the temp file is deleted and no file appears at the destination.
    /// Before streaming this case never touched disk; now it does, so cleanup matters.
    #[tokio::test]
    async fn test_restore_file_mid_file_failure_removes_temp() {
        let dek = Dek::generate().expect("DEK generation should succeed");
        let storage = MockStorage::new();
        let mut chunks = build_chunks(&storage, &dek, "mid", &[b"chunk zero", b"chunk one"]);
        // Corrupt the expected hash of the second chunk so it fails verification.
        chunks[1].hash = vec![0u8; 32];

        let dest_dir = tempfile::tempdir().expect("failed to create temp dir");
        let dest_path = dest_dir.path().join("partial.txt");

        let (ok, err) = drain(restore_file(
            storage,
            LocalFsRestoreFileWriter,
            chunks,
            dest_path.clone(),
            dek,
            CancellationToken::new(),
        ))
        .await;
        assert_eq!(ok, 1, "first chunk should succeed before the failure");
        assert!(err.is_some(), "second chunk must report an error");
        assert!(!dest_path.exists(), "no partial file at the destination");
        assert!(
            !temp_path_for(&dest_path).exists(),
            "temp file must be cleaned up after a failure"
        );
    }

    /// A failed restore over an existing file must leave the existing file untouched
    /// (the user's current copy is never replaced by a broken restore).
    #[tokio::test]
    async fn test_restore_file_failure_keeps_existing_destination() {
        let dek = Dek::generate().expect("DEK generation should succeed");
        let storage = MockStorage::new();
        let mut chunks = build_chunks(&storage, &dek, "keep", &[b"new content"]);
        chunks[0].hash = vec![0u8; 32];

        let dest_dir = tempfile::tempdir().expect("failed to create temp dir");
        let dest_path = dest_dir.path().join("existing.txt");
        tokio::fs::write(&dest_path, b"original content")
            .await
            .expect("seed existing file");

        let (_, err) = drain(restore_file(
            storage,
            LocalFsRestoreFileWriter,
            chunks,
            dest_path.clone(),
            dek,
            CancellationToken::new(),
        ))
        .await;
        assert!(err.is_some());
        let still_there = tokio::fs::read(&dest_path)
            .await
            .expect("read existing file");
        assert_eq!(still_there, b"original content");
    }

    /// A successful restore over an existing file replaces it completely (no leftover
    /// bytes from a longer previous file, since the temp file is written fresh).
    #[tokio::test]
    async fn test_restore_file_success_replaces_existing_destination() {
        let dek = Dek::generate().expect("DEK generation should succeed");
        let storage = MockStorage::new();
        let chunks = build_chunks(&storage, &dek, "replace", &[b"short"]);

        let dest_dir = tempfile::tempdir().expect("failed to create temp dir");
        let dest_path = dest_dir.path().join("existing.txt");
        tokio::fs::write(&dest_path, b"a much longer previous version of the file")
            .await
            .expect("seed existing file");

        let (_, err) = drain(restore_file(
            storage,
            LocalFsRestoreFileWriter,
            chunks,
            dest_path.clone(),
            dek,
            CancellationToken::new(),
        ))
        .await;
        assert!(err.is_none(), "unexpected error: {err:?}");
        let restored = tokio::fs::read(&dest_path)
            .await
            .expect("read restored file");
        assert_eq!(restored, b"short");
    }

    /// Tests that RestoreChunkMeta fields are correctly populated.
    #[test]
    fn test_restore_chunk_meta_construction() {
        let meta = RestoreChunkMeta {
            index: 5,
            size: 4096,
        };
        assert_eq!(meta.index, 5);
        assert_eq!(meta.size, 4096);
    }

    /// Two MiB, the chunk size every backup made before chunks became exactly
    /// 4 MiB (one tokio read per chunk).
    const OLD_CHUNK: usize = 2 * 1024 * 1024;

    /// Restores `chunks_info` from `storage` into a temp dir through the real
    /// [`restore_file`] path and returns the chunk count and the file's bytes.
    async fn restore_to_bytes(
        storage: MockStorage,
        chunks_info: Vec<RestoreChunkInfo>,
        dek: Dek,
    ) -> (usize, Vec<u8>) {
        let dest_dir = tempfile::tempdir().expect("failed to create temp dir");
        let dest_path = dest_dir.path().join("restored.bin");
        let rx = restore_file(
            storage,
            LocalFsRestoreFileWriter,
            chunks_info,
            dest_path.clone(),
            dek,
            CancellationToken::new(),
        );
        let (count, err) = drain(rx).await;
        assert!(err.is_none(), "restore failed: {err:?}");
        let bytes = tokio::fs::read(&dest_path).await.expect("read restored");
        (count, bytes)
    }

    /// Existing legacy backups hold 2 MiB chunks (SHA-256 ids, nonce in the row).
    /// Restore takes each chunk's size from the server and assumes no chunk
    /// size, so such a file (two full 2 MiB chunks and a short last one) still
    /// restores byte for byte now that new backups use 4 MiB chunks.
    #[tokio::test]
    async fn legacy_2mib_chunks_restore_byte_identical() {
        let data = crate::test_fixtures::short_reads::test_bytes(2 * OLD_CHUNK + 12_345);
        let dek = Dek::generate().expect("DEK generation should succeed");
        let storage = MockStorage::new();
        let parts: Vec<&[u8]> = data.chunks(OLD_CHUNK).collect();
        let chunks_info = build_chunks(&storage, &dek, "legacy-2mib", &parts);
        assert_eq!(chunks_info.len(), 3);

        let (count, restored) = restore_to_bytes(storage, chunks_info, dek).await;
        assert_eq!(count, 3);
        assert_eq!(restored, data);
    }

    /// The same for 2 MiB chunks written in the v2 object format (keyed chunk
    /// id, written by this branch before chunks became 4 MiB), and for a file
    /// whose chunks mix the two formats and both sizes.
    #[tokio::test]
    async fn v2_2mib_and_mixed_size_chunks_restore_byte_identical() {
        use crate::domain::chunk_format_v2::{ChunkIdScheme, seal_chunk_v2};

        let dek = Dek::generate().expect("DEK generation should succeed");
        let codec = ChunkCodec::new(&dek).expect("codec");
        let compressor = ZstdCompressor::new(4);
        // Stores `part` as a v2 object and returns its manifest entry.
        let v2_chunk = |storage: &MockStorage, index: i32, part: &[u8]| {
            let id = codec.v2_keys().chunk_id(part);
            let key = format!("chunks/v2-{index}");
            let compressed = compressor.compress(part).expect("compress");
            let object =
                seal_chunk_v2(codec.v2_keys(), ChunkIdScheme::HmacSha256, &id, &compressed)
                    .expect("seal");
            storage.insert(&key, object);
            RestoreChunkInfo {
                chunk_id: uuid::Uuid::now_v7(),
                chunk_index: index,
                hash: id.to_vec(),
                size: part.len() as i64,
                storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                    key,
                    hash: hex::encode(id),
                    encryption: None,
                }),
            }
        };

        // All v2, 2 MiB chunks.
        let data = crate::test_fixtures::short_reads::test_bytes(2 * OLD_CHUNK + 777);
        let storage = MockStorage::new();
        let chunks_info: Vec<_> = data
            .chunks(OLD_CHUNK)
            .enumerate()
            .map(|(i, part)| v2_chunk(&storage, i as i32, part))
            .collect();
        let (count, restored) = restore_to_bytes(storage, chunks_info, dek.clone()).await;
        assert_eq!(count, 3);
        assert_eq!(restored, data);

        // Mixed: a legacy 2 MiB chunk, then a v2 4 MiB chunk, then a v2 tail.
        let data = crate::test_fixtures::short_reads::test_bytes(3 * OLD_CHUNK + 5);
        let storage = MockStorage::new();
        let mut chunks_info = build_chunks(&storage, &dek, "mixed", &[&data[..OLD_CHUNK]]);
        chunks_info.push(v2_chunk(&storage, 1, &data[OLD_CHUNK..3 * OLD_CHUNK]));
        chunks_info.push(v2_chunk(&storage, 2, &data[3 * OLD_CHUNK..]));
        let (count, restored) = restore_to_bytes(storage, chunks_info, dek).await;
        assert_eq!(count, 3);
        assert_eq!(restored, data);
    }
}
