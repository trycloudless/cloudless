use std::io;
use std::path::PathBuf;

use sha2::{Digest, Sha256};
use tokio::fs::File;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;
use tracing::error;

use crate::model::base::AppResult;
use crate::model::base::Chunk;
use crate::model::base::ChunkMeta;
use crate::ports::AsyncChunker;

/// Chunk size used for backups: every chunk of a file is exactly this long,
/// except the last one, which holds the remainder (1..=this many bytes).
pub const BACKUP_CHUNK_SIZE: usize = 4 * 1024 * 1024;

/// Splits a file into fixed-size chunks and hashes each one (plain SHA-256).
///
/// Boundaries depend only on the file's bytes and `chunk_size`, never on how
/// the operating system happens to split reads: each chunk is filled with
/// [`read_full`] until it is full or the file ends.
pub struct FixedSizeChunker {
    chunk_size: usize,
}

impl FixedSizeChunker {
    /// Creates a chunker producing chunks of exactly `chunk_size` bytes (the last
    /// chunk of a file may be shorter). A size of 0 makes every stream fail.
    pub fn new(chunk_size: usize) -> Self {
        Self { chunk_size }
    }
}

/// Reads into `buf` until it is full or the reader reaches end of file, and
/// returns the number of bytes read.
///
/// A single `read` may return fewer bytes than asked for (tokio's file reads
/// return at most 2 MiB, pipes and network filesystems return less), so one
/// call must never be taken as "the next chunk". A result shorter than
/// `buf.len()` means end of file was reached.
pub(crate) async fn read_full<R>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize>
where
    R: AsyncRead + Unpin + ?Sized,
{
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]).await {
            Ok(0) => break,
            Ok(n) => filled += n,
            // Retry an interrupted read, as `read_exact` does.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Reads the next chunk of at most `chunk_size` bytes, or `None` at end of file.
///
/// One buffer of `chunk_size` bytes is allocated per chunk, so memory per chunk
/// is bounded by the chunk size whatever the file size.
async fn read_chunk<R>(reader: &mut R, chunk_size: usize) -> io::Result<Option<Vec<u8>>>
where
    R: AsyncRead + Unpin + ?Sized,
{
    if chunk_size == 0 {
        // A zero-sized buffer reads nothing and would make every file look
        // empty: fail loudly instead of backing up nothing.
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "chunk size must be greater than zero",
        ));
    }
    let mut buffer = vec![0u8; chunk_size];
    let n = read_full(reader, &mut buffer).await?;
    if n == 0 {
        return Ok(None);
    }
    buffer.truncate(n);
    Ok(Some(buffer))
}

/// Splits `reader` into chunks and sends `make(index, hash, data)` for each one,
/// in order. Stops early, without error, if the receiver is dropped.
///
/// Shared by both [`AsyncChunker`] methods and by the tests, which drive it
/// with readers that return short reads.
async fn chunk_reader<R, T, F>(
    reader: &mut R,
    chunk_size: usize,
    tx: &mpsc::Sender<AppResult<T>>,
    make: F,
) -> io::Result<()>
where
    R: AsyncRead + Unpin + ?Sized,
    F: Fn(u32, [u8; 32], Vec<u8>) -> T,
{
    let mut index: u32 = 0;
    while let Some(data) = read_chunk(reader, chunk_size).await? {
        let hash: [u8; 32] = Sha256::digest(&data).into();
        if tx.send(Ok(make(index, hash, data))).await.is_err() {
            break;
        }
        index = index.checked_add(1).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "file has too many chunks")
        })?;
    }
    Ok(())
}

/// Builds a full chunk (with its bytes) for [`AsyncChunker::stream_chunks`].
fn full_chunk(index: u32, hash: [u8; 32], data: Vec<u8>) -> Chunk {
    Chunk {
        index,
        hash,
        size: data.len() as u32,
        data,
    }
}

/// Builds chunk metadata (bytes dropped) for [`AsyncChunker::stream_chunks_meta`].
fn chunk_meta(index: u32, hash: [u8; 32], data: Vec<u8>) -> ChunkMeta {
    ChunkMeta {
        index,
        hash,
        size: data.len() as u32,
        uploaded_size: 0,
        deduplicated: false,
    }
}

