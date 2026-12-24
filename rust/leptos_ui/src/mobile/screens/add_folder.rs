//! Add a folder of this phone (wireframe 23).
//!
//! Pick a folder (through the permission gate and the validated pick of
//! [`crate::mobile::folder_access`]), name it, choose the storage, and save it
//! with `create_backup_config`. The desktop wizard's cleanup and exclusion
//! steps are not here: a new folder keeps the defaults (no cleanup, default
//! exclusions) and both are changed in its settings (24), as the design says.

use api_types::backup_config::CreateBackupConfigUiRequest;
use api_types::remote_storage::{ListRemoteStoragesResponse, RemoteStorageSummary};
use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::ScreenHeader;
use crate::components::common::{storage_option_label, tauri_invoke, tauri_invoke_no_args};
use crate::components::main_layout::backup_config_actions::create_backup_config;
use crate::mobile::copy::*;
use crate::mobile::files_model::file_name;
use crate::mobile::files_store::FilesStore;
use crate::mobile::flow::{FlowError, FlowField, online_signal};
use crate::mobile::folder_access::{
    FolderAccess, PickGate, PickOutcome, folder_access_status, open_folder_access_settings,
    pick_gate, pick_phone_folder, should_recheck_access, validate_picked_path,
};
use crate::mobile::history;
use crate::mobile::path_label::ChosenFolder;
use crate::mobile::restore_model::PhonePlatform;
use crate::mobile::screens::setup::storage::phone_storage_row;
use crate::mobile::shell::PhoneSheet;
use crate::state::{LoadState, SessionSignal};

/// The storages a new folder may use, in the server's order: the ones the
/// phone lists at all ([`phone_storage_row`], the same rule as the setup
/// storage step and Settings › Storage). That drops External folder
/// (`LocalFilesystem`, a disk path on another device that a phone can't
/// reach, decision Q8) and types this build doesn't know. Only new choices
/// are filtered: a folder already on such a storage is still listed and
/// labelled as before.
pub(crate) fn usable_storages(list: Vec<RemoteStorageSummary>) -> Vec<RemoteStorageSummary> {
    list.into_iter()
        .filter(|s| phone_storage_row(s).is_some())
        .collect()
}

/// The storage chosen at first: the one connected during setup when it is
/// usable, else the first usable one.
pub(crate) fn default_storage(
    storages: &[RemoteStorageSummary],
    session_storage: Option<Uuid>,
) -> Option<Uuid> {
    session_storage
        .filter(|id| storages.iter().any(|s| s.id == *id))
        .or_else(|| storages.first().map(|s| s.id))
}

/// The name a picked folder suggests: its last path part.
pub(crate) fn suggested_name(path: &str) -> String {
    file_name(path.trim_end_matches('/')).to_string()
}

/// Whether the picked folder is a subfolder of Android's Download folder, so
/// the screen says only that subfolder is backed up (wireframe 23).
pub(crate) fn is_downloads_subfolder(path: &str) -> bool {
    path.trim_end_matches('/')
        .split_once("/Download/")
        .is_some_and(|(_, rest)| !rest.is_empty())
}

/// What stops the form from being saved, checked in field order.
pub(crate) fn add_folder_problem(
    path: &str,
    name: &str,
    storage: Option<Uuid>,
) -> Option<&'static str> {
    if path.trim().is_empty() {
        Some(ADD_FOLDER_FOLDER_REQUIRED)
    } else if name.trim().is_empty() {
        Some(ADD_FOLDER_NAME_REQUIRED)
    } else if storage.is_none() {
        Some(ADD_FOLDER_NO_STORAGE)
    } else {
        None
    }
}

