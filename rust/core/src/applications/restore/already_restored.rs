//! Finding a file that an interrupted restore already wrote but never recorded.
//!
//! A restore writes a file (atomically: temp file + rename, or a single `put` for
//! configured storage) and only then records it as done on the server. If the
//! network drops between those two steps, the file is on disk but its job row is
//! still `pending`, so a resume restores it again. With "Keep both" that would add
//! a duplicate `name (1).ext` next to the copy the first run already wrote.
//!
//! On resume, before picking a new "Keep both" name, these helpers look at the
//! original name and the existing `name (n).ext` copies and report one whose
//! content is proven to be the version being restored: same size and every chunk
//! matching its manifest chunk id, read in restore order. A chunk id is either the
//! plain SHA-256 (legacy chunks) or the keyed HMAC (v2 chunks); see
//! [`ChunkCodec::plaintext_matches_id`]. Anything less (other
//! size, other bytes, a symlink, a read error) is not proof, and the caller falls
//! back to the normal "Keep both" behaviour. Nothing here writes, renames or
//! deletes a file.

use std::path::{Path, PathBuf};

use api_types::restore_file_info::RestoreChunkInfo;
use tokio::io::{AsyncRead, AsyncReadExt};
use tracing::{info, warn};

use crate::{
    applications::restore::restore_job::with_keep_both_suffix,
    domain::chunk_codec::ChunkCodec,
    model::{base::AppResult, file::ObjectKey},
    ports::storage::StoragePort,
};

/// Upper bound on `name (n).ext` copies examined, matching the "Keep both" naming
/// loop. The scan also stops at the first free name, since a restore always writes
/// to the first free name.
const MAX_KEEP_BOTH_CANDIDATES: u32 = 10_000;

/// Reads `reader` to the end and reports whether its bytes are exactly the chunks
/// in `chunks` (in that order, which is the order restore writes them): each
/// chunk must match its manifest chunk id under either id scheme (legacy SHA-256
/// or v2 keyed HMAC, checked by `codec`) and nothing may follow the last chunk.
/// A short read means "no match", not an error.
pub(crate) async fn reader_matches_chunks<R: AsyncRead + Unpin>(
    reader: &mut R,
    chunks: &[RestoreChunkInfo],
    codec: &ChunkCodec,
) -> AppResult<bool> {
    let mut buf = Vec::new();
    for chunk in chunks {
        let Ok(len) = usize::try_from(chunk.size) else {
            return Ok(false);
        };
        buf.resize(len, 0);
        match reader.read_exact(&mut buf).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        if !codec.plaintext_matches_id(&buf, &chunk.hash) {
            return Ok(false);
        }
    }
    // Extra bytes after the last chunk: a different (longer) file.
    let mut trailing = [0u8; 1];
    Ok(reader.read(&mut trailing).await? == 0)
}

