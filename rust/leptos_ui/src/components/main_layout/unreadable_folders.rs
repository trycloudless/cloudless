//! Lists backup folders that can't be read with the account's key.
//!
//! Such folders are left out of the normal lists and are never backed up or
//! scheduled. This block shows them by name with the reason and a "Turn off"
//! button, so the user can see what isn't being backed up and switch it off.
//!
//! A folder on a storage type added in a later version is listed here too, with
//! its own note and no button: this version leaves it exactly as it is.

use api_types::backup_config::{UNREADABLE_BACKUP_CONFIG_MESSAGE, UnreadableBackupConfig};
use api_types::remote_storage::UNSUPPORTED_STORAGE_TYPE_MESSAGE;
use leptos::prelude::*;
use uuid::Uuid;

/// Label for an unreadable folder's on/off state: what the button does when it
/// is on, and a plain "Off" when it is already off.
pub fn unreadable_state_label(is_active: bool) -> &'static str {
    if is_active { "Turn off" } else { "Off" }
}

/// True when at least one folder is unreadable because of the key (not because
/// its storage type is unsupported), so the key explanation is worth showing.
pub fn any_key_unreadable(folders: &[UnreadableBackupConfig]) -> bool {
    folders.iter().any(|f| f.storage_type.is_supported())
}

/// The block's explanation: the key message when a folder is unreadable because
/// of the key, then the folder-limit reminder.
pub fn unreadable_block_text(key_unreadable: bool) -> String {
    const LIMIT_NOTE: &str = "They still count towards your folder limit.";
    if key_unreadable {
        format!("{UNREADABLE_BACKUP_CONFIG_MESSAGE} {LIMIT_NOTE}")
    } else {
        LIMIT_NOTE.to_string()
    }
}

/// The unreadable folders block. Renders nothing when `folders` is empty.
/// `on_turn_off` is called with a folder id when the user turns it off.
#[component]
pub fn UnreadableFolders(
    folders: Signal<Vec<UnreadableBackupConfig>>,
    on_turn_off: Callback<Uuid>,
) -> impl IntoView {
    move || {
        let list = folders.get();
        (!list.is_empty()).then(|| {
            view! {
                <div
                    class="mb-4 rounded-2xl border border-warning-border bg-warning-tint p-4"
                    role="status"
                >
                    <h4 class="text-sm font-semibold text-text-primary mb-1">
                        "Folders that can't be read"
                    </h4>
                    <p class="text-xs text-text-secondary mb-3">
                        {unreadable_block_text(any_key_unreadable(&list))}
                    </p>
                    <ul class="space-y-2">
                        {list
                            .into_iter()
                            .map(|f| {
                                let id = f.config_id;
                                let active = f.is_active;
                                if !f.storage_type.is_supported() {
                                    // Storage type from a later version: note only, no
                                    // button, so this version never changes the folder.
                                    return view! {
                                        <li class="flex items-center justify-between gap-3 text-sm">
                                            <span class="truncate text-text-primary">{f.display_name}</span>
                                            <span class="text-xs text-text-secondary text-right">
                                                {UNSUPPORTED_STORAGE_TYPE_MESSAGE}
                                            </span>
                                        </li>
                                    }
                                    .into_any();
                                }
                                view! {
                                    <li class="flex items-center justify-between gap-3 text-sm">
                                        <span class="truncate text-text-primary">{f.display_name}</span>
                                        <button
                                            class="text-xs font-medium text-primary-light hover:text-primary transition-colors disabled:text-text-secondary disabled:cursor-default"
                                            disabled=!active
                                            on:click=move |_| on_turn_off.run(id)
                                        >
                                            {unreadable_state_label(active)}
                                        </button>
                                    </li>
                                }
                                .into_any()
                            })
                            .collect_view()}
                    </ul>
                </div>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An active unreadable folder offers "Turn off"; an inactive one just says
    /// "Off" (it is already never backed up, and turning it on would do nothing).
    #[test]
    fn state_label_matches_active_flag() {
        assert_eq!(unreadable_state_label(true), "Turn off");
        assert_eq!(unreadable_state_label(false), "Off");
    }

    fn folder(
        storage_type: api_types::remote_storage::RemoteStorageType,
    ) -> UnreadableBackupConfig {
        UnreadableBackupConfig {
            config_id: Uuid::now_v7(),
            display_name: "Photos".to_string(),
            storage_id: Uuid::now_v7(),
            storage_type,
            local_device_id: None,
            physical_device_id: None,
            is_active: true,
        }
    }

    /// The key explanation is shown only when a folder is unreadable because of
    /// the key; a folder that is only on an unsupported storage type doesn't
    /// need it (it gets its own "needs a newer version" note).
    #[test]
    fn key_message_only_for_key_unreadable_folders() {
        use api_types::remote_storage::RemoteStorageType;
        let future = folder(RemoteStorageType::Unknown("FutureCloud".to_string()));
        let key = folder(RemoteStorageType::Aws);
        assert!(!any_key_unreadable(std::slice::from_ref(&future)));
        assert!(any_key_unreadable(&[future, key]));
        assert!(!any_key_unreadable(&[]));
        assert!(unreadable_block_text(true).starts_with(UNREADABLE_BACKUP_CONFIG_MESSAGE));
        assert_eq!(
            unreadable_block_text(false),
            "They still count towards your folder limit."
        );
    }
}
