//! The photo location permission's state on the Backups tab, shared by the
//! Photos & videos sheet and the folder list, and the one "Photo locations
//! may not be backed up" notice at the top of that list.
//!
//! [`MediaLocationWatch`] reads the state once (Android only), takes the
//! answer of the sheet's request, and reads it again when the app becomes
//! visible after the user was sent to the app's settings page. The rules
//! are in [`crate::mobile::media_location`].

use api_types::phone_media::MediaLocationStatus;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::mobile::copy::{PHOTOS_LOCATION_OPEN_SETTINGS, PHOTOS_LOCATION_WARNING};
use crate::mobile::folder_access::should_recheck_access;
use crate::mobile::media_location::{
    MediaLocationUi, location_notice_shown, media_location_status, media_location_ui_for,
    open_app_settings,
};
use crate::state::SessionSignal;

/// The permission's last known state and the "read again when visible"
/// flag. Copy; [`MediaLocationWatch::provide`] creates one for a screen.
#[derive(Clone, Copy)]
pub struct MediaLocationWatch {
    /// `None` until read, and when the read failed (then nothing is shown).
    status: RwSignal<Option<MediaLocationStatus>>,
    /// Set when the user was sent to the app's settings page.
    awaiting_settings: RwSignal<bool>,
    /// The session's platform name ("android", "ios", ...).
    platform: Signal<String>,
}

impl MediaLocationWatch {
    /// Creates the watch, puts it in context for the screen's children,
    /// reads the state on Android, and reads it again when the app is
    /// visible after the settings page (listener removed with the caller).
    pub fn provide() -> Option<Self> {
        let (session, _) = use_context::<SessionSignal>()?;
        let watch = Self {
            status: RwSignal::new(None),
            awaiting_settings: RwSignal::new(false),
            platform: Signal::derive(move || session.with(|s| s.device_platform.clone())),
        };
        provide_context(watch);
        if watch.platform.get_untracked() == "android" {
            watch.reload();
        }
        let visibility = window_event_listener(leptos::ev::visibilitychange, move |_| {
            let state = if document().hidden() {
                "hidden"
            } else {
                "visible"
            };
            if should_recheck_access(watch.awaiting_settings.get_untracked(), state) {
                watch.awaiting_settings.set(false);
                watch.reload();
            }
        });
        on_cleanup(move || visibility.remove());
        Some(watch)
    }

    /// The watch of the current screen, when there is one.
    pub fn from_context() -> Option<Self> {
        use_context::<Self>()
    }

    /// Reads the state from the phone.
    pub fn reload(&self) {
        let status = self.status;
        spawn_local(async move {
            let read = media_location_status().await;
            let _ = status.try_set(read);
        });
    }

    /// Records the state returned by the sheet's request.
    pub fn set(&self, status: Option<MediaLocationStatus>) {
        let _ = self.status.try_set(status);
    }

    /// Whether the sheet asks for the permission on submit. Reactive.
    pub fn ui(&self) -> MediaLocationUi {
        let status = self.status.get();
        self.platform.with(|p| media_location_ui_for(p, status))
    }

    /// Whether the folder list shows the notice, given whether this phone
    /// backs up a preset photo folder. Reactive.
    pub fn notice(&self, has_preset_folders: bool) -> bool {
        let status = self.status.get();
        self.platform
            .with(|p| location_notice_shown(p, status, has_preset_folders))
    }

    /// Opens the app's settings page and reads the state again when the
    /// user is back. The error is the message to show.
    pub async fn open_settings(&self) -> Result<(), String> {
        self.awaiting_settings.set(true);
        let opened = open_app_settings().await;
        if opened.is_err() {
            let _ = self.awaiting_settings.try_set(false);
        }
        opened
    }
}

/// "Photo locations may not be backed up" with "Open settings": the one
/// notice at the top of the Backups folder list, shown while
/// [`MediaLocationWatch::notice`] says so for `has_preset_folders`. A
/// failure to open the settings page is said in the notice.
#[component]
pub fn MediaLocationNotice(
    /// Whether this phone backs up at least one preset photo folder.
    has_preset_folders: Signal<bool>,
) -> impl IntoView {
    let Some(watch) = MediaLocationWatch::from_context() else {
        return ().into_any();
    };
    let error = RwSignal::new(None::<String>);
    let on_open = move |_| {
        error.set(None);
        spawn_local(async move {
            if let Err(message) = watch.open_settings().await {
                let _ = error.try_set(Some(message));
            }
        });
    };
    (move || {
        watch.notice(has_preset_folders.get()).then(|| {
            view! {
                <div class="mob-status mob-status-warning" role="status" data-testid="mobile-location-notice">
                    <span>{PHOTOS_LOCATION_WARNING}</span>
                    {move || error.get().map(|m| view! { <span class="mob-hint">{m}</span> })}
                    <button type="button" class="mob-btn mob-btn-secondary" on:click=on_open>
                        {PHOTOS_LOCATION_OPEN_SETTINGS}
                    </button>
                </div>
            }
        })
    })
    .into_any()
}

#[cfg(test)]
mod tests {
    /// The notice is shown once, by the folder list, and never inside a
    /// folder row or by the Photos & videos card (which hides once every
    /// preset folder is added, so the notice must not depend on it).
    #[test]
    fn notice_is_shown_once_by_the_folder_list() {
        let backups = include_str!("screens/backups.rs");
        assert_eq!(
            backups.matches("<MediaLocationNotice").count(),
            1,
            "one notice on the Backups tab"
        );
        let row = &backups[backups.find("fn FolderRow(").expect("row component")..];
        assert!(!row.contains("MediaLocationNotice"), "no notice in a row");
        let card = include_str!("screens/photos_card.rs");
        assert!(
            !card.contains("MediaLocationNotice"),
            "not tied to the card"
        );
        for src in [backups, card] {
            assert!(!src.contains("PHOTOS_LOCATION_WARNING"), "no copy of it");
        }
    }

    /// The Backups tab creates the watch, so the sheet and the notice read
    /// the same state.
    #[test]
    fn backups_tab_provides_the_watch() {
        let src = include_str!("screens/backups.rs");
        assert!(src.contains("MediaLocationWatch::provide()"));
    }
}
