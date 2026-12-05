//! Local-filesystem implementation of [`RestoreFileWriter`].
//!
//! Restored chunks are streamed into `<dest>.cloudless.tmp`, then the temp file is
//! fsynced and renamed onto `dest`. Memory use is one chunk at a time regardless of
//! file size, and `dest` only ever holds either the old file or the complete new one.

use std::path::{Path, PathBuf};

use tokio::{
    fs::File,
    io::{AsyncWriteExt, BufWriter},
    sync::mpsc,
};
use tracing::warn;

use crate::{
    model::{app_error::AppError, base::AppResult},
    ports::RestoreFileWriter,
};

/// Stateless adapter: all state lives in the function arguments of one write.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalFsRestoreFileWriter;

#[async_trait::async_trait]
impl RestoreFileWriter for LocalFsRestoreFileWriter {
    /// Streams `chunks` into a temp file and renames it onto `dest` only when the
    /// stream completed without errors and produced exactly `expected_len` bytes.
    async fn write_atomically(
        &self,
        dest: PathBuf,
        expected_len: u64,
        chunks: mpsc::Receiver<AppResult<Vec<u8>>>,
    ) -> AppResult<()> {
        let tmp = temp_path_for(&dest);
        let result = write_then_commit(&dest, &tmp, expected_len, chunks).await;
        if result.is_err() {
            remove_temp(&tmp).await;
        }
        result
    }
}

/// Builds the temp path for a restore: `<dest>.cloudless.tmp`.
///
/// The suffix is appended rather than replacing the extension, so `file.tar.gz`
/// becomes `file.tar.gz.cloudless.tmp` (not `file.tar.tmp`). It sits in the same
/// directory as `dest`, so the final rename never crosses filesystems.
pub(crate) fn temp_path_for(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_os_string();
    name.push(".cloudless.tmp");
    PathBuf::from(name)
}

/// Checks the number of bytes written against the number expected.
///
/// Why: if the producer stops early (task cancelled, panic) the channel simply closes,
/// which looks like a normal end of stream. Comparing lengths turns that into a loud
/// error instead of a silently truncated restore.
fn verify_length(written: u64, expected: u64) -> AppResult<()> {
    if written == expected {
        Ok(())
    } else {
        // Integrity, not Internal: the verified chunks do not add up to the size the
        // backup recorded, so a resumed restore would hit the same mismatch.
        Err(AppError::Integrity {
            message: format!(
                "Restored file length mismatch: wrote {written} bytes, expected {expected}"
            ),
            source: None,
        })
    }
}

/// Pipeline for one file: create parent dirs → stream chunks to temp → verify length
/// → fsync → rename. Any error short-circuits; the caller removes the temp file.
async fn write_then_commit(
    dest: &Path,
    tmp: &Path,
    expected_len: u64,
    chunks: mpsc::Receiver<AppResult<Vec<u8>>>,
) -> AppResult<()> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut out = BufWriter::new(File::create(tmp).await?);
    let written = write_chunks(&mut out, chunks).await?;
    verify_length(written, expected_len)?;
    out.flush().await?;
    // fsync before rename so a power cut can't leave a renamed but empty file.
    out.get_ref().sync_all().await?;
    drop(out);
    tokio::fs::rename(tmp, dest).await?;
    Ok(())
}

/// Folds the chunk stream into the writer, returning the total bytes written.
/// The first `Err` item from the producer is returned as-is.
async fn write_chunks(
    out: &mut BufWriter<File>,
    mut chunks: mpsc::Receiver<AppResult<Vec<u8>>>,
) -> AppResult<u64> {
    let mut written = 0_u64;
    while let Some(chunk) = chunks.recv().await {
        let data = chunk?;
        out.write_all(&data).await?;
        written += data.len() as u64;
    }
    Ok(written)
}

/// Best-effort removal of a leftover temp file; failure is logged, never hidden.
async fn remove_temp(tmp: &Path) {
    match tokio::fs::remove_file(tmp).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => warn!(path = %tmp.display(), error = %e, "Failed to remove restore temp file"),
    }
}

#[cfg(test)]
mod tests {
    //! These tests use a real temp directory because the adapter's whole job is
    //! filesystem behaviour (temp file, rename, cleanup).

    use super::*;

