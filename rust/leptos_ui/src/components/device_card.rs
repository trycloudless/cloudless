//! How a computer (device) is shown to the user (DEV-1).
//!
//! One card for the desktop device step ("which computer does this replace?") and
//! Settings › Devices, plus the small text rules the Files view uses to label other
//! computers' folders. The rules are plain functions so they are unit-tested
//! natively; dates are formatted by the caller (formatting needs the browser's
//! time zone).

use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use api_types::local_device::{DeviceSummary, ReplaceLocalDeviceResponse};
use leptos::prelude::*;
use serde::Serialize;
use shared_ui::dialog::Modal;
use shared_ui::display::ErrorAlert;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::{
    TauriClientError, copy_to_clipboard, format_local_date, masked_uuid, tauri_invoke_with_args,
};

/// The name to show for a computer: its display name, or "Unnamed <platform>
/// computer" when it has none (never the raw machine id).
pub fn device_name(display_name: Option<&str>, platform: &str) -> String {
    match display_name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => name.to_string(),
        None => format!("Unnamed {platform} computer"),
    }
}

/// "Replaced on <date>" for a retired computer, `None` for an active one.
/// `retired_on` is the already formatted retirement date, if any.
pub fn replaced_on_text(retired_on: Option<&str>) -> Option<String> {
    retired_on.map(|date| format!("Replaced on {date}"))
}

/// "Last backup <date>" or "No backups yet" (D7: tells two computers with the
/// same name apart). `last_backup_on` is the already formatted date, if any.
pub fn last_backup_text(last_backup_on: Option<&str>) -> String {
    match last_backup_on {
        Some(date) => format!("Last backup {date}"),
        None => "No backups yet".to_string(),
    }
}

/// The device a folder (backup config) belongs to, looked up in the account's
/// device list.
pub fn folder_device<'a>(
    config: &DecryptedBackupConfigWithRemoteStorage,
    devices: &'a [DeviceSummary],
) -> Option<&'a DeviceSummary> {
    let id: Uuid = config.local_device_id?;
    devices.iter().find(|d| d.id == id)
}

/// Shown for a folder's computer when it isn't in the account's device list
/// (for example while the list is loading or if it couldn't be loaded).
pub const UNKNOWN_COMPUTER: &str = "Unknown computer";

/// The name to show for a folder's computer, given the device found for it (see
/// [`folder_device`]): the device's name via [`device_name`], or
/// [`UNKNOWN_COMPUTER`] when there is no device. Never the raw machine id. Used
/// wherever a folder is labelled with its computer (Backup page, Settings ›
/// Backups, reports) so they all show the same name.
pub fn device_label(device: Option<&DeviceSummary>) -> String {
    match device {
        Some(d) => device_name(d.display_name.as_deref(), &d.platform),
        None => UNKNOWN_COMPUTER.to_string(),
    }
}

/// [`device_label`] for a folder, looked up in the account's device list.
pub fn folder_device_name(
    config: &DecryptedBackupConfigWithRemoteStorage,
    devices: &[DeviceSummary],
) -> String {
    device_label(folder_device(config, devices))
}

/// Label for a folder card in the Files view (fixes checklist G10): the name of
/// the computer it came from, plus "(replaced)" for a replaced computer. `None`
/// for this computer's own folders (they carry the "This device" badge instead)
/// and when the device is unknown.
pub fn folder_device_label(device: Option<&DeviceSummary>, is_current: bool) -> Option<String> {
    if is_current {
        return None;
    }
    let device = device?;
    let name = device_name(device.display_name.as_deref(), &device.platform);
    Some(if device.retired_at.is_some() {
        format!("{name} (replaced)")
    } else {
        name
    })
}

/// Whether the Files view lists a folder. Paused folders are normally hidden, but
/// replacing a computer pauses all of its folders, and those must stay visible so
/// their files can be restored. When the device list couldn't be loaded
/// (`devices_known == false`) paused folders are shown too: hiding a folder the
/// user may need to restore is worse than showing one they paused.
pub fn show_folder_in_files(
    config: &DecryptedBackupConfigWithRemoteStorage,
    device: Option<&DeviceSummary>,
    devices_known: bool,
) -> bool {
    config.is_active || !devices_known || device.is_some_and(|d| d.retired_at.is_some())
}

/// Title of the replace confirmation dialog.
pub fn replace_confirm_title(old_name: &str) -> String {
    format!("Replace {old_name} with this computer?")
}

