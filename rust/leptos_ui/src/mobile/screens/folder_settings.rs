//! Settings of one folder of this phone (wireframe 24) and its sub-screens:
//! rename, cleanup and exclusions.
//!
//! The folder comes from the shared [`FilesStore`] list. A saved change is
//! written into that list in place (no reload), so the Backups and Files tabs
//! show it at once; a failed save keeps the old value and says why.

use api_types::backup_config::{
    CleanupType, DecryptedBackupConfigWithRemoteStorage, PreviewBackupExclusionsResponse,
};
use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::ScreenHeader;
use crate::components::main_layout::backup_config_actions::{
    preview_exclusions, rename_backup_config, save_cleanup_type, set_backup_config_active,
};
use crate::components::main_layout::settings_view::{
    cleanup_needs_confirmation, cleanup_policy_label, parse_cleanup_days,
};
use crate::mobile::copy::*;
use crate::mobile::files_model::file_name;
use crate::mobile::files_store::FilesStore;
use crate::mobile::flow::{FlowError, FlowField};
use crate::mobile::history;
use crate::mobile::nav::Route;
use crate::mobile::shell::{MobileNav, PhoneConfirmSheet};
use crate::state::{LoadState, SessionSignal};

/// Apply `change` to the folder `config_id` in a loaded folder list. Returns
/// whether the folder was there.
pub(crate) fn patch_config(
    list: &mut [DecryptedBackupConfigWithRemoteStorage],
    config_id: Uuid,
    change: impl FnOnce(&mut DecryptedBackupConfigWithRemoteStorage),
) -> bool {
    match list.iter_mut().find(|c| c.config_id == config_id) {
        Some(config) => {
            change(config);
            true
        }
        None => false,
    }
}

/// Write a saved change into the shared folder list.
fn patch_store(
    store: FilesStore,
    config_id: Uuid,
    change: impl FnOnce(&mut DecryptedBackupConfigWithRemoteStorage),
) {
    store.configs.update(|state| {
        if let LoadState::Ready(list) = state
            && !patch_config(list, config_id, change)
        {
            leptos::logging::warn!("Folder settings: folder {config_id} left the list");
        }
    });
}

/// The cleanup the form describes: "Never", or "after N days" with the days
/// typed. Errors are the shared desktop messages.
pub(crate) fn cleanup_choice(after: bool, days: &str) -> Result<CleanupType, String> {
    if after {
        parse_cleanup_days(days).map(CleanupType::DaysAfterLastBackup)
    } else {
        Ok(CleanupType::NoCleanup)
    }
}

/// The name to save, or why it can't be saved.
pub(crate) fn rename_value(input: &str) -> Result<String, &'static str> {
    let name = input.trim();
    if name.is_empty() {
        Err(ADD_FOLDER_NAME_REQUIRED)
    } else {
        Ok(name.to_string())
    }
}

/// Render `body` with the folder once the list has it: a skeleton while it
/// loads, the error with Retry when it failed, and a plain note when the
/// folder is gone (removed on another device).
fn with_config(
    store: FilesStore,
    config_id: Uuid,
    body: impl Fn(DecryptedBackupConfigWithRemoteStorage) -> AnyView + Send + Sync + 'static,
) -> impl Fn() -> AnyView + Send + Sync + 'static {
    // Only a change in whether the folder is there remounts the body, so a
    // form keeps what the user typed while the list is updated in place.
    let found = Memo::new(move |_| {
        store.configs.with(|c| match c {
            LoadState::Loading => None,
            LoadState::Failed(m) => Some(Err(m.clone())),
            LoadState::Ready(list) => Some(Ok(list.iter().any(|c| c.config_id == config_id))),
        })
    });
    move || match found.get() {
        None => view! {
            <div class="mob-skeleton-card" aria-busy="true">
                <span class="mob-skeleton-line"></span>
                <span class="mob-skeleton-line mob-skeleton-short"></span>
            </div>
        }
        .into_any(),
        Some(Err(message)) => view! {
            <FlowError message=message on_retry=Callback::new(move |()| store.load_configs()) />
        }
        .into_any(),
        Some(Ok(false)) => view! { <p class="mob-hint">{FOLDER_SETTINGS_GONE}</p> }.into_any(),
        Some(Ok(true)) => match store.configs.with_untracked(|c| {
            c.ready()
                .and_then(|l| l.iter().find(|c| c.config_id == config_id).cloned())
        }) {
            Some(config) => body(config),
            None => view! { <p class="mob-hint">{FOLDER_SETTINGS_GONE}</p> }.into_any(),
        },
    }
}

