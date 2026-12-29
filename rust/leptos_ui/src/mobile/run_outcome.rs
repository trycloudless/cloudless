//! Plain-words reading of a backup's failed files on the phone.
//!
//! Core writes one technical reason per failed file ("Network error: SFTP
//! server not reachable: Connection refused (os error 61)"). The phone keeps
//! that text as it is (it is shown in a small secondary line) and adds a plain
//! sentence for the few classes a user can act on: the connection to the
//! CloudLess server was interrupted (phone locked or offline), the storage
//! server can't be reached, it refused the sign-in, or it is full. Files that failed with
//! the very same reason are shown once, with their count ([`group_failures`]).
//!
//! A run that finished "with errors" but saved no file at all is a failure
//! in plain words on the phone ([`nothing_saved`], F-16): core still stores
//! it as `completed_with_errors` (desktop shows that), but "The others are
//! safe" would be untrue when there are no others.
//!
//! The rules are pure, so they are unit tested without a WebView. Core error
//! strings and job statuses are not changed; desktop shows them as before.

use api_types::backup::{API_CONNECTION_INTERRUPTED_MESSAGE, BackupResult};
use leptos::prelude::*;

use crate::mobile::copy::{
    FAILURE_FULL_PLAIN, FAILURE_INTERRUPTED_PLAIN, FAILURE_REFUSED_PLAIN,
    FAILURE_UNREACHABLE_PLAIN, NOTHING_SAVED_LEAD, NOTHING_SAVED_TAIL, NOTHING_SAVED_TITLE,
    count_text_usize,
};

/// What kind of problem a failed file's reason describes, when the phone has
/// plain words for it. Reasons that fit none of these stay as core wrote them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureClass {
    /// The connection to the CloudLess server kept failing through core's
    /// retries (reason carries `API_CONNECTION_INTERRUPTED_MESSAGE`), e.g.
    /// the phone was locked or went offline. Running again continues.
    Interrupted,
    /// The storage server could not be reached: connection refused, not
    /// reachable, a timeout, or a name (DNS) lookup that failed.
    Unreachable,
    /// The storage server refused the sign-in or the folder permissions.
    Refused,
    /// The storage has no room left (disk or quota full).
    Full,
}

/// Lowercase fragments of a "storage is full" reason (local disk, SFTP
/// server, S3/Drive/OneDrive/Dropbox quota).
const FULL_MARKERS: [&str; 7] = [
    "no space left",
    "disk full",
    "quota",
    "insufficient storage",
    "insufficient_storage",
    "storage is full",
    "not enough space",
];

/// Lowercase fragments of a "storage server can't be reached" reason.
const UNREACHABLE_MARKERS: [&str; 12] = [
    "connection refused",
    "not reachable",
    "unreachable",
    "timed out",
    "timeout",
    "dns",
    "failed to lookup address",
    "name or service not known",
    "nodename nor servname",
    "could not resolve",
    "no route to host",
    "network is down",
];

/// Lowercase fragments of a "storage refused the sign-in or permissions"
/// reason. `"permission denied:"` matches only as the prefix core's
/// `AppError::PermissionDenied` puts first, see [`is_refused`].
const REFUSED_MARKERS: [&str; 8] = [
    "authentication",
    "auth token expired",
    "access denied",
    "accessdenied",
    "forbidden",
    "unauthorized",
    "invalid credentials",
    "rejected the access keys",
];

/// Sorts a failed file's raw reason into a [`FailureClass`], or `None` when
/// the phone has no plain words for it (the raw text is then shown alone).
///
/// The checks run full first, then unreachable, then refused: "quota" or "no
/// space" is the actionable part even when the text also says "permission",
/// and an "SFTP authentication timed out" is a connection problem (the server
/// did not answer), not a refused sign-in. Before all of them, core's
/// "connection to the CloudLess server was interrupted" marker: its network
/// error text often says "timed out", which would otherwise read as the
/// storage server being unreachable.
pub fn classify_failure(raw: &str) -> Option<FailureClass> {
    let text = raw.to_lowercase();
    if text.contains(&API_CONNECTION_INTERRUPTED_MESSAGE.to_lowercase()) {
        return Some(FailureClass::Interrupted);
    }
    if FULL_MARKERS.iter().any(|m| text.contains(m)) {
        return Some(FailureClass::Full);
    }
    if UNREACHABLE_MARKERS.iter().any(|m| text.contains(m)) {
        return Some(FailureClass::Unreachable);
    }
    if is_refused(&text) {
        return Some(FailureClass::Refused);
    }
    None
}

