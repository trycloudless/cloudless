//! Connect storage (11).
//!
//! Storage the account already has comes first: pick one and Continue. Below
//! it, a new connection can be made, and a phone offers only Amazon S3 and
//! SFTP. Google Drive, OneDrive and Dropbox (browser sign-in) and External
//! Folder (a disk on a computer) are not offered as new connections. "Skip for
//! now" finishes setup without storage, as on the desktop.
//!
//! Saving and testing call the same functions as the desktop step
//! ([`probe_s3`], [`add_s3_storage`], [`SftpStorageForm`],
//! [`record_connected_storage`]).

use api_types::remote_storage::{
    ConnectionProbeReport, ListRemoteStoragesResponse, RemoteStorageStatus, RemoteStorageSummary,
    RemoteStorageType,
};
use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::{setup_back, setup_step_text, sign_out_action};
use crate::components::common::tauri_invoke_no_args;
use crate::components::setup::remote_storage_config::{
    DEFAULT_S3_REGION, S3Fields, add_s3_storage, probe_s3, record_connected_storage,
};
use crate::components::storage::connection_probe::ConnectionProbeResult;
use crate::components::storage::sftp_storage_form::{
    CreateRemoteStorageResponse as SftpCreateRemoteStorageResponse, SftpStorageForm,
};
use crate::mobile::copy::*;
use crate::mobile::flow::{FlowActions, FlowError, FlowField, FlowScreen, SecretField};
use crate::state::*;

/// Id of the S3 form, so the submit button in the action bar can submit it.
const S3_FORM_ID: &str = "mobile-storage-s3-form";

/// Label recorded for a new SFTP storage, as on the desktop.
const SFTP_CONNECTED_LABEL: &str = "SFTP server";

/// Which part of the screen is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageMode {
    /// Continue with storage the account already has.
    Existing,
    /// Connect a new S3 bucket.
    S3,
    /// Connect a new SFTP server.
    Sftp,
}

/// Whether the phone can back up to an existing storage: S3 and SFTP that
/// are connected. Storage that needs a browser sign-in on this phone (Drive,
/// OneDrive, Dropbox), a computer's disk (External Folder), an expired
/// connection or a type this build doesn't know are left out.
pub fn phone_can_use(storage: &RemoteStorageSummary) -> bool {
    matches!(
        storage.storage_type,
        RemoteStorageType::Aws | RemoteStorageType::Sftp
    ) && storage.status == RemoteStorageStatus::Active
}

/// The storage the phone can use, oldest first.
pub fn usable_storages(mut list: Vec<RemoteStorageSummary>) -> Vec<RemoteStorageSummary> {
    list.retain(phone_can_use);
    list.sort_by_key(|s| s.created_at);
    list
}

/// Which storage starts selected: the one this setup already connected (back
/// from the folder step), else the only one there is.
pub fn initial_pick(connected: Option<Uuid>, usable: &[RemoteStorageSummary]) -> Option<Uuid> {
    match connected {
        Some(id) if usable.iter().any(|s| s.id == id) => Some(id),
        _ if usable.len() == 1 => usable.first().map(|s| s.id),
        _ => None,
    }
}

/// The existing storage list while it loads.
#[derive(Debug, Clone)]
enum Existing {
    Loading,
    Failed(String),
    Loaded(Vec<RemoteStorageSummary>),
}

