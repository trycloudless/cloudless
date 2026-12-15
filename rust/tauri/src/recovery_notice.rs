//! Whether the signed-in account has seen the one-time "Recovery without
//! CloudLess" notice on this computer.
//!
//! Kept per account in `<data dir>/accounts/<user id>/recovery-notice.json`,
//! next to the account's recovery export state. It is a local flag only: it is
//! never sent to the server, so it needs no migration, and another computer of
//! the same account shows the notice once too.
//!
//! The file is written atomically (temporary file, flush, rename; see
//! [`write_atomic`]), so a crash leaves either no flag or the whole flag.

use std::path::{Path, PathBuf};

use cloudless_core::adapters::{
    account_local_index::account_dir, json_file_recovery_export_state::write_atomic,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// File name of the flag inside an account's directory.
pub const RECOVERY_NOTICE_FILE_NAME: &str = "recovery-notice.json";

/// Layout version of the flag file.
const RECOVERY_NOTICE_VERSION: u32 = 1;

/// Where the account saw what the setting does: in the setup wizard (new
/// accounts) or in the notice shown after an upgrade (existing accounts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeSeenVia {
    Setup,
    Notice,
}

/// Content of the flag file. Its presence means "seen".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RecoveryNoticeFile {
    version: u32,
    via: NoticeSeenVia,
    /// Seconds since the Unix epoch, device time. For support only.
    seen_at_unix: u64,
}

/// Serialises writes of the flag files, so two saves never share the
/// temporary file name.
static WRITE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Path of `user`'s flag file under `data_dir`.
pub fn notice_path(data_dir: &Path, user: Uuid) -> PathBuf {
    account_dir(data_dir, user).join(RECOVERY_NOTICE_FILE_NAME)
}

/// True when `user` has seen the notice (or the setup step) on this computer.
///
/// A missing file means "not seen". An unreadable or corrupt file is logged and
/// also counts as "not seen": the worst case is that the notice shows once more,
/// which is safer than never telling the user what is written to their storage.
pub fn has_seen_notice(data_dir: &Path, user: Uuid) -> bool {
    let path = notice_path(data_dir, user);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
        Err(e) => {
            tracing::warn!(error = %e, "Recovery notice flag unreadable; showing the notice");
            return false;
        }
    };
    match serde_json::from_slice::<RecoveryNoticeFile>(&bytes) {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!(error = %e, "Recovery notice flag is corrupt; showing the notice");
            false
        }
    }
}

/// Records that `user` has seen the notice, atomically. Other accounts' flags
/// are untouched. Saving again overwrites the earlier flag.
pub async fn mark_notice_seen(
    data_dir: &Path,
    user: Uuid,
    via: NoticeSeenVia,
) -> std::io::Result<()> {
    let file = RecoveryNoticeFile {
        version: RECOVERY_NOTICE_VERSION,
        via,
        seen_at_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default(),
    };
    let bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
    let path = notice_path(data_dir, user);
    let _guard = WRITE_LOCK.lock().await;
    tokio::task::spawn_blocking(move || write_atomic(&path, &bytes))
        .await
        .map_err(std::io::Error::other)?
}

#[cfg(test)]
mod tests {
    //! The flag must be per account, written atomically, and fail towards
    //! showing the notice rather than hiding it.
    use super::*;

    /// A fresh, empty data directory under the system temp dir. The caller
    /// removes it at the end of the test.
    fn temp_data_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rec-notice-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    /// Nothing saved: not seen, and reading creates no file.
    #[test]
    fn missing_flag_is_not_seen() {
        let dir = temp_data_dir();
        let user = Uuid::now_v7();
        assert!(!has_seen_notice(&dir, user));
        assert!(!notice_path(&dir, user).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Marking one account as seen does not mark another account on the same
    /// computer (per-account isolation).
    #[tokio::test]
    async fn flag_is_per_account() {
        let dir = temp_data_dir();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        mark_notice_seen(&dir, a, NoticeSeenVia::Notice)
            .await
            .expect("save");
        assert!(has_seen_notice(&dir, a));
        assert!(!has_seen_notice(&dir, b), "B never saw it");
        assert!(notice_path(&dir, a).ends_with(format!("accounts/{a}/{RECOVERY_NOTICE_FILE_NAME}")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The save goes through a temporary file that is renamed away: after a
    /// save no `.tmp` file is left, and the file holds the whole flag.
    #[tokio::test]
    async fn save_is_atomic_and_leaves_no_temp_file() {
        let dir = temp_data_dir();
        let user = Uuid::now_v7();
        mark_notice_seen(&dir, user, NoticeSeenVia::Setup)
            .await
            .expect("save");
        let path = notice_path(&dir, user);
        assert!(
            !path.with_extension("json.tmp").exists(),
            "temp file left behind"
        );
        let saved: RecoveryNoticeFile =
            serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("parses");
        assert_eq!(saved.version, RECOVERY_NOTICE_VERSION);
        assert_eq!(saved.via, NoticeSeenVia::Setup);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A crash during an earlier save can leave a half-written temp file. It
    /// is not the flag: the account still counts as not seen, and the next
    /// save replaces it.
    #[tokio::test]
    async fn stale_temp_file_is_ignored_and_replaced() {
        let dir = temp_data_dir();
        let user = Uuid::now_v7();
        let path = notice_path(&dir, user);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path.with_extension("json.tmp"), b"{\"vers").expect("write tmp");
        assert!(!has_seen_notice(&dir, user));

        mark_notice_seen(&dir, user, NoticeSeenVia::Notice)
            .await
            .expect("save");
        assert!(has_seen_notice(&dir, user));
        assert!(!path.with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A corrupt flag file counts as not seen (the notice shows once more)
    /// rather than hiding the notice for good.
    #[test]
    fn corrupt_flag_counts_as_not_seen() {
        let dir = temp_data_dir();
        let user = Uuid::now_v7();
        let path = notice_path(&dir, user);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, b"not json").expect("write");
        assert!(!has_seen_notice(&dir, user));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two saves at the same time for the same account both succeed (the write
    /// lock keeps them from sharing the temp file) and leave a valid flag.
    #[tokio::test]
    async fn concurrent_saves_do_not_collide() {
        let dir = temp_data_dir();
        let user = Uuid::now_v7();
        let (r1, r2) = tokio::join!(
            mark_notice_seen(&dir, user, NoticeSeenVia::Notice),
            mark_notice_seen(&dir, user, NoticeSeenVia::Setup),
        );
        r1.expect("first save");
        r2.expect("second save");
        assert!(has_seen_notice(&dir, user));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The UI sends `{ via: "setup" | "notice" }`; both names parse.
    #[test]
    fn via_accepts_the_ui_wire_names() {
        assert_eq!(
            serde_json::from_str::<NoticeSeenVia>("\"setup\"").ok(),
            Some(NoticeSeenVia::Setup)
        );
        assert_eq!(
            serde_json::from_str::<NoticeSeenVia>("\"notice\"").ok(),
            Some(NoticeSeenVia::Notice)
        );
    }
}