/// True when the lowercase reason says the storage refused the sign-in or the
/// permissions.
///
/// A bare "permission denied" is not enough: "Internal error: Permission
/// denied (os error 13)" is this phone failing to read its own file, and a
/// source folder the app can't list ("Source folder can't be read") is about
/// the phone too. Only core's `PermissionDenied` prefix (the storage adaptors
/// use it for refused sign-ins and folders) or one of [`REFUSED_MARKERS`]
/// counts, and never a local OS error.
fn is_refused(text: &str) -> bool {
    if text.contains("(os error 13)") || text.contains("source folder can't be read") {
        return false;
    }
    text.starts_with("permission denied:") || REFUSED_MARKERS.iter().any(|m| text.contains(m))
}

/// The plain sentence of a failure class (Fix M wording).
pub fn plain_reason(class: FailureClass) -> &'static str {
    match class {
        FailureClass::Interrupted => FAILURE_INTERRUPTED_PLAIN,
        FailureClass::Unreachable => FAILURE_UNREACHABLE_PLAIN,
        FailureClass::Refused => FAILURE_REFUSED_PLAIN,
        FailureClass::Full => FAILURE_FULL_PLAIN,
    }
}

/// The plain sentence shared by every failed file, or `None` when there are
/// no reasons, any reason has no class, or two files fall in different
/// classes. Used where one sentence has to stand for the whole run.
pub fn shared_reason<'a>(reasons: impl IntoIterator<Item = &'a str>) -> Option<&'static str> {
    let mut shared: Option<FailureClass> = None;
    for raw in reasons {
        let class = classify_failure(raw)?;
        match shared {
            None => shared = Some(class),
            Some(seen) if seen != class => return None,
            Some(_) => {}
        }
    }
    shared.map(plain_reason)
}

/// Files that failed with the very same reason, shown once on the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureGroup {
    /// The reason exactly as core wrote it.
    pub raw: String,
    /// Plain sentence for the reason's class, when it has one.
    pub plain: Option<&'static str>,
    /// File names (last path part) in the order the report lists them.
    pub names: Vec<String>,
}

/// Groups failed files by identical reason, in the order each reason first
/// appears, so the report shows "4 files" with one reason instead of the same
/// line four times. Input pairs are (file name, raw reason).
pub fn group_failures<I, N, R>(files: I) -> Vec<FailureGroup>
where
    I: IntoIterator<Item = (N, R)>,
    N: Into<String>,
    R: AsRef<str>,
{
    let mut groups: Vec<FailureGroup> = Vec::new();
    for (name, raw) in files {
        let raw = raw.as_ref();
        match groups.iter_mut().find(|g| g.raw == raw) {
            Some(group) => group.names.push(name.into()),
            None => groups.push(FailureGroup {
                raw: raw.to_string(),
                plain: classify_failure(raw).map(plain_reason),
                names: vec![name.into()],
            }),
        }
    }
    groups
}

/// How many names a group shows before "and N more" (the rest are behind
/// the expander).
pub const GROUP_NAMES_SHOWN: usize = 3;

/// The count line of a group: "1 file: a.jpg", or "4 files: a.jpg, b.jpg,
/// c.jpg and 1 more". The first [`GROUP_NAMES_SHOWN`] names are listed.
pub fn group_files_text(names: &[String]) -> String {
    let count = count_text_usize(names.len(), "file", "files");
    if names.is_empty() {
        return count;
    }
    let shown = names
        .iter()
        .take(GROUP_NAMES_SHOWN)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let rest = names.len().saturating_sub(GROUP_NAMES_SHOWN);
    if rest == 0 {
        format!("{count}: {shown}")
    } else {
        format!("{count}: {shown} and {} more", rest)
    }
}

/// Above this many distinct reasons the report keeps its one-row-per-file
/// list (virtualised, so a run with thousands of different errors stays
/// smooth) instead of the grouped cards.
pub const MAX_FAILURE_GROUPS: usize = 20;

// ── Nothing saved (F-16) ─────────────────────────────────────────────

/// The phone's words for a run that saved no file: a failure, not a
/// "Completed with errors".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NothingSaved {
    /// "Backup failed".
    pub headline: &'static str,
    /// "Nothing was backed up. <reason> Your files are unchanged."
    pub text: String,
}