/// The storage screen.
#[component]
pub fn StorageScreen() -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();

    let existing = RwSignal::new(Existing::Loading);
    let picked = RwSignal::new(None::<Uuid>);
    let mode = RwSignal::new(StorageMode::Existing);

    let load = move || {
        existing.set(Existing::Loading);
        spawn_local(async move {
            match tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages").await {
                Ok(resp) => {
                    let usable = usable_storages(resp.list);
                    let connected = session.get_untracked().storage_id;
                    let _ = picked.try_set(initial_pick(connected, &usable));
                    // Nothing to continue with: start on the S3 form.
                    if usable.is_empty() && mode.get_untracked() == StorageMode::Existing {
                        let _ = mode.try_set(StorageMode::S3);
                    }
                    let _ = existing.try_set(Existing::Loaded(usable));
                }
                Err(e) => {
                    let _ = existing
                        .try_set(Existing::Failed(e.ui_message("Couldn't load your storage")));
                }
            }
        });
    };
    load();

    let on_continue_existing = move |_| {
        let Some(id) = picked.get_untracked() else {
            return;
        };
        let name = match existing.get_untracked() {
            Existing::Loaded(list) => list.into_iter().find(|s| s.id == id).map(|s| s.name),
            _ => None,
        };
        let Some(name) = name else {
            return;
        };
        record_connected_storage(set_session, id, name);
        set_phase.set(AppPhase::Setup(SetupStep::BackupConfig));
    };

    let on_skip = move |_| {
        is_unlocked.set(true);
        set_phase.set(AppPhase::Main(MainView::Dashboard));
    };

    let existing_view = move || {
        match existing.get() {
        Existing::Loading => {
            view! { <p class="mob-status" role="status">{STORAGE_LOADING}</p> }.into_any()
        }
        Existing::Failed(message) => {
            view! { <FlowError message=message on_retry=Callback::new(move |()| load()) /> }
                .into_any()
        }
        Existing::Loaded(list) if list.is_empty() => ().into_any(),
        Existing::Loaded(list) => view! {
            <p class="mob-label">{STORAGE_EXISTING_HEADING}</p>
            <div class="mob-list" role="radiogroup" aria-label=STORAGE_EXISTING_HEADING>
                {list.into_iter().map(|storage| {
                    let id = storage.id;
                    view! {
                        <button
                            type="button"
                            role="radio"
                            class="mob-card mob-choice"
                            data-testid="mobile-storage-existing"
                            aria-checked=move || (mode.get() == StorageMode::Existing && picked.get() == Some(id)).to_string()
                            on:click=move |_| {
                                picked.set(Some(id));
                                mode.set(StorageMode::Existing);
                            }
                        >
                            <span class="mob-card-title">{storage.name}</span>
                            <span class="mob-hint">{storage.storage_type.to_string()}</span>
                        </button>
                    }
                }).collect_view()}
            </div>
        }
        .into_any(),
    }
    };

    let new_choice = move |target: StorageMode, label: &'static str, testid: &'static str| {
        view! {
            <button
                type="button"
                role="radio"
                class="mob-card mob-choice"
                data-testid=testid
                aria-checked=move || (mode.get() == target).to_string()
                on:click=move |_| mode.set(target)
            >
                <span class="mob-card-title">{label}</span>
            </button>
        }
    };

    let sftp_saved = Callback::new(move |resp: SftpCreateRemoteStorageResponse| {
        record_connected_storage(set_session, resp.id, SFTP_CONNECTED_LABEL.to_string());
        set_phase.set(AppPhase::Setup(SetupStep::BackupConfig));
    });

    // Back goes to the device step (the desktop wizard's rule).
    let back = setup_back(SetupStep::RemoteStorage, false);

    view! {
        <FlowScreen
            title=STORAGE_TITLE
            lead=STORAGE_LEAD
            step=setup_step_text(SetupStep::RemoteStorage)
            testid="mobile-setup-storage"
            on_back=back.unwrap_or_else(|| Callback::new(|()| {}))
            show_back=back.is_some()
            trailing=sign_out_action()
        >
            {existing_view}
            <p class="mob-label">{STORAGE_NEW_HEADING}</p>
            <div class="mob-list" role="radiogroup" aria-label=STORAGE_NEW_HEADING>
                {new_choice(StorageMode::S3, STORAGE_S3_LABEL, "mobile-storage-s3")}
                {new_choice(StorageMode::Sftp, STORAGE_SFTP_LABEL, "mobile-storage-sftp")}
            </div>
            {move || match mode.get() {
                StorageMode::Existing => ().into_any(),
                StorageMode::S3 => S3Form().into_any(),
                StorageMode::Sftp => view! {
                    <SftpStorageForm
                        id_prefix="mobile-sftp"
                        submit_label=CONTINUE_LABEL
                        loading_label=S3_SAVE_BUSY
                        on_success=sftp_saved
                    />
                }
                .into_any(),
            }}
            <FlowActions slot>
                {move || match mode.get() {
                    StorageMode::Existing => view! {
                        <button
                            type="button"
                            class="mob-btn mob-btn-primary"
                            data-testid="mobile-storage-continue"
                            disabled=move || picked.get().is_none()
                            on:click=on_continue_existing
                        >
                            {STORAGE_USE_EXISTING}
                        </button>
                    }
                    .into_any(),
                    StorageMode::S3 => view! {
                        <button
                            type="submit"
                            form=S3_FORM_ID
                            class="mob-btn mob-btn-primary"
                            data-testid="mobile-storage-s3-submit"
                        >
                            {CONTINUE_LABEL}
                        </button>
                    }
                    .into_any(),
                    // The SFTP form has its own submit button (it checks the
                    // server's host key first).
                    StorageMode::Sftp => ().into_any(),
                }}
                <button
                    type="button"
                    class="mob-btn mob-btn-link"
                    data-testid="mobile-storage-skip"
                    on:click=on_skip
                >
                    {STORAGE_SKIP}
                </button>
            </FlowActions>
        </FlowScreen>
    }
}