/// What replacing a computer does, shown in the confirmation dialog before the
/// user commits (plan option A). How often a computer may be replaced is a
/// server capability (`replace_cooldown_days`), so no number is hard-coded here;
/// if the server refuses, its own message says when the next replace is allowed.
pub fn replace_consequences_text(old_name: &str) -> String {
    format!(
        "{old_name} will stop backing up and its folders will be paused. Its backups are \
         kept, and you can restore its files from this computer. Your plan may limit how \
         often a computer can be replaced."
    )
}

/// The "This computer was replaced" headline (DEV-1, a retired computer comes
/// back). `replaced_on` is the formatted retirement date.
pub fn retired_headline(replaced_by: Option<&str>, replaced_on: Option<&str>) -> String {
    match (replaced_by, replaced_on) {
        (Some(name), Some(date)) => format!("This computer was replaced by {name} on {date}."),
        (Some(name), None) => format!("This computer was replaced by {name}."),
        (None, Some(date)) => format!("This computer was replaced on {date}."),
        (None, None) => "This computer was replaced by another computer.".to_string(),
    }
}

/// Arguments of the Tauri `replace_device` command (snake_case names).
#[derive(Serialize)]
struct ReplaceDeviceArgs {
    replaced_device_id: Uuid,
    display_name: String,
}

/// Replaces the device `replaced_device_id` with this one, which gets (or
/// keeps) `display_name`. The server checks the replace cooldown and refuses
/// with its own message, which callers show unchanged. Shared by the desktop
/// dialog and the phone confirm sheet.
pub async fn replace_device(
    replaced_device_id: Uuid,
    display_name: String,
) -> Result<ReplaceLocalDeviceResponse, TauriClientError> {
    let args = ReplaceDeviceArgs {
        replaced_device_id,
        display_name,
    };
    tauri_invoke_with_args::<_, ReplaceLocalDeviceResponse>("replace_device", &args).await
}

/// Confirmation dialog for "replace `replaced` with this computer" (DEV-1). On
/// Confirm it calls the Tauri `replace_device` command and hands the result to
/// `on_replaced`; a failure (cooldown, a computer that's already active, an older
/// server that can't replace) is shown inside the dialog as the server worded it,
/// and the dialog stays open. Used by the desktop device step and Settings ›
/// Devices.
#[component]
pub fn ReplaceComputerDialog(
    /// The computer that stops backing up.
    replaced: DeviceSummary,
    /// The name this computer gets (or keeps).
    #[prop(into)]
    display_name: Signal<String>,
    /// Optional extra line (for example that the folders stay paused).
    #[prop(optional)]
    note: Option<&'static str>,
    on_replaced: Callback<ReplaceLocalDeviceResponse>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let old_name = device_name(replaced.display_name.as_deref(), &replaced.platform);
    let replaced_id = replaced.id;
    let (busy, set_busy) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);

    let on_confirm = move |_| {
        set_busy.set(true);
        set_error.set(None);
        let name = display_name.get_untracked();
        spawn_local(async move {
            match replace_device(replaced_id, name).await {
                Ok(response) => on_replaced.run(response),
                Err(e) => {
                    let _ = set_error.try_set(Some(e.ui_message("Couldn't replace the computer")));
                    let _ = set_busy.try_set(false);
                }
            }
        });
    };

    view! {
        <Modal on_close=on_cancel title=replace_confirm_title(&old_name) max_width="max-w-md">
            <p class="text-sm text-text-secondary mb-3">{replace_consequences_text(&old_name)}</p>
            {note.map(|n| view! { <p class="text-sm text-text-secondary mb-3">{n}</p> })}
            {move || error.get().map(|e| view! { <ErrorAlert message=e class="mb-4" /> })}
            <div class="flex items-center justify-end gap-3 pt-2">
                <button
                    type="button"
                    class="px-4 py-2 rounded-xl text-sm text-text-secondary border border-border hover:bg-bg transition-all disabled:opacity-50"
                    disabled=move || busy.get()
                    on:click=move |_| on_cancel.run(())
                >
                    "Cancel"
                </button>
                <button
                    type="button"
                    class="btn-gradient text-white px-6 py-2 rounded-xl font-semibold disabled:opacity-50 disabled:cursor-not-allowed"
                    data-testid="replace-computer-confirm"
                    disabled=move || busy.get()
                    on:click=on_confirm
                >
                    {move || if busy.get() { "Replacing\u{2026}" } else { "Replace computer" }}
                </button>
            </div>
        </Modal>
    }
}

