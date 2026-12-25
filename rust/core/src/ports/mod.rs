use std::{path::PathBuf, time::SystemTime};

use tokio::sync::mpsc;

pub mod api;
pub mod local_index;

use crate::{
    domain::dek::Dek,
    model::base::{AppResult, Chunk, ChunkMeta, EncryptedData},
};

pub mod recovery_export_state;
pub mod storage;
pub mod storage_opener;

pub trait AsyncChunker {
    fn stream_chunks(&self, path: PathBuf) -> mpsc::Receiver<AppResult<Chunk>>;
    fn stream_chunks_meta(&self, path: PathBuf) -> mpsc::Receiver<AppResult<ChunkMeta>>;
}

/// Writes a restored file to its destination from an ordered stream of plaintext chunks.
///
/// This is the write-side counterpart of [`AsyncChunker`]: restore logic produces chunks,
/// the adapter decides how they reach disk. Contract (all implementations MUST keep it):
/// - Nothing appears at `dest` unless every chunk arrived and the total length equals
///   `expected_len` (a truncated stream is an error, never a short file).
/// - An `Err` item in the stream aborts the write and is returned unchanged.
/// - On any failure the existing file at `dest` (if any) is left untouched and no
///   temporary data is left behind.
/// - Memory use is independent of file size (chunks are written as they arrive).
/// - When a modified time is given, the file at `dest` carries it once committed.
///   Setting it is best effort: if the filesystem refuses, the write still succeeds
///   (the restored bytes matter more than the timestamp). Creation and access times
///   are not changed.
#[async_trait::async_trait]
pub trait RestoreFileWriter: Send + Sync {
    /// Writes `dest` without setting its modified time (it gets the time of the write).
    async fn write_atomically(
        &self,
        dest: PathBuf,
        expected_len: u64,
        chunks: mpsc::Receiver<AppResult<Vec<u8>>>,
    ) -> AppResult<()> {
        self.write_atomically_with_modified_time(dest, expected_len, None, chunks)
            .await
    }

    /// Writes `dest` like [`Self::write_atomically`] and, when `modified` is `Some`,
    /// gives it that modified time: the original file's time recorded at backup, so a
    /// restored file sorts where it did before (galleries and file managers use it).
    async fn write_atomically_with_modified_time(
        &self,
        dest: PathBuf,
        expected_len: u64,
        modified: Option<SystemTime>,
        chunks: mpsc::Receiver<AppResult<Vec<u8>>>,
    ) -> AppResult<()>;
}

pub trait Compressor: Send + Sync {
    fn compress(&self, data: &[u8]) -> AppResult<Vec<u8>>;
    fn decompress(&self, data: &[u8]) -> AppResult<Vec<u8>>;
}

//todo: try removing Send + Sync
pub trait Encryptor: Send + Sync {
    fn encrypt(&self, data: &[u8]) -> AppResult<EncryptedData>;
    fn decrypt(&self, data: &EncryptedData) -> AppResult<Vec<u8>>;
}

#[async_trait::async_trait]
pub trait KeyManager: Send + Sync + 'static {
    async fn load_or_create_dek(&self) -> AppResult<Dek>;
    async fn rotate_kek(&self, new_passphrase: &str) -> AppResult<()>;
    // `rotate_dek` was removed on purpose. Rotating the DEK re-encrypts chunks with new
    // nonces, but the server's chunk upsert is `ON CONFLICT (hash, user_id, storage_id)
    // DO NOTHING` (`api_server/src/infra/psql/pg_chunk_repo.rs`), so it would keep the
    // old nonce and make those chunks undecryptable on restore. Do not reintroduce DEK
    // rotation without changing that upsert to update `storage_meta`, plus a restore
    // test that spans a rotation. See `docs/engineering/known_issues.md`.
}

#[async_trait::async_trait]
pub trait FileManager: Send + Sync + 'static {
    async fn upload(&self, path: PathBuf) -> AppResult<()>;
    async fn download(&self, path: PathBuf) -> AppResult<()>;
}

#[async_trait::async_trait]
pub trait Api: Send + Sync + 'static {
    async fn get_chunk(&self, file_id: String, chunk_hash: [u8; 32]) -> AppResult<Vec<u8>>;
}
