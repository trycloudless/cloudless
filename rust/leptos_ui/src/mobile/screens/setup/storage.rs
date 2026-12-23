//! Connect storage (11).
//!
//! Storage the account already has comes first: pick one and Continue. That
//! includes Google Drive, OneDrive and Dropbox storage connected on the
//! desktop (decision 8): their credentials, refresh token included, are stored
//! encrypted on the account and refreshed over plain HTTPS, so they keep
//! working on a phone. They are labelled "Managed on desktop"; one whose sign-in
//! has expired is listed but can't be picked, with "Reconnect this storage in
//! the desktop app". External Folder (a disk on another device) and storage
//! types this build doesn't know are not listed.
//!
//! Below the list, a new connection can be made, and a phone offers only
//! Amazon S3 and SFTP: a new browser sign-in (Drive, OneDrive, Dropbox) is not
//! offered on phones (decision 1). "Skip for now" finishes setup without
//! storage, as on the desktop.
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
    save_s3_storage,
};
use crate::components::storage::connection_probe::ConnectionProbeResult;
use crate::components::storage::sftp_storage_form::{
    CreateRemoteStorageResponse as SftpCreateRemoteStorageResponse, PinnedSubmit, SftpStorageForm,
    submit_text,
};
use crate::mobile::copy::*;
use crate::mobile::flow::{FlowActions, FlowError, FlowField, FlowScreen, SecretField};
use crate::state::*;

/// Id of the S3 form, so the submit button in the action bar can submit it.
pub(crate) const S3_FORM_ID: &str = "mobile-storage-s3-form";
/// `id` of the SFTP form, so its submit button can sit in the action bar.
pub(crate) const SFTP_FORM_ID: &str = "mobile-storage-sftp-form";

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

/// How an existing storage is listed on the phone's storage step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneStorageRow {
    /// The phone can back up to it. `managed_on_desktop` marks storage that
    /// was signed in to on the desktop (Drive, OneDrive, Dropbox): it works
    /// here, but its connection is changed only in the desktop app.
    Usable { managed_on_desktop: bool },
    /// Its sign-in expired; it is shown but can't be picked until it is
    /// reconnected in the desktop app (a phone can't start a new sign-in).
    ReconnectOnDesktop,
}

/// How `storage` is listed on a phone, or `None` when it is not listed at
/// all: External Folder (a disk on another device) and types this build
/// doesn't know.
///
/// This reverses the first phone build, which hid Drive/OneDrive/Dropbox:
/// storage already connected on the account keeps working on phones, only a
/// new sign-in is desktop-only (decision 8).
pub fn phone_storage_row(storage: &RemoteStorageSummary) -> Option<PhoneStorageRow> {
    let managed_on_desktop = match storage.storage_type {
        RemoteStorageType::Aws | RemoteStorageType::Sftp => false,
        RemoteStorageType::GoogleDrive
        | RemoteStorageType::OneDrive
        | RemoteStorageType::Dropbox => true,
        RemoteStorageType::LocalFilesystem | RemoteStorageType::Unknown(_) => return None,
    };
    Some(match storage.status {
        RemoteStorageStatus::Active => PhoneStorageRow::Usable { managed_on_desktop },
        RemoteStorageStatus::AuthTokenExpired => PhoneStorageRow::ReconnectOnDesktop,
    })
}

/// Whether the phone can back up to `storage` right now (it is listed and
/// its connection is active).
pub fn phone_can_use(storage: &RemoteStorageSummary) -> bool {
    matches!(
        phone_storage_row(storage),
        Some(PhoneStorageRow::Usable { .. })
    )
}

/// The storage listed on the phone, oldest first. Includes storage that
/// needs a reconnect on the desktop (shown disabled); see
/// [`phone_storage_row`].
pub fn listed_storages(mut list: Vec<RemoteStorageSummary>) -> Vec<RemoteStorageSummary> {
    list.retain(|s| phone_storage_row(s).is_some());
    list.sort_by_key(|s| s.created_at);
    list
}