/// The one mapping of "nothing was saved" for every phone screen that shows
/// a backup's outcome (run card, report, reports list, Home).
///
/// `Some` only when files failed, none was backed up, and the user did not
/// cancel (a cancel is the user's choice, shown as such). `reason` is the
/// plain sentence every failed file shares ([`shared_reason`]); without one
/// the text sends the user to the report (`see_why`, normally
/// [`NOTHING_SAVED_SEE_REPORT`](crate::mobile::copy::NOTHING_SAVED_SEE_REPORT)). Any saved file keeps the "Completed with
/// errors" wording, so this returns `None` then.
pub fn nothing_saved(
    files_completed: i64,
    files_failed: i64,
    cancelled: bool,
    reason: Option<&'static str>,
    see_why: &'static str,
) -> Option<NothingSaved> {
    if cancelled || files_completed > 0 || files_failed <= 0 {
        return None;
    }
    Some(NothingSaved {
        headline: NOTHING_SAVED_TITLE,
        text: format!(
            "{NOTHING_SAVED_LEAD} {} {NOTHING_SAVED_TAIL}",
            reason.unwrap_or(see_why)
        ),
    })
}

/// What the failed files of the running (or last) backup have in common,
/// kept from the `FileFailed` events: no failure yet, all of one class, or
/// mixed (two classes, or one the phone has no words for).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RunFailureClasses {
    /// No file failed in this run (yet).
    #[default]
    NoneYet,
    /// Every failed file so far has this class.
    One(FailureClass),
    /// The failures don't share one plain reason.
    Mixed,
}

impl RunFailureClasses {
    /// Folds one backup event in: a new run starts over, a failed file adds
    /// its class. Only the class is kept (not the text), so a run with
    /// thousands of failures costs nothing.
    pub fn apply(&mut self, event: &BackupResult) {
        match event {
            BackupResult::ConfigLoaded { .. } => *self = Self::NoneYet,
            BackupResult::FileFailed { reason, .. } => {
                *self = match (*self, classify_failure(reason)) {
                    (_, None) | (Self::Mixed, _) => Self::Mixed,
                    (Self::NoneYet, Some(class)) => Self::One(class),
                    (Self::One(seen), Some(class)) if seen == class => Self::One(seen),
                    (Self::One(_), Some(_)) => Self::Mixed,
                };
            }
            _ => {}
        }
    }

    /// The plain sentence every failed file of the run shares, if any.
    pub fn shared(self) -> Option<&'static str> {
        match self {
            Self::One(class) => Some(plain_reason(class)),
            Self::NoneYet | Self::Mixed => None,
        }
    }
}

/// Phone-only context with [`RunFailureClasses`] of the current run, fed by
/// the app-wide `backup-progress` listener (it is registered once, in `App`).
#[derive(Clone, Copy)]
pub struct RunFailures(pub RwSignal<RunFailureClasses>);

impl RunFailures {
    /// Creates the context; called once by `App` in the phone build.
    pub fn provide() -> Self {
        let this = Self(RwSignal::new(RunFailureClasses::default()));
        provide_context(this);
        this
    }

    /// The context, if `App` provided it.
    pub fn from_context() -> Option<Self> {
        use_context::<Self>()
    }

    /// Folds one backup event in (see [`RunFailureClasses::apply`]).
    pub fn apply(&self, event: &BackupResult) {
        self.0.update(|classes| classes.apply(event));
    }

    /// The plain reason the run's failed files share (tracked).
    pub fn shared(&self) -> Option<&'static str> {
        self.0.with(|classes| classes.shared())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mobile::copy::NOTHING_SAVED_SEE_REPORT;

    /// The exact reason from the iOS walk (F-17): SFTP server down.
    const SFTP_REFUSED: &str =
        "Network error: SFTP server not reachable: Connection refused (os error 61)";

    /// Connection refused, not reachable, timeouts and DNS lookups all read as
    /// "couldn't reach your storage server". The strings are the ones core
    /// writes (sftp_storage_adaptor, reqwest/hyper transport errors).
    #[test]
    fn unreachable_reasons_read_as_server_not_reachable() {
        for raw in [
            SFTP_REFUSED,
            "Network error: SFTP connection timed out",
            "Network error: SFTP authentication timed out",
            "Network error: SFTP server not reachable: failed to lookup address information: nodename nor servname provided, or not known",
            "Network error: SFTP server not reachable: No route to host (os error 65)",
            "Network error: request timeout",
            "dns error: failed to lookup address information",
        ] {
            assert_eq!(
                classify_failure(raw),
                Some(FailureClass::Unreachable),
                "{raw}"
            );
        }
        assert_eq!(
            plain_reason(FailureClass::Unreachable),
            "CloudLess couldn't reach your storage server. Check that it is online and that this phone is connected."
        );
    }

