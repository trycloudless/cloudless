//! Folders that can't be read with this account's key (wireframe 28).
//!
//! The same list and the same explanation as the desktop block in Settings
//! (`unreadable_folders`), in a pushed phone screen. Turning a folder off is
//! the only action; the list then loads again.

use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::ScreenHeader;
use crate::components::main_layout::backup_config_actions::turn_off_unreadable_config;
use crate::components::main_layout::unreadable_folders::{
    any_key_unreadable, unreadable_block_text, unreadable_state_label,
};
use crate::mobile::backups_store::BackupsStore;
use crate::mobile::copy::*;
use crate::mobile::flow::FlowError;
use crate::state::LoadState;

/// The unreadable folders screen.
#[component]
pub fn UnreadableScreen() -> impl IntoView {
    let Some(store) = BackupsStore::from_context() else {
        return ().into_any();
    };
    store.ensure_unreadable();
    let busy = RwSignal::new(None::<Uuid>);
    let error = RwSignal::new(None::<String>);

    let turn_off = move |id: Uuid| {
        busy.set(Some(id));
        error.set(None);
        spawn_local(async move {
            match turn_off_unreadable_config(id).await {
                Ok(()) => store.load_unreadable(),
                Err(message) => {
                    let _ = error.try_set(Some(message));
                }
            }
            let _ = busy.try_set(None);
        });
    };

    let body = move || match store.unreadable.get() {
        LoadState::Loading => view! {
            <div class="mob-skeleton-card" aria-busy="true">
                <span class="mob-skeleton-line"></span>
                <span class="mob-skeleton-line mob-skeleton-short"></span>
            </div>
        }
        .into_any(),
        LoadState::Failed(message) => view! {
            <FlowError message=message on_retry=Callback::new(move |()| store.load_unreadable()) />
        }
        .into_any(),
        LoadState::Ready(list) if list.is_empty() => {
            view! { <p class="mob-hint">{UNREADABLE_NONE}</p> }.into_any()
        }
        LoadState::Ready(list) => view! {
            <p class="mob-flow-lead">{unreadable_block_text(any_key_unreadable(&list))}</p>
            <div class="mob-list" data-testid="mobile-unreadable-list">
                {list
                    .into_iter()
                    .map(|f| {
                        let id = f.config_id;
                        let label = unreadable_state_label(f.is_active);
                        view! {
                            <div class="mob-row">
                                <span class="mob-row-text">
                                    <span class="mob-row-label">{f.display_name}</span>
                                    <span class="mob-row-detail">{f.storage_type.to_string()}</span>
                                </span>
                                {if f.is_active {
                                    view! {
                                        <button
                                            type="button"
                                            class="mob-btn mob-btn-secondary mob-row-trailing"
                                            data-testid="mobile-unreadable-turn-off"
                                            disabled=move || busy.get().is_some()
                                            on:click=move |_| turn_off(id)
                                        >
                                            {label}
                                        </button>
                                    }
                                    .into_any()
                                } else {
                                    view! { <span class="mob-row-reason">{label}</span> }.into_any()
                                }}
                            </div>
                        }
                    })
                    .collect_view()}
            </div>
        }
        .into_any(),
    };

    view! {
        <section class="mob-screen" data-testid="mobile-unreadable-screen">
            <ScreenHeader title=UNREADABLE_TITLE can_go_back=true />
            <div class="mob-content">
                {body}
                {move || error.get().map(|m| view! { <FlowError message=m /> })}
            </div>
        </section>
    }
    .into_any()
}