/// The store and the restore-only flag, or `None` outside the shell.
fn context() -> Option<(FilesStore, bool)> {
    let store = FilesStore::from_context()?;
    let restore_only = use_context::<SessionSignal>()
        .map(|(s, _)| s.with_untracked(|s| s.restore_only))
        .unwrap_or(false);
    store.ensure_configs();
    Some((store, restore_only))
}

/// The folder's settings (wireframe 24).
#[component]
pub fn FolderSettingsScreen(config_id: Uuid) -> impl IntoView {
    let (Some((store, restore_only)), Some(nav)) = (context(), use_context::<MobileNav>()) else {
        return ().into_any();
    };
    let title = move || {
        store
            .config(config_id)
            .map(|c| c.display_name)
            .unwrap_or_default()
    };
    let confirm_off = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let set_active = move |is_active: bool| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match set_backup_config_active(config_id, is_active).await {
                Ok(()) => patch_store(store, config_id, |c| c.is_active = is_active),
                Err(message) => {
                    let _ = error.try_set(Some(message));
                }
            }
            let _ = busy.try_set(false);
            let _ = confirm_off.try_set(false);
        });
    };

    let body = with_config(store, config_id, move |config| {
        let is_active = move || store.config(config_id).is_some_and(|c| c.is_active);
        let cleanup = move || {
            store
                .config(config_id)
                .map(|c| cleanup_policy_label(&c.cleanup_type))
                .unwrap_or_default()
        };
        let exclusions = move || {
            store
                .config(config_id)
                .map(|c| exclusions_label(&c))
                .unwrap_or_default()
        };
        // A restore-only phone shows the facts without anything to change.
        let edit_row = move |label: &'static str,
                             value: Box<dyn Fn() -> String + Send + Sync>,
                             route: Route,
                             testid: &'static str| {
            if restore_only {
                view! {
                    <div class="mob-row">
                        <span class="mob-row-text">
                            <span class="mob-row-label">{label}</span>
                            <span class="mob-row-detail">{move || value()}</span>
                        </span>
                    </div>
                }
                .into_any()
            } else {
                view! {
                    <button
                        type="button"
                        class="mob-row"
                        data-testid=testid
                        on:click=move |_| nav.push(route.clone())
                    >
                        <span class="mob-row-text">
                            <span class="mob-row-label">{label}</span>
                            <span class="mob-row-detail">{move || value()}</span>
                        </span>
                        <span class="mob-row-chevron" aria-hidden="true">"\u{203a}"</span>
                    </button>
                }
                .into_any()
            }
        };
        let name = Box::new(title);
        view! {
            {restore_only.then(|| view! { <p class="mob-hint">{PHONE_REPLACED_FOLDERS_NOTE}</p> })}
            {(!restore_only).then(|| view! {
                <button
                    type="button"
                    role="switch"
                    class="mob-card mob-switch"
                    data-testid="mobile-folder-switch"
                    aria-checked=move || is_active().to_string()
                    disabled=move || busy.get()
                    on:click=move |_| {
                        if is_active() { confirm_off.set(true) } else { set_active(true) }
                    }
                >
                    <span class="mob-row-text">
                        <span class="mob-row-label">{FOLDER_SWITCH_LABEL}</span>
                        <span class="mob-row-detail">{FOLDER_SWITCH_HINT}</span>
                    </span>
                    <span class="mob-switch-track" aria-hidden="true"></span>
                </button>
            })}
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            <div class="mob-list">
                {edit_row(FOLDER_ROW_NAME, name, Route::FolderRename(config_id), "mobile-folder-rename")}
                <div class="mob-row">
                    <span class="mob-row-text">
                        <span class="mob-row-label">{FOLDER_ROW_SOURCE}</span>
                        <span class="mob-row-detail mob-wrap">
                            {friendly_location(&config.source_directory, session_platform())}
                        </span>
                    </span>
                </div>
                <div class="mob-row">
                    <span class="mob-row-text">
                        <span class="mob-row-label">{FOLDER_ROW_STORAGE}</span>
                        <span class="mob-row-detail">{config.storage_type.to_string()}</span>
                    </span>
                </div>
                <div class="mob-row">
                    <span class="mob-row-text">
                        <span class="mob-row-label">{FOLDER_ROW_ENCRYPTION}</span>
                        <span class="mob-row-detail">{FOLDER_ENCRYPTION_VALUE}</span>
                    </span>
                </div>
                {edit_row(
                    FOLDER_ROW_EXCLUSIONS,
                    Box::new(exclusions),
                    Route::FolderExclusions(config_id),
                    "mobile-folder-exclusions",
                )}
                {edit_row(
                    FOLDER_ROW_CLEANUP,
                    Box::new(cleanup),
                    Route::FolderCleanup(config_id),
                    "mobile-folder-cleanup",
                )}
            </div>
        }
        .into_any()
    });

    let confirm_view = move || {
        confirm_off.get().then(|| {
            view! {
                <PhoneConfirmSheet
                    title=FOLDER_DISABLE_TITLE
                    body=folder_disable_body(&title())
                    confirm_label=FOLDER_DISABLE_CONFIRM
                    destructive=true
                    busy=busy
                    on_confirm=Callback::new(move |()| set_active(false))
                    on_cancel=Callback::new(move |()| confirm_off.set(false))
                />
            }
        })
    };

    view! {
        <section class="mob-screen" data-testid="mobile-folder-settings-screen">
            <ScreenHeader title=title can_go_back=true />
            <div class="mob-content">{body}</div>
            {confirm_view}
        </section>
    }
    .into_any()
}

