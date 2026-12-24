//! Settings › Storage (wireframe 30).
//!
//! The account's storage, listed as the phone's setup step lists it
//! ([`phone_storage_row`], [`listed_storages`]): Google Drive, OneDrive and
//! Dropbox connected on the desktop are "Managed on desktop"; one whose
//! sign-in expired is shown disabled with "Reconnect this storage in the
//! desktop app" (a phone never starts a new browser sign-in); External Folder
//! is not listed. An S3 storage can get new access keys here
//! (`reconnect_s3_storage`, through the shared [`S3ReconnectForm`]).
//!
//! New S3 or SFTP storage is added with the setup step's forms. Here the new
//! storage is only saved, not made "this setup's storage": Add folder reads
//! that from the session, and a Settings visit must not change it.

use api_types::remote_storage::{
    ListRemoteStoragesResponse, RemoteStorageSummary, RemoteStorageType,
};
use leptos::prelude::*;
use shared_ui::display::ToastTone;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::tauri_invoke_no_args;
use crate::components::storage::s3_reconnect_form::S3ReconnectForm;
use crate::components::storage::sftp_storage_form::SftpStorageForm;
use crate::mobile::copy::*;
use crate::mobile::flow::FlowError;
use crate::mobile::screens::setup::storage::{
    PhoneStorageRow, S3_FORM_ID, S3Form, listed_storages, phone_storage_row,
};
use crate::state::{LoadState, show_toast};

/// What a storage row offers on the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StorageRowState {
    /// Works; nothing to do. `managed_on_desktop` adds the desktop note.
    Usable { managed_on_desktop: bool },
    /// An S3 storage: new access keys can be entered here. `expired` when
    /// the current keys stopped working.
    S3Keys { expired: bool },
    /// The sign-in expired and only the desktop app can renew it.
    ReconnectOnDesktop,
}

/// How `storage` is shown in Settings, or `None` when the phone doesn't list
/// it. Builds on the setup step's [`phone_storage_row`]; the only change is
/// that S3 keys can be replaced on the phone (no browser sign-in needed).
pub(crate) fn storage_row_state(storage: &RemoteStorageSummary) -> Option<StorageRowState> {
    let row = phone_storage_row(storage)?;
    if matches!(storage.storage_type, RemoteStorageType::Aws) {
        return Some(StorageRowState::S3Keys {
            expired: row == PhoneStorageRow::ReconnectOnDesktop,
        });
    }
    Some(match row {
        PhoneStorageRow::Usable { managed_on_desktop } => {
            StorageRowState::Usable { managed_on_desktop }
        }
        PhoneStorageRow::ReconnectOnDesktop => StorageRowState::ReconnectOnDesktop,
    })
}

/// Which new-storage form is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Adding {
    None,
    S3,
    Sftp,
}

/// Loads the storage the phone lists (`list_remote_storages`).
async fn load_storages() -> Result<Vec<RemoteStorageSummary>, String> {
    tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages")
        .await
        .map(|resp| listed_storages(resp.list))
        .map_err(|e| e.ui_message(SETTINGS_STORAGE_LOAD_FAILED))
}

/// Settings › Storage screen body.
#[component]
pub(super) fn StorageSettings() -> impl IntoView {
    let state = RwSignal::new(LoadState::<Vec<RemoteStorageSummary>>::Loading);
    let adding = RwSignal::new(Adding::None);

    let load = move || {
        state.set(LoadState::Loading);
        spawn_local(async move {
            let _ = state.try_set(LoadState::from_result(load_storages().await));
        });
    };
    load();
    let reload = Callback::new(move |()| load());

    // A new storage was saved: close the form, say so and show it in the list.
    let saved = Callback::new(move |()| {
        adding.set(Adding::None);
        show_toast(ToastTone::Success, SETTINGS_STORAGE_ADDED);
        load();
    });

    let list_view = move || match state.get() {
        LoadState::Loading => view! {
            <p class="mob-status" role="status">{STORAGE_LOADING}</p>
        }
        .into_any(),
        LoadState::Failed(message) => {
            view! { <FlowError message=message on_retry=reload /> }.into_any()
        }
        LoadState::Ready(list) if list.is_empty() => {
            view! { <p class="mob-hint">{SETTINGS_STORAGE_EMPTY}</p> }.into_any()
        }
        LoadState::Ready(list) => list
            .into_iter()
            .filter_map(|storage| storage_row_state(&storage).map(|row| (storage, row)))
            .map(|(storage, row)| storage_card(storage, row, reload))
            .collect_view()
            .into_any(),
    };

    view! {
        <div class="mob-list" data-testid="mobile-settings-storage-list">{list_view}</div>
        <p class="mob-label">{STORAGE_NEW_HEADING}</p>
        {move || match adding.get() {
            Adding::None => view! {
                <div class="mob-card-actions">
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-settings-storage-add-s3"
                        on:click=move |_| adding.set(Adding::S3)
                    >
                        {SETTINGS_STORAGE_ADD_S3}
                    </button>
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-settings-storage-add-sftp"
                        on:click=move |_| adding.set(Adding::Sftp)
                    >
                        {SETTINGS_STORAGE_ADD_SFTP}
                    </button>
                </div>
            }
            .into_any(),
            Adding::S3 => view! {
                <div class="mob-card" data-testid="mobile-settings-storage-s3">
                    <S3Form on_saved=saved />
                    <button
                        type="submit"
                        form=S3_FORM_ID
                        class="mob-btn mob-btn-primary"
                        data-testid="mobile-settings-storage-s3-save"
                    >
                        {SETTINGS_STORAGE_SAVE}
                    </button>
                    <button
                        type="button"
                        class="mob-btn mob-btn-link"
                        on:click=move |_| adding.set(Adding::None)
                    >
                        {CANCEL_LABEL}
                    </button>
                </div>
            }
            .into_any(),
            Adding::Sftp => view! {
                <div class="mob-card" data-testid="mobile-settings-storage-sftp">
                    <SftpStorageForm
                        id_prefix="mobile-settings-sftp"
                        submit_label=SETTINGS_STORAGE_SAVE
                        loading_label=S3_SAVE_BUSY
                        on_success=Callback::new(move |_| saved.run(()))
                    />
                    <button
                        type="button"
                        class="mob-btn mob-btn-link"
                        on:click=move |_| adding.set(Adding::None)
                    >
                        {CANCEL_LABEL}
                    </button>
                </div>
            }
            .into_any(),
        }}
        <p class="mob-hint">{STORAGE_OAUTH_ON_DESKTOP}</p>
    }
}