/// `name (counter).ext` next to `dest` for local "Keep both" restores, e.g.
/// `/a/photo.jpg` → `/a/photo (2).jpg`. Shared with the naming loop in
/// `resolve_file_destination` so both agree on the names.
pub(crate) fn local_keep_both_candidate(dest: &Path, counter: u32) -> PathBuf {
    let stem = dest
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let ext = dest
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let name = format!("{stem} ({counter}){ext}");
    match dest.parent() {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

/// Whether the local file at `path` is a regular file (symlinks are not followed)
/// holding exactly the version described by `chunks`. Read errors are logged and
/// count as "not proven".
async fn local_file_matches(
    path: &Path,
    chunks: &[RestoreChunkInfo],
    codec: &ChunkCodec,
    expected_size: i64,
) -> bool {
    let check = async {
        let meta = tokio::fs::symlink_metadata(path).await?;
        if !meta.is_file() || i64::try_from(meta.len()).ok() != Some(expected_size) {
            return Ok(false);
        }
        let mut file = tokio::fs::File::open(path).await?;
        reader_matches_chunks(&mut file, chunks, codec).await
    };
    match check.await {
        Ok(matches) => matches,
        Err(e) => {
            warn!(path = %path.display(), error = %e, "Could not check an existing file on resume; treating it as different");
            false
        }
    }
}

/// On a "Keep both" resume, finds a copy of this version already at `desired`
/// or at one of its `name (n).ext` siblings (stopping at the first free name).
/// Returns the path of the first proven copy, or `None` if there is none.
pub(crate) async fn find_restored_local_copy(
    desired: &Path,
    chunks: &[RestoreChunkInfo],
    codec: &ChunkCodec,
    expected_size: i64,
) -> AppResult<Option<PathBuf>> {
    let candidates = std::iter::once(desired.to_path_buf())
        .chain((1..=MAX_KEEP_BOTH_CANDIDATES).map(|n| local_keep_both_candidate(desired, n)));
    for candidate in candidates {
        if !tokio::fs::try_exists(&candidate).await? {
            break;
        }
        if local_file_matches(&candidate, chunks, codec, expected_size).await {
            info!(path = %candidate.display(), "Resume: this version is already at the destination");
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// Configured-storage counterpart of [`find_restored_local_copy`]: checks
/// `desired_key` and its `name (n).ext` siblings in the destination storage.
/// Objects are read whole, as the configured-storage restore already holds the
/// whole file in memory. A failed read is logged and counts as "not proven".
pub(crate) async fn find_restored_remote_copy(
    storage: &dyn StoragePort,
    desired_key: &ObjectKey,
    chunks: &[RestoreChunkInfo],
    codec: &ChunkCodec,
    expected_size: i64,
) -> AppResult<Option<ObjectKey>> {
    let candidates = std::iter::once(desired_key.clone())
        .chain((1..=MAX_KEEP_BOTH_CANDIDATES).map(|n| with_keep_both_suffix(desired_key, n)));
    for candidate in candidates {
        if !storage.exists(&candidate).await? {
            break;
        }
        let data = match storage.get(&candidate).await {
            Ok(data) => data,
            Err(e) => {
                warn!(key = %candidate.as_str(), error = %e, "Could not read an existing object on resume; treating it as different");
                continue;
            }
        };
        if i64::try_from(data.len()).ok() == Some(expected_size)
            && reader_matches_chunks(&mut data.as_slice(), chunks, codec).await?
        {
            info!(key = %candidate.as_str(), "Resume: this version is already in the destination storage");
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use api_types::chunk::{ChunkObjectStoreMeta, ChunkStorageMeta};
    use async_trait::async_trait;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::*;
    use crate::{model::app_error::AppError, test_fixtures::legacy};
    use sha2::{Digest, Sha256};

    /// Chunk codec for the fixed fixture DEK.
    fn codec() -> ChunkCodec {
        ChunkCodec::new(&legacy::dek()).expect("codec")
    }

    /// Manifest entries for `data` split into chunks of `chunk_size` bytes, the
    /// way the backup chunker records them (plaintext SHA-256 per chunk).
    fn chunks_for(data: &[u8], chunk_size: usize) -> Vec<RestoreChunkInfo> {
        data.chunks(chunk_size)
            .enumerate()
            .map(|(i, part)| RestoreChunkInfo {
                chunk_id: Uuid::now_v7(),
                chunk_index: i as i32,
                hash: Sha256::digest(part).to_vec(),
                size: part.len() as i64,
                storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                    key: format!("chunks/{i}"),
                    hash: String::new(),
                    encryption: None,
                }),
            })
            .collect()
    }

    /// Exactly the manifest's bytes match.
    #[tokio::test]
    async fn reader_matches_exact_content() {
        let data = b"hello world, this is a restored file".to_vec();
        let chunks = chunks_for(&data, 8);
        assert!(
            reader_matches_chunks(&mut data.as_slice(), &chunks, &codec())
                .await
                .expect("read")
        );
    }

    /// One changed byte, a missing tail or an extra tail are all "no match".
    #[tokio::test]
    async fn reader_rejects_changed_short_or_long_content() {
        let data = b"hello world, this is a restored file".to_vec();
        let chunks = chunks_for(&data, 8);

        let mut changed = data.clone();
        changed[20] ^= 0xff;
        assert!(
            !reader_matches_chunks(&mut changed.as_slice(), &chunks, &codec())
                .await
                .expect("read")
        );

        let short = &data[..data.len() - 1];
        assert!(
            !reader_matches_chunks(&mut &short[..], &chunks, &codec())
                .await
                .expect("read")
        );

        let mut long = data.clone();
        long.push(b'!');
        assert!(
            !reader_matches_chunks(&mut long.as_slice(), &chunks, &codec())
                .await
                .expect("read")
        );
    }

    /// Manifest entries like [`chunks_for`], but with the v2 keyed chunk id
    /// (HMAC under the fixture DEK) that v2 backups record in `chunks.hash`.
    fn v2_chunks_for(data: &[u8], chunk_size: usize) -> Vec<RestoreChunkInfo> {
        let codec = codec();
        let mut chunks = chunks_for(data, chunk_size);
        for (chunk, part) in chunks.iter_mut().zip(data.chunks(chunk_size)) {
            chunk.hash = codec.v2_keys().chunk_id(part).to_vec();
        }
        chunks
    }

    /// A version backed up in the v2 format records keyed chunk ids, not plain
    /// SHA-256. The already-restored check must still recognise the file.
    #[tokio::test]
    async fn reader_matches_v2_chunk_ids() {
        let data = b"hello world, this is a restored file".to_vec();
        let chunks = v2_chunks_for(&data, 8);
        assert!(
            reader_matches_chunks(&mut data.as_slice(), &chunks, &codec())
                .await
                .expect("read")
        );
        let mut changed = data.clone();
        changed[3] ^= 0x01;
        assert!(
            !reader_matches_chunks(&mut changed.as_slice(), &chunks, &codec())
                .await
                .expect("read")
        );
    }

    /// A file whose chunks were written partly by an older app (legacy SHA-256
    /// ids) and partly by a newer one (keyed ids) still matches: each chunk is
    /// checked against whichever id its row holds.
    #[tokio::test]
    async fn reader_matches_mixed_legacy_and_v2_chunk_ids() {
        let data = b"hello world, this is a restored file".to_vec();
        let mut chunks = chunks_for(&data, 8);
        let v2 = v2_chunks_for(&data, 8);
        chunks[1].hash = v2[1].hash.clone();
        chunks[3].hash = v2[3].hash.clone();
        assert!(
            reader_matches_chunks(&mut data.as_slice(), &chunks, &codec())
                .await
                .expect("read")
        );
    }

    /// The check reads each chunk with `read_exact`, so it does not depend on
    /// how many bytes one read returns, and it takes chunk sizes from the
    /// manifest, so existing 2 MiB chunks and new 4 MiB chunks both match.
    /// Read patterns of 1 byte, 2 MiB and a mix give the same answer.
    #[tokio::test]
    async fn reader_check_ignores_read_sizes_and_chunk_size() {
        use crate::test_fixtures::short_reads::{ShortReader, test_bytes};
        const MIB: usize = 1024 * 1024;

        let data = test_bytes(4 * MIB + 3);
        let manifests = [chunks_for(&data, 2 * MIB), v2_chunks_for(&data, 4 * MIB)];
        let mut changed = data.clone();
        changed[3 * MIB] ^= 0x01;
        for chunks in &manifests {
            for pattern in [&[2 * MIB][..], &[7, MIB + 1, 2 * MIB], &[64 * 1024 + 1]] {
                let mut same = ShortReader::new(data.clone(), pattern);
                assert!(
                    reader_matches_chunks(&mut same, chunks, &codec())
                        .await
                        .expect("read"),
                    "pattern {pattern:?} must match"
                );
                let mut other = ShortReader::new(changed.clone(), pattern);
                assert!(
                    !reader_matches_chunks(&mut other, chunks, &codec())
                        .await
                        .expect("read"),
                    "pattern {pattern:?} must not match changed data"
                );
            }
        }

        // 1-byte reads on a small file across several chunks.
        let small = test_bytes(100);
        let chunks = chunks_for(&small, 16);
        let mut reader = ShortReader::new(small.clone(), &[1]);
        assert!(
            reader_matches_chunks(&mut reader, &chunks, &codec())
                .await
                .expect("read")
        );
    }

    /// Keyed ids from another account's DEK do not match: the HMAC check really
    /// is keyed, so a file is only "already restored" under the right key.
    #[tokio::test]
    async fn reader_rejects_v2_ids_from_another_key() {
        let data = b"hello world, this is a restored file".to_vec();
        let other =
            ChunkCodec::new(&crate::domain::dek::Dek::generate().expect("dek")).expect("codec");
        let mut chunks = chunks_for(&data, 8);
        for (chunk, part) in chunks.iter_mut().zip(data.chunks(8)) {
            chunk.hash = other.v2_keys().chunk_id(part).to_vec();
        }
        assert!(
            !reader_matches_chunks(&mut data.as_slice(), &chunks, &codec())
                .await
                .expect("read")
        );
    }

    /// Configured storage: a copy of a v2-backed-up version is found too.
    #[tokio::test]
    async fn remote_copy_found_for_v2_chunk_ids() {
        let data = vec![9u8; 64];
        let storage = MemStorage::with(&[("restored/u/a.txt", data.clone())]);
        let found = find_restored_remote_copy(
            &storage,
            &ObjectKey::new("restored/u/a.txt".to_string()),
            &v2_chunks_for(&data, 16),
            &codec(),
            64,
        )
        .await
        .expect("scan");
        assert_eq!(found, Some(ObjectKey::new("restored/u/a.txt".to_string())));
    }

    /// Keep-both names put the counter before the extension, as the restore does.
    #[test]
    fn local_candidate_names() {
        assert_eq!(
            local_keep_both_candidate(Path::new("/a/photo.jpg"), 2),
            PathBuf::from("/a/photo (2).jpg")
        );
        assert_eq!(
            local_keep_both_candidate(Path::new("/a/README"), 1),
            PathBuf::from("/a/README (1)")
        );
    }

    /// The drop landed after the first run wrote `photo.jpg` (no conflict then):
    /// resume finds it at the original name.
    #[tokio::test]
    async fn local_copy_found_at_original_name() {
        let dir = TempDir::new().expect("tempdir");
        let data = vec![7u8; 100];
        let dest = dir.path().join("photo.jpg");
        tokio::fs::write(&dest, &data).await.expect("write");

        let found = find_restored_local_copy(&dest, &chunks_for(&data, 30), &codec(), 100)
            .await
            .expect("scan");
        assert_eq!(found, Some(dest));
    }

    /// The user's own (different) `photo.jpg` was there, so the first run wrote
    /// `photo (1).jpg`; resume finds that copy and leaves the user's file alone.
    #[tokio::test]
    async fn local_copy_found_at_keep_both_name_next_to_user_file() {
        let dir = TempDir::new().expect("tempdir");
        let data = vec![7u8; 100];
        let dest = dir.path().join("photo.jpg");
        tokio::fs::write(&dest, vec![1u8; 100])
            .await
            .expect("write user file");
        let copy = dir.path().join("photo (1).jpg");
        tokio::fs::write(&copy, &data).await.expect("write copy");

        let found = find_restored_local_copy(&dest, &chunks_for(&data, 30), &codec(), 100)
            .await
            .expect("scan");
        assert_eq!(found, Some(copy));
        assert_eq!(tokio::fs::read(&dest).await.expect("read"), vec![1u8; 100]);
    }

    /// Only different files exist: nothing is proven, so resume keeps both.
    #[tokio::test]
    async fn local_no_copy_when_contents_differ() {
        let dir = TempDir::new().expect("tempdir");
        let data = vec![7u8; 100];
        let dest = dir.path().join("photo.jpg");
        tokio::fs::write(&dest, vec![1u8; 100])
            .await
            .expect("write");
        tokio::fs::write(dir.path().join("photo (1).jpg"), vec![7u8; 99])
            .await
            .expect("write");

        let found = find_restored_local_copy(&dest, &chunks_for(&data, 30), &codec(), 100)
            .await
            .expect("scan");
        assert_eq!(found, None);
    }

    /// Nothing at the destination: nothing found.
    #[tokio::test]
    async fn local_no_copy_when_destination_empty() {
        let dir = TempDir::new().expect("tempdir");
        let data = vec![7u8; 10];
        let found = find_restored_local_copy(
            &dir.path().join("photo.jpg"),
            &chunks_for(&data, 4),
            &codec(),
            10,
        )
        .await
        .expect("scan");
        assert_eq!(found, None);
    }

    /// A symlink pointing at matching content is not proof that the restore
    /// wrote it, so it is not treated as already restored.
    #[cfg(unix)]
    #[tokio::test]
    async fn local_symlink_is_not_a_restored_copy() {
        let dir = TempDir::new().expect("tempdir");
        let data = vec![7u8; 100];
        let target = dir.path().join("elsewhere.bin");
        tokio::fs::write(&target, &data).await.expect("write");
        let dest = dir.path().join("photo.jpg");
        tokio::fs::symlink(&target, &dest).await.expect("symlink");

        let found = find_restored_local_copy(&dest, &chunks_for(&data, 30), &codec(), 100)
            .await
            .expect("scan");
        assert_eq!(found, None);
    }

    /// In-memory destination storage for the configured-storage checks.
    #[derive(Default)]
    struct MemStorage {
        objects: Mutex<HashMap<String, Vec<u8>>>,
    }

    impl MemStorage {
        fn with(objects: &[(&str, Vec<u8>)]) -> Self {
            let map = objects
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect();
            Self {
                objects: Mutex::new(map),
            }
        }
    }

    #[async_trait]
    impl StoragePort for MemStorage {
        async fn put(&self, key: &ObjectKey, data: Vec<u8>) -> AppResult<()> {
            self.objects
                .lock()
                .expect("lock")
                .insert(key.as_str().to_string(), data);
            Ok(())
        }
        async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
            self.objects
                .lock()
                .expect("lock")
                .get(key.as_str())
                .cloned()
                .ok_or_else(|| AppError::NotFound {
                    message: key.as_str().to_string(),
                    source: None,
                })
        }
        async fn delete(&self, _key: &ObjectKey) -> AppResult<()> {
            Ok(())
        }
        async fn list(&self, _prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
            Ok(vec![])
        }
        async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
            Ok(self
                .objects
                .lock()
                .expect("lock")
                .contains_key(key.as_str()))
        }
    }

    /// Configured storage: a different object at the original key and the
    /// restored copy at `name (1).ext`; the copy is found.
    #[tokio::test]
    async fn remote_copy_found_at_keep_both_key() {
        let data = vec![9u8; 64];
        let storage = MemStorage::with(&[
            ("restored/u/a.txt", vec![1u8; 64]),
            ("restored/u/a (1).txt", data.clone()),
        ]);
        let found = find_restored_remote_copy(
            &storage,
            &ObjectKey::new("restored/u/a.txt".to_string()),
            &chunks_for(&data, 16),
            &codec(),
            64,
        )
        .await
        .expect("scan");
        assert_eq!(
            found,
            Some(ObjectKey::new("restored/u/a (1).txt".to_string()))
        );
    }

    /// Configured storage: only different objects, so nothing is proven.
    #[tokio::test]
    async fn remote_no_copy_when_contents_differ() {
        let data = vec![9u8; 64];
        let storage = MemStorage::with(&[("restored/u/a.txt", vec![1u8; 64])]);
        let found = find_restored_remote_copy(
            &storage,
            &ObjectKey::new("restored/u/a.txt".to_string()),
            &chunks_for(&data, 16),
            &codec(),
            64,
        )
        .await
        .expect("scan");
        assert_eq!(found, None);
    }
}