/// The Add folder screen.
#[component]
pub fn AddFolderScreen() -> impl IntoView {
    let (Some(store), Some((session, set_session))) =
        (FilesStore::from_context(), use_context::<SessionSignal>())
    else {
        leptos::logging::error!("AddFolder: context missing");
        return ().into_any();
    };
    let platform = session.with_untracked(|s| s.device_platform.clone());
    let phone_platform = PhonePlatform::from_name(&platform);
    let online = online_signal();

    let path = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    // Once the user types a name, picking another folder no longer replaces it.
    let name_edited = RwSignal::new(false);
    let storage = RwSignal::new(None::<Uuid>);
    let storages = RwSignal::new(LoadState::<Vec<RemoteStorageSummary>>::Loading);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let access_sheet = RwSignal::new(None::<PickGate>);
    // Set when the user was sent to the system screen; the permission is
    // checked again when the app is visible again.
    let awaiting_settings = RwSignal::new(false);

    let load_storages = move || {
        storages.set(LoadState::Loading);
        spawn_local(async move {
            let result = tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages")
                .await
                .map(|r| usable_storages(r.list))
                .map_err(|e| format!("{ADD_FOLDER_STORAGES_ERROR} {}", e.user_message()));
            let state = LoadState::from_result(result);
            if let Some(list) = state.ready() {
                let session_storage = session.with_untracked(|s| s.storage_id);
                let _ = storage.try_set(default_storage(list, session_storage));
            }
            let _ = storages.try_set(state);
        });
    };
    load_storages();

    let set_path = move |picked: String| {
        if !name_edited.get_untracked() {
            name.set(suggested_name(&picked));
        }
        path.set(picked);
    };

    let on_pick = move || {
        error.set(None);
        spawn_local(async move {
            match pick_phone_folder().await {
                PickOutcome::Picked(p) => set_path(p),
                PickOutcome::Cancelled => {}
                PickOutcome::NeedsAccess(gate) => {
                    let _ = access_sheet.try_set(Some(gate));
                }
                PickOutcome::Failed(message) => {
                    let _ = error.try_set(Some(message));
                }
            }
        });
    };

    // Android quick folders: the same permission gate as the picker, then
    // the folder the OS reports (`resolve_standard_dir`).
    let on_quick = move |dir: &'static str| {
        error.set(None);
        spawn_local(async move {
            let gate = pick_gate(folder_access_status(false).await);
            if gate != PickGate::OpenPicker {
                let _ = access_sheet.try_set(Some(gate));
                return;
            }
            match tauri_invoke::<_, String>("resolve_standard_dir", "dir", dir).await {
                Ok(p) => match validate_picked_path(&p) {
                    Ok(p) => set_path(p),
                    Err(message) => {
                        let _ = error.try_set(Some(message.to_string()));
                    }
                },
                Err(e) => {
                    let _ = error.try_set(Some(format!(
                        "{ADD_FOLDER_QUICK_ERROR} {}",
                        e.user_message()
                    )));
                }
            }
        });
    };

    // Coming back from the system screen: check again, close the sheet when
    // access is now allowed, or show the denied state.
    let visibility = window_event_listener(leptos::ev::visibilitychange, move |_| {
        let state = if document().hidden() {
            "hidden"
        } else {
            "visible"
        };
        if should_recheck_access(awaiting_settings.get_untracked(), state) {
            awaiting_settings.set(false);
            spawn_local(async move {
                // Back from the system screen: still off means declined.
                let access = folder_access_status(true).await;
                let _ = access_sheet.try_set(match access {
                    FolderAccess::Allowed => None,
                    other => Some(pick_gate(other)),
                });
            });
        }
    });
    on_cleanup(move || visibility.remove());

    let open_settings = Callback::new(move |()| {
        awaiting_settings.set(true);
        spawn_local(async move {
            if let Err(message) = open_folder_access_settings().await {
                let _ = awaiting_settings.try_set(false);
                let _ = error.try_set(Some(message));
                let _ = access_sheet.try_set(None);
            }
        });
    });

    let on_save = move |_| {
        if saving.get_untracked() {
            return;
        }
        let dir = path.get_untracked();
        let display_name = name.get_untracked().trim().to_string();
        let storage_id = storage.get_untracked();
        if let Some(problem) = add_folder_problem(&dir, &display_name, storage_id) {
            error.set(Some(problem.to_string()));
            return;
        }
        let (Some(storage_id), Some(local_device_id)) =
            (storage_id, session.with_untracked(|s| s.local_device_id))
        else {
            // The phone is signed in past setup, so this is a broken session.
            leptos::logging::error!("AddFolder: no local device id in the session");
            error.set(Some(ADD_FOLDER_NO_STORAGE.to_string()));
            return;
        };
        error.set(None);
        saving.set(true);
        spawn_local(async move {
            let req = CreateBackupConfigUiRequest {
                storage_id,
                display_name,
                local_device_id,
                source_directory: dir.clone(),
                cleanup_type: Default::default(),
                exclusion_config: Default::default(),
            };
            match create_backup_config(req).await {
                Ok(id) => {
                    let _ = set_session.try_update(|s| {
                        if s.config_id.is_none() {
                            s.config_id = Some(id);
                            s.source_directory = Some(dir);
                            s.storage_configured = true;
                        }
                    });
                    store.load_configs();
                    history::back();
                }
                Err(message) => {
                    let _ = error.try_set(Some(message));
                }
            }
            let _ = saving.try_set(false);
        });
    };

    let quick_chips = (platform == "android").then(|| {
        view! {
            <div class="mob-chips" role="group" aria-label=ADD_FOLDER_QUICK_LABEL>
                {ADD_FOLDER_QUICK_DIRS
                    .iter()
                    .map(|dir| {
                        let dir = *dir;
                        view! {
                            <button type="button" class="mob-chip" on:click=move |_| on_quick(dir)>
                                {dir}
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
        }
    });
    let ios_hint =
        (platform == "ios").then(|| view! { <p class="mob-hint">{ADD_FOLDER_IOS_HINT}</p> });

    let storage_field = move || {
        match storages.get() {
        LoadState::Loading => view! {
            <div class="mob-skeleton-card" aria-busy="true"><span class="mob-skeleton-line"></span></div>
        }
        .into_any(),
        LoadState::Failed(message) => view! {
            <FlowError message=message on_retry=Callback::new(move |()| load_storages()) />
        }
        .into_any(),
        LoadState::Ready(list) if list.is_empty() => {
            view! { <p class="mob-hint">{ADD_FOLDER_NO_STORAGE}</p> }.into_any()
        }
        LoadState::Ready(list) => view! {
            <div class="mob-list" role="radiogroup" aria-labelledby="add-folder-storage-head">
                {list
                    .into_iter()
                    .map(|s| {
                        let id = s.id;
                        view! {
                            <button
                                type="button"
                                role="radio"
                                class="mob-card mob-choice"
                                data-testid="mobile-add-folder-storage"
                                aria-checked=move || (storage.get() == Some(id)).to_string()
                                on:click=move |_| storage.set(Some(id))
                            >
                                {storage_option_label(&s.name, &s.storage_type)}
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
        }
        .into_any(),
    }
    };

    let access_view = move || {
        access_sheet.get().map(|gate| {
            let close = Callback::new(move |()| access_sheet.set(None));
            let denied = gate == PickGate::Denied;
            view! {
                <PhoneSheet title=FOLDER_ACCESS_TITLE on_close=close>
                    <div class="mob-sheet-stack" data-testid="mobile-folder-access">
                        {if denied {
                            view! {
                                <p class="mob-flow-lead">{FOLDER_ACCESS_DENIED}</p>
                                <p class="mob-hint">{FOLDER_ACCESS_RECHECK}</p>
                            }
                            .into_any()
                        } else {
                            view! { <p class="mob-flow-lead">{FOLDER_ACCESS_BODY}</p> }.into_any()
                        }}
                        <button
                            type="button"
                            class="mob-btn mob-btn-primary"
                            data-testid="mobile-folder-access-open"
                            on:click=move |_| open_settings.run(())
                        >
                            {FOLDER_ACCESS_OPEN}
                        </button>
                        <button type="button" class="mob-btn mob-btn-secondary" on:click=move |_| close.run(())>
                            {FOLDER_ACCESS_NOT_NOW}
                        </button>
                    </div>
                </PhoneSheet>
            }
        })
    };

    view! {
        <section class="mob-screen" data-testid="mobile-add-folder-screen">
            <ScreenHeader title=ADD_FOLDER_TITLE can_go_back=true />
            <div class="mob-content">
                {move || (!online.get()).then(|| view! {
                    <p class="mob-offline" role="status" data-testid="mobile-offline">{OFFLINE_NOTICE}</p>
                })}
                <p class="mob-flow-lead">{ADD_FOLDER_LEAD}</p>
                <div class="mob-field">
                    <p class="mob-label">{ADD_FOLDER_FOLDER_LABEL}</p>
                    <ChosenFolder path=path platform=phone_platform testid="mobile-add-folder-path" />
                    {move || is_downloads_subfolder(&path.get()).then(|| view! {
                        <p class="mob-hint">{ADD_FOLDER_DOWNLOADS_NOTE}</p>
                    })}
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-add-folder-pick"
                        on:click=move |_| on_pick()
                    >
                        {ADD_FOLDER_CHOOSE}
                    </button>
                    {ios_hint}
                </div>
                {quick_chips}
                <div on:input=move |_| name_edited.set(true)>
                    <FlowField
                        id="add-folder-name"
                        label=ADD_FOLDER_NAME_LABEL
                        value=name
                        testid="mobile-add-folder-name"
                    />
                </div>
                <p class="mob-label" id="add-folder-storage-head">{ADD_FOLDER_STORAGE_LABEL}</p>
                {storage_field}
                {move || error.get().map(|m| view! { <FlowError message=m /> })}
            </div>
            <div class="mob-screen-actions">
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-add-folder-submit"
                    disabled=move || saving.get()
                    on:click=on_save
                >
                    {move || if saving.get() { ADD_FOLDER_SUBMIT_BUSY } else { ADD_FOLDER_SUBMIT }}
                </button>
            </div>
            {access_view}
        </section>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::remote_storage::{RemoteStorageStatus, RemoteStorageType};

    /// A storage named `name` of `storage_type`.
    fn storage(name: &str, storage_type: RemoteStorageType) -> RemoteStorageSummary {
        RemoteStorageSummary {
            id: Uuid::now_v7(),
            name: name.into(),
            storage_type,
            status: RemoteStorageStatus::Active,
            created_at: chrono::Utc::now(),
        }
    }

    /// The setup storage is preselected when it is still there; otherwise
    /// the first one; with none, nothing is (and saving says why).
    #[test]
    fn default_storage_prefers_the_setup_one() {
        let a = storage("a", RemoteStorageType::Aws);
        let b = storage("b", RemoteStorageType::Aws);
        let list = vec![a.clone(), b.clone()];
        assert_eq!(default_storage(&list, Some(b.id)), Some(b.id));
        assert_eq!(default_storage(&list, Some(Uuid::now_v7())), Some(a.id));
        assert_eq!(default_storage(&list, None), Some(a.id));
        assert_eq!(default_storage(&[], Some(a.id)), None);
    }

    /// Fix R: of all six storage types plus one this build doesn't know,
    /// a new folder may use exactly the five that work on a phone, in the
    /// order the server sent them. External folder (a desktop disk path)
    /// and the unknown type are not offered.
    #[test]
    fn usable_storages_drop_external_folder_and_unknown_types() {
        use RemoteStorageType::*;
        let list = vec![
            storage("ext", LocalFilesystem),
            storage("sftp", Sftp),
            storage("drive", GoogleDrive),
            storage("future", Unknown("tape".into())),
            storage("s3", Aws),
            storage("box", Dropbox),
            storage("one", OneDrive),
        ];
        let names: Vec<String> = usable_storages(list).into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["sftp", "drive", "s3", "box", "one"]);
    }

    /// The name defaults to the folder's own name.
    #[test]
    fn name_defaults_to_the_folder_name() {
        assert_eq!(
            suggested_name("/storage/emulated/0/Download/Receipts"),
            "Receipts"
        );
        assert_eq!(suggested_name("/storage/emulated/0/DCIM/"), "DCIM");
    }

    /// The Downloads note shows for a subfolder of Download, not for
    /// Download itself or other folders.
    #[test]
    fn downloads_note_only_for_subfolders() {
        assert!(is_downloads_subfolder(
            "/storage/emulated/0/Download/Receipts"
        ));
        assert!(!is_downloads_subfolder("/storage/emulated/0/Download"));
        assert!(!is_downloads_subfolder("/storage/emulated/0/Download/"));
        assert!(!is_downloads_subfolder("/storage/emulated/0/Documents"));
    }

    /// Saving asks for what is missing, in field order.
    #[test]
    fn save_checks_fields_in_order() {
        let id = Some(Uuid::now_v7());
        assert_eq!(
            add_folder_problem("", "x", id),
            Some(ADD_FOLDER_FOLDER_REQUIRED)
        );
        assert_eq!(
            add_folder_problem("/a", "  ", id),
            Some(ADD_FOLDER_NAME_REQUIRED)
        );
        assert_eq!(
            add_folder_problem("/a", "A", None),
            Some(ADD_FOLDER_NO_STORAGE)
        );
        assert_eq!(add_folder_problem("/a", "A", id), None);
    }

    /// Phones offer Documents, Pictures and Downloads, never Desktop or Home.
    #[test]
    fn quick_folders_have_no_desktop_or_home() {
        assert!(!ADD_FOLDER_QUICK_DIRS.contains(&"Desktop"));
        assert!(!ADD_FOLDER_QUICK_DIRS.contains(&"Home"));
    }
}