    /// Core's "connection to the CloudLess server was interrupted" reason
    /// (a network failure that survived the API retries, e.g. the phone was
    /// locked) reads as an interrupted connection, even though its transport
    /// text says "timed out" or "connection refused", which alone would mean
    /// the storage server is unreachable.
    #[test]
    fn interrupted_api_connection_reads_as_interrupted() {
        let marker = api_types::backup::API_CONNECTION_INTERRUPTED_MESSAGE;
        for raw in [
            format!(
                "Network error: {marker}: error sending request for url (http://h:9099/api/backup_job/file/create): operation timed out"
            ),
            format!(
                "Network error: {marker}: error sending request: Connection refused (os error 61)"
            ),
            marker.to_uppercase(),
        ] {
            assert_eq!(
                classify_failure(&raw),
                Some(FailureClass::Interrupted),
                "{raw}"
            );
        }
        assert_eq!(
            plain_reason(FailureClass::Interrupted),
            "The connection was interrupted, for example because the phone was locked or went offline. Run the backup again to continue."
        );
    }

    /// A refused sign-in or folder permission on the storage side.
    #[test]
    fn refused_sign_in_reads_as_storage_refused() {
        for raw in [
            "Permission denied: SFTP authentication failed",
            "Permission denied: SFTP authentication failed: Wrong password",
            "Permission denied: Google Drive authentication failed (token expired or revoked)",
            "Permission denied: s3 rejected the access keys (InvalidAccessKeyId)",
            "Permission denied: upload chunk: Permission denied",
            "Auth token expired for storage 0190a5f1-0000-7000-8000-000000000000",
            "Internal error: 403 Forbidden",
        ] {
            assert_eq!(classify_failure(raw), Some(FailureClass::Refused), "{raw}");
        }
        assert_eq!(
            plain_reason(FailureClass::Refused),
            "The storage server refused the sign-in or the folder permissions."
        );
    }

    /// The phone failing to read its own file is not the storage's fault:
    /// a local OS permission error and an unreadable source folder stay raw.
    #[test]
    fn local_permission_errors_are_not_storage_refusals() {
        assert_eq!(
            classify_failure("Internal error: Permission denied (os error 13)"),
            None
        );
        assert_eq!(
            classify_failure(
                "Permission denied: Source folder can't be read: /var/mobile/Photos. Pick it again."
            ),
            None
        );
    }

    /// Disk or quota full, on any storage.
    #[test]
    fn full_storage_reads_as_storage_full() {
        for raw in [
            "Internal error: No space left on device (os error 28)",
            "Internal error: Google Drive upload failed: storageQuotaExceeded",
            "Network error: SFTP write failed: disk full",
            "Internal error: 507 Insufficient Storage",
        ] {
            assert_eq!(classify_failure(raw), Some(FailureClass::Full), "{raw}");
        }
        assert_eq!(plain_reason(FailureClass::Full), "Your storage is full.");
    }

    /// Anything else is left exactly as core wrote it (no plain sentence).
    #[test]
    fn other_reasons_have_no_class() {
        assert_eq!(
            classify_failure("Internal error: unexpected s3 error"),
            None
        );
        assert_eq!(classify_failure("File changed while it was read"), None);
        assert_eq!(classify_failure(""), None);
    }

    /// One sentence stands for the run only when every file shares a class.
    #[test]
    fn shared_reason_needs_one_class_for_every_file() {
        assert_eq!(
            shared_reason([
                SFTP_REFUSED,
                SFTP_REFUSED,
                "Network error: SFTP connection timed out"
            ]),
            Some(FAILURE_UNREACHABLE_PLAIN),
            "different texts of the same class still share the sentence"
        );
        assert_eq!(
            shared_reason([
                SFTP_REFUSED,
                "Internal error: No space left on device (os error 28)"
            ]),
            None,
            "two classes: no single reason"
        );
        assert_eq!(
            shared_reason([SFTP_REFUSED, "Internal error: unexpected s3 error"]),
            None,
            "one unclassified reason: no single reason"
        );
        assert_eq!(shared_reason(std::iter::empty::<&str>()), None);
    }