/// The exclusions row's value: the rules' summary, or "none".
fn exclusions_label(config: &DecryptedBackupConfigWithRemoteStorage) -> String {
    if config.exclusion_config.is_empty() {
        EXCLUSIONS_NONE.to_string()
    } else {
        config.exclusion_config.summary_label()
    }
}

/// Rename the folder (wireframe 24).
#[component]
pub fn FolderRenameScreen(config_id: Uuid) -> impl IntoView {
    let Some((store, _)) = context() else {
        return ().into_any();
    };
    let name = RwSignal::new(
        store
            .config(config_id)
            .map(|c| c.display_name)
            .unwrap_or_default(),
    );
    let saving = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let on_save = move |_| {
        if saving.get_untracked() {
            return;
        }
        let new_name = match rename_value(&name.get_untracked()) {
            Ok(n) => n,
            Err(problem) => {
                error.set(Some(problem.to_string()));
                return;
            }
        };
        error.set(None);
        saving.set(true);
        spawn_local(async move {
            match rename_backup_config(config_id, new_name.clone()).await {
                Ok(()) => {
                    patch_store(store, config_id, |c| c.display_name = new_name);
                    history::back();
                }
                Err(message) => {
                    let _ = error.try_set(Some(message));
                }
            }
            let _ = saving.try_set(false);
        });
    };
    let body = with_config(store, config_id, move |_| {
        view! {
            <FlowField id="folder-rename" label=RENAME_LABEL value=name testid="mobile-folder-rename-input" />
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
        }
        .into_any()
    });
    view! {
        <section class="mob-screen" data-testid="mobile-folder-rename-screen">
            <ScreenHeader title=RENAME_TITLE can_go_back=true />
            <div class="mob-content">{body}</div>
            <div class="mob-screen-actions">
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-folder-rename-save"
                    disabled=move || saving.get()
                    on:click=on_save
                >
                    {move || if saving.get() { SAVE_BUSY } else { SAVE_LABEL }}
                </button>
            </div>
        </section>
    }
    .into_any()
}

