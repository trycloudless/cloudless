use crate::state::*;
use api_types::local_device::RETIRED_DEVICE_MESSAGE;
use leptos::prelude::*;

use super::backup_view::{BackupTab, BackupView};
use super::dashboard::Dashboard;
use super::files_view::FilesView;
use super::settings_view::SettingsView;
use super::sidebar::Sidebar;

#[component]
pub fn MainLayout(active_view: MainView) -> impl IntoView {
    view! {
        <div class="flex h-screen w-full">
            <Sidebar active_view=active_view />
            <main class="flex-1 overflow-y-auto p-4 md:p-8 pb-24 md:pb-8">
                <div class="max-w-5xl mx-auto">
                    <RestoreOnlyBanner />
                    <crate::components::recovery_export_notice::RecoveryNotice />
                    {match active_view {
                        MainView::Dashboard => view! { <Dashboard /> }.into_any(),
                        MainView::Files => view! { <FilesView /> }.into_any(),
                        MainView::Backup | MainView::BackupReports | MainView::RestoreReports => {
                            view! { <BackupView initial_tab=BackupTab::for_view(active_view) /> }.into_any()
                        }
                        MainView::Settings => view! { <SettingsView /> }.into_any(),
                    }}
                </div>
            </main>
        </div>
    }
}

/// How to back up this computer again, under the restore-only banner (DEV-1).
pub(crate) const RESTORE_ONLY_HINT: &str = "To back up this computer again, open Settings \u{203a} Storage \u{203a} Devices and replace the computer that replaced it.";

/// Banner on every main screen while this computer is in restore-only mode
/// (it was replaced by another computer): browsing and restoring work, backups
/// don't.
#[component]
fn RestoreOnlyBanner() -> impl IntoView {
    let Some((session, _)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("RestoreOnlyBanner rendered without SessionSignal");
        return ().into_any();
    };
    (move || {
        session.get().restore_only.then(|| {
            view! {
                <div
                    class="mb-6 rounded-xl border border-warning-border bg-warning-tint px-4 py-3 text-sm text-warning"
                    role="status"
                    data-testid="restore-only-banner"
                >
                    <p class="font-medium">{RETIRED_DEVICE_MESSAGE}</p>
                    <p class="mt-1">{RESTORE_ONLY_HINT}</p>
                </div>
            }
        })
    })
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The banner tells the user where the way back is (Settings › Storage ›
    /// Devices, where DevicesSection lives).
    #[test]
    fn restore_only_hint_points_at_devices() {
        assert!(RESTORE_ONLY_HINT.contains("Storage"));
        assert!(RESTORE_ONLY_HINT.contains("Devices"));
    }
}
