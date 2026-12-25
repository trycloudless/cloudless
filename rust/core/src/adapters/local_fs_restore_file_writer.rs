//! Local-filesystem implementation of [`RestoreFileWriter`].
//!
//! Restored chunks are streamed into `<dest>.cloudless.tmp`, then the temp file is
//! fsynced and renamed onto `dest`. Memory use is one chunk at a time regardless of
//! file size, and `dest` only ever holds either the old file or the complete new one.
//!
//! When the backup recorded the original modified time, it is set on the temp file
//! before the rename, so `dest` never shows the restore time once it exists.

use std::{
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use tokio::{
    fs::File,
    io::{AsyncWriteExt, BufWriter},
    sync::mpsc,
};
use tracing::{debug, warn};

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
    /// `modified`, when given, becomes the file's modified time (best effort).
    async fn write_atomically_with_modified_time(
        &self,
        dest: PathBuf,
        expected_len: u64,
        modified: Option<SystemTime>,
        chunks: mpsc::Receiver<AppResult<Vec<u8>>>,
    ) -> AppResult<()> {
        write_atomically_using(&dest, expected_len, modified, chunks, set_file_modified).await
    }
}

/// How the modified time is applied to an open file. A function pointer so tests can
/// swap in one that fails; production always uses [`set_file_modified`].
type SetModifiedFn = fn(&std::fs::File, SystemTime) -> io::Result<()>;

/// The real setter: `File::set_modified` (std, every platform we ship on). It only
/// changes the modified time; access and creation times stay as they are.
fn set_file_modified(file: &std::fs::File, modified: SystemTime) -> io::Result<()> {
    file.set_modified(modified)
}

