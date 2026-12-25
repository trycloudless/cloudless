//! Backups tab root (wireframe 22): this phone's backup folders with Run Now
//! and Add folder, the unreadable folders banner, and the segments that
//! switch to the backup and restore reports (wireframe 26).
//!
//! Only this phone's folders are listed: other devices' folders are shown
//! read-only in Files. Phones never get scheduling UI (decision 17), and a
//! replaced (restore-only) phone keeps its list but loses Run Now and Add
//! folder, with the reason in phone wording (decision 9).

use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use leptos::prelude::*;
use shared_ui::display::EmptyState;
use shared_ui::mobile::SegmentedControl;
use uuid::Uuid;

use super::ScreenHeader;
use super::photos_card::PhotosEntryPoint;
use super::reports::ReportsList;
use crate::components::main_layout::backup_folder_model::{
    BackupCardAction, backup_card_action, run_now_blocked_reason,
};
use crate::components::main_layout::report_history::protected_files_label;
use crate::mobile::backups_store::BackupsStore;
use crate::mobile::copy::LeafMode;
use crate::mobile::copy::{
    BACKUPS_ADD_FIRST, BACKUPS_ADD_FOLDER, BACKUPS_CONFIG_DISABLED, BACKUPS_EMPTY,
    BACKUPS_OTHER_DEVICES_NOTE, BACKUPS_RUN_NOW, BACKUPS_RUNNING, BACKUPS_SEGMENTS,
    BACKUPS_SEGMENTS_LABEL, BACKUPS_THIS_PHONE, BACKUPS_UNREADABLE_REVIEW, OFFLINE_NOTICE,
    PHONE_REPLACED_FOLDERS_NOTE, PHONE_REPLACED_REASON, TAB_LABELS, folder_row_status,
    unreadable_banner_text,
};
use crate::mobile::files_store::FilesStore;
use crate::mobile::flow::{FlowError, online_signal};
use crate::mobile::media_location::has_photo_folders;
use crate::mobile::media_location_watch::{MediaLocationNotice, MediaLocationWatch};
use crate::mobile::nav::Route;
use crate::mobile::path_label::PathLabel;
use crate::mobile::shell::MobileNav;
use crate::state::{BackupProgress, BackupProgressSignal, LoadState, SessionSignal};

