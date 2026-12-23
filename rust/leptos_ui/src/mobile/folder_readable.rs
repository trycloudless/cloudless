//! Can the phone read a saved folder right now? (walkfix 3, fix H)
//!
//! The backup scan treats a source folder it can't read as "nothing to back
//! up": a missing folder only adds a scan error, and with Android "All files
//! access" off the folder lists as empty (scoped storage hides other apps'
//! files without an error). The run then reports "All files are up to date"
//! and Home says the phone is protected while nothing was backed up.
//!
//! So before a phone backup starts, and when a run ends with nothing to back
//! up, the phone checks the folder itself: the permission (the folder-picker
//! plugin's status, as the folder step uses) and the folder (it exists and
//! can be listed, the `check_folder_readable` command). A folder that can't
//! be read never starts, and shows [`FOLDER_CANT_READ`] with Open settings.
//!
//! A check that itself fails answers [`FolderReadable::Unknown`], which does
//! not block: a broken check must not stop backups that would work.

use api_types::folder_access::{
    CheckFolderReadableRequest, CheckFolderReadableResponse, FolderAccessStatusResponse,
};
use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::copy::{FOLDER_ACCESS_OPEN, FOLDER_CANT_READ};
use super::folder_access::{open_folder_access_settings, should_recheck_access};
use crate::components::common::{TauriClientError, tauri_invoke, tauri_invoke_no_args};
use crate::components::main_layout::backup_outcome_panel::start_backup;
use crate::state::BackupProgress;

/// Whether the phone can read a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderReadable {
    /// Access is granted and the folder can be listed.
    Readable,
    /// Access is off, or the folder is missing or can't be listed.
    Unreadable,
    /// A check failed; nothing is known, so nothing is blocked.
    Unknown,
}

/// Combines the two checks. `access`: the permission answer (`None` when the
/// check failed). `listable`: the folder answer (`None` when it failed).
/// Either one saying no is enough to call the folder unreadable.
pub fn folder_readability(access: Option<bool>, listable: Option<bool>) -> FolderReadable {
    match (access, listable) {
        (Some(false), _) | (_, Some(false)) => FolderReadable::Unreadable,
        (Some(true), Some(true)) => FolderReadable::Readable,
        _ => FolderReadable::Unknown,
    }
}

/// Asks the native side whether the folder at `path` can be read now.
pub async fn check_folder_readable(path: &str) -> FolderReadable {
    let access = tauri_invoke_no_args::<FolderAccessStatusResponse>("folder_access_status")
        .await
        .map(|r| r.granted)
        .map_err(|e| leptos::logging::warn!("folder_access_status failed: {}", e.user_message()))
        .ok();
    let listable = tauri_invoke::<_, CheckFolderReadableResponse>(
        "check_folder_readable",
        "request",
        CheckFolderReadableRequest {
            path: path.to_string(),
        },
    )
    .await
    .map(|r| r.readable)
    .map_err(|e| leptos::logging::warn!("check_folder_readable failed: {}", e.user_message()))
    .ok();
    folder_readability(access, listable)
}

/// Why a phone backup did not start.
#[derive(Debug, Clone)]
pub enum StartRefused {
    /// The folder can't be read: show [`FolderUnreadableNote`].
    Unreadable,
    /// The start request failed.
    Failed(TauriClientError),
}

/// Whether a start may go ahead after the check: only an unreadable folder
/// is refused (an unknown answer is not, see the module note).
pub fn start_allowed(readable: FolderReadable) -> bool {
    readable != FolderReadable::Unreadable
}

/// Every phone start goes through here: check the folder at `source_dir`,
/// then start the backup of `config_id` as the desktop does.
pub async fn start_phone_backup(
    config_id: Uuid,
    source_dir: &str,
    set_bp: WriteSignal<BackupProgress>,
) -> Result<(), StartRefused> {
    if !start_allowed(check_folder_readable(source_dir).await) {
        leptos::logging::warn!("Backup of {config_id} not started: its folder can't be read");
        return Err(StartRefused::Unreadable);
    }
    start_backup(config_id, set_bp)
        .await
        .map_err(StartRefused::Failed)
}

/// After a run started on the phone ends, what its outcome card shows.
/// `up_to_date`: the run found nothing to back up. `check`: the folder check
/// made after it, once it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterRun {
    /// The run's own outcome card.
    Outcome,
    /// Nothing yet: the check runs (never "up to date" before it is known).
    Checking,
    /// The folder can't be read: [`FolderUnreadableNote`], not "up to date".
    Unreadable,
}

/// Picks [`AfterRun`]. Only "nothing to back up" is checked: a run that
/// uploaded files read the folder.
pub fn after_run(up_to_date: bool, check: Option<FolderReadable>) -> AfterRun {
    match (up_to_date, check) {
        (false, _) => AfterRun::Outcome,
        (true, None) => AfterRun::Checking,
        (true, Some(FolderReadable::Unreadable)) => AfterRun::Unreadable,
        (true, Some(_)) => AfterRun::Outcome,
    }
}

/// Whether the ended run in `bp` found nothing to back up.
pub fn ended_up_to_date(bp: &BackupProgress) -> bool {
    use crate::components::main_layout::backup_outcome_panel::{PanelState, panel_state};
    !bp.is_running && matches!(panel_state(bp), PanelState::UpToDate)
}

