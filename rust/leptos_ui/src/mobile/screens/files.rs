//! Files tab root: the folder list (wireframe 15).
//!
//! Every backed-up folder of the account, this phone's first. Tapping one
//! opens its root level ([`super::folder::FolderScreen`]). A retired or
//! restore-only phone still lists and opens folders: browsing and restoring
//! never need the phone to be the active backup device.

use leptos::prelude::*;
use shared_ui::display::EmptyState;

use super::ScreenHeader;
use super::home::HomeRestoreBanner;
use super::restore_progress::FilesRestoreBanner;
use crate::components::device_card::{folder_device, show_folder_in_files};
use crate::mobile::copy::{
    FILES_ALL_DEVICES_NOTE, FILES_EMPTY, FILES_THIS_DEVICE, TAB_LABELS, phone_folder_device_label,
};
use crate::mobile::copy::{LeafMode, session_platform};
use crate::mobile::files_model::order_folders;
use crate::mobile::files_store::FilesStore;
use crate::mobile::flow::FlowError;
use crate::mobile::nav::Route;
use crate::mobile::path_label::PathLabel;
use crate::mobile::restore_model::PhonePlatform;
use crate::mobile::shell::MobileNav;
use crate::state::{LoadState, SessionSignal};

/// One row of the folder list: what it shows and which folder it opens.
#[derive(Debug, Clone, PartialEq)]
struct FolderRow {
    config_id: uuid::Uuid,
    name: String,
    /// "This device" or "Pixel (replaced)"; `None` when the device is
    /// unknown.
    device: Option<String>,
    /// The folder's path as saved, shown short through [`PathLabel`].
    source_directory: String,
    /// The owning device's platform: its Files app names the path.
    platform: PhonePlatform,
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
                            device: label,
                            source_directory: cfg.source_directory,
                            name: cfg.display_name,
                            platform,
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
                                    // Name and device open the folder; the
                                    // path under them opens the full path
                                    // (Fix Q), so they are sibling buttons.
                                    view! {
                                        <div class="mob-row mob-row-tall">
                                            <div class="mob-row-stack">
                                                <button
                                                    type="button"
                                                    class="mob-row-main"
                                                    data-testid="mobile-folder-row"
                                                    on:click=move |_| open(id)
                                                >
                                                    <span class="mob-row-text">
                                                        <span class="mob-row-label mob-truncate">{row.name.clone()}</span>
                                                        {row.device.map(|d| view! { <span class="mob-row-detail">{d}</span> })}
                                                    </span>
                                                    <span class="mob-row-chevron" aria-hidden="true">"›"</span>
                                                </button>
                                                <PathLabel
                                                    path=row.source_directory
                                                    name=row.name
                                                    platform=row.platform
                                                    leaf=LeafMode::Omit
                                                />
                                            </div>
                                        </div>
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

    /// A folder row's path is named by the owning device's platform: an
    /// iPhone folder seen from any phone reads "On My iPhone", a
    /// computer's folder keeps its last two parts (Fix Q). The title above
    /// is the folder's name, so the line shows only its parents (Fix S).
    #[test]
    fn folder_row_paths_follow_the_owning_device() {
        use crate::mobile::copy::LeafMode;
        use crate::mobile::path_label::path_details;
        let iphone = "/private/var/mobile/Containers/Shared/AppGroup/0F6B/File Provider Storage/CloudlessIOS";
        assert_eq!(
            path_details(iphone, None, PhonePlatform::Ios, LeafMode::Omit).short,
            "On My iPhone"
        );
        assert_eq!(
            path_details(
                "/Users/a/Docs/Work",
                None,
                PhonePlatform::Other,
                LeafMode::Omit
            )
            .short,
            "\u{2026} \u{203a} a \u{203a} Docs"
        );
        assert_eq!(
            path_details(
                "/storage/emulated/0/DCIM/Camera",
                None,
                PhonePlatform::Android,
                LeafMode::Omit,
            )
            .short,
            "Internal storage \u{203a} DCIM"
        );
    }
}
