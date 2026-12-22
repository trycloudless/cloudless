use crate::components::common::{TauriClientError, tauri_invoke, tauri_invoke_no_args};
use crate::state::*;
use api_types::remote_storage::{
    ListRemoteStoragesResponse, RemoteStorageStatus, RemoteStorageSummary,
};
use api_types::restore_job::{OverwriteBehavior, RestoreDestination};
use leptos::prelude::*;
use serde::Serialize;
use shared_ui::dialog::Modal;
use shared_ui::display::ErrorAlert;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

#[derive(Debug, Clone, Serialize)]
struct RestoreFileSelectionDto {
    pub version_id: Uuid,
    pub file_path: String,
    pub size: i64,
    pub version: u32,
}

#[derive(Debug, Clone, Serialize)]
struct StartRestoreRequest {
    pub config_id: Uuid,
    pub file_selections: Vec<RestoreFileSelectionDto>,
    pub destination: RestoreDestination,
    pub overwrite_behavior: OverwriteBehavior,
}

/// Information about a file version selected for restore.
#[derive(Debug, Clone)]
pub struct RestoreSelection {
    pub version_id: Uuid,
    pub file_path: String,
    pub size: i64,
    pub version: u32,
}

/// Default (destination, "if file exists") choices when the restore modal opens
/// (UX-SAFE-08 / D7a).
///
/// The conflict policy is always "keep_both": restoring must never silently replace
/// a file the user has now. On this device the destination stays the original
/// location; for another device's backup "Original location" is not offered (the
/// paths belong to that machine), so the Downloads folder is the default.
pub(crate) fn default_restore_options(is_current_device: bool) -> (&'static str, &'static str) {
    let destination = if is_current_device {
        "original"
    } else {
        "download"
    };
    (destination, "keep_both")
}

/// DOM id of the modal's error message, referenced by `aria-describedby` on the
/// custom-path field when that field is the cause of the error.
const RESTORE_ERROR_ID: &str = "restore-modal-error";

/// Shown in the restore dialog while another restore runs (UX-FILES-01). The app
/// runs one restore at a time; the backend refuses a second one too.
pub(crate) const RESTORE_RUNNING_NOTE: &str =
    "A restore is already running. Wait for it to finish or cancel it before starting another.";

/// Whether the dialog may start a restore: not while one is already running
/// (`rp.is_running`) and not while this dialog's own start request is in flight.
pub(crate) fn can_start_restore(rp: &RestoreProgress, submitting: bool) -> bool {
    !rp.is_running && !submitting
}

/// The "if the file exists" policy for a choice key of the restore dialogs:
/// "keep_both", "skip", anything else means overwrite. Shared by the desktop
/// dialog and the phone restore sheet so both send the same policy.
pub(crate) fn overwrite_behavior_for(choice: &str) -> OverwriteBehavior {
    match choice {
        "keep_both" => OverwriteBehavior::KeepBoth,
        "skip" => OverwriteBehavior::SkipIfExists,
        _ => OverwriteBehavior::Overwrite,
    }
}

/// Progress state right after a restore of `total_files` files was accepted:
/// running, "Starting...", and nothing left over from the previous restore.
pub(crate) fn restore_started_progress(total_files: usize) -> RestoreProgress {
    RestoreProgress {
        is_running: true,
        phase: "Starting...".to_string(),
        total_files,
        ..RestoreProgress::default()
    }
}

/// Ask the Rust side to start restoring `selections` of `config_id` to
/// `destination`. Shared by the desktop dialog and the phone restore sheet; the
/// caller shows the error and sets the progress state on success.
pub(crate) async fn request_start_restore(
    config_id: Uuid,
    selections: &[RestoreSelection],
    destination: RestoreDestination,
    overwrite_behavior: OverwriteBehavior,
) -> Result<(), TauriClientError> {
    let req = StartRestoreRequest {
        config_id,
        file_selections: selections
            .iter()
            .map(|s| RestoreFileSelectionDto {
                version_id: s.version_id,
                file_path: s.file_path.clone(),
                size: s.size,
                version: s.version,
            })
            .collect(),
        destination,
        overwrite_behavior,
    };
    tauri_invoke::<_, ()>("start_restore_command", "request", req).await
}

