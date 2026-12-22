//! Backups tab root (wireframe 22), placeholder.

use leptos::prelude::*;
use shared_ui::display::EmptyState;
use shared_ui::mobile::SegmentedControl;

use super::{PreviewNotice, ScreenHeader};
use crate::mobile::copy::{
    BACKUPS_EMPTY, BACKUPS_OTHER_DEVICES_NOTE, BACKUPS_SEGMENTS, BACKUPS_SEGMENTS_LABEL, TAB_LABELS,
};

/// This phone's backup folders, with the segmented control that switches to
/// the backup and restore reports. Only the Folders segment has content (the
/// empty state); the reports arrive in a later slice.
#[component]
pub fn BackupsScreen() -> impl IntoView {
    let segment = RwSignal::new(0_usize);
    view! {
        <section class="mob-screen" data-testid="mobile-backups">
            <ScreenHeader title=TAB_LABELS[2] />
            <div class="mob-content">
                <SegmentedControl
                    label=BACKUPS_SEGMENTS_LABEL
                    options=BACKUPS_SEGMENTS.to_vec()
                    selected=segment
                    on_select=Callback::new(move |i: usize| segment.set(i))
                />
                <PreviewNotice />
                {move || (segment.get() == 0).then(|| view! {
                    <EmptyState message=BACKUPS_EMPTY />
                    <p class="mob-footnote">{BACKUPS_OTHER_DEVICES_NOTE}</p>
                })}
            </div>
        </section>
    }
}
