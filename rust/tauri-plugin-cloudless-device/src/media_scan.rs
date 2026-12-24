//! The media scan after a restore (Android): restored photos and videos are
//! handed to the system media scanner so Gallery and Google Photos list them
//! without waiting for the next full scan.
//!
//! The app's restore command calls this, never the backup engine. It is
//! best effort: a failed scan leaves the restored files in place and only
//! means they show up in Gallery later. Only files in shared storage
//! (`/storage/...`) are scanned; the app's own folders are not media. The
//! filter and the batching are decided here so they are unit tested on the
//! host.

use serde::{Deserialize, Serialize};

/// How many paths go to the native scanner in one call: small enough that
/// one call answers quickly (and a failure loses little), large enough that
/// a big photo restore needs few calls.
pub const MEDIA_SCAN_BATCH: usize = 100;

/// The argument of `scanMediaFiles`: absolute paths of restored files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScanArgs {
    /// Paths to scan, all in shared storage ([`is_shared_storage_path`]).
    pub paths: Vec<String>,
}

/// The reply of `scanMediaFiles`: how many paths the scanner took and how
/// many it could not index (unknown types, removed files, a timeout).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct ScanReply {
    /// Paths the scanner indexed.
    #[serde(default)]
    pub scanned: u32,
    /// Paths it did not index.
    #[serde(default)]
    pub failed: u32,
}

impl ScanReply {
    /// Adds another batch's counts (saturating, so a huge restore never
    /// overflows a log line).
    pub fn plus(self, other: ScanReply) -> ScanReply {
        ScanReply {
            scanned: self.scanned.saturating_add(other.scanned),
            failed: self.failed.saturating_add(other.failed),
        }
    }
}

/// Whether `path` is a file in Android shared storage, the only place the
/// media scanner indexes for other apps: an absolute path under
/// `/storage/<volume>/...` with no `.`/`..` parts. The app's private
/// folders (`/data/...`) and anything relative are left out.
pub fn is_shared_storage_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/storage/") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('/').collect();
    // At least a volume and a file name, none of them empty or a dot part.
    parts.len() >= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && *p != "." && *p != "..")
}

/// The paths to scan, in batches of [`MEDIA_SCAN_BATCH`]: only shared
/// storage paths, each once, in their first order.
pub fn media_scan_batches<S: AsRef<str>>(paths: &[S]) -> Vec<Vec<String>> {
    let mut seen = std::collections::HashSet::new();
    let kept: Vec<String> = paths
        .iter()
        .map(AsRef::as_ref)
        .filter(|p| is_shared_storage_path(p))
        .filter(|p| seen.insert(p.to_string()))
        .map(str::to_string)
        .collect();
    kept.chunks(MEDIA_SCAN_BATCH)
        .map(<[String]>::to_vec)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files in shared storage (internal and SD card) are scanned; app
    /// private folders, relative paths, bare volumes and dot parts are not.
    #[test]
    fn only_shared_storage_files_are_scanned() {
        assert!(is_shared_storage_path(
            "/storage/emulated/0/DCIM/Camera/a.jpg"
        ));
        assert!(is_shared_storage_path("/storage/1A2B-3C4D/DCIM/b.mp4"));
        assert!(is_shared_storage_path(
            "/storage/emulated/0/Download/CloudLess/c.png"
        ));
        for no in [
            "/data/user/0/io.trycloudless.app/files/a.jpg",
            "storage/emulated/0/a.jpg",
            "/storage/",
            "/storage/emulated",
            "/storage/emulated/0/../../data/a.jpg",
            "/storage/emulated/0/./a.jpg",
            "/storage//a.jpg",
            "/sdcard/DCIM/a.jpg",
            "",
        ] {
            assert!(!is_shared_storage_path(no), "{no}");
        }
    }

    /// Batches hold at most [`MEDIA_SCAN_BATCH`] paths, keep the order, drop
    /// paths outside shared storage and repeated paths.
    #[test]
    fn batches_are_filtered_deduplicated_and_sized() {
        let mut paths: Vec<String> = (0..250)
            .map(|i| format!("/storage/emulated/0/DCIM/{i}.jpg"))
            .collect();
        paths.push("/data/user/0/app/x.jpg".into());
        paths.push("/storage/emulated/0/DCIM/0.jpg".into());
        let batches = media_scan_batches(&paths);
        let sizes: Vec<usize> = batches.iter().map(Vec::len).collect();
        assert_eq!(sizes, vec![100, 100, 50]);
        assert_eq!(batches[0][0], "/storage/emulated/0/DCIM/0.jpg");
        assert_eq!(batches[2][49], "/storage/emulated/0/DCIM/249.jpg");
        assert!(batches.iter().flatten().all(|p| p.starts_with("/storage/")));
    }

    /// Nothing to scan gives no batch at all (no native call).
    #[test]
    fn nothing_to_scan_gives_no_batch() {
        assert!(media_scan_batches::<&str>(&[]).is_empty());
        assert!(media_scan_batches(&["/data/a.jpg"]).is_empty());
    }

    /// Batch counts add up, and a missing field reads as zero.
    #[test]
    fn replies_add_up() {
        let total = ScanReply {
            scanned: 3,
            failed: 1,
        }
        .plus(ScanReply {
            scanned: u32::MAX,
            failed: 2,
        });
        assert_eq!(total.scanned, u32::MAX);
        assert_eq!(total.failed, 3);
        let empty: ScanReply = serde_json::from_str("{}").expect("decodes");
        assert_eq!(empty, ScanReply::default());
        let args = serde_json::to_string(&ScanArgs {
            paths: vec!["/storage/emulated/0/a.jpg".into()],
        })
        .expect("encodes");
        assert_eq!(args, r#"{"paths":["/storage/emulated/0/a.jpg"]}"#);
    }
}