/// Opens `path` and streams its chunks through a bounded channel from a
/// spawned task; a read error is logged and sent as the last item.
fn stream_file<T, F>(path: PathBuf, chunk_size: usize, make: F) -> mpsc::Receiver<AppResult<T>>
where
    T: Send + 'static,
    F: Fn(u32, [u8; 32], Vec<u8>) -> T + Send + 'static,
{
    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(async move {
        let result = async {
            let mut file = File::open(&path).await?;
            chunk_reader(&mut file, chunk_size, &tx, make).await
        }
        .await;
        if let Err(e) = result {
            // No path: the app log is sent to support. The caller logs the failed file by job file id.
            error!(error = %e, "Failed to read file for chunking");
            let _ = tx.send(Err(e.into())).await;
        }
    });
    rx
}

impl AsyncChunker for FixedSizeChunker {
    fn stream_chunks(&self, path: PathBuf) -> mpsc::Receiver<AppResult<Chunk>> {
        stream_file(path, self.chunk_size, full_chunk)
    }

    fn stream_chunks_meta(&self, path: PathBuf) -> mpsc::Receiver<AppResult<ChunkMeta>> {
        stream_file(path, self.chunk_size, chunk_meta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{
        legacy::{CHUNK_PLAINTEXT, CHUNK_SHA256_HEX},
        short_reads::{ShortReader, test_bytes},
    };

    const MIB: usize = 1024 * 1024;
    const CS: usize = BACKUP_CHUNK_SIZE;

    /// The expected result, computed without the chunker: `(size, sha256)` of
    /// each `chunk_size` slice of `data`.
    fn expected_chunks(data: &[u8], chunk_size: usize) -> Vec<(u32, [u8; 32])> {
        data.chunks(chunk_size)
            .map(|c| (c.len() as u32, Sha256::digest(c).into()))
            .collect()
    }

    /// Runs the chunk loop over a [`ShortReader`] and returns `(index, size, hash)`
    /// per chunk; also checks each chunk's bytes are the matching file slice.
    async fn chunk_with_pattern(
        data: &[u8],
        chunk_size: usize,
        pattern: &[usize],
    ) -> Vec<(u32, u32, [u8; 32])> {
        let (tx, mut rx) = mpsc::channel(4);
        let mut reader = ShortReader::new(data.to_vec(), pattern);
        let producer = async move {
            let result = chunk_reader(&mut reader, chunk_size, &tx, full_chunk).await;
            drop(tx);
            result
        };
        let consumer = async {
            let mut out = Vec::new();
            while let Some(chunk) = rx.recv().await {
                let chunk = chunk.expect("chunk ok");
                let start = chunk.index as usize * chunk_size;
                assert_eq!(chunk.data, data[start..start + chunk.data.len()]);
                out.push((chunk.index, chunk.size, chunk.hash));
            }
            out
        };
        let (result, out) = tokio::join!(producer, consumer);
        result.expect("chunking succeeds");
        out
    }

    /// `read_full` keeps reading until the buffer is full, whatever the read
    /// sizes, and reports a short count only at end of file.
    #[tokio::test]
    async fn read_full_fills_buffer_across_short_reads() {
        let data = test_bytes(10);
        let mut reader = ShortReader::new(data.clone(), &[1, 3]);
        let mut buf = [0u8; 6];
        assert_eq!(read_full(&mut reader, &mut buf).await.expect("read"), 6);
        assert_eq!(buf, data[..6]);
        // Only 4 bytes left: a short count means EOF.
        assert_eq!(read_full(&mut reader, &mut buf).await.expect("read"), 4);
        assert_eq!(buf[..4], data[6..]);
        assert_eq!(read_full(&mut reader, &mut buf).await.expect("read"), 0);
    }

    /// The main property: with the real 4 MiB chunk size, every chunk except the
    /// last is exactly 4 MiB and the chunk ids are the same for every read
    /// pattern (1-byte reads, exactly 2 MiB reads like tokio's file reads, and a
    /// mixed pattern), for files of 0, 1, cs-1, cs, cs+1 bytes and several chunks.
    #[tokio::test]
    async fn chunk_ids_do_not_depend_on_read_sizes() {
        let sizes = [0, 1, CS - 1, CS, CS + 1, 3 * CS + 12_345];
        let patterns: [&[usize]; 4] = [
            &[CS],
            &[2 * MIB],
            &[1, 7, 4096, 2 * MIB, 3, 65_536, MIB + 1],
            &[1],
        ];
        let all = test_bytes(*sizes.iter().max().expect("sizes"));
        for size in sizes {
            let data = &all[..size];
            let expected = expected_chunks(data, CS);
            for pattern in patterns {
                // 1-byte reads of a multi-chunk file take too long in debug
                // builds; the cs+1 case already covers a boundary with them.
                if pattern == [1] && size > CS + 1 {
                    continue;
                }
                let got = chunk_with_pattern(data, CS, pattern).await;
                let got_sizes_and_ids: Vec<_> = got.iter().map(|(_, s, h)| (*s, *h)).collect();
                assert_eq!(
                    got_sizes_and_ids,
                    expected,
                    "size {size}, read pattern starting {:?}",
                    &pattern[..pattern.len().min(3)]
                );
                let indices: Vec<u32> = got.iter().map(|(i, _, _)| *i).collect();
                assert_eq!(indices, (0..expected.len() as u32).collect::<Vec<_>>());
            }
        }
    }

    /// Exact chunk counts and sizes at the boundaries, spelled out.
    #[tokio::test]
    async fn chunk_counts_at_boundaries() {
        let cases: [(usize, &[usize]); 6] = [
            (0, &[]),
            (1, &[1]),
            (CS - 1, &[CS - 1]),
            (CS, &[CS]),
            (CS + 1, &[CS, 1]),
            (2 * CS + 5, &[CS, CS, 5]),
        ];
        let all = test_bytes(2 * CS + 5);
        for (size, want) in cases {
            let got = chunk_with_pattern(&all[..size], CS, &[2 * MIB]).await;
            let sizes: Vec<usize> = got.iter().map(|(_, s, _)| *s as usize).collect();
            assert_eq!(sizes, want, "file of {size} bytes");
        }
    }

    /// Through a real file: both trait methods give exactly 4 MiB chunks (tokio
    /// file reads return at most 2 MiB each, so this checks the real read path)
    /// with the same ids as the in-memory reference.
    #[tokio::test]
    async fn real_file_chunks_are_full_size() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("big.bin");
        let data = test_bytes(2 * CS + 77);
        std::fs::write(&path, &data).expect("write file");
        let expected = expected_chunks(&data, CS);

        let mut rx = FixedSizeChunker::new(CS).stream_chunks(path.clone());
        let mut full = Vec::new();
        while let Some(chunk) = rx.recv().await {
            let chunk = chunk.expect("chunk ok");
            full.push((chunk.size, chunk.hash));
        }
        assert_eq!(full, expected);

        let mut rx = FixedSizeChunker::new(CS).stream_chunks_meta(path);
        let mut meta = Vec::new();
        while let Some(chunk) = rx.recv().await {
            let chunk = chunk.expect("meta ok");
            meta.push((chunk.size, chunk.hash));
        }
        assert_eq!(meta, expected);
    }

    /// An empty file has no chunks, and a chunk size of 0 is an error rather
    /// than a silent "file is empty".
    #[tokio::test]
    async fn empty_file_and_zero_chunk_size() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("empty.bin");
        std::fs::write(&path, b"").expect("write file");
        let mut rx = FixedSizeChunker::new(CS).stream_chunks(path.clone());
        assert!(rx.recv().await.is_none(), "no chunks for an empty file");

        std::fs::write(&path, b"data").expect("write file");
        let mut rx = FixedSizeChunker::new(0).stream_chunks(path);
        assert!(
            matches!(rx.recv().await, Some(Err(_))),
            "chunk size 0 fails"
        );
    }

    /// Golden: the chunker's per-chunk hash is the plain SHA-256 of the chunk
    /// bytes, with the exact fixture value. Legacy chunk names, `chunks.hash`
    /// and the legacy restore check all depend on it.
    #[tokio::test]
    async fn legacy_chunk_hash_golden() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("fixture.bin");
        std::fs::write(&path, CHUNK_PLAINTEXT).expect("write fixture");

        let mut rx = FixedSizeChunker::new(CS).stream_chunks(path);
        let chunk = rx.recv().await.expect("one chunk").expect("chunk ok");
        assert_eq!(chunk.index, 0);
        assert_eq!(chunk.data, CHUNK_PLAINTEXT);
        assert_eq!(chunk.hash_string(), CHUNK_SHA256_HEX);
        assert!(rx.recv().await.is_none(), "exactly one chunk");
    }
}