    /// Four files with the same reason become one group of four; a different
    /// reason starts its own group, in first-seen order.
    #[test]
    fn identical_reasons_are_grouped_in_first_seen_order() {
        let groups = group_failures([
            ("a.jpg", SFTP_REFUSED),
            ("b.jpg", SFTP_REFUSED),
            ("c.txt", "Internal error: unexpected s3 error"),
            ("d.jpg", SFTP_REFUSED),
            ("e.jpg", SFTP_REFUSED),
        ]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].raw, SFTP_REFUSED);
        assert_eq!(groups[0].plain, Some(FAILURE_UNREACHABLE_PLAIN));
        assert_eq!(groups[0].names, ["a.jpg", "b.jpg", "d.jpg", "e.jpg"]);
        assert_eq!(groups[1].plain, None, "unclassified keeps no plain line");
        assert_eq!(groups[1].names, ["c.txt"]);
    }

    /// The count line lists the first names and how many more there are.
    #[test]
    fn group_files_text_lists_the_first_names() {
        let names = |n: usize| (1..=n).map(|i| format!("f{i}.jpg")).collect::<Vec<_>>();
        assert_eq!(group_files_text(&names(1)), "1 file: f1.jpg");
        assert_eq!(
            group_files_text(&names(3)),
            "3 files: f1.jpg, f2.jpg, f3.jpg"
        );
        assert_eq!(
            group_files_text(&names(4)),
            "4 files: f1.jpg, f2.jpg, f3.jpg and 1 more"
        );
        assert_eq!(group_files_text(&[]), "0 files");
    }

    /// F-16, the iOS walk: SFTP down, all 4 files failed. The run is a
    /// failure in plain words, with the shared reason.
    #[test]
    fn nothing_saved_when_every_file_failed() {
        let copy = nothing_saved(
            0,
            4,
            false,
            Some(FAILURE_UNREACHABLE_PLAIN),
            NOTHING_SAVED_SEE_REPORT,
        )
        .expect("all failed is a failure");
        assert_eq!(copy.headline, "Backup failed");
        assert_eq!(
            copy.text,
            "Nothing was backed up. CloudLess couldn't reach your storage server. Check that it is online and that this phone is connected. Your files are unchanged."
        );
        // Without a shared reason the text sends the user to the report.
        let copy = nothing_saved(0, 4, false, None, NOTHING_SAVED_SEE_REPORT).expect("failure");
        assert_eq!(
            copy.text,
            "Nothing was backed up. Open the report to see why. Your files are unchanged."
        );
    }

    /// Some files saved: the existing "Completed with errors" stays.
    #[test]
    fn some_failed_keeps_completed_with_errors() {
        assert_eq!(
            nothing_saved(3, 1, false, None, NOTHING_SAVED_SEE_REPORT),
            None
        );
    }

    /// No failure at all: nothing to say here.
    #[test]
    fn none_failed_is_not_a_failure() {
        assert_eq!(
            nothing_saved(4, 0, false, None, NOTHING_SAVED_SEE_REPORT),
            None
        );
    }

    /// A cancel is the user's choice, even when no file was saved yet.
    #[test]
    fn cancelled_is_never_nothing_saved() {
        assert_eq!(
            nothing_saved(0, 2, true, None, NOTHING_SAVED_SEE_REPORT),
            None
        );
    }

    /// A run with no files (everything up to date) is not a failure.
    #[test]
    fn zero_files_is_not_a_failure() {
        assert_eq!(
            nothing_saved(0, 0, false, None, NOTHING_SAVED_SEE_REPORT),
            None
        );
    }

    /// The run tracker keeps only the shared class: one class stays shared,
    /// a second class or an unknown reason makes it mixed, and a new run
    /// (ConfigLoaded) starts over.
    #[test]
    fn run_failure_classes_follow_the_events() {
        let failed = |reason: &str| BackupResult::FileFailed {
            file_path: "/a.jpg".into(),
            reason: reason.into(),
        };
        let mut classes = RunFailureClasses::default();
        assert_eq!(classes.shared(), None);
        classes.apply(&failed(SFTP_REFUSED));
        classes.apply(&failed("Network error: SFTP connection timed out"));
        assert_eq!(classes.shared(), Some(FAILURE_UNREACHABLE_PLAIN));
        classes.apply(&failed(
            "Internal error: No space left on device (os error 28)",
        ));
        assert_eq!(classes, RunFailureClasses::Mixed);
        assert_eq!(classes.shared(), None);
        classes.apply(&failed(SFTP_REFUSED));
        assert_eq!(classes, RunFailureClasses::Mixed, "mixed stays mixed");
        classes.apply(&BackupResult::ConfigLoaded {
            config_id: uuid::Uuid::now_v7(),
            storage_id: uuid::Uuid::now_v7(),
        });
        assert_eq!(classes, RunFailureClasses::NoneYet, "a new run starts over");
        classes.apply(&failed("Internal error: unexpected s3 error"));
        assert_eq!(
            classes,
            RunFailureClasses::Mixed,
            "no words for it: no shared reason"
        );
    }
}
