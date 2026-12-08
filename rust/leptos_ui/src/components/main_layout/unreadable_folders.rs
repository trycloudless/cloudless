//! Lists backup folders that can't be read with the account's key.
//!
//! Such folders are left out of the normal lists and are never backed up or
//! scheduled. This block shows them by name with the reason and a "Turn off"
//! button, so the user can see what isn't being backed up and switch it off.

use api_types::backup_config::{UNREADABLE_BACKUP_CONFIG_MESSAGE, UnreadableBackupConfig};
use leptos::prelude::*;
use uuid::Uuid;

/// Label for an unreadable folder's on/off state: what the button does when it
/// is on, and a plain "Off" when it is already off.
pub fn unreadable_state_label(is_active: bool) -> &'static str {
    if is_active { "Turn off" } else { "Off" }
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
                        {UNREADABLE_BACKUP_CONFIG_MESSAGE}
                        " They still count towards your folder limit."
                    </p>
                    <ul class="space-y-2">
                        {list
                            .into_iter()
                            .map(|f| {
                                let id = f.config_id;
                                let active = f.is_active;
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
}