/// The new S3 storage form: Test Connection, then save and go to the folder
/// step. The secret only passes through to the Tauri command, which stores it
/// encrypted.
#[component]
fn S3Form() -> impl IntoView {
    let (_, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();

    let storage_name = RwSignal::new(String::new());
    let access_key = RwSignal::new(String::new());
    let secret = RwSignal::new(String::new());
    let region = RwSignal::new(DEFAULT_S3_REGION.to_string());
    let bucket = RwSignal::new(String::new());
    let testing = RwSignal::new(false);
    let saving = RwSignal::new(false);
    let probe = RwSignal::new(None::<Result<ConnectionProbeReport, String>>);
    let error = RwSignal::new(None::<String>);

    let fields = move || S3Fields {
        storage_name: storage_name.get_untracked(),
        access_key: access_key.get_untracked(),
        secret: secret.get_untracked(),
        region: region.get_untracked(),
        bucket: bucket.get_untracked(),
    };

    let on_test = move |_| {
        if testing.get_untracked() {
            return;
        }
        testing.set(true);
        probe.set(None);
        let fields = fields();
        spawn_local(async move {
            let result = probe_s3(&fields).await;
            let _ = probe.try_set(Some(result));
            let _ = testing.try_set(false);
        });
    };

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if saving.get_untracked() {
            return;
        }
        saving.set(true);
        error.set(None);
        let fields = fields();
        spawn_local(async move {
            match add_s3_storage(fields, set_session).await {
                Ok(()) => {
                    let _ = set_phase.try_set(AppPhase::Setup(SetupStep::BackupConfig));
                }
                Err(message) => {
                    let _ = error.try_set(Some(message));
                    let _ = saving.try_set(false);
                }
            }
        });
    };

    view! {
        <form id=S3_FORM_ID class="mob-form" on:submit=on_submit>
            <FlowField id="mobile-s3-name" label=S3_NAME_LABEL value=storage_name placeholder="My Backup Storage" />
            <FlowField id="mobile-s3-access-key" label=S3_ACCESS_KEY_LABEL value=access_key placeholder="AKIA..." />
            <SecretField
                id="mobile-s3-secret"
                label=S3_SECRET_LABEL
                value=secret
                autocomplete="off"
                hint=S3_SECRET_HINT
            />
            <FlowField id="mobile-s3-region" label=S3_REGION_LABEL value=region hint=S3_REGION_HINT />
            <FlowField
                id="mobile-s3-bucket"
                label=S3_BUCKET_LABEL
                value=bucket
                placeholder="my-backup-bucket"
                hint=S3_BUCKET_HINT
            />
            <button
                type="button"
                class="mob-btn mob-btn-secondary"
                data-testid="mobile-s3-test"
                disabled=move || testing.get()
                on:click=on_test
            >
                {move || if testing.get() { S3_TEST_BUSY } else { S3_TEST_ACTION }}
            </button>
            {move || probe.get().map(|result| match result {
                Ok(report) => view! { <ConnectionProbeResult report=report /> }.into_any(),
                Err(message) => view! { <FlowError message=message /> }.into_any(),
            })}
            {move || saving.get().then(|| view! { <p class="mob-status" role="status">{S3_SAVE_BUSY}</p> })}
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
        </form>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A storage summary of `storage_type` with `status`, created `age_days` ago.
    fn storage(
        storage_type: RemoteStorageType,
        status: RemoteStorageStatus,
        age_days: i64,
    ) -> RemoteStorageSummary {
        RemoteStorageSummary {
            id: Uuid::now_v7(),
            name: format!("{storage_type}"),
            storage_type,
            status,
            created_at: chrono::Utc::now() - chrono::Duration::days(age_days),
        }
    }

    /// Only connected S3 and SFTP storage is offered on a phone: browser
    /// sign-in providers, a computer's folder, expired connections and
    /// unknown types are left out.
    #[test]
    fn phone_uses_only_connected_s3_and_sftp() {
        use RemoteStorageStatus::*;
        use RemoteStorageType::*;
        assert!(phone_can_use(&storage(Aws, Active, 0)));
        assert!(phone_can_use(&storage(Sftp, Active, 0)));
        assert!(!phone_can_use(&storage(Aws, AuthTokenExpired, 0)));
        for other in [
            GoogleDrive,
            OneDrive,
            Dropbox,
            LocalFilesystem,
            Unknown("x".into()),
        ] {
            assert!(!phone_can_use(&storage(other, Active, 0)));
        }
    }

    /// The usable list is filtered and sorted oldest first.
    #[test]
    fn usable_storages_filters_and_sorts() {
        use RemoteStorageStatus::*;
        use RemoteStorageType::*;
        let newer = storage(Sftp, Active, 1);
        let older = storage(Aws, Active, 5);
        let drive = storage(GoogleDrive, Active, 9);
        let list = usable_storages(vec![newer.clone(), drive, older.clone()]);
        let ids: Vec<Uuid> = list.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![older.id, newer.id]);
    }

    /// Back from the folder step keeps the storage this setup connected; a
    /// single storage is picked for the user; otherwise nothing is picked.
    #[test]
    fn initial_pick_prefers_the_connected_storage() {
        use RemoteStorageStatus::*;
        use RemoteStorageType::*;
        let a = storage(Aws, Active, 2);
        let b = storage(Sftp, Active, 1);
        let both = vec![a.clone(), b.clone()];
        assert_eq!(initial_pick(Some(b.id), &both), Some(b.id));
        assert_eq!(initial_pick(None, &both), None);
        assert_eq!(initial_pick(Some(Uuid::now_v7()), &both), None);
        assert_eq!(initial_pick(None, std::slice::from_ref(&a)), Some(a.id));
        assert_eq!(initial_pick(None, &[]), None);
    }
}