/// Two-step restore dialog: choose destination and conflict policy, then confirm.
/// Built on the shared accessible `Modal` (UX-A11Y-01). Closing (X, Escape,
/// backdrop or Cancel) calls `on_close(false)`; a started restore calls `on_close(true)`.
#[component]
pub fn RestoreModal(
    config_id: Uuid,
    selections: Vec<RestoreSelection>,
    is_current_device: bool,
    /// Called with `true` when the restore job successfully starts, `false` when dismissed.
    on_close: Callback<bool>,
) -> impl IntoView {
    let Some((restore_progress, set_restore_progress)) = use_context::<RestoreProgressSignal>()
    else {
        leptos::logging::error!("RestoreModal: RestoreProgressSignal context missing");
        return ().into_any();
    };
    let (error, set_error) = signal(Option::<String>::None);
    let (submitting, set_submitting) = signal(false);
    let (confirming, set_confirming) = signal(false);
    let (default_dest, default_overwrite) = default_restore_options(is_current_device);
    let (destination, set_destination) = signal(default_dest.to_string());
    let (custom_path, set_custom_path) = signal(String::new());
    let (remote_storages, set_remote_storages) = signal(Vec::<RemoteStorageSummary>::new());
    let (selected_storage_id, set_selected_storage_id) = signal(String::new());
    let (overwrite, set_overwrite) = signal(default_overwrite.to_string());
    // Failure to list storages only matters for the "Configured storage" choice,
    // so it is shown there (UX-FAIL-01) instead of blocking the whole dialog.
    let (storages_error, set_storages_error) = signal(Option::<String>::None);

    let total_files = selections.len();
    let total_size: i64 = selections.iter().map(|s| s.size).sum();
    // StoredValue (Copy) so the portal children closure can be re-run.
    let total_size_str = StoredValue::new(format_bytes(total_size as u64));

    // Stored once for reuse across reactive closures.
    let stored_selections = StoredValue::new(selections);

    Effect::new(move |_| {
        spawn_local(async move {
            match tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages").await {
                Ok(resp) => {
                    let active = resp
                        .list
                        .into_iter()
                        // Only storages this version can write to: active, and of a
                        // known type (a type added later can't be opened here).
                        .filter(|s| {
                            s.status == RemoteStorageStatus::Active && s.storage_type.is_supported()
                        })
                        .collect::<Vec<_>>();
                    if selected_storage_id.get_untracked().is_empty()
                        && let Some(first) = active.first()
                    {
                        let _ = set_selected_storage_id.try_set(first.id.to_string());
                    }
                    let _ = set_storages_error.try_set(None);
                    let _ = set_remote_storages.try_set(active);
                }
                Err(e) => {
                    leptos::logging::error!("RestoreModal: list_remote_storages failed: {}", e);
                    let _ = set_storages_error.try_set(Some(format!(
                        "Couldn't load your storages. {}",
                        e.user_message()
                    )));
                }
            }
        });
    });

    // The custom-path field is the cause of the current error (it was left empty).
    let custom_path_invalid = move || {
        error.get().is_some()
            && destination.get() == "custom"
            && custom_path.get().trim().is_empty()
    };

    // Another restore is running: both steps' buttons are disabled and a note says why.
    let restore_busy = move || restore_progress.with(|rp| rp.is_running);

    let do_restore = move || {
        if !restore_progress.with_untracked(|rp| can_start_restore(rp, submitting.get_untracked()))
        {
            return;
        }
        set_submitting.set(true);
        set_error.set(None);

        let dest = match destination.get_untracked().as_str() {
            "download" => RestoreDestination::DownloadFolder,
            "custom" => RestoreDestination::CustomPath(custom_path.get_untracked()),
            "configured_storage" => match Uuid::parse_str(&selected_storage_id.get_untracked()) {
                Ok(storage_id) => RestoreDestination::RemoteStorage { storage_id },
                Err(_) => {
                    set_error.set(Some(
                        "Please select a configured storage destination.".to_string(),
                    ));
                    set_submitting.set(false);
                    return;
                }
            },
            _ => RestoreDestination::OriginalPath,
        };

        let overwrite_behavior = overwrite_behavior_for(&overwrite.get_untracked());
        let selections = stored_selections.get_value();

        let set_rp = set_restore_progress;

        spawn_local(async move {
            match request_start_restore(config_id, &selections, dest, overwrite_behavior).await {
                Ok(_) => {
                    // Start from a clean slate so the previous outcome and counts
                    // don't show while the new restore runs.
                    set_rp.update(|rp| *rp = restore_started_progress(total_files));
                    on_close.run(true);
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(format!(
                        "Couldn't start the restore. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = set_submitting.try_set(false);
        });
    };

    view! {
        <Modal
            on_close=Callback::new(move |()| on_close.run(false))
            title="Restore Files"
            close_on_backdrop=true
            max_width="max-w-md"
        >

                {move || restore_busy().then(|| view! {
                    <p class="mb-4 p-3 rounded-xl bg-warning-tint border border-warning-border text-sm text-text" role="status" data-testid="restore-running-note">
                        {RESTORE_RUNNING_NOTE}
                    </p>
                })}
                {move || {
                    if confirming.get() {
                        // ── Phase 2: Confirmation Summary ──
                        let dest_label = match destination.get().as_str() {
                            "download" => "Downloads folder".to_string(),
                            "custom" => {
                                let p = custom_path.get();
                                if p.is_empty() { "Custom path".to_string() } else { p }
                            }
                            "configured_storage" => {
                                let selected = selected_storage_id.get();
                                remote_storages
                                    .get()
                                    .iter()
                                    .find(|s| s.id.to_string() == selected)
                                    .map(|s| format!("{} / cloudless-restored", s.name))
                                    .unwrap_or_else(|| "Configured storage / cloudless-restored".to_string())
                            }
                            _ => "Original location".to_string(),
                        };
                        let overwrite_label = match overwrite.get().as_str() {
                            "keep_both" => "Keep both (rename new)",
                            "skip" => "Skip existing",
                            _ => "Overwrite",
                        };
                        let is_overwrite = overwrite.get() == "overwrite";
                        let is_configured_storage = destination.get() == "configured_storage";
                        let total_size_str = total_size_str.get_value();

                        view! {
                            <form on:submit=move |ev: leptos::ev::SubmitEvent| {
                                ev.prevent_default();
                                do_restore();
                            }>
                                <div class="space-y-4">
                                    <p class="text-base font-semibold">"Confirm Restore"</p>
                                    // Summary rows
                                    <div class="space-y-3">
                                        <div class="flex justify-between py-2 border-b border-border">
                                            <span class="text-sm text-text-secondary">"Files"</span>
                                            <span class="text-sm font-medium">
                                                {format!("{} file{}", total_files, if total_files != 1 { "s" } else { "" })}
                                            </span>
                                        </div>
                                        <div class="flex justify-between py-2 border-b border-border">
                                            <span class="text-sm text-text-secondary">"Total size"</span>
                                            <span class="text-sm font-medium">{total_size_str}</span>
                                        </div>
                                        <div class="flex justify-between py-2 border-b border-border">
                                            <span class="text-sm text-text-secondary">"Destination"</span>
                                            <span class="text-sm font-medium truncate ml-4 text-right">{dest_label}</span>
                                        </div>
                                        <div class="flex justify-between py-2 border-b border-border">
                                            <span class="text-sm text-text-secondary">"If file exists"</span>
                                            <span class="text-sm font-medium">{overwrite_label}</span>
                                        </div>
                                    </div>

                                    // Warning for overwrite mode
                                    {if is_overwrite {
                                        view! {
                                            <div class="flex items-start gap-2 p-3 bg-warning-tint border border-warning-tint rounded-xl">
                                                <svg class="w-4 h-4 text-warning flex-shrink-0 mt-0.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                                    <path d="M10.29 3.86L1.82 18a2 2 0 001.71 3h16.94a2 2 0 001.71-3L13.71 3.86a2 2 0 00-3.42 0z"/>
                                                    <line x1="12" y1="9" x2="12" y2="13"/>
                                                    <line x1="12" y1="17" x2="12.01" y2="17"/>
                                                </svg>
                                                <p class="text-xs text-warning">"Existing files at the destination will be overwritten. This cannot be undone."</p>
                                            </div>
                                        }.into_any()
                                    } else {
                                        ().into_any()
                                    }}

                                    {if is_configured_storage {
                                        view! {
                                            <div class="flex items-start gap-2 p-3 bg-primary-tint border border-primary-glow rounded-xl">
                                                <p class="text-xs text-primary">"Restored files will be written as normal files to the selected storage under cloudless-restored. CloudLess decrypts locally; the CloudLess server cannot read the files."</p>
                                            </div>
                                        }.into_any()
                                    } else {
                                        ().into_any()
                                    }}

                                    // Error
                                    {move || error.get().map(|e| view! {
                                        <ErrorAlert message=e class="mb-0" id=RESTORE_ERROR_ID />
                                    })}
                                </div>

                                // Footer
                                <div class="flex justify-end gap-3 pt-5 mt-5 border-t border-border">
                                    <button
                                        type="button"
                                        class="px-4 py-2 rounded-xl text-sm font-medium border border-border hover:bg-bg transition-all"
                                        on:click=move |_| set_confirming.set(false)
                                    >
                                        "Back"
                                    </button>
                                    <button
                                        type="submit"
                                        data-testid="confirm-restore-button"
                                        class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50 disabled:cursor-not-allowed"
                                        disabled=move || restore_progress.with(|rp| !can_start_restore(rp, submitting.get()))
                                    >
                                        {move || if submitting.get() { "Restoring..." } else { "Confirm & Restore" }}
                                    </button>
                                </div>
                            </form>
                        }.into_any()
                    } else {
                        // ── Phase 1: Configuration Form ──
                        let total_size_str = total_size_str.get_value();

                        view! {
                            <form on:submit=move |ev: leptos::ev::SubmitEvent| {
                                ev.prevent_default();
                                // Validate custom path if selected
                                if destination.get_untracked() == "custom" && custom_path.get_untracked().is_empty() {
                                    set_error.set(Some("Please select a custom destination path.".to_string()));
                                    return;
                                }
                                if destination.get_untracked() == "configured_storage" && selected_storage_id.get_untracked().is_empty() {
                                    set_error.set(Some("Please select a configured storage destination.".to_string()));
                                    return;
                                }
                                set_error.set(None);
                                set_confirming.set(true);
                            }>
                                <div class="space-y-5">
                                    // Summary
                                    <div class="bg-bg/50 rounded-xl p-3">
                                        <div class="text-sm text-text-secondary mb-1">"Selected"</div>
                                        <div class="text-sm font-medium">
                                            {format!("{} file{}, {}", total_files, if total_files != 1 { "s" } else { "" }, total_size_str)}
                                        </div>
                                    </div>

                                    // Destination
                                    <fieldset>
                                        <legend class="block text-sm font-medium mb-2">"Destination"</legend>
                                        <div class="space-y-2">
                                            {if is_current_device {
                                                view! {
                                                    <label class="flex items-center gap-2 cursor-pointer">
                                                        <input
                                                            type="radio"
                                                            name="destination"
                                                            value="original"
                                                            checked=move || destination.get() == "original"
                                                            on:change=move |_| set_destination.set("original".to_string())
                                                            class="accent-primary"
                                                        />
                                                        <span class="text-sm">"Original location"</span>
                                                    </label>
                                                }.into_any()
                                            } else {
                                                ().into_any()
                                            }}
                                            <label class="flex items-center gap-2 cursor-pointer">
                                                <input
                                                    type="radio"
                                                    name="destination"
                                                    value="download"
                                                    checked=move || destination.get() == "download"
                                                    on:change=move |_| set_destination.set("download".to_string())
                                                    class="accent-primary"
                                                />
                                                <span class="text-sm">"Downloads folder"</span>
                                            </label>
                                            <label class="flex items-center gap-2 cursor-pointer">
                                                <input
                                                    type="radio"
                                                    name="destination"
                                                    value="custom"
                                                    checked=move || destination.get() == "custom"
                                                    on:change=move |_| set_destination.set("custom".to_string())
                                                    class="accent-primary"
                                                />
                                                <span class="text-sm">"Custom path"</span>
                                            </label>
                                            <label class="flex items-center gap-2 cursor-pointer">
                                                <input
                                                    type="radio"
                                                    name="destination"
                                                    value="configured_storage"
                                                    checked=move || destination.get() == "configured_storage"
                                                    on:change=move |_| set_destination.set("configured_storage".to_string())
                                                    class="accent-primary"
                                                />
                                                <span class="text-sm">"Configured storage"</span>
                                            </label>
                                            {move || {
                                                if destination.get() == "custom" {
                                                    view! {
                                                        <div class="flex gap-2 mt-1">
                                                            <input
                                                                type="text"
                                                                placeholder="/path/to/restore"
                                                                aria-label="Custom restore path"
                                                                aria-invalid=move || custom_path_invalid().then_some("true")
                                                                aria-describedby=move || custom_path_invalid().then_some(RESTORE_ERROR_ID)
                                                                class="flex-1 px-3 py-2 bg-input border border-border rounded-xl text-sm focus:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                                                                prop:value=move || custom_path.get()
                                                                on:input=move |ev| set_custom_path.set(event_target_value(&ev))
                                                            />
                                                            <button
                                                                type="button"
                                                                class="flex-shrink-0 px-3 py-2 bg-primary-tint border border-primary-glow rounded-xl text-primary text-sm font-medium hover:bg-primary-tint transition-all"
                                                                on:click=move |_| {
                                                                    spawn_local(async move {
                                                                        match tauri_invoke_no_args::<Option<String>>("pick_directory").await {
                                                                            Ok(Some(path)) => {
                                                                                let _ = set_custom_path.try_set(path);
                                                                            }
                                                                            // The user closed the picker without choosing.
                                                                            Ok(None) => {}
                                                                            Err(e) => {
                                                                                let _ = set_error.try_set(Some(format!(
                                                                                    "Couldn't open the folder picker. {}",
                                                                                    e.user_message()
                                                                                )));
                                                                            }
                                                                        }
                                                                    });
                                                                }
                                                            >
                                                                "Browse"
                                                            </button>
                                                        </div>
                                                    }.into_any()
                                                } else {
                                                    ().into_any()
                                                }
                                            }}
                                            {move || {
                                                if destination.get() == "configured_storage" {
                                                    let storages = remote_storages.get();
                                                    view! {
                                                        <div class="space-y-2 mt-1">
                                                            {move || storages_error.get().map(|e| view! {
                                                                <ErrorAlert message=e class="mb-0" />
                                                            })}
                                                            <select
                                                                aria-label="Storage to restore to"
                                                                class="w-full px-3 py-2 bg-input border border-border rounded-xl text-sm text-text-primary focus:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                                                                prop:value=move || selected_storage_id.get()
                                                                on:change=move |ev| set_selected_storage_id.set(event_target_value(&ev))
                                                            >
                                                                {storages.iter().map(|storage| {
                                                                    let id = storage.id.to_string();
                                                                    let label = format!("{} ({})", storage.name, storage.storage_type);
                                                                    view! {
                                                                        <option value=id>{label}</option>
                                                                    }
                                                                }).collect_view()}
                                                            </select>
                                                            <p class="text-xs text-text-secondary">
                                                                "Restored files will be written as normal files under cloudless-restored."
                                                            </p>
                                                        </div>
                                                    }.into_any()
                                                } else {
                                                    ().into_any()
                                                }
                                            }}
                                        </div>
                                    </fieldset>

                                    // Overwrite behavior
                                    <fieldset>
                                        <legend class="block text-sm font-medium mb-2">"If file exists"</legend>
                                        <div class="space-y-2">
                                            <label class="flex items-center gap-2 cursor-pointer">
                                                <input
                                                    type="radio"
                                                    name="overwrite"
                                                    value="overwrite"
                                                    checked=move || overwrite.get() == "overwrite"
                                                    on:change=move |_| set_overwrite.set("overwrite".to_string())
                                                    class="accent-primary"
                                                />
                                                <span class="text-sm">"Overwrite"</span>
                                            </label>
                                            <label class="flex items-center gap-2 cursor-pointer">
                                                <input
                                                    type="radio"
                                                    name="overwrite"
                                                    value="keep_both"
                                                    checked=move || overwrite.get() == "keep_both"
                                                    on:change=move |_| set_overwrite.set("keep_both".to_string())
                                                    class="accent-primary"
                                                />
                                                <span class="text-sm">"Keep both (rename new)"</span>
                                            </label>
                                            <label class="flex items-center gap-2 cursor-pointer">
                                                <input
                                                    type="radio"
                                                    name="overwrite"
                                                    value="skip"
                                                    checked=move || overwrite.get() == "skip"
                                                    on:change=move |_| set_overwrite.set("skip".to_string())
                                                    class="accent-primary"
                                                />
                                                <span class="text-sm">"Skip existing"</span>
                                            </label>
                                        </div>
                                        // Inline warning when overwrite is selected
                                        {move || (overwrite.get() == "overwrite").then(|| view! {
                                            <div class="flex items-start gap-2 p-2.5 mt-2 bg-warning-tint border border-warning-tint rounded-lg">
                                                <svg class="w-3.5 h-3.5 text-warning flex-shrink-0 mt-0.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                                    <path d="M10.29 3.86L1.82 18a2 2 0 001.71 3h16.94a2 2 0 001.71-3L13.71 3.86a2 2 0 00-3.42 0z"/>
                                                    <line x1="12" y1="9" x2="12" y2="13"/>
                                                    <line x1="12" y1="17" x2="12.01" y2="17"/>
                                                </svg>
                                                <p class="text-xs text-warning">"Existing files at the destination will be overwritten. This cannot be undone."</p>
                                            </div>
                                        })}
                                    </fieldset>

                                    // Error
                                    {move || error.get().map(|e| view! {
                                        <ErrorAlert message=e class="mb-0" id=RESTORE_ERROR_ID />
                                    })}
                                </div>

                                // Footer
                                <div class="flex justify-end gap-3 pt-5 mt-5 border-t border-border">
                                    <button
                                        type="button"
                                        class="px-4 py-2 rounded-xl text-sm font-medium border border-border hover:bg-bg transition-all"
                                        on:click=move |_| on_close.run(false)
                                    >
                                        "Cancel"
                                    </button>
                                    <button
                                        type="submit"
                                        data-testid="review-restore-button"
                                        class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50 disabled:cursor-not-allowed"
                                        disabled=restore_busy
                                    >
                                        "Review & Restore"
                                    </button>
                                </div>
                            </form>
                        }.into_any()
                    }
                }}
        </Modal>
    }
    .into_any()
}

fn format_bytes(bytes: u64) -> String {
    shared_ui::utils::format_bytes(bytes)
}

#[cfg(test)]
mod tests {
    /// UX-FILES-01: a restore can't be started from the dialog while another runs
    /// or while this dialog's own start request is still in flight.
    #[test]
    fn restore_cannot_start_while_one_is_running() {
        use super::{RestoreProgress, can_start_restore};
        let idle = RestoreProgress::default();
        assert!(can_start_restore(&idle, false), "nothing running: allowed");
        assert!(
            !can_start_restore(&idle, true),
            "own request in flight: blocked"
        );
        let running = RestoreProgress {
            is_running: true,
            ..RestoreProgress::default()
        };
        assert!(
            !can_start_restore(&running, false),
            "another restore running: blocked"
        );
        assert!(super::RESTORE_RUNNING_NOTE.contains("already running"));
    }

    use super::*;

    /// On this device the restore goes back to where the file came from, but an
    /// existing file there is kept and the restored copy is renamed (D7a): the old
    /// default "overwrite" could silently destroy the user's current file.
    #[test]
    fn current_device_defaults_to_original_location_and_keep_both() {
        assert_eq!(default_restore_options(true), ("original", "keep_both"));
    }

    /// Another device's paths don't exist here, so "Original location" is not even
    /// offered; the default is the Downloads folder, still with Keep both.
    #[test]
    fn other_device_defaults_to_downloads_and_keep_both() {
        assert_eq!(default_restore_options(false), ("download", "keep_both"));
    }

    /// Whatever the device, the conflict policy never defaults to overwrite.
    #[test]
    fn default_policy_is_never_overwrite() {
        for current in [true, false] {
            assert_ne!(default_restore_options(current).1, "overwrite");
        }
    }

    /// The choice keys the dialogs use map to the policies the engine knows;
    /// an unknown key falls back to Overwrite, as the desktop dialog always did.
    #[test]
    fn overwrite_choice_keys_map_to_policies() {
        assert_eq!(
            overwrite_behavior_for("keep_both"),
            OverwriteBehavior::KeepBoth
        );
        assert_eq!(
            overwrite_behavior_for("skip"),
            OverwriteBehavior::SkipIfExists
        );
        assert_eq!(
            overwrite_behavior_for("overwrite"),
            OverwriteBehavior::Overwrite
        );
    }

    /// A started restore shows as running from a clean slate: no outcome or
    /// counts from the previous restore leak into the new one.
    #[test]
    fn started_progress_is_running_and_clean() {
        let rp = restore_started_progress(4);
        assert!(rp.is_running);
        assert_eq!(rp.phase, "Starting...");
        assert_eq!(rp.total_files, 4);
        assert_eq!(rp.completed_files, 0);
        assert!(rp.outcome.is_none());
        assert!(!rp.seen_on_files);
    }
}