    /// Sends the given items into a channel and closes it, like a finished producer.
    fn stream_of(items: Vec<AppResult<Vec<u8>>>) -> mpsc::Receiver<AppResult<Vec<u8>>> {
        let (tx, rx) = mpsc::channel(items.len().max(1));
        for item in items {
            tx.try_send(item).expect("channel sized to fit all items");
        }
        rx
    }

    /// Builds a simple error for "the producer failed on this chunk".
    fn producer_error() -> AppError {
        AppError::Internal {
            message: "chunk 1 hash mismatch".into(),
            source: None,
        }
    }

    /// The temp path keeps the full name, including multi-part extensions.
    #[test]
    fn temp_path_appends_suffix() {
        assert_eq!(
            temp_path_for(Path::new("/r/archive.tar.gz")),
            PathBuf::from("/r/archive.tar.gz.cloudless.tmp")
        );
    }

    /// Length check passes only on an exact match.
    #[test]
    fn verify_length_exact_match_only() {
        assert!(verify_length(10, 10).is_ok());
        assert!(verify_length(9, 10).is_err());
        assert!(verify_length(11, 10).is_err());
    }

    /// Happy path: chunks are concatenated in order into `dest` (parent dirs created)
    /// and the temp file is gone afterwards.
    #[tokio::test]
    async fn writes_chunks_in_order_and_removes_temp() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("a/b/file.bin");
        let rx = stream_of(vec![Ok(b"hello ".to_vec()), Ok(b"world".to_vec())]);

        LocalFsRestoreFileWriter
            .write_atomically(dest.clone(), 11, rx)
            .await
            .expect("write should succeed");

        assert_eq!(tokio::fs::read(&dest).await.expect("read"), b"hello world");
        assert!(!temp_path_for(&dest).exists());
    }

    /// An empty file (zero chunks, expected length 0) is restored as an empty file.
    #[tokio::test]
    async fn writes_empty_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("empty.txt");

        LocalFsRestoreFileWriter
            .write_atomically(dest.clone(), 0, stream_of(vec![]))
            .await
            .expect("empty write should succeed");

        assert_eq!(tokio::fs::read(&dest).await.expect("read").len(), 0);
    }

    /// A producer error mid-stream is returned unchanged; no dest, no temp file.
    #[tokio::test]
    async fn producer_error_aborts_and_cleans_up() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("file.bin");
        let rx = stream_of(vec![Ok(b"part".to_vec()), Err(producer_error())]);

        let err = LocalFsRestoreFileWriter
            .write_atomically(dest.clone(), 100, rx)
            .await
            .expect_err("must fail");

        assert!(err.to_string().contains("hash mismatch"), "got: {err}");
        assert!(!dest.exists());
        assert!(!temp_path_for(&dest).exists());
    }

    /// A stream that ends early (producer died without sending an error) must not be
    /// committed as a short file. This is the case the length check exists for.
    #[tokio::test]
    async fn truncated_stream_is_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("file.bin");
        let rx = stream_of(vec![Ok(b"only half".to_vec())]);

        let err = LocalFsRestoreFileWriter
            .write_atomically(dest.clone(), 18, rx)
            .await
            .expect_err("must fail");

        assert!(err.to_string().contains("length mismatch"), "got: {err}");
        assert!(!dest.exists());
        assert!(!temp_path_for(&dest).exists());
    }

    /// A failed write over an existing file leaves the user's existing file untouched.
    #[tokio::test]
    async fn failure_keeps_existing_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("existing.txt");
        tokio::fs::write(&dest, b"original").await.expect("seed");

        let rx = stream_of(vec![Err(producer_error())]);
        let _ = LocalFsRestoreFileWriter
            .write_atomically(dest.clone(), 3, rx)
            .await;

        assert_eq!(tokio::fs::read(&dest).await.expect("read"), b"original");
    }

    /// A successful write over a longer existing file replaces it completely.
    #[tokio::test]
    async fn success_replaces_existing_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("existing.txt");
        tokio::fs::write(&dest, b"a much longer old version")
            .await
            .expect("seed");

        LocalFsRestoreFileWriter
            .write_atomically(dest.clone(), 3, stream_of(vec![Ok(b"new".to_vec())]))
            .await
            .expect("write should succeed");

        assert_eq!(tokio::fs::read(&dest).await.expect("read"), b"new");
    }
}