/// A computer on the account: name, status badge, platform, short id (with a copy
/// button), when it was added and when it last backed up. `children` is an
/// optional action area under the details (for example "Replace with this
/// computer").
#[component]
pub fn DeviceCard(
    device: DeviceSummary,
    /// Highlight it as the computer the app is running on.
    #[prop(optional)]
    is_current: bool,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    let name = device_name(device.display_name.as_deref(), &device.platform);
    let replaced = replaced_on_text(device.retired_at.as_ref().map(format_local_date).as_deref());
    let added = format_local_date(&device.created_at);
    let last_backup = last_backup_text(
        device
            .last_backup_at
            .as_ref()
            .map(format_local_date)
            .as_deref(),
    );
    let full_id = device.id.to_string();
    let card_class = if is_current {
        "py-3 px-4 bg-primary-tint border border-primary-glow rounded-xl"
    } else {
        "py-3 px-4 bg-bg/30 border border-border rounded-xl"
    };

    view! {
        <div class=card_class data-testid="device-card">
            <div class="flex items-center justify-between">
                <div class="min-w-0">
                    <div class="flex items-center gap-2 flex-wrap">
                        <span class="font-medium text-sm" data-testid="device-card-name">{name}</span>
                        {if is_current {
                            view! {
                                <span class="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-medium bg-success-tint text-success">
                                    <span class="w-1.5 h-1.5 rounded-full bg-success"></span>
                                    "This device"
                                </span>
                            }.into_any()
                        } else {
                            ().into_any()
                        }}
                        {match replaced {
                            Some(text) => view! {
                                <span class="inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-medium bg-warning-tint text-warning" data-testid="device-card-replaced">
                                    {text}
                                </span>
                            }.into_any(),
                            None if !is_current => view! {
                                <span class="inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-medium bg-bg text-text-secondary">
                                    "Registered"
                                </span>
                            }.into_any(),
                            None => ().into_any(),
                        }}
                    </div>
                    <div class="flex items-center gap-1.5 text-xs text-text-secondary mt-0.5">
                        <span>{format!("{} \u{00b7} {}", device.platform, masked_uuid(&device.id))}</span>
                        <button
                            type="button"
                            class="text-text-secondary/60 hover:text-text-primary transition-colors"
                            title="Copy full device ID"
                            aria-label="Copy full device ID"
                            on:click=move |_| copy_to_clipboard(&full_id)
                        >
                            <svg class="w-3 h-3" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"/><path d="M5 15H4a2 2 0 01-2-2V4a2 2 0 012-2h9a2 2 0 012 2v1"/></svg>
                        </button>
                    </div>
                </div>
                <div class="text-right flex-shrink-0 ml-3">
                    <div class="text-xs text-text-secondary">"Added"</div>
                    <div class="text-xs font-medium">{added}</div>
                    <div class="text-xs text-text-secondary mt-1" data-testid="device-card-last-backup">{last_backup}</div>
                </div>
            </div>
            {children.map(|c| view! { <div class="mt-3">{c()}</div> })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    /// A device on the account; `retired` marks it as replaced.
    fn device(name: Option<&str>, retired: bool) -> DeviceSummary {
        DeviceSummary {
            id: Uuid::now_v7(),
            physical_device_id: "uid".into(),
            display_name: name.map(str::to_string),
            platform: "macos".into(),
            created_at: Utc::now(),
            retired_at: retired.then(Utc::now),
            replaced_by_device_id: None,
            last_backup_at: None,
        }
    }

    /// A folder belonging to `device_id`, active or paused.
    fn folder(device_id: Option<Uuid>, is_active: bool) -> DecryptedBackupConfigWithRemoteStorage {
        DecryptedBackupConfigWithRemoteStorage {
            storage_id: Uuid::nil(),
            source_directory: "/Users/me/Documents".into(),
            config_id: Uuid::nil(),
            display_name: "Documents".into(),
            storage_type: api_types::remote_storage::RemoteStorageType::Aws,
            config: api_types::common::Base64EncryptedData {
                nonce: String::new(),
                ciphertext: String::new(),
                algorithm: api_types::common::EncryptionAlgorithm::Aes256Gcm,
            },
            local_device_id: device_id,
            physical_device_id: None,
            is_active,
            cleanup_type: Default::default(),
            exclusion_config: Default::default(),
        }
    }

    /// Unnamed or blank-named computers get a readable fallback, never the
    /// machine id.
    #[test]
    fn device_name_falls_back_to_platform() {
        assert_eq!(device_name(Some("Studio"), "macos"), "Studio");
        assert_eq!(device_name(Some("  "), "macos"), "Unnamed macos computer");
        assert_eq!(device_name(None, "windows"), "Unnamed windows computer");
    }

    /// A folder is labelled with its computer's name, the platform fallback for
    /// an unnamed computer, and "Unknown computer" when its computer isn't in the
    /// device list. The folder's machine id is never used as the label.
    #[test]
    fn folder_device_name_uses_the_device_list() {
        let named = device(Some("Studio"), false);
        let unnamed = device(None, false);
        let devices = vec![named.clone(), unnamed.clone()];

        let mut on_named = folder(Some(named.id), true);
        on_named.physical_device_id = Some("ACF273F5-9C5A-5AFA-0000".into());
        assert_eq!(folder_device_name(&on_named, &devices), "Studio");

        let on_unnamed = folder(Some(unnamed.id), true);
        assert_eq!(
            folder_device_name(&on_unnamed, &devices),
            "Unnamed macos computer"
        );

        // Not in the list (or the list is empty): the fallback, not the id.
        assert_eq!(folder_device_name(&on_named, &[]), UNKNOWN_COMPUTER);
        let no_device = folder(None, true);
        assert_eq!(folder_device_name(&no_device, &devices), UNKNOWN_COMPUTER);

        assert_eq!(device_label(Some(&named)), "Studio");
        assert_eq!(device_label(None), UNKNOWN_COMPUTER);
    }

    /// The card's date lines read naturally with and without a date.
    #[test]
    fn replaced_and_last_backup_texts() {
        assert_eq!(
            replaced_on_text(Some("2026-12-01")).as_deref(),
            Some("Replaced on 2026-12-01")
        );
        assert_eq!(replaced_on_text(None), None);
        assert_eq!(
            last_backup_text(Some("2026-11-30")),
            "Last backup 2026-11-30"
        );
        assert_eq!(last_backup_text(None), "No backups yet");
    }

    /// G10: another computer's folders say which computer they came from, and a
    /// replaced one says "(replaced)"; this computer's own folders get no label.
    #[test]
    fn folder_labels_name_the_other_computer() {
        let old = device(Some("Old"), true);
        let other = device(Some("Laptop"), false);
        assert_eq!(
            folder_device_label(Some(&old), false).as_deref(),
            Some("Old (replaced)")
        );
        assert_eq!(
            folder_device_label(Some(&other), false).as_deref(),
            Some("Laptop")
        );
        assert_eq!(folder_device_label(Some(&old), true), None);
        assert_eq!(folder_device_label(None, false), None);
    }

    /// The confirmation spells out what happens to the old computer before the
    /// user commits, including that nothing is deleted.
    #[test]
    fn replace_confirmation_texts() {
        assert_eq!(
            replace_confirm_title("MacBook-Old"),
            "Replace MacBook-Old with this computer?"
        );
        let body = replace_consequences_text("MacBook-Old");
        assert!(body.starts_with("MacBook-Old will stop backing up"));
        assert!(body.contains("Its backups are kept"));
        // The cooldown is a server capability: no fixed number of days here.
        assert!(body.contains("how often a computer can be replaced"));
        assert!(!body.contains("30 days"));
    }

    /// The retired-computer headline names the replacing computer and the date
    /// when known, and still reads well without them.
    #[test]
    fn retired_headline_variants() {
        assert_eq!(
            retired_headline(Some("MacBook-New"), Some("2026-12-01")),
            "This computer was replaced by MacBook-New on 2026-12-01."
        );
        assert_eq!(
            retired_headline(None, Some("2026-12-01")),
            "This computer was replaced on 2026-12-01."
        );
        assert_eq!(
            retired_headline(Some("MacBook-New"), None),
            "This computer was replaced by MacBook-New."
        );
        assert_eq!(
            retired_headline(None, None),
            "This computer was replaced by another computer."
        );
    }

    /// A folder is matched to its computer through `local_device_id`.
    #[test]
    fn folder_device_is_found_by_id() {
        let old = device(Some("Old"), true);
        let devices = vec![device(Some("Other"), false), old.clone()];
        assert_eq!(
            folder_device(&folder(Some(old.id), true), &devices),
            Some(&old)
        );
        assert_eq!(folder_device(&folder(None, true), &devices), None);
    }

    /// Paused folders stay hidden, except a replaced computer's (all paused by the
    /// replace, but they must stay restorable) and when the devices are unknown.
    #[test]
    fn files_view_keeps_replaced_computers_paused_folders() {
        let old = device(Some("Old"), true);
        let current = device(Some("New"), false);
        assert!(show_folder_in_files(
            &folder(Some(current.id), true),
            Some(&current),
            true
        ));
        assert!(!show_folder_in_files(
            &folder(Some(current.id), false),
            Some(&current),
            true
        ));
        assert!(show_folder_in_files(
            &folder(Some(old.id), false),
            Some(&old),
            true
        ));
        assert!(show_folder_in_files(&folder(None, false), None, false));
    }
}
