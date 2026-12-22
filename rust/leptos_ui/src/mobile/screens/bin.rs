//! A backed-up folder's Bin (wireframe 21): versions moved to the Bin, each
//! with Restore, and the retention note. Restoring brings the version back
//! into the folder through the desktop's shared code.

use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::ScreenHeader;
use crate::components::common::format_local_datetime_compact;
use crate::components::main_layout::file_browser_model::{
    bin_retention_note, restore_from_bin_and_refresh,
};
use crate::mobile::copy::{
    BIN_EMPTY, BIN_RESTORE, BIN_RESTORING, BIN_TITLE, FILES_BACK_TO_BACKUPS,
};
use crate::mobile::files_model::file_name;
use crate::mobile::files_store::FilesStore;
use crate::mobile::flow::FlowError;
use crate::mobile::history;
use crate::state::LoadState;

/// One Bin row: which version of which file, and what to restore.
#[derive(Debug, Clone, PartialEq)]
struct BinRow {
    version_id: Uuid,
    name: String,
    detail: String,
}

/// Second line of a Bin row: "v2 · <version date>". The server does not say
/// when a version was moved to the Bin, so the version's own date is shown,
/// as on desktop.
fn bin_row_detail(version: u32, date: &str) -> String {
    format!("v{version} · {date}")
}

/// The Bin of backup `config_id`.
#[component]
pub fn BinScreen(config_id: Uuid) -> impl IntoView {
    let Some(store) = FilesStore::from_context() else {
        return ().into_any();
    };
    store.open(config_id);

    let rows = Memo::new(move |_| {
        store.bin_files.with(|files| {
            files
                .iter()
                .flat_map(|f| {
                    let name = file_name(&f.path).to_string();
                    f.versions.iter().map(move |v| BinRow {
                        version_id: v.version_id,
                        name: name.clone(),
                        detail: bin_row_detail(
                            v.version,
                            &format_local_datetime_compact(&v.created_at),
                        ),
                    })
                })
                .collect::<Vec<_>>()
        })
    });
    let restoring: RwSignal<Option<Uuid>> = RwSignal::new(None);

    let restore = move |version_id: Uuid| {
        restoring.set(Some(version_id));
        spawn_local(async move {
            restore_from_bin_and_refresh(version_id, config_id, store.files, store.bin_files).await;
            let _ = restoring.try_set(None);
        });
    };

    let body = move || {
        if let Some(message) = store.bin_load.with(|l| l.error().map(str::to_string)) {
            return view! {
                <FlowError message=message on_retry=Callback::new(move |()| store.load_bin(config_id)) />
                <button type="button" class="mob-btn mob-btn-link" on:click=move |_| history::back()>
                    {FILES_BACK_TO_BACKUPS}
                </button>
            }
            .into_any();
        }
        if store.bin_load.with(LoadState::is_loading) {
            return view! {
                <div class="mob-skeleton-card" aria-busy="true">
                    <span class="mob-skeleton-line"></span>
                </div>
            }
            .into_any();
        }
        let list = rows.get();
        if list.is_empty() {
            return view! { <p class="mob-empty-detail" data-testid="mobile-bin-empty">{BIN_EMPTY}</p> }
                .into_any();
        }
        view! {
            <div class="mob-list" data-testid="mobile-bin-list">
                {list
                    .into_iter()
                    .map(|row| {
                        let id = row.version_id;
                        let busy = move || restoring.get() == Some(id);
                        view! {
                            <div class="mob-row mob-row-tall" data-testid="mobile-bin-row">
                                <span class="mob-row-text">
                                    <span class="mob-row-label">{row.name}</span>
                                    <span class="mob-row-detail">{row.detail}</span>
                                </span>
                                <button
                                    type="button"
                                    class="mob-btn mob-btn-secondary"
                                    disabled=move || restoring.get().is_some()
                                    on:click=move |_| restore(id)
                                >
                                    {move || if busy() { BIN_RESTORING } else { BIN_RESTORE }}
                                </button>
                            </div>
                        }
                    })
                    .collect_view()}
            </div>
        }
        .into_any()
    };

    view! {
        <section class="mob-screen" data-testid="mobile-bin">
            <ScreenHeader title=BIN_TITLE can_go_back=true />
            <div class="mob-content">
                <p class="mob-footnote">{move || bin_retention_note(store.bin_retention.get())}</p>
                {body}
            </div>
        </section>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bin rows name the version and its date.
    #[test]
    fn bin_row_names_version_and_date() {
        assert_eq!(bin_row_detail(2, "10 Dec 14:05"), "v2 · 10 Dec 14:05");
    }
}
