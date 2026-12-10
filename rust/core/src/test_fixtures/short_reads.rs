//! Test reader that returns short reads, and deterministic test data.
//!
//! Real readers (tokio files, pipes, network filesystems) may return fewer bytes
//! than asked for on any read. Code that splits a file into chunks or compares
//! a file against chunks must give the same answer whatever the read sizes, so
//! tests drive it through [`ShortReader`] with patterns such as 1 byte or 2 MiB.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, ReadBuf};

/// In-memory reader that returns at most `pattern[i % len]` bytes on read `i`,
/// so a test controls exactly how short each read is.
pub(crate) struct ShortReader {
    data: Vec<u8>,
    pos: usize,
    pattern: Vec<usize>,
    reads: usize,
}

impl ShortReader {
    /// Reader over `data` with the given read-size pattern (all sizes > 0,
    /// because a 0-byte read means end of file).
    pub(crate) fn new(data: Vec<u8>, pattern: &[usize]) -> Self {
        assert!(
            !pattern.is_empty() && pattern.iter().all(|&n| n > 0),
            "a 0-byte read means EOF"
        );
        Self {
            data,
            pos: 0,
            pattern: pattern.to_vec(),
            reads: 0,
        }
    }
}

impl AsyncRead for ShortReader {
    /// Copies at most the pattern's next size into `buf` (fewer at the end).
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let limit = self.pattern[self.reads % self.pattern.len()];
        let n = limit.min(buf.remaining()).min(self.data.len() - self.pos);
        let start = self.pos;
        buf.put_slice(&self.data[start..start + n]);
        self.pos += n;
        self.reads += 1;
        Poll::Ready(Ok(()))
    }
}

/// Deterministic, non-repeating test bytes (xorshift), so chunks at different
/// offsets differ and a misplaced boundary changes the chunk ids.
pub(crate) fn test_bytes(len: usize) -> Vec<u8> {
    let mut state: u32 = 0x9E37_79B9;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 24) as u8
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;

    use super::*;

    /// Each read returns at most the pattern's size, cycling through it, and the
    /// reader still yields every byte once and then EOF.
    #[tokio::test]
    async fn reads_follow_the_pattern_and_return_all_bytes() {
        let data = test_bytes(10);
        let mut reader = ShortReader::new(data.clone(), &[1, 4]);
        let mut buf = [0u8; 8];
        assert_eq!(reader.read(&mut buf).await.expect("read"), 1);
        assert_eq!(reader.read(&mut buf).await.expect("read"), 4);
        assert_eq!(reader.read(&mut buf).await.expect("read"), 1);
        assert_eq!(reader.read(&mut buf).await.expect("read"), 4);
        assert_eq!(reader.read(&mut buf).await.expect("read"), 0);
        let mut all = Vec::new();
        ShortReader::new(data.clone(), &[3])
            .read_to_end(&mut all)
            .await
            .expect("read");
        assert_eq!(all, data);
    }
}
