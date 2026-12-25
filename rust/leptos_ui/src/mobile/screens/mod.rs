//! Placeholder screens of the phone shell (plan S1).
//!
//! Each tab root has its final chrome (title, empty state, footer note) from
//! the wireframes, but loads no data yet; later slices fill them in. Until
//! then every placeholder shows [`PREVIEW_NOTICE`] so an empty state is never
//! mistaken for the user's real data, and no button is shown that would do
//! nothing when tapped.

pub mod add_folder;
pub mod auth;
pub mod backups;
pub mod bin;
pub mod files;
pub mod folder;
pub mod folder_settings;
pub mod home;
pub mod interrupted_restore;
pub mod photos_card;
pub mod reports;
pub mod restore;
pub mod restore_progress;
pub mod run;
pub mod settings;
pub mod setup;
pub mod unreadable;
pub mod versions;

use leptos::prelude::*;

use super::copy::{BACK_LABEL, PREVIEW_NOTICE};
use super::history;

/// Top bar of a phone screen.
///
/// Tab roots use a large title (wireframe 29) and no back button. Pushed
/// screens get a compact title and a back button; the button goes through the
/// browser history, so it does exactly what the system back gesture does.
#[component]
pub fn ScreenHeader(
    /// Screen title: fixed text, or a closure for a title that depends on
    /// loaded data (a folder's name).
    #[prop(into)]
    title: TextProp,
    /// Show the back button (pushed screens) instead of a large title.
    #[prop(optional)]
    can_go_back: bool,
    /// Actions at the trailing end of a pushed screen's bar ("Select", a
    /// menu). Ignored on tab roots, whose large title fills the bar.
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    if can_go_back {
        view! {
            <header class="mob-appbar">
                <button
                    type="button"
                    class="mob-icon-btn"
                    aria-label=BACK_LABEL
                    data-testid="mobile-back"
                    on:click=move |_| history::back()
                >
                    <span aria-hidden="true">"‹"</span>
                </button>
                <h1 class="mob-appbar-title">{move || title.get()}</h1>
                {children.map(|c| view! { <div class="mob-appbar-trailing">{c()}</div> })}
            </header>
        }
        .into_any()
    } else {
        view! {
            <header class="mob-appbar mob-appbar-large">
                <h1 class="mob-large-title">{move || title.get()}</h1>
            </header>
        }
        .into_any()
    }
}

/// The "not finished yet" line shown on every placeholder screen.
#[component]
pub fn PreviewNotice() -> impl IntoView {
    view! { <p class="mob-preview-notice" data-testid="mobile-preview-notice">{PREVIEW_NOTICE}</p> }
}
