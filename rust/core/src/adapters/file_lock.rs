//! Exclusive advisory file locks that also work on phones.
//!
//! `std::fs::File::lock()` returns `Unsupported` ("lock() not supported") on
//! Android, so an account's local index could not be opened there and no backup
//! could run. [`lock_exclusive`] uses `std` on every other target (desktop
//! behaviour unchanged) and calls `flock(fd, LOCK_EX)` directly on Android and
//! iOS. Either way the lock belongs to the open file and is released when the
//! `File` is dropped (closing the descriptor drops a `flock` lock).
//!
//! `flock` is declared here rather than taken from the `libc` crate because
//! `libc` is only a dev-dependency of this crate. The function and the constants
//! below have the same values in bionic (Android), glibc and Apple's libc.

use std::fs::File;
use std::io;

/// Blocks until `file` holds an exclusive lock. The lock is released when
/// `file` is dropped.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn lock_exclusive(file: &File) -> io::Result<()> {
    file.lock()
}

/// Blocks until `file` holds an exclusive lock. The lock is released when
/// `file` is dropped. Phones: `std`'s `File::lock` is unsupported on Android,
/// so both phone targets use `flock` directly.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn lock_exclusive(file: &File) -> io::Result<()> {
    posix::lock_exclusive(file)
}

/// Direct `flock` calls. Compiled for the phone targets, and for unit tests on
/// any Unix host so the code the phones run is exercised by `cargo test`.
#[cfg(all(unix, any(target_os = "android", target_os = "ios", test)))]
mod posix {
    use std::ffi::c_int;
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;

    /// `LOCK_EX` from `<sys/file.h>`: same value on Linux, Android and Apple.
    const LOCK_EX: c_int = 2;
    /// `LOCK_NB` from `<sys/file.h>`: same value on Linux, Android and Apple.
    #[cfg(test)]
    const LOCK_NB: c_int = 4;

    unsafe extern "C" {
        /// `int flock(int fd, int operation)` from the platform C library.
        fn flock(fd: c_int, operation: c_int) -> c_int;
    }

    /// Calls `flock(fd, operation)`, retrying when a signal interrupts the wait.
    fn flock_retrying(file: &File, operation: c_int) -> io::Result<()> {
        loop {
            // SAFETY: the descriptor is valid for as long as `file` is borrowed,
            // and `flock` only reads its two integer arguments.
            let rc = unsafe { flock(file.as_raw_fd(), operation) };
            if rc == 0 {
                return Ok(());
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }

    /// Blocks until `file` holds an exclusive `flock` lock.
    pub(super) fn lock_exclusive(file: &File) -> io::Result<()> {
        flock_retrying(file, LOCK_EX)
    }

    /// Takes an exclusive `flock` lock without waiting. `Ok(false)` when another
    /// open file already holds it. Only the tests need the non-blocking form.
    #[cfg(test)]
    pub(super) fn try_lock_exclusive(file: &File) -> io::Result<bool> {
        match flock_retrying(file, LOCK_EX | LOCK_NB) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens `path` for writing the way `lock_file` in `account_local_index` does.
    fn open(path: &std::path::Path) -> File {
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .expect("open lock file")
    }

    /// The helper this target uses (std on desktop): while one handle holds the
    /// lock a second handle can't take it; after the first handle is dropped it can.
    #[test]
    fn lock_exclusive_is_held_until_drop() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("index.lock");

        let first = open(&path);
        lock_exclusive(&first).expect("first lock");

        let second = open(&path);
        assert!(
            second.try_lock().is_err(),
            "a second open file must not get the lock while the first holds it"
        );

        // Dropping the first handle closes its descriptor, which releases the lock.
        drop(first);
        lock_exclusive(&second).expect("lock after the first handle is dropped");
    }

    /// The `flock` code the phones run, exercised on this Unix host: two open
    /// files on the same path contend, and dropping the holder releases the lock.
    #[cfg(unix)]
    #[test]
    fn flock_path_contends_and_releases_on_drop() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("index.lock");

        let first = open(&path);
        posix::lock_exclusive(&first).expect("first flock");

        let second = open(&path);
        assert!(
            !posix::try_lock_exclusive(&second).expect("try flock"),
            "the second open file must see the lock as taken"
        );

        drop(first);
        assert!(
            posix::try_lock_exclusive(&second).expect("try flock after drop"),
            "the lock must be free once the holder is dropped"
        );
        // Taking the lock again on the handle that already holds it is a no-op.
        posix::lock_exclusive(&second).expect("re-lock own handle");
    }

    /// `flock` and std's lock are the same lock on Unix hosts (std uses `flock`
    /// too), so a phone-style lock blocks a desktop-style try-lock.
    #[cfg(unix)]
    #[test]
    fn flock_path_and_std_lock_see_each_other() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("index.lock");

        let first = open(&path);
        posix::lock_exclusive(&first).expect("flock");
        let second = open(&path);
        assert!(second.try_lock().is_err(), "std must see the flock lock");
    }
}
