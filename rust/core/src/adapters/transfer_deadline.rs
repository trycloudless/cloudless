//! Size-aware deadlines for transfers of object data to and from cloud storage.
//!
//! The HTTP storage adaptors (Google Drive, OneDrive, Dropbox) give every request a short
//! fixed timeout. That suits metadata calls, but an object upload or download
//! moves up to [`MAX_CHUNK_OBJECT_LEN`] bytes, and on a slow link the fixed
//! timeout would cut it off even though data is still flowing. Transfer requests
//! therefore get a deadline that grows with the payload:
//!
//! ```text
//! deadline = TRANSFER_BASE_ALLOWANCE + bytes / MIN_TRANSFER_RATE
//! ```
//!
//! The base allowance covers connecting, TLS, request latency and HTTP framing;
//! the second term lets a link that sustains [`MIN_TRANSFER_RATE`] finish the
//! payload. When the size is not known before a download starts, use
//! [`max_object_deadline`], which assumes the largest object a backup writes.

use std::time::Duration;

use crate::adapters::fixed_size_chunker::BACKUP_CHUNK_SIZE;
use crate::domain::chunk_format_v2::{HEADER_LEN, TAG_LEN};

/// Slowest sustained link (bytes per second) a transfer must survive.
///
/// 32 KiB/s is the release requirement: the largest chunk object must upload
/// and download within its deadline at this rate.
pub const MIN_TRANSFER_RATE: u64 = 32 * 1024;

/// Fixed part of every transfer deadline: connection setup, TLS, server latency
/// and protocol overhead. Equal to the adaptors' metadata timeout, so a tiny
/// object never gets less time than before.
pub const TRANSFER_BASE_ALLOWANCE: Duration = Duration::from_secs(60);

/// Upper bound on the size of one stored chunk object.
///
/// A backup chunk is at most [`BACKUP_CHUNK_SIZE`] bytes of plaintext. zstd can
/// grow incompressible input by at most `n / 256` plus a small frame overhead
/// (its `ZSTD_COMPRESSBOUND`), and the v2 object adds a header and an AEAD tag.
/// Legacy (pre-v2) objects held 2 MiB chunks and are far below this bound.
/// A 1 KiB margin covers the zstd frame header and block headers.
pub const MAX_CHUNK_OBJECT_LEN: u64 =
    (BACKUP_CHUNK_SIZE + BACKUP_CHUNK_SIZE / 256 + HEADER_LEN + TAG_LEN + 1024) as u64;

/// Returns the deadline for transferring `bytes` bytes of object data.
///
/// The per-byte term is rounded up to whole seconds and the sum saturates, so
/// a huge payload yields a very long deadline instead of overflowing.
pub fn transfer_deadline(bytes: u64) -> Duration {
    let transfer_secs = bytes.div_ceil(MIN_TRANSFER_RATE);
    TRANSFER_BASE_ALLOWANCE.saturating_add(Duration::from_secs(transfer_secs))
}

/// Convenience wrapper of [`transfer_deadline`] for an in-memory payload length.
pub fn transfer_deadline_for_len(len: usize) -> Duration {
    transfer_deadline(u64::try_from(len).unwrap_or(u64::MAX))
}

/// Deadline for a download whose size is not known before it starts: enough
/// for the largest chunk object ([`MAX_CHUNK_OBJECT_LEN`]) at
/// [`MIN_TRANSFER_RATE`].
pub fn max_object_deadline() -> Duration {
    transfer_deadline(MAX_CHUNK_OBJECT_LEN)
}

