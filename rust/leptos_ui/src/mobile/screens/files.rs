//! Files tab root: the folder list (wireframe 15), placeholder.

use leptos::prelude::*;
use shared_ui::display::EmptyState;

use super::{PreviewNotice, ScreenHeader};
use crate::mobile::copy::{
    FILES_ALL_DEVICES_NOTE, FILES_EMPTY, FILES_SEARCH_PLACEHOLDER, TAB_LABELS,
};

/// Folder list of every device's backups. The search field is shown but
/// disabled until the folder browser (S2) can open with it.
#[component]
pub fn FilesScreen() -> impl IntoView {
    view! {
        <section class="mob-screen" data-testid="mobile-files">
            <ScreenHeader title=TAB_LABELS[1] />
            <div class="mob-content">
                <input
                    type="search"
                    class="mob-search"
                    placeholder=FILES_SEARCH_PLACEHOLDER
                    aria-label=FILES_SEARCH_PLACEHOLDER
                    disabled=true
                />
                <PreviewNotice />
                <EmptyState message=FILES_EMPTY />
                <p class="mob-footnote">{FILES_ALL_DEVICES_NOTE}</p>
            </div>
        </section>
    }
}
