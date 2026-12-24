//! Remembers that the app crashed, so the next launch can offer to send
//! diagnostics (design screen S1, crash variant).
//!
//! A panic hook writes a small marker file in the app data folder; the next
//! launch reads and removes it ([`take_crash_marker`]). A "clean exit"
//! marker would be wrong on phones: the OS ends apps without any exit
//! callback, so every normal close would look like a crash.
//!
//! What this does not see: crashes in native (Kotlin / Swift) code and the
//! OS killing the app for memory. Those need a native hook (a follow-up).
//!
//! The marker holds no panic message (it could carry a path or a value),
//! only a fixed text. The panic location is logged at ERROR, so it lands in
//! the redacted log tail of the report.

use std::io;
use std::path::{Path, PathBuf};

/// File name of the marker in the app data folder.
pub const CRASH_MARKER_FILE: &str = "previous_run_crashed";

/// Fixed marker contents: never the panic message.
const CRASH_MARKER_CONTENTS: &str = "panic\n";

/// Writes the crash marker into `dir` (creating `dir` if needed).
pub fn write_crash_marker(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(CRASH_MARKER_FILE), CRASH_MARKER_CONTENTS)
}

/// Whether the previous run left a crash marker in `dir`, removing it so it
/// is reported once. A missing marker is `false`, not an error.
pub fn take_crash_marker(dir: &Path) -> io::Result<bool> {
    match std::fs::remove_file(dir.join(CRASH_MARKER_FILE)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Installs a panic hook that writes the crash marker into `dir`, logs the
/// panic location at ERROR (no message) and then runs the previous hook, so
/// the default panic output and behaviour are unchanged.
pub fn install_panic_hook(dir: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "unknown".to_string());
        tracing::error!(location = %location, "The app panicked");
        if let Err(e) = write_crash_marker(&dir) {
            tracing::error!(error = %e, "Couldn't write the crash marker");
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    /// A fresh folder under the system temp folder for one test.
    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("cl-crash-{}", Uuid::now_v7()))
    }

    /// No marker: nothing to report, and taking it again is still fine.
    #[test]
    fn no_marker_means_no_crash() {
        let dir = temp_dir();
        assert!(!take_crash_marker(&dir).expect("missing folder is fine"));
    }

    /// A written marker is reported once, then gone.
    #[test]
    fn marker_is_reported_once() {
        let dir = temp_dir();
        write_crash_marker(&dir).expect("write");
        assert!(take_crash_marker(&dir).expect("take"));
        assert!(!take_crash_marker(&dir).expect("take again"));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// The marker never holds the panic message.
    #[test]
    fn marker_contents_are_fixed() {
        let dir = temp_dir();
        write_crash_marker(&dir).expect("write");
        let text = std::fs::read_to_string(dir.join(CRASH_MARKER_FILE)).expect("read");
        assert_eq!(text, "panic\n");
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