/// What the trailing end of a folder row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FolderRowAction {
    /// "Run Now": opens Back up now (25) for this folder.
    RunNow,
    /// This folder's backup is running: "Running" opens the job (14).
    Running,
    /// Run Now greyed out, with the desktop reason ("Another backup is running").
    Blocked(&'static str),
    /// No button, only the reason ("Config disabled", "Phone replaced …").
    Reason(&'static str),
}

/// Picks a phone folder row's action from the shared desktop rule
/// ([`backup_card_action`]) and the running backup.
pub(crate) fn folder_row_action(
    is_active: bool,
    restore_only: bool,
    bp: &BackupProgress,
    config_id: Uuid,
) -> FolderRowAction {
    // Every row here is this phone's, so `is_current_device` is true and the
    // phone itself being replaced is the restore-only flag.
    match backup_card_action(true, is_active, restore_only, false) {
        BackupCardAction::Replaced => FolderRowAction::Reason(PHONE_REPLACED_REASON),
        BackupCardAction::Disabled => FolderRowAction::Reason(BACKUPS_CONFIG_DISABLED),
        // Not reachable for this phone's folders; no button is the safe answer.
        BackupCardAction::NotThisDevice => FolderRowAction::Reason(BACKUPS_CONFIG_DISABLED),
        BackupCardAction::RunNow => {
            if bp.is_running && bp.active_config_id == Some(config_id) {
                FolderRowAction::Running
            } else {
                match run_now_blocked_reason(bp, config_id) {
                    Some(reason) => FolderRowAction::Blocked(reason),
                    None => FolderRowAction::RunNow,
                }
            }
        }
    }
}

/// This phone's folders, in the order the server lists them.
pub(crate) fn this_phone_folders(
    configs: &[DecryptedBackupConfigWithRemoteStorage],
    physical_device_id: &str,
) -> Vec<DecryptedBackupConfigWithRemoteStorage> {
    configs
        .iter()
        .filter(|c| c.physical_device_id.as_deref() == Some(physical_device_id))
        .cloned()
        .collect()
}

/// The Backups tab root.
#[component]
pub fn BackupsScreen() -> impl IntoView {
    let segment = RwSignal::new(0_usize);
    view! {
        <section class="mob-screen" data-testid="mobile-backups">
            <ScreenHeader title=TAB_LABELS[2] />
            <div class="mob-content">
                <SegmentedControl
                    label=BACKUPS_SEGMENTS_LABEL
                    options=BACKUPS_SEGMENTS.to_vec()
                    selected=segment
                    on_select=Callback::new(move |i: usize| segment.set(i))
                />
                {move || match segment.get() {
                    0 => view! { <FolderList /> }.into_any(),
                    1 => view! { <ReportsList restore=false /> }.into_any(),
                    _ => view! { <ReportsList restore=true /> }.into_any(),
                }}
            </div>
        </section>
    }
}

/// The Folders segment.
#[component]
fn FolderList() -> impl IntoView {
    let (Some(store), Some(backups), Some(nav), Some((session, _)), Some((progress, _))) = (
        FilesStore::from_context(),
        BackupsStore::from_context(),
        use_context::<MobileNav>(),
        use_context::<SessionSignal>(),
        use_context::<BackupProgressSignal>(),
    ) else {
        leptos::logging::error!("Backups: context missing");
        return ().into_any();
    };
    store.ensure_configs();
    backups.ensure_unreadable();
    // The photo location permission, read once for the Photos & videos
    // sheet and the notice above the folders (Android).
    let _ = MediaLocationWatch::provide();
    let online = online_signal();
    let restore_only = Memo::new(move |_| session.with(|s| s.restore_only));

    // Derived, not memoised: the folder type has no `PartialEq`.
    let folders = Signal::derive(move || {
        let me = session.with(|s| s.physical_device_id.clone());
        store.configs.with(|state| match state {
            LoadState::Loading => LoadState::Loading,
            LoadState::Failed(e) => LoadState::Failed(e.clone()),
            LoadState::Ready(configs) => LoadState::Ready(this_phone_folders(configs, &me)),
        })
    });

    // Protected counts: when the list loads and again when a backup stops.
    let was_running = StoredValue::new(None::<bool>);
    Effect::new(move || {
        let running = progress.with(|p| p.is_running);
        let ids = folders.with(|f| {
            f.ready()
                .map(|list| list.iter().map(|c| c.config_id).collect::<Vec<_>>())
        });
        let previous = was_running.get_value();
        was_running.set_value(Some(running));
        let just_stopped = previous == Some(true) && !running;
        if let Some(ids) = ids
            && (previous.is_none() || just_stopped || !running)
        {
            backups.refresh_protected(ids);
        }
    });

    // Whether this phone backs up a preset photo folder, however it was
    // added: the photo location notice is about those.
    let has_preset_folders = Signal::derive(move || {
        folders.with(|f| {
            f.ready().is_some_and(|list| {
                has_photo_folders(list.iter().map(|c| c.source_directory.as_str()))
            })
        })
    });

    let unreadable_banner = move || {
        let count = backups
            .unreadable
            .with(|u| u.ready().map(Vec::len))
            .unwrap_or(0);
        (count > 0).then(|| {
            view! {
                <button
                    type="button"
                    class="mob-card mob-banner"
                    data-testid="mobile-unreadable-banner"
                    on:click=move |_| nav.push(Route::UnreadableFolders)
                >
                    <span class="mob-card-title">{unreadable_banner_text(count)}</span>
                    <span class="mob-banner-action">{BACKUPS_UNREADABLE_REVIEW}</span>
                </button>
            }
        })
    };

    let add_button = move |label: &'static str| {
        (!restore_only.get()).then(|| {
            view! {
                <button
                    type="button"
                    class="mob-btn mob-btn-secondary"
                    data-testid="mobile-add-folder"
                    on:click=move |_| nav.push(Route::AddFolder)
                >
                    {label}
                </button>
            }
        })
    };

    // The Photos & videos card (Android) or the iOS sentence, right above
    // Add folder; not offered on a replaced phone, like Add folder.
    let photos_entry = move || (!restore_only.get()).then(|| view! { <PhotosEntryPoint /> });

    let list = move || match folders.get() {
        LoadState::Loading => view! {
            <div class="mob-skeleton-card" aria-busy="true" data-testid="mobile-backups-loading">
                <span class="mob-skeleton-line"></span>
                <span class="mob-skeleton-line mob-skeleton-short"></span>
            </div>
        }
        .into_any(),
        LoadState::Failed(message) => view! {
            <FlowError message=message on_retry=Callback::new(move |()| store.load_configs()) />
        }
        .into_any(),
        LoadState::Ready(list) if list.is_empty() => view! {
            <EmptyState message=BACKUPS_EMPTY />
            {photos_entry}
            {add_button(BACKUPS_ADD_FIRST)}
        }
        .into_any(),
        LoadState::Ready(list) => view! {
            // One photo location notice above all folders, never per row.
            <MediaLocationNotice has_preset_folders=has_preset_folders />
            <p class="mob-list-head">{BACKUPS_THIS_PHONE}</p>
            <div class="mob-list" data-testid="mobile-backup-folders">
                {list
                    .into_iter()
                    .map(|cfg| view! { <FolderRow config=cfg nav=nav restore_only=restore_only /> })
                    .collect_view()}
            </div>
            {photos_entry}
            {add_button(BACKUPS_ADD_FOLDER)}
        }
        .into_any(),
    };

    view! {
        {move || (!online.get()).then(|| view! {
            <p class="mob-offline" role="status" data-testid="mobile-offline">{OFFLINE_NOTICE}</p>
        })}
        {move || restore_only.get().then(|| view! {
            <p class="mob-status mob-status-warning" role="status" data-testid="mobile-backups-restore-only">
                {PHONE_REPLACED_FOLDERS_NOTE}
            </p>
        })}
        {unreadable_banner}
        {list}
        <p class="mob-footnote">{BACKUPS_OTHER_DEVICES_NOTE}</p>
    }
    .into_any()
}