/// Choose the folder's cleanup (wireframe 24): never, or delete the phone's
/// originals N days after backup, confirmed when files would go sooner.
#[component]
pub fn FolderCleanupScreen(config_id: Uuid) -> impl IntoView {
    let Some((store, _)) = context() else {
        return ().into_any();
    };
    let saved = store
        .config(config_id)
        .map(|c| c.cleanup_type)
        .unwrap_or_default();
    let after = RwSignal::new(matches!(saved, CleanupType::DaysAfterLastBackup(_)));
    let days = RwSignal::new(match saved {
        CleanupType::DaysAfterLastBackup(d) => d.to_string(),
        CleanupType::NoCleanup => "30".to_string(),
    });
    let saving = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let pending = RwSignal::new(None::<u16>);

    let save = move |cleanup: CleanupType| {
        saving.set(true);
        error.set(None);
        spawn_local(async move {
            match save_cleanup_type(config_id, cleanup.clone()).await {
                Ok(()) => {
                    patch_store(store, config_id, |c| c.cleanup_type = cleanup);
                    let _ = pending.try_set(None);
                    history::back();
                }
                Err(message) => {
                    let _ = pending.try_set(None);
                    let _ = error.try_set(Some(message));
                }
            }
            let _ = saving.try_set(false);
        });
    };
    let on_save = move |_| {
        if saving.get_untracked() {
            return;
        }
        let cleanup = match cleanup_choice(after.get_untracked(), &days.get_untracked()) {
            Ok(c) => c,
            Err(message) => {
                error.set(Some(message));
                return;
            }
        };
        let old = store
            .config(config_id)
            .map(|c| c.cleanup_type)
            .unwrap_or_default();
        match cleanup {
            CleanupType::DaysAfterLastBackup(d) if cleanup_needs_confirmation(&old, &cleanup) => {
                pending.set(Some(d));
            }
            other => save(other),
        }
    };

    let body = with_config(store, config_id, move |_| {
        let choice = move |label: &'static str, value: bool, testid: &'static str| {
            view! {
                <button
                    type="button"
                    role="radio"
                    class="mob-card mob-choice"
                    data-testid=testid
                    aria-checked=move || (after.get() == value).to_string()
                    on:click=move |_| after.set(value)
                >
                    {label}
                </button>
            }
        };
        view! {
            <div class="mob-list" role="radiogroup" aria-label=FOLDER_ROW_CLEANUP>
                {choice(CLEANUP_NEVER, false, "mobile-cleanup-never")}
                {choice(CLEANUP_AFTER, true, "mobile-cleanup-after")}
            </div>
            {move || after.get().then(|| view! {
                <FlowField
                    id="folder-cleanup-days"
                    label=CLEANUP_DAYS_LABEL
                    value=days
                    inputmode="numeric"
                    testid="mobile-cleanup-days"
                />
                <p class="mob-status mob-status-warning">{CLEANUP_WARNING}</p>
            })}
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
        }
        .into_any()
    });

    let confirm_view = move || {
        pending.get().map(|d| {
            let folder = store
                .config(config_id)
                .map(|c| c.display_name)
                .unwrap_or_default();
            view! {
                <PhoneConfirmSheet
                    title=CLEANUP_CONFIRM_TITLE
                    body=phone_cleanup_confirm_body(&folder, d)
                    confirm_label=CLEANUP_CONFIRM_LABEL
                    destructive=true
                    busy=saving
                    on_confirm=Callback::new(move |()| save(CleanupType::DaysAfterLastBackup(d)))
                    on_cancel=Callback::new(move |()| pending.set(None))
                />
            }
        })
    };

    view! {
        <section class="mob-screen" data-testid="mobile-folder-cleanup-screen">
            <ScreenHeader title=FOLDER_ROW_CLEANUP can_go_back=true />
            <div class="mob-content">{body}</div>
            <div class="mob-screen-actions">
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-cleanup-save"
                    disabled=move || saving.get()
                    on:click=on_save
                >
                    {move || if saving.get() { SAVE_BUSY } else { SAVE_LABEL }}
                </button>
            </div>
            {confirm_view}
        </section>
    }
    .into_any()
}