/// Deadline for a download whose size may have been reported by the storage
/// provider: size-aware when known, otherwise [`max_object_deadline`].
///
/// A reported size below the maximum object size still gets the maximum
/// object deadline, so a wrong (too small) size reported by an untrusted
/// provider never shortens the deadline below what any chunk needs.
pub fn download_deadline(reported_size: Option<u64>) -> Duration {
    match reported_size {
        Some(size) if size > MAX_CHUNK_OBJECT_LEN => transfer_deadline(size),
        _ => max_object_deadline(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        adapters::zstd_compressor::ZstdCompressor,
        domain::{
            chunk_format_v2::{ChunkIdScheme, ChunkKeysV2, seal_chunk_v2},
            dek::Dek,
        },
        ports::Compressor,
    };

    /// An empty payload only gets the base allowance: there is nothing to move.
    #[test]
    fn empty_payload_gets_the_base_allowance() {
        assert_eq!(transfer_deadline(0), TRANSFER_BASE_ALLOWANCE);
    }

    /// The per-byte term is `bytes / MIN_TRANSFER_RATE`, rounded up so a single
    /// extra byte costs a whole extra second rather than being dropped.
    #[test]
    fn deadline_adds_one_second_per_min_rate_bytes_rounded_up() {
        assert_eq!(
            transfer_deadline(MIN_TRANSFER_RATE),
            TRANSFER_BASE_ALLOWANCE + Duration::from_secs(1)
        );
        assert_eq!(
            transfer_deadline(MIN_TRANSFER_RATE + 1),
            TRANSFER_BASE_ALLOWANCE + Duration::from_secs(2)
        );
        assert_eq!(
            transfer_deadline(4 * 1024 * 1024),
            TRANSFER_BASE_ALLOWANCE + Duration::from_secs(128)
        );
    }

    /// Larger payloads never get a shorter deadline, and an absurd size does
    /// not overflow (it saturates).
    #[test]
    fn deadline_is_monotonic_and_saturates() {
        let mut previous = Duration::ZERO;
        for bytes in [0, 1, 1024, 32 * 1024, 1 << 20, 4 << 20, 1 << 40, u64::MAX] {
            let deadline = transfer_deadline(bytes);
            assert!(deadline >= previous, "deadline shrank at {bytes} bytes");
            previous = deadline;
        }
        assert!(transfer_deadline(u64::MAX) > Duration::from_secs(u64::MAX / MIN_TRANSFER_RATE));
    }

    /// The usize wrapper agrees with the u64 function.
    #[test]
    fn len_wrapper_matches_u64_function() {
        assert_eq!(
            transfer_deadline_for_len(BACKUP_CHUNK_SIZE),
            transfer_deadline(BACKUP_CHUNK_SIZE as u64)
        );
    }

    /// Release requirement: a link sustaining 32 KiB/s finishes the largest
    /// chunk object in either direction. Even with 10% of the bandwidth lost to
    /// HTTP/TLS framing, the pure transfer time must fit with at least 30 s of
    /// the deadline left for connecting and server latency.
    #[test]
    fn largest_object_fits_at_32_kib_per_second() {
        let link_rate = 32.0 * 1024.0;
        let wire_secs = MAX_CHUNK_OBJECT_LEN as f64 * 1.10 / link_rate;
        let deadline = max_object_deadline().as_secs_f64();
        assert!(
            deadline >= wire_secs + 30.0,
            "deadline {deadline}s leaves too little room for a {wire_secs}s transfer"
        );
        // And the deadline is bounded: about three minutes, not hours.
        assert!(
            deadline < 200.0,
            "max object deadline unexpectedly long: {deadline}s"
        );
    }

    /// Downloads with an unknown size, or with a reported size at or below the
    /// maximum object size, get the maximum object deadline; only a larger
    /// reported size (a whole restored file) gets more.
    #[test]
    fn download_deadline_never_drops_below_the_max_object_deadline() {
        assert_eq!(download_deadline(None), max_object_deadline());
        assert_eq!(download_deadline(Some(0)), max_object_deadline());
        assert_eq!(
            download_deadline(Some(MAX_CHUNK_OBJECT_LEN)),
            max_object_deadline()
        );
        let big = 100 * 1024 * 1024;
        assert_eq!(download_deadline(Some(big)), transfer_deadline(big));
        assert!(download_deadline(Some(big)) > max_object_deadline());
    }

    /// The bound really holds for the worst case: a full-size chunk of random
    /// (incompressible) bytes, compressed with the production compressor and
    /// sealed as a v2 object, is not larger than `MAX_CHUNK_OBJECT_LEN`.
    #[test]
    fn incompressible_full_chunk_object_fits_the_bound() {
        // Deterministic pseudo-random bytes (xorshift), which zstd cannot shrink.
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let plaintext: Vec<u8> = (0..BACKUP_CHUNK_SIZE)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect();
        // Same compressor and level as the backup pipeline.
        let compressed = ZstdCompressor::new(4)
            .compress(&plaintext)
            .expect("compress");
        let keys = ChunkKeysV2::derive(&Dek::generate().expect("dek")).expect("keys");
        let chunk_id = keys.chunk_id(&plaintext);
        let object =
            seal_chunk_v2(&keys, ChunkIdScheme::HmacSha256, &chunk_id, &compressed).expect("seal");
        assert!(
            object.len() as u64 <= MAX_CHUNK_OBJECT_LEN,
            "object of {} bytes exceeds bound {}",
            object.len(),
            MAX_CHUNK_OBJECT_LEN
        );
    }
}
