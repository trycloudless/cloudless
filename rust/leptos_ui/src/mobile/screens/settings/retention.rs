//! Settings › Data retention (wireframe 35): how long the Bin keeps deleted
//! versions (`get_retention_settings`), read-only. Cleanup runs from the
//! desktop app, so the phone has no cleanup card or history (decision 16).

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::main_layout::settings_view::load_bin_retention_days;
use crate::mobile::copy::*;
use crate::mobile::flow::FlowError;
use crate::state::LoadState;

/// Settings › Data retention screen body.
#[component]
pub(super) fn RetentionSettings() -> impl IntoView {
    let days = RwSignal::new(LoadState::<i32>::Loading);
    let load = move || {
        days.set(LoadState::Loading);
        spawn_local(async move {
            let _ = days.try_set(LoadState::from_result(load_bin_retention_days().await));
        });
    };
    load();

    view! {
        {move || match days.get() {
            LoadState::Loading => ().into_any(),
            LoadState::Failed(message) => view! {
                <FlowError message=message on_retry=Callback::new(move |()| load()) />
            }
            .into_any(),
            LoadState::Ready(d) => view! {
                <div class="mob-card" data-testid="mobile-settings-retention">
                    <p class="mob-label">{RETENTION_BIN_LABEL}</p>
                    <p class="mob-card-title">{days_text(i64::from(d))}</p>
                    <p class="mob-hint">{RETENTION_BIN_EXPLAIN}</p>
                </div>
            }
            .into_any(),
        }}
        <p class="mob-hint">{RETENTION_DESKTOP_NOTE}</p>
    }
}