/// The whole write with an injectable time setter; removes the temp file on failure.
async fn write_atomically_using(
    dest: &Path,
    expected_len: u64,
    modified: Option<SystemTime>,
    chunks: mpsc::Receiver<AppResult<Vec<u8>>>,
    set_modified: SetModifiedFn,
) -> AppResult<()> {
    let tmp = temp_path_for(dest);
    let result = write_then_commit(dest, &tmp, expected_len, modified, chunks, set_modified).await;
    if result.is_err() {
        remove_temp(&tmp).await;
    }
    result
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
/// → fsync → set the modified time (if any) → rename. Any error short-circuits; the
/// caller removes the temp file. A failure to set the time is not an error.
async fn write_then_commit(
    dest: &Path,
    tmp: &Path,
    expected_len: u64,
    modified: Option<SystemTime>,
    chunks: mpsc::Receiver<AppResult<Vec<u8>>>,
    set_modified: SetModifiedFn,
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
    let file = out.into_inner();
    // The time is set after the last write (a write would move it again) and before
    // the rename, which keeps it: `dest` appears with the original time or not at all.
    if let Some(modified) = modified {
        apply_modified_time(file.into_std().await, modified, set_modified).await;
    } else {
        drop(file);
    }
    tokio::fs::rename(tmp, dest).await?;
    Ok(())
}

/// Sets the modified time on the (closed after this) temp file, off the async
/// runtime because it is a blocking syscall. Best effort by design: some
/// filesystems (FAT before 1980, some network or Android shared storage) refuse
/// certain times, and a restored file with the restore time is still a correct
/// restore. The failure is logged at debug without the file name (names are user
/// data).
async fn apply_modified_time(
    file: std::fs::File,
    modified: SystemTime,
    set_modified: SetModifiedFn,
) {
    let result = tokio::task::spawn_blocking(move || set_modified(&file, modified)).await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            debug!(error = %e, "Could not set the original modified time on a restored file");
        }
        Err(e) => {
            debug!(error = %e, "Setting the modified time on a restored file did not finish");
        }
    }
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

    // ── Original modified time ─────────────────────────────────────────

    /// A fixed point in the past (2019-03-04 05:06:07.5 UTC) used as "the time the
    /// original file was last modified". Sub-second on purpose, to show that the
    /// comparison below allows for filesystems that store less precision.
    fn original_time() -> SystemTime {
        SystemTime::UNIX_EPOCH + std::time::Duration::new(1_551_675_967, 500_000_000)
    }

    /// Difference between two times, whichever is later.
    fn abs_diff(a: SystemTime, b: SystemTime) -> std::time::Duration {
        a.duration_since(b)
            .or_else(|_| b.duration_since(a))
            .expect("one of the two orders works")
    }

    /// True when `actual` equals `expected` up to filesystem resolution. 2 s covers
    /// the coarsest filesystem we could meet (FAT); APFS, ext4 and NTFS are far finer.
    fn same_time(actual: SystemTime, expected: SystemTime) -> bool {
        abs_diff(actual, expected) < std::time::Duration::from_secs(2)
    }

    /// Modified time of the file at `path`.
    fn mtime_of(path: &Path) -> SystemTime {
        std::fs::metadata(path)
            .expect("metadata")
            .modified()
            .expect("modified time")
    }

    /// The restored file carries the original modified time, not the restore time,
    /// and its bytes are exactly the chunks. No temp file is left.
    #[tokio::test]
    async fn sets_original_modified_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("photo.jpg");

        LocalFsRestoreFileWriter
            .write_atomically_with_modified_time(
                dest.clone(),
                5,
                Some(original_time()),
                stream_of(vec![Ok(b"bytes".to_vec())]),
            )
            .await
            .expect("write should succeed");

        assert_eq!(tokio::fs::read(&dest).await.expect("read"), b"bytes");
        assert!(
            same_time(mtime_of(&dest), original_time()),
            "mtime {:?} should be the original {:?}",
            mtime_of(&dest),
            original_time()
        );
        assert!(!temp_path_for(&dest).exists());
    }

    /// Only the modified time changes: the access time stays at the time of the
    /// write (here: now), years away from the 2019 modified time.
    #[tokio::test]
    async fn leaves_access_time_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("photo.jpg");

        LocalFsRestoreFileWriter
            .write_atomically_with_modified_time(
                dest.clone(),
                5,
                Some(original_time()),
                stream_of(vec![Ok(b"bytes".to_vec())]),
            )
            .await
            .expect("write should succeed");

        let accessed = std::fs::metadata(&dest)
            .expect("metadata")
            .accessed()
            .expect("access time");
        assert!(
            abs_diff(accessed, original_time()) > std::time::Duration::from_secs(86_400 * 365),
            "access time {accessed:?} must not be moved to the modified time"
        );
    }

    /// Without a recorded time (old backups, or a lookup that failed) the file is
    /// written exactly as before: its modified time is the time of the restore.
    #[tokio::test]
    async fn no_modified_time_keeps_restore_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("file.txt");
        let before = SystemTime::now();

        LocalFsRestoreFileWriter
            .write_atomically_with_modified_time(
                dest.clone(),
                2,
                None,
                stream_of(vec![Ok(b"hi".to_vec())]),
            )
            .await
            .expect("write should succeed");

        assert!(same_time(mtime_of(&dest), before));
    }

    /// Overwrite: replacing an existing file gives the new file the original time,
    /// whatever time the old file had.
    #[tokio::test]
    async fn overwrite_sets_original_modified_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("existing.txt");
        tokio::fs::write(&dest, b"old content").await.expect("seed");

        LocalFsRestoreFileWriter
            .write_atomically_with_modified_time(
                dest.clone(),
                3,
                Some(original_time()),
                stream_of(vec![Ok(b"new".to_vec())]),
            )
            .await
            .expect("write should succeed");

        assert_eq!(tokio::fs::read(&dest).await.expect("read"), b"new");
        assert!(same_time(mtime_of(&dest), original_time()));
    }

    /// The filesystem refuses the time: the restore still succeeds with the right
    /// bytes, the file simply keeps the restore time, and no temp file is left.
    #[tokio::test]
    async fn failure_to_set_time_does_not_fail_the_write() {
        /// A setter that always fails, like a filesystem that rejects the time.
        fn refuse(_: &std::fs::File, _: SystemTime) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "refused"))
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("file.txt");
        let before = SystemTime::now();

        write_atomically_using(
            &dest,
            2,
            Some(original_time()),
            stream_of(vec![Ok(b"ok".to_vec())]),
            refuse,
        )
        .await
        .expect("a refused time must not fail the restore");

        assert_eq!(tokio::fs::read(&dest).await.expect("read"), b"ok");
        assert!(same_time(mtime_of(&dest), before), "keeps the restore time");
        assert!(!temp_path_for(&dest).exists());
    }

    /// A failed write never applies the time and leaves nothing behind (the time is
    /// only set once the bytes are complete).
    #[tokio::test]
    async fn failed_write_with_modified_time_cleans_up() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("file.bin");

        LocalFsRestoreFileWriter
            .write_atomically_with_modified_time(
                dest.clone(),
                100,
                Some(original_time()),
                stream_of(vec![Ok(b"part".to_vec()), Err(producer_error())]),
            )
            .await
            .expect_err("must fail");

        assert!(!dest.exists());
        assert!(!temp_path_for(&dest).exists());
    }

    /// Times before 1980 (the FAT/zip epoch) are kept too. Unix filesystems used for
    /// temp dirs (APFS, ext4, tmpfs) store them; Windows is skipped because the temp
    /// dir's filesystem is not known there, and FAT cannot store them.
    #[cfg(unix)]
    #[tokio::test]
    async fn sets_modified_time_before_1980() {
        // 1975-06-15 12:00:00 UTC
        let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(171_892_800);
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("scan.tif");

        LocalFsRestoreFileWriter
            .write_atomically_with_modified_time(
                dest.clone(),
                1,
                Some(old),
                stream_of(vec![Ok(b"x".to_vec())]),
            )
            .await
            .expect("write should succeed");

        assert!(same_time(mtime_of(&dest), old));
    }
}