/// One storage: name, type and what can be done with it here.
fn storage_card(
    storage: RemoteStorageSummary,
    row: StorageRowState,
    reload: Callback<()>,
) -> AnyView {
    let kind = storage_type_label(&storage.storage_type);
    let disabled = row == StorageRowState::ReconnectOnDesktop;
    let detail = match row {
        StorageRowState::Usable {
            managed_on_desktop: true,
        } => {
            format!("{kind} \u{00b7} {STORAGE_MANAGED_ON_DESKTOP}")
        }
        _ => kind.to_string(),
    };
    let id = storage.id;
    view! {
        <div
            class="mob-card"
            data-testid="mobile-settings-storage-row"
            aria-disabled=disabled.then_some("true")
        >
            <p class="mob-card-title">{storage.name}</p>
            <p class="mob-hint">{detail}</p>
            {match row {
                StorageRowState::Usable { .. } => ().into_any(),
                StorageRowState::ReconnectOnDesktop => view! {
                    <p class="mob-status mob-status-warning">{STORAGE_RECONNECT_ON_DESKTOP}</p>
                }
                .into_any(),
                StorageRowState::S3Keys { expired } => view! {
                    {expired.then(|| view! {
                        <p class="mob-status mob-status-warning">{SETTINGS_STORAGE_S3_EXPIRED}</p>
                    })}
                    <S3ReconnectForm storage_id=id on_saved=reload />
                }
                .into_any(),
            }}
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::remote_storage::RemoteStorageStatus;
    use chrono::Utc;
    use uuid::Uuid;

    /// A storage summary of `storage_type` with `status`.
    fn storage(
        storage_type: RemoteStorageType,
        status: RemoteStorageStatus,
    ) -> RemoteStorageSummary {
        RemoteStorageSummary {
            id: Uuid::now_v7(),
            name: "Backups".to_string(),
            storage_type,
            status,
            created_at: Utc::now(),
        }
    }

    /// Wireframe 30: Drive/OneDrive/Dropbox work but are managed on the
    /// desktop; an expired one is disabled with the desktop note; S3 keys can
    /// be replaced on the phone, expired or not; SFTP just works.
    #[test]
    fn rows_follow_the_phone_rules() {
        use RemoteStorageStatus::{Active, AuthTokenExpired};
        use RemoteStorageType::*;
        assert_eq!(
            storage_row_state(&storage(GoogleDrive, Active)),
            Some(StorageRowState::Usable {
                managed_on_desktop: true
            })
        );
        assert_eq!(
            storage_row_state(&storage(Dropbox, AuthTokenExpired)),
            Some(StorageRowState::ReconnectOnDesktop)
        );
        assert_eq!(
            storage_row_state(&storage(Aws, Active)),
            Some(StorageRowState::S3Keys { expired: false })
        );
        assert_eq!(
            storage_row_state(&storage(Aws, AuthTokenExpired)),
            Some(StorageRowState::S3Keys { expired: true })
        );
        assert_eq!(
            storage_row_state(&storage(Sftp, Active)),
            Some(StorageRowState::Usable {
                managed_on_desktop: false
            })
        );
    }

    /// External Folder (a disk on another device) is never listed on a phone.
    #[test]
    fn external_folder_is_hidden() {
        assert_eq!(
            storage_row_state(&storage(
                RemoteStorageType::LocalFilesystem,
                RemoteStorageStatus::Active
            )),
            None
        );
    }
}