/// "CloudLess can't read this folder..." with Open settings (the "All files
/// access" page). Shown before a start is refused, after a run that could
/// not read its folder, and on Home.
#[component]
pub fn FolderUnreadableNote(
    /// `data-testid` of the note.
    #[prop(into)]
    testid: String,
    /// Optional title above the sentence (Home names the folder).
    #[prop(optional, into)]
    title: Option<String>,
    /// Run when the app is visible again after Open settings, so the screen
    /// checks the folder again instead of keeping a stale note.
    #[prop(optional)]
    on_recheck: Option<Callback<()>>,
) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let awaiting_settings = RwSignal::new(false);
    let open = move |_| {
        error.set(None);
        awaiting_settings.set(true);
        spawn_local(async move {
            if let Err(message) = open_folder_access_settings().await {
                let _ = awaiting_settings.try_set(false);
                let _ = error.try_set(Some(message));
            }
        });
    };
    let visibility = window_event_listener(leptos::ev::visibilitychange, move |_| {
        let state = if document().hidden() {
            "hidden"
        } else {
            "visible"
        };
        if should_recheck_access(awaiting_settings.get_untracked(), state) {
            awaiting_settings.set(false);
            if let Some(recheck) = on_recheck {
                recheck.run(());
            }
        }
    });
    on_cleanup(move || visibility.remove());
    view! {
        <div class="mob-card mob-home-warning" role="alert" data-testid=testid>
            {title.map(|t| view! { <h2 class="mob-card-title">{t}</h2> })}
            <p>{FOLDER_CANT_READ}</p>
            <div class="mob-card-actions">
                <button
                    type="button"
                    class="mob-btn mob-btn-secondary"
                    data-testid="mobile-folder-unreadable-open"
                    on:click=open
                >
                    {FOLDER_ACCESS_OPEN}
                </button>
            </div>
            {move || error.get().map(|m| view! { <p class="mob-hint" role="status">{m}</p> })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::backup::BackupResult;

    /// The repro: "All files access" off, the folder lists (empty). Access
    /// off is enough to call it unreadable, whatever the listing says.
    #[test]
    fn access_off_is_unreadable() {
        assert_eq!(
            folder_readability(Some(false), Some(true)),
            FolderReadable::Unreadable
        );
        assert_eq!(
            folder_readability(Some(false), None),
            FolderReadable::Unreadable
        );
    }

    /// A missing or unlistable folder is unreadable even with access on.
    #[test]
    fn missing_folder_is_unreadable() {
        assert_eq!(
            folder_readability(Some(true), Some(false)),
            FolderReadable::Unreadable
        );
        assert_eq!(
            folder_readability(None, Some(false)),
            FolderReadable::Unreadable
        );
    }

    /// Both checks say yes: readable. A failed check with no "no" is unknown,
    /// and unknown does not block a start; only unreadable does.
    #[test]
    fn unknown_never_blocks() {
        assert_eq!(
            folder_readability(Some(true), Some(true)),
            FolderReadable::Readable
        );
        assert_eq!(
            folder_readability(None, Some(true)),
            FolderReadable::Unknown
        );
        assert_eq!(
            folder_readability(Some(true), None),
            FolderReadable::Unknown
        );
        assert_eq!(folder_readability(None, None), FolderReadable::Unknown);
        assert!(start_allowed(FolderReadable::Readable));
        assert!(start_allowed(FolderReadable::Unknown));
        assert!(!start_allowed(FolderReadable::Unreadable));
    }

    /// A run that found nothing waits for the folder check, and an
    /// unreadable folder replaces "All files are up to date"; a readable (or
    /// unknown) one keeps it. A run that backed files up is never checked.
    #[test]
    fn up_to_date_result_is_checked_first() {
        assert_eq!(after_run(true, None), AfterRun::Checking);
        assert_eq!(
            after_run(true, Some(FolderReadable::Unreadable)),
            AfterRun::Unreadable
        );
        assert_eq!(
            after_run(true, Some(FolderReadable::Readable)),
            AfterRun::Outcome
        );
        assert_eq!(
            after_run(true, Some(FolderReadable::Unknown)),
            AfterRun::Outcome
        );
        assert_eq!(after_run(false, None), AfterRun::Outcome);
        assert_eq!(
            after_run(false, Some(FolderReadable::Unreadable)),
            AfterRun::Outcome
        );
    }

    /// "Nothing to back up" is a completed run with no candidates; a run
    /// with files, a running one and a cancel are not.
    #[test]
    fn ended_up_to_date_is_the_empty_completed_run() {
        let mut bp = BackupProgress {
            is_running: true,
            ..BackupProgress::default()
        };
        crate::state::apply_backup_event(
            &mut bp,
            BackupResult::CandidatesFound {
                total_files: 0,
                total_bytes: 0,
            },
        );
        assert!(!ended_up_to_date(&bp));
        crate::state::apply_backup_event(
            &mut bp,
            BackupResult::Completed {
                total_files: 0,
                total_bytes: 0,
                uploaded_bytes: 0,
                deduplicated_bytes: 0,
            },
        );
        assert!(ended_up_to_date(&bp));

        let mut with_files = BackupProgress {
            is_running: true,
            ..BackupProgress::default()
        };
        crate::state::apply_backup_event(
            &mut with_files,
            BackupResult::CandidatesFound {
                total_files: 6,
                total_bytes: 60,
            },
        );
        crate::state::apply_backup_event(
            &mut with_files,
            BackupResult::Completed {
                total_files: 6,
                total_bytes: 60,
                uploaded_bytes: 60,
                deduplicated_bytes: 0,
            },
        );
        assert!(!ended_up_to_date(&with_files));
    }

    /// The sentence the walkthrough asked for, word for word.
    #[test]
    fn unreadable_message_wording() {
        assert_eq!(
            FOLDER_CANT_READ,
            "CloudLess can\u{2019}t read this folder. Allow All files access, or choose the folder again."
        );
    }
}