/// The folder's exclusion rules, read-only on the phone, with a preview of
/// what they leave out (wireframe 24).
#[component]
pub fn FolderExclusionsScreen(config_id: Uuid) -> impl IntoView {
    let Some((store, _)) = context() else {
        return ().into_any();
    };
    let previewing = RwSignal::new(false);
    let preview = RwSignal::new(None::<Result<PreviewBackupExclusionsResponse, String>>);
    let on_preview = move |_| {
        let Some(config) = store.config(config_id) else {
            return;
        };
        previewing.set(true);
        spawn_local(async move {
            let result = preview_exclusions(config.source_directory, config.exclusion_config).await;
            let _ = preview.try_set(Some(result));
            let _ = previewing.try_set(false);
        });
    };
    let body = with_config(store, config_id, move |config| {
        view! {
            <p class="mob-card">{exclusions_label(&config)}</p>
            <p class="mob-hint">{EXCLUSIONS_READ_ONLY}</p>
            <button
                type="button"
                class="mob-btn mob-btn-secondary"
                data-testid="mobile-exclusions-preview"
                disabled=move || previewing.get()
                on:click=on_preview
            >
                {move || if previewing.get() { EXCLUSIONS_PREVIEW_BUSY } else { EXCLUSIONS_PREVIEW }}
            </button>
            {move || preview.get().map(|result| match result {
                Ok(p) => view! {
                    <div class="mob-card" data-testid="mobile-exclusions-result">
                        <p class="mob-card-title">
                            {exclusions_preview_counts(p.included_files as u64, p.excluded_files as u64)}
                        </p>
                        {(!p.sample_excluded_files.is_empty()).then(|| view! {
                            <p class="mob-label">{EXCLUSIONS_SAMPLE_HEAD}</p>
                        })}
                        <ul class="mob-list">
                            {p.sample_excluded_files
                                .iter()
                                .map(|f| view! { <li class="mob-row-detail">{file_name(&f.path).to_string()}</li> })
                                .collect_view()}
                        </ul>
                        {p.errors.iter().map(|e| view! { <p class="mob-hint">{e.clone()}</p> }).collect_view()}
                    </div>
                }
                .into_any(),
                Err(message) => view! { <FlowError message=message /> }.into_any(),
            })}
        }
        .into_any()
    });
    view! {
        <section class="mob-screen" data-testid="mobile-folder-exclusions-screen">
            <ScreenHeader title=FOLDER_ROW_EXCLUSIONS can_go_back=true />
            <div class="mob-content">{body}</div>
        </section>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::common::{Base64EncryptedData, EncryptionAlgorithm};
    use api_types::remote_storage::RemoteStorageType;

    /// A folder with `name`.
    fn config(name: &str) -> DecryptedBackupConfigWithRemoteStorage {
        DecryptedBackupConfigWithRemoteStorage {
            storage_id: Uuid::now_v7(),
            source_directory: "/storage/emulated/0/DCIM".into(),
            config_id: Uuid::now_v7(),
            display_name: name.into(),
            storage_type: RemoteStorageType::Aws,
            config: Base64EncryptedData {
                nonce: String::new(),
                ciphertext: String::new(),
                algorithm: EncryptionAlgorithm::Aes256Gcm,
            },
            local_device_id: None,
            physical_device_id: None,
            is_active: true,
            cleanup_type: CleanupType::NoCleanup,
            exclusion_config: Default::default(),
        }
    }

    /// A saved change lands on the right folder only; a folder that left
    /// the list is reported, not invented.
    #[test]
    fn patch_changes_only_the_named_folder() {
        let mut list = vec![config("A"), config("B")];
        let b = list[1].config_id;
        assert!(patch_config(&mut list, b, |c| c.display_name = "Bee".into()));
        assert_eq!(list[0].display_name, "A");
        assert_eq!(list[1].display_name, "Bee");
        assert!(!patch_config(&mut list, Uuid::now_v7(), |c| c.is_active = false));
        assert!(list.iter().all(|c| c.is_active));
    }

    /// "Never" ignores the days; "after" needs 1 to 3650 days, with the
    /// desktop's messages for anything else (never a silent default).
    #[test]
    fn cleanup_choice_validates_the_days() {
        assert_eq!(cleanup_choice(false, "abc"), Ok(CleanupType::NoCleanup));
        assert_eq!(
            cleanup_choice(true, " 7 "),
            Ok(CleanupType::DaysAfterLastBackup(7))
        );
        assert!(cleanup_choice(true, "").is_err());
        assert!(cleanup_choice(true, "0").is_err());
        assert!(cleanup_choice(true, "3651").is_err());
        assert!(cleanup_choice(true, "1.5").is_err());
    }

    /// A rename trims the name and refuses a blank one.
    #[test]
    fn rename_trims_and_rejects_blank() {
        assert_eq!(rename_value("  Photos "), Ok("Photos".to_string()));
        assert_eq!(rename_value("   "), Err(ADD_FOLDER_NAME_REQUIRED));
    }

    /// With no rules the row says so instead of an empty label.
    #[test]
    fn no_exclusions_says_so() {
        assert_eq!(exclusions_label(&config("A")), EXCLUSIONS_NONE);
    }
}
