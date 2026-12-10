//! Per-chunk locks shared by every backup job in this process.
//!
//! Chunks are deduplicated per storage, under a name derived from the keyed
//! chunk id. Two jobs that upload the same chunk to the same storage at once
//! (two configs on one Drive, or a manual "Back up now" during a scheduled run)
//! could both find the chunk missing, both upload, and both register it.
//!
//! Chunks written as v2 objects carry their nonce in the object header, so
//! whichever upload storage keeps is readable through the single DB row. Legacy
//! chunks kept the nonce only in the DB row, where the row and the stored object
//! had to come from the same upload.
//!
//! Holding a lock per `(storage, chunk key)` from the existence check until the
//! chunk is registered makes the second job wait. It then finds the chunk in
//! storage and in the database and deduplicates it instead of uploading it again.
//!
//! This only covers jobs inside one app process. Two *devices* of the same user
//! backing up the same chunk to the same storage at the same moment are not
//! serialised by it; for v2 chunks that costs one duplicate upload (see
//! `known_issues.md`).

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use uuid::Uuid;

/// The lock for one chunk, held while it is checked, uploaded and registered.
pub type ChunkLockGuard = OwnedMutexGuard<()>;

/// Map from `(storage id, chunk key)` to a weak handle on that chunk's lock.
type LockMap = HashMap<(Uuid, String), Weak<AsyncMutex<()>>>;

/// Keyed async locks. Entries hold only weak references, so a lock is freed as
/// soon as no job holds or waits for it, and the map never grows past the
/// number of chunks in flight (plus dead entries swept on the next insert).
#[derive(Default)]
pub struct ChunkLocks {
    locks: Mutex<LockMap>,
}

impl ChunkLocks {
    /// Waits for and returns the lock for chunk `key` on storage `storage_id`.
    ///
    /// Callers hold the guard across the whole check → upload → register step.
    pub async fn lock(&self, storage_id: Uuid, key: &str) -> ChunkLockGuard {
        let lock = self.entry(storage_id, key);
        lock.lock_owned().await
    }

    /// Returns the shared lock for one chunk, creating it if no live one exists.
    ///
    /// The std mutex is held only for this map update, never across an await.
    fn entry(&self, storage_id: Uuid, key: &str) -> Arc<AsyncMutex<()>> {
        // A poisoned map only means another thread panicked mid-update; the map
        // itself is still a valid cache of weak pointers, so keep using it.
        let mut locks = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        let map_key = (storage_id, key.to_string());
        if let Some(existing) = locks.get(&map_key).and_then(Weak::upgrade) {
            return existing;
        }
        locks.retain(|_, weak| weak.strong_count() > 0);
        let fresh = Arc::new(AsyncMutex::new(()));
        locks.insert(map_key, Arc::downgrade(&fresh));
        fresh
    }

    /// Number of map entries whose lock is still alive. Used by tests.
    #[cfg(test)]
    fn live_entries(&self) -> usize {
        let locks = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        locks.values().filter(|w| w.strong_count() > 0).count()
    }
}

/// The process-wide chunk locks used by `backup_file`.
///
/// Process-wide on purpose: every job in the app writes to the same storages,
/// whatever `BackupEnv` value it was started with.
pub fn chunk_locks() -> &'static ChunkLocks {
    static LOCKS: LazyLock<ChunkLocks> = LazyLock::new(ChunkLocks::default);
    &LOCKS
}

#[cfg(test)]
mod tests {
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    use super::*;

    /// Two tasks locking the same chunk on the same storage must take turns:
    /// at most one is ever inside the critical section.
    #[tokio::test]
    async fn same_chunk_same_storage_is_exclusive() {
        let locks = Arc::new(ChunkLocks::default());
        let storage = Uuid::now_v7();
        let inside = Arc::new(AtomicUsize::new(0));
        let max_inside = Arc::new(AtomicUsize::new(0));

        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let (locks, inside, max_inside) =
                    (locks.clone(), inside.clone(), max_inside.clone());
                tokio::spawn(async move {
                    let _guard = locks.lock(storage, "user/abc").await;
                    let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                    max_inside.fetch_max(now, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    inside.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        for t in tasks {
            t.await.expect("task panicked");
        }
        assert_eq!(max_inside.load(Ordering::SeqCst), 1);
    }

    /// Different chunks, or the same chunk key on a different storage, must not
    /// block each other: unrelated uploads keep running in parallel.
    #[tokio::test]
    async fn different_chunk_or_storage_does_not_block() {
        let locks = ChunkLocks::default();
        let (s1, s2) = (Uuid::now_v7(), Uuid::now_v7());
        let _held = locks.lock(s1, "user/abc").await;

        let other_chunk = tokio::time::timeout(Duration::from_secs(1), locks.lock(s1, "user/def"));
        assert!(other_chunk.await.is_ok(), "another chunk must not wait");

        let other_storage =
            tokio::time::timeout(Duration::from_secs(1), locks.lock(s2, "user/abc"));
        assert!(other_storage.await.is_ok(), "another storage must not wait");
    }

    /// While a chunk is locked, a second caller for it waits; once the guard is
    /// dropped, it gets the lock.
    #[tokio::test]
    async fn waiter_gets_lock_after_release() {
        let locks = ChunkLocks::default();
        let storage = Uuid::now_v7();
        let held = locks.lock(storage, "user/abc").await;

        let blocked =
            tokio::time::timeout(Duration::from_millis(50), locks.lock(storage, "user/abc"));
        assert!(
            blocked.await.is_err(),
            "must wait while the chunk is locked"
        );

        drop(held);
        let after = tokio::time::timeout(Duration::from_secs(1), locks.lock(storage, "user/abc"));
        assert!(after.await.is_ok(), "must get the lock once it is released");
    }

    /// Released locks are freed, so a long backup of millions of chunks does not
    /// grow the map without bound.
    #[tokio::test]
    async fn released_locks_are_freed() {
        let locks = ChunkLocks::default();
        let storage = Uuid::now_v7();
        for i in 0..100 {
            let _guard = locks.lock(storage, &format!("user/{i}")).await;
        }
        assert_eq!(locks.live_entries(), 0);
        let _guard = locks.lock(storage, "user/last").await;
        assert_eq!(locks.live_entries(), 1);
        assert!(
            locks.locks.lock().map(|m| m.len()).unwrap_or(0) <= 2,
            "dead entries are swept when a new lock is created"
        );
    }
}