/// One folder row: tapping the text opens its settings (24); the trailing
/// button is Run Now (25), Running (14), or the reason there is none.
#[component]
fn FolderRow(
    config: DecryptedBackupConfigWithRemoteStorage,
    nav: MobileNav,
    restore_only: Memo<bool>,
) -> impl IntoView {
    let Some((progress, _)) = use_context::<BackupProgressSignal>() else {
        return ().into_any();
    };
    let Some(backups) = BackupsStore::from_context() else {
        return ().into_any();
    };
    let id = config.config_id;
    let is_active = config.is_active;
    let status = move || {
        let count = backups.protected.with(|m| m.get(&id).copied());
        folder_row_status(is_active, protected_files_label(count).as_deref())
    };
    let action = Memo::new(move |_| {
        progress.with(|bp| folder_row_action(is_active, restore_only.get(), bp, id))
    });

    view! {
        <div class="mob-row mob-row-tall" data-testid="mobile-backup-folder-row">
            // The name opens settings; the path under it opens the full
            // path (Fix Q), so the two are sibling buttons.
            <div class="mob-row-stack">
                <button
                    type="button"
                    class="mob-row-main"
                    on:click=move |_| nav.push(Route::FolderSettings(id))
                >
                    <span class="mob-row-text">
                        <span class="mob-row-label mob-truncate">{config.display_name.clone()}</span>
                        <span class="mob-row-detail">{status}</span>
                    </span>
                </button>
                <PathLabel path=config.source_directory.clone() name=config.display_name.clone() leaf=LeafMode::Omit />
            </div>
            {move || match action.get() {
                FolderRowAction::RunNow => view! {
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-run-now"
                        on:click=move |_| nav.push(Route::BackUpNow(Some(id)))
                    >
                        {BACKUPS_RUN_NOW}
                    </button>
                }
                .into_any(),
                FolderRowAction::Running => view! {
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-running"
                        on:click=move |_| nav.push(Route::ActiveJob)
                    >
                        {BACKUPS_RUNNING}
                    </button>
                }
                .into_any(),
                FolderRowAction::Blocked(reason) => view! {
                    <span class="mob-row-trailing">
                        <button type="button" class="mob-btn mob-btn-secondary" disabled=true>
                            {BACKUPS_RUN_NOW}
                        </button>
                        <span class="mob-row-detail">{reason}</span>
                    </span>
                }
                .into_any(),
                FolderRowAction::Reason(reason) => view! {
                    <span class="mob-row-detail mob-row-reason">{reason}</span>
                }
                .into_any(),
            }}
        </div>
    }
    .into_any()
}

