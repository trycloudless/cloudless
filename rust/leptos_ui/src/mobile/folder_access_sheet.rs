//! The "All files access" sheet (Android), shared by Add folder (23) and the
//! Photos & videos preset on the Backups tab.
//!
//! [`AccessSheet`] holds whether the sheet is open (and in which state) and
//! checks the permission again when the app becomes visible after the user
//! was sent to the system screen. [`FolderAccessSheet`] draws it. The rules
//! (which state, when to check again) are the pure functions of
//! [`crate::mobile::folder_access`].

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::mobile::copy::{
    FOLDER_ACCESS_BODY, FOLDER_ACCESS_DENIED, FOLDER_ACCESS_NOT_NOW, FOLDER_ACCESS_OPEN,
    FOLDER_ACCESS_RECHECK, FOLDER_ACCESS_TITLE,
};
use crate::mobile::folder_access::{
    FolderAccess, PickGate, folder_access_status, open_folder_access_settings, pick_gate,
    should_recheck_access,
};
use crate::mobile::shell::PhoneSheet;

/// The open state of the access sheet and the "check again when visible"
/// flag. Copy; create one per screen with [`AccessSheet::new`].
#[derive(Clone, Copy)]
pub struct AccessSheet {
    /// `Some` while the sheet is shown: the explainer or the denied state.
    gate: RwSignal<Option<PickGate>>,
    /// Set when the user was sent to the system screen; the permission is
    /// checked again when the app is visible again.
    awaiting_settings: RwSignal<bool>,
}

impl AccessSheet {
    /// A closed sheet, listening for the app becoming visible again (the
    /// listener is removed with the calling component). After the system
    /// screen, access now allowed closes the sheet and runs `on_allowed`
    /// (when given, so the screen can go on with what the user tapped);
    /// still off shows the denied state.
    pub fn new(on_allowed: Option<Callback<()>>) -> Self {
        let sheet = Self {
            gate: RwSignal::new(None),
            awaiting_settings: RwSignal::new(false),
        };
        let visibility = window_event_listener(leptos::ev::visibilitychange, move |_| {
            let state = if document().hidden() {
                "hidden"
            } else {
                "visible"
            };
            if should_recheck_access(sheet.awaiting_settings.get_untracked(), state) {
                sheet.awaiting_settings.set(false);
                spawn_local(async move {
                    // Back from the system screen: still off means declined.
                    let access = folder_access_status(true).await;
                    let allowed = access == FolderAccess::Allowed;
                    let _ = sheet.gate.try_set((!allowed).then(|| pick_gate(access)));
                    if allowed && let Some(cb) = on_allowed {
                        cb.run(());
                    }
                });
            }
        });
        on_cleanup(move || visibility.remove());
        sheet
    }

    /// Opens the sheet in `gate`'s state (the explainer or denied). An
    /// [`PickGate::OpenPicker`] gate needs no sheet and closes it.
    pub fn show(&self, gate: PickGate) {
        let _ = self
            .gate
            .try_set((gate != PickGate::OpenPicker).then_some(gate));
    }

    /// Closes the sheet.
    pub fn close(&self) {
        let _ = self.gate.try_set(None);
    }
}

/// The access sheet: why the permission is needed (or that it is still
/// off), "Open settings" and "Not now". `on_error` gets the message when
/// the system screen cannot be opened (the sheet closes then).
#[component]
pub fn FolderAccessSheet(
    /// The sheet's state, from [`AccessSheet::new`].
    sheet: AccessSheet,
    /// Shows a message on the calling screen.
    on_error: Callback<String>,
) -> impl IntoView {
    let open_settings = Callback::new(move |()| {
        sheet.awaiting_settings.set(true);
        spawn_local(async move {
            if let Err(message) = open_folder_access_settings().await {
                let _ = sheet.awaiting_settings.try_set(false);
                on_error.run(message);
                sheet.close();
            }
        });
    });

    move || {
        sheet.gate.get().map(|gate| {
            let close = Callback::new(move |()| sheet.close());
            let denied = gate == PickGate::Denied;
            view! {
                <PhoneSheet title=FOLDER_ACCESS_TITLE on_close=close>
                    <div class="mob-sheet-stack" data-testid="mobile-folder-access">
                        {if denied {
                            view! {
                                <p class="mob-flow-lead">{FOLDER_ACCESS_DENIED}</p>
                                <p class="mob-hint">{FOLDER_ACCESS_RECHECK}</p>
                            }
                            .into_any()
                        } else {
                            view! { <p class="mob-flow-lead">{FOLDER_ACCESS_BODY}</p> }.into_any()
                        }}
                        <button
                            type="button"
                            class="mob-btn mob-btn-primary"
                            data-testid="mobile-folder-access-open"
                            on:click=move |_| open_settings.run(())
                        >
                            {FOLDER_ACCESS_OPEN}
                        </button>
                        <button type="button" class="mob-btn mob-btn-secondary" on:click=move |_| close.run(())>
                            {FOLDER_ACCESS_NOT_NOW}
                        </button>
                    </div>
                </PhoneSheet>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    /// Both screens that need the permission use this one sheet, so its
    /// wording and test ids are not copied into either of them.
    #[test]
    fn access_sheet_is_not_duplicated() {
        for src in [
            include_str!("screens/add_folder.rs"),
            include_str!("screens/photos_card.rs"),
        ] {
            assert!(src.contains("FolderAccessSheet"), "uses the shared sheet");
            assert!(!src.contains("FOLDER_ACCESS_TITLE"), "no copy of the sheet");
            assert!(
                !src.contains("mobile-folder-access-open"),
                "no copy of the sheet"
            );
        }
    }
}
