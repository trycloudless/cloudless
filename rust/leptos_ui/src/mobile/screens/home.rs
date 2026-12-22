//! Home tab root (wireframe 13), placeholder.

use leptos::prelude::*;
use shared_ui::display::EmptyState;

use super::{PreviewNotice, ScreenHeader};
use crate::mobile::copy::{HOME_EMPTY_DETAIL, HOME_EMPTY_TITLE, TAB_LABELS};

/// Home: "are my files safe?". Shows the no-folders state until S3 loads the
/// real protection status. The "Back up now" button arrives with it.
#[component]
pub fn HomeScreen() -> impl IntoView {
    view! {
        <section class="mob-screen" data-testid="mobile-home">
            <ScreenHeader title=TAB_LABELS[0] />
            <div class="mob-content">
                <PreviewNotice />
                <EmptyState message=HOME_EMPTY_TITLE />
                <p class="mob-empty-detail">{HOME_EMPTY_DETAIL}</p>
            </div>
        </section>
    }
}