/// Which storage starts selected: the one this setup already connected (back
/// from the folder step), else the only usable one there is. Storage that
/// needs a reconnect is never picked.
pub fn initial_pick(connected: Option<Uuid>, listed: &[RemoteStorageSummary]) -> Option<Uuid> {
    let usable: Vec<&RemoteStorageSummary> = listed.iter().filter(|s| phone_can_use(s)).collect();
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
                    let listed = listed_storages(resp.list);
                    let connected = session.get_untracked().storage_id;
                    let _ = picked.try_set(initial_pick(connected, &listed));
                    // Nothing to continue with: start on the S3 form.
                    if !listed.iter().any(phone_can_use)
                        && mode.get_untracked() == StorageMode::Existing
                    {
                        let _ = mode.try_set(StorageMode::S3);
                    }
                    let _ = existing.try_set(Existing::Loaded(listed));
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
            Existing::Loaded(list) => list
                .into_iter()
                .find(|s| s.id == id && phone_can_use(s))
                .map(|s| s.name),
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
                    let row = phone_storage_row(&storage);
                    let usable = matches!(row, Some(PhoneStorageRow::Usable { .. }));
                    let note = match row {
                        Some(PhoneStorageRow::Usable { managed_on_desktop: true }) => {
                            Some(STORAGE_MANAGED_ON_DESKTOP)
                        }
                        Some(PhoneStorageRow::ReconnectOnDesktop) => Some(STORAGE_RECONNECT_ON_DESKTOP),
                        _ => None,
                    };
                    view! {
                        <button
                            type="button"
                            role="radio"
                            class="mob-card mob-choice"
                            data-testid="mobile-storage-existing"
                            disabled=!usable
                            aria-disabled=(!usable).to_string()
                            aria-checked=move || (usable && mode.get() == StorageMode::Existing && picked.get() == Some(id)).to_string()
                            on:click=move |_| {
                                if !usable {
                                    return;
                                }
                                picked.set(Some(id));
                                mode.set(StorageMode::Existing);
                            }
                        >
                            <span class="mob-card-title">{storage.name}</span>
                            <span class="mob-hint">{storage.storage_type.to_string()}</span>
                            {note.map(|text| view! { <span class="mob-hint" data-testid="mobile-storage-note">{text}</span> })}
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

    // The SFTP form's submit button lives in the action bar (see SFTP_FORM_ID).
    let sftp_submit = PinnedSubmit {
        form_id: SFTP_FORM_ID,
        loading: RwSignal::new(false),
        disabled: RwSignal::new(true),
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
            <p class="mob-hint">{STORAGE_OAUTH_ON_DESKTOP}</p>
            {move || match mode.get() {
                StorageMode::Existing => ().into_any(),
                StorageMode::S3 => view! { <S3Form /> }.into_any(),
                StorageMode::Sftp => view! {
                    <SftpStorageForm
                        id_prefix="mobile-sftp"
                        submit_label=CONTINUE_LABEL
                        loading_label=S3_SAVE_BUSY
                        on_success=sftp_saved
                        pinned=sftp_submit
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
                    // The SFTP form's submit, pinned here so it stays above
                    // the keyboard; the form runs it (Test Connection and the
                    // server identity check stay in the form).
                    StorageMode::Sftp => view! {
                        <button
                            type="submit"
                            form=SFTP_FORM_ID
                            class="mob-btn mob-btn-primary"
                            data-testid="mobile-storage-sftp-submit"
                            disabled=move || sftp_submit.disabled.get()
                        >
                            {move || submit_text(sftp_submit.loading.get(), CONTINUE_LABEL, S3_SAVE_BUSY)}
                        </button>
                    }
                    .into_any(),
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

/// The new S3 storage form: Test Connection, then save. The secret only passes
/// through to the Tauri command, which stores it encrypted.
///
/// In setup (`on_saved` is `None`) the new storage becomes this setup's storage
/// ([`add_s3_storage`]) and the wizard goes to the folder step. Settings →
/// Storage passes `on_saved`: the storage is only saved ([`save_s3_storage`]),
/// so the session's setup storage, which Add folder reads, is left alone.
#[component]
pub(crate) fn S3Form(#[prop(optional)] on_saved: Option<Callback<()>>) -> impl IntoView {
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
            let saved = match on_saved {
                Some(_) => save_s3_storage(fields).await.map(|_| ()),
                None => add_s3_storage(fields, set_session).await,
            };
            match saved {
                Ok(()) => match on_saved {
                    Some(done) => {
                        let _ = saving.try_set(false);
                        done.run(());
                    }
                    None => {
                        let _ = set_phase.try_set(AppPhase::Setup(SetupStep::BackupConfig));
                    }
                },
                Err(message) => {
                    let _ = error.try_set(Some(message));
                    let _ = saving.try_set(false);
                }
            }
        });
    };

    // The probe result opens below the Test button; bring it into view so it
    // is not left under the tab bar (errors reveal themselves in FlowError).
    let probe_panel = NodeRef::<leptos::html::Div>::new();
    crate::mobile::reveal::reveal_when_shown(probe_panel);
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
                Ok(report) => view! {
                    <div node_ref=probe_panel><ConnectionProbeResult report=report /></div>
                }.into_any(),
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

    /// Storage connected on the account keeps working on a phone: S3, SFTP
    /// and (connected on the desktop) Drive, OneDrive and Dropbox. This is
    /// decision 8 and reverses the first phone build, which hid the last three.
    #[test]
    fn phone_lists_connected_storage_including_desktop_sign_ins() {
        use RemoteStorageStatus::*;
        use RemoteStorageType::*;
        for own in [Aws, Sftp] {
            assert_eq!(
                phone_storage_row(&storage(own, Active, 0)),
                Some(PhoneStorageRow::Usable {
                    managed_on_desktop: false
                })
            );
        }
        for oauth in [GoogleDrive, OneDrive, Dropbox] {
            let s = storage(oauth, Active, 0);
            assert_eq!(
                phone_storage_row(&s),
                Some(PhoneStorageRow::Usable {
                    managed_on_desktop: true
                })
            );
            assert!(phone_can_use(&s));
        }
    }

    /// Expired storage is listed (so the user knows it exists) but can't be
    /// used: it must be reconnected in the desktop app.
    #[test]
    fn expired_storage_is_listed_but_not_usable() {
        use RemoteStorageType::*;
        for kind in [Aws, Sftp, GoogleDrive, OneDrive, Dropbox] {
            let s = storage(kind, RemoteStorageStatus::AuthTokenExpired, 0);
            assert_eq!(
                phone_storage_row(&s),
                Some(PhoneStorageRow::ReconnectOnDesktop)
            );
            assert!(!phone_can_use(&s));
        }
    }

    /// External Folder (a disk on another device) and types this build
    /// doesn't know are never listed, whatever their status.
    #[test]
    fn external_folder_and_unknown_types_stay_hidden() {
        use RemoteStorageStatus::*;
        use RemoteStorageType::*;
        for status in [Active, AuthTokenExpired] {
            for kind in [LocalFilesystem, Unknown("x".into())] {
                assert_eq!(phone_storage_row(&storage(kind, status.clone(), 0)), None);
            }
        }
    }

    /// The listed storage is filtered and sorted oldest first; expired
    /// storage stays in the list, External Folder does not.
    #[test]
    fn listed_storages_filters_and_sorts() {
        use RemoteStorageStatus::*;
        use RemoteStorageType::*;
        let newer = storage(Sftp, Active, 1);
        let older = storage(Aws, Active, 5);
        let drive = storage(GoogleDrive, Active, 9);
        let expired = storage(Dropbox, AuthTokenExpired, 3);
        let local = storage(LocalFilesystem, Active, 7);
        let list = listed_storages(vec![
            newer.clone(),
            drive.clone(),
            local,
            older.clone(),
            expired.clone(),
        ]);
        let ids: Vec<Uuid> = list.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![drive.id, older.id, expired.id, newer.id]);
    }

    /// Storage that needs a reconnect is never preselected, not even when it
    /// is the only one listed or the one this setup connected.
    #[test]
    fn initial_pick_skips_storage_that_needs_a_reconnect() {
        use RemoteStorageType::*;
        let expired = storage(OneDrive, RemoteStorageStatus::AuthTokenExpired, 2);
        let only = std::slice::from_ref(&expired);
        assert_eq!(initial_pick(None, only), None);
        assert_eq!(initial_pick(Some(expired.id), only), None);
        let ok = storage(Aws, RemoteStorageStatus::Active, 1);
        assert_eq!(initial_pick(None, &[expired, ok.clone()]), Some(ok.id));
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