/// A folder of `device` with the fields the Backups screens read, for the
/// unit tests of this tab's screens.
#[cfg(test)]
pub(crate) fn test_folder(device: &str, active: bool) -> DecryptedBackupConfigWithRemoteStorage {
    use api_types::backup_config::CleanupType;
    use api_types::common::{Base64EncryptedData, EncryptionAlgorithm};
    use api_types::remote_storage::RemoteStorageType;
    DecryptedBackupConfigWithRemoteStorage {
        storage_id: Uuid::now_v7(),
        source_directory: "/storage/emulated/0/Documents".into(),
        config_id: Uuid::now_v7(),
        display_name: "Documents".into(),
        storage_type: RemoteStorageType::Aws,
        config: Base64EncryptedData {
            algorithm: EncryptionAlgorithm::Aes256Gcm,
            nonce: String::new(),
            ciphertext: String::new(),
        },
        local_device_id: None,
        physical_device_id: Some(device.into()),
        is_active: active,
        cleanup_type: CleanupType::NoCleanup,
        exclusion_config: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run Now (and Running) is a direct child of the folder row: the row
    /// CSS keeps it from shrinking or wrapping, so a long folder name is
    /// cut with an ellipsis while the button keeps its 44 px height and its
    /// place at the row's end.
    #[test]
    fn run_now_keeps_its_size_beside_long_names() {
        let css = include_str!("../../../input-mobile.css");
        let rule = css
            .split(".mob-row > .mob-btn {")
            .nth(1)
            .and_then(|r| r.split('}').next())
            .expect("a rule for buttons in a row");
        assert!(rule.contains("flex: none;") && rule.contains("white-space: nowrap;"));
        let btn = css
            .split("\n.mob-btn {")
            .nth(1)
            .and_then(|r| r.split('}').next());
        assert!(
            btn.is_some_and(|b| b.contains("min-height: var(--mob-touch);")),
            "44 px"
        );
        let src = include_str!("backups.rs");
        assert!(
            src.contains(r#"class="mob-row-label mob-truncate""#),
            "names are cut"
        );
    }

    /// A folder of `device` (shared fixture).
    fn folder(device: &str, active: bool) -> DecryptedBackupConfigWithRemoteStorage {
        test_folder(device, active)
    }

    /// Only this phone's folders are listed; other devices' folders stay in
    /// Files (they back up only from their own device).
    #[test]
    fn lists_only_this_phones_folders() {
        let mine = folder("phone", true);
        let other = folder("laptop", true);
        let list = this_phone_folders(&[other, mine.clone()], "phone");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].config_id, mine.config_id);
    }

    /// Fix R hides External folder only from new storage choices: a folder
    /// already saved on that storage type is still listed on Backups and
    /// keeps today's label.
    #[test]
    fn a_folder_on_external_folder_storage_is_still_listed() {
        use api_types::remote_storage::RemoteStorageType;
        let mut on_external = folder("phone", true);
        on_external.storage_type = RemoteStorageType::LocalFilesystem;
        let list = this_phone_folders(&[on_external.clone()], "phone");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].config_id, on_external.config_id);
        assert_eq!(list[0].storage_type.to_string(), "Local Filesystem");
    }

    /// An idle, active folder offers Run Now.
    #[test]
    fn idle_active_folder_offers_run_now() {
        let id = Uuid::now_v7();
        let bp = BackupProgress::default();
        assert_eq!(
            folder_row_action(true, false, &bp, id),
            FolderRowAction::RunNow
        );
    }

    /// While this folder backs up, the row says Running (opens the job);
    /// while another one does, Run Now is greyed out with the desktop reason.
    #[test]
    fn running_backup_changes_the_row() {
        let id = Uuid::now_v7();
        let bp = BackupProgress {
            is_running: true,
            active_config_id: Some(id),
            ..BackupProgress::default()
        };
        assert_eq!(
            folder_row_action(true, false, &bp, id),
            FolderRowAction::Running
        );
        assert_eq!(
            folder_row_action(true, false, &bp, Uuid::now_v7()),
            FolderRowAction::Blocked("Another backup is running")
        );
    }

    /// A paused folder says "Config disabled"; a replaced phone never offers
    /// Run Now and says so in phone wording, even for an active folder.
    #[test]
    fn disabled_and_replaced_rows_have_no_run_now() {
        let id = Uuid::now_v7();
        let bp = BackupProgress::default();
        assert_eq!(
            folder_row_action(false, false, &bp, id),
            FolderRowAction::Reason(BACKUPS_CONFIG_DISABLED)
        );
        assert_eq!(
            folder_row_action(true, true, &bp, id),
            FolderRowAction::Reason(PHONE_REPLACED_REASON)
        );
        assert!(!PHONE_REPLACED_REASON.to_lowercase().contains("computer"));
    }
}
