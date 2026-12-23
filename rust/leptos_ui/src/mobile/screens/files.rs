//! Files tab root: the folder list (wireframe 15).
//!
//! Every backed-up folder of the account, this phone's first. Tapping one
//! opens its root level ([`super::folder::FolderScreen`]). A retired or
//! restore-only phone still lists and opens folders: browsing and restoring
//! never need the phone to be the active backup device.

use leptos::prelude::*;
use shared_ui::display::EmptyState;
use shared_ui::mobile::ListRow;

use super::ScreenHeader;
use super::home::HomeRestoreBanner;
use super::restore_progress::FilesRestoreBanner;
use crate::components::device_card::{folder_device, show_folder_in_files};
use crate::mobile::copy::{
    FILES_ALL_DEVICES_NOTE, FILES_EMPTY, FILES_THIS_DEVICE, TAB_LABELS, phone_folder_device_label,
};
use crate::mobile::copy::{folder_location_text, session_platform};
use crate::mobile::files_model::order_folders;
use crate::mobile::files_store::FilesStore;
use crate::mobile::flow::FlowError;
use crate::mobile::nav::Route;
use crate::mobile::restore_model::PhonePlatform;
use crate::mobile::shell::MobileNav;
use crate::state::{LoadState, SessionSignal};

/// One row of the folder list: what it shows and which folder it opens.
#[derive(Debug, Clone, PartialEq)]
struct FolderRow {
    config_id: uuid::Uuid,
    name: String,
    /// "This device · …/DCIM/Camera" or "Pixel (replaced) · …/Documents".
    detail: String,
}

/// Second line of a folder row: whose folder it is and where it was backed up
/// from, as the owning device's Files app names it ([`folder_location_text`];
/// `platform` is that device's). The device part is left out when the device
/// is unknown.
fn folder_row_detail(
    device: Option<String>,
    source_directory: &str,
    platform: PhonePlatform,
) -> String {
    let path = folder_location_text(source_directory, platform);
    match device {
        Some(device) => format!("{device} · {path}"),
        None => path,
    }
}

/// Folder list of every device's backups.
#[component]
pub fn FilesScreen() -> impl IntoView {
    let (Some(store), Some(nav), Some((session, _))) = (
        FilesStore::from_context(),
        use_context::<MobileNav>(),
        use_context::<SessionSignal>(),
    ) else {
        leptos::logging::error!("FilesScreen: context missing");
        return ().into_any();
    };
    store.ensure_configs();

    // The rows, in wireframe order, with the device labels. Folders of a
    // removed device are hidden the same way as on desktop.
    let my_platform = session_platform();
    let rows = Memo::new(move |_| {
        let me = session.with(|s| s.physical_device_id.clone());
        let devices = store.devices.get();
        store.configs.with(|state| match state {
            LoadState::Loading => LoadState::Loading,
            LoadState::Failed(e) => LoadState::Failed(e.clone()),
            LoadState::Ready(configs) => {
                let known = devices.as_deref().unwrap_or(&[]);
                let rows = order_folders(configs, &me)
                    .into_iter()
                    .filter_map(|cfg| {
                        let device = folder_device(&cfg, known);
                        if !show_folder_in_files(&cfg, device, devices.is_some()) {
                            return None;
                        }
                        let is_current = cfg.physical_device_id.as_deref() == Some(me.as_str());
                        let label = if is_current {
                            Some(FILES_THIS_DEVICE.to_string())
                        } else {
                            phone_folder_device_label(device, false)
                        };
                        // Paths are named the way the folder's own device
                        // shows them, which may differ from this phone.
                        let platform = if is_current {
                            my_platform
                        } else {
                            device
                                .map(|d| PhonePlatform::from_name(&d.platform))
                                .unwrap_or(PhonePlatform::Other)
                        };
                        Some(FolderRow {
                            config_id: cfg.config_id,
                            detail: folder_row_detail(label, &cfg.source_directory, platform),
                            name: cfg.display_name,
                        })
                    })
                    .collect::<Vec<_>>();
                LoadState::Ready(rows)
            }
        })
    });

    let open = move |config_id| {
        store.open(config_id);
        nav.push(Route::Folder {
            config_id,
            path: Vec::new(),
        });
    };

    view! {
        <section class="mob-screen" data-testid="mobile-files">
            <ScreenHeader title=TAB_LABELS[1] />
            <div class="mob-content">
                <FilesRestoreBanner nav=nav />
                <HomeRestoreBanner nav=nav />
                {move || match rows.get() {
                    LoadState::Loading => view! {
                        <div class="mob-skeleton-card" aria-busy="true" data-testid="mobile-files-loading">
                            <span class="mob-skeleton-line"></span>
                            <span class="mob-skeleton-line mob-skeleton-short"></span>
                        </div>
                    }
                    .into_any(),
                    LoadState::Failed(message) => view! {
                        <FlowError
                            message=message
                            on_retry=Callback::new(move |()| store.load_configs())
                        />
                    }
                    .into_any(),
                    LoadState::Ready(rows) if rows.is_empty() => {
                        view! { <EmptyState message=FILES_EMPTY /> }.into_any()
                    }
                    LoadState::Ready(rows) => view! {
                        <div class="mob-list" data-testid="mobile-folder-list">
                            {rows
                                .into_iter()
                                .map(|row| {
                                    let id = row.config_id;
                                    view! {
                                        <ListRow
                                            label=row.name
                                            detail=row.detail
                                            chevron=true
                                            tall=true
                                            testid="mobile-folder-row"
                                            on_select=Callback::new(move |()| open(id))
                                        />
                                    }
                                })
                                .collect_view()}
                        </div>
                    }
                    .into_any(),
                }}
                <p class="mob-footnote">{FILES_ALL_DEVICES_NOTE}</p>
            </div>
        </section>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder row names its device and a short path; an unknown device
    /// leaves only the path.
    #[test]
    fn folder_row_detail_names_device_and_path() {
        assert_eq!(
            folder_row_detail(
                Some("This device".into()),
                "/storage/emulated/0/DCIM/Camera",
                PhonePlatform::Android,
            ),
            "This device · Internal storage › DCIM › Camera"
        );
        // An iPhone folder seen from the iPhone (F-2).
        assert_eq!(
            folder_row_detail(
                Some("This device".into()),
                "/private/var/mobile/Containers/Shared/AppGroup/0F6B/File Provider Storage/CloudlessIOS",
                PhonePlatform::Ios,
            ),
            "This device · On My iPhone › CloudlessIOS"
        );
        // A computer's folder keeps the short path.
        assert_eq!(
            folder_row_detail(
                Some("MacBook".into()),
                "/Users/a/Docs/Work",
                PhonePlatform::Other
            ),
            "MacBook · …/Docs/Work"
        );
        assert_eq!(
            folder_row_detail(None, "/Docs", PhonePlatform::Other),
            "/Docs"
        );
    }
}
