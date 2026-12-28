//! Clearing the recovery key from the clipboard after a delay (phones).
//!
//! Each copy gets a new generation number. The clear timer only acts if no
//! newer copy was made in the meantime, so copying twice never clears the
//! second copy early. The native side also checks that the clip is still the
//! app's own (label on Android, change count on iOS) before clearing it.
//!
//! This changes only how the key is copied; the key itself is not stored,
//! derived or sent anywhere by this code.

// Desktop builds compile the counter (for the host tests) but never use it.
#![cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]

use std::sync::atomic::{AtomicU64, Ordering};

/// Counts copies so a timer can tell whether its copy is still the latest.
#[derive(Debug, Default)]
pub(crate) struct CopyGenerations(AtomicU64);

impl CopyGenerations {
    /// A counter starting at zero (no copy yet).
    pub(crate) const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    /// Records a new copy and returns its generation.
    pub(crate) fn next(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Whether `generation` is still the latest copy.
    pub(crate) fn is_latest(&self, generation: u64) -> bool {
        self.0.load(Ordering::SeqCst) == generation
    }
}

/// The app-wide copy counter.
pub(crate) static COPIES: CopyGenerations = CopyGenerations::new();

/// Copies `text` as sensitive through the device plugin and schedules the
/// clear. Returns the delay in seconds, which the UI shows ("Clears in 60 s").
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) async fn copy_and_schedule_clear(
    app: &tauri::AppHandle,
    text: String,
) -> Result<u64, crate::error::TauriError> {
    use crate::error::TauriError;
    use tauri::Manager;

    let delay = tauri_plugin_cloudless_device::clear_delay_secs(None);
    let device = app.state::<crate::device_actions::Device>().inner().clone();
    let copier = device.clone();
    tokio::task::spawn_blocking(move || copier.copy_sensitive(text, delay))
        .await
        .map_err(|e| TauriError::from(e.to_string()))?
        .map_err(|e| TauriError::from(e.to_string()))?;

    let generation = COPIES.next();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
        if !COPIES.is_latest(generation) {
            return;
        }
        match tokio::task::spawn_blocking(move || device.clear_sensitive_clipboard()).await {
            Ok(Ok(cleared)) => tracing::info!(cleared, "Recovery key clipboard timer ran"),
            Ok(Err(e)) => tracing::warn!(error = %e, "Couldn't clear the clipboard"),
            Err(e) => tracing::warn!(error = %e, "Clipboard clear task failed"),
        }
    });
    Ok(delay)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first copy is generation 1 and is the latest.
    #[test]
    fn first_copy_is_latest() {
        let g = CopyGenerations::new();
        let first = g.next();
        assert_eq!(first, 1);
        assert!(g.is_latest(first));
    }

    /// A second copy makes the first timer stand down, so the second copy
    /// keeps its full delay.
    #[test]
    fn newer_copy_supersedes_older_timer() {
        let g = CopyGenerations::new();
        let first = g.next();
        let second = g.next();
        assert!(!g.is_latest(first));
        assert!(g.is_latest(second));
    }
}
