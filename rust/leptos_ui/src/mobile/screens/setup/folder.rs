//! First backup folder (12), then the "start the first backup now" choice.
//!
//! Same steps and shared functions as the desktop folder step
//! ([`first_config_ids`], [`create_first_config`],
//! [`start_backup`]); only the layout and the folder pick
//! ([`pick_phone_folder`]) differ.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use super::{setup_back_step, setup_step_text, sign_out_action};
use crate::components::main_layout::backup_outcome_panel::start_backup;
use crate::components::setup::backup_config::{
    create_first_config, first_config_ids, missing_step_prompt,
};
use crate::mobile::copy::*;
use crate::mobile::flow::{FlowActions, FlowError, FlowScreen};
use crate::mobile::folder_access::{PickGate, PickOutcome, pick_phone_folder};
use crate::state::*;

/// The text in the folder field: the chosen path, or "No folder selected".
pub fn folder_text(path: &str) -> &str {
    if path.is_empty() { FOLDER_NONE } else { path }
}

/// The folder screen; switches to the first-backup choice once the folder is
/// saved (or when returning here after it was).
#[component]
pub fn FolderScreen() -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();
    let (_, set_backup_progress) = use_context::<BackupProgressSignal>().unwrap();

    let source_dir = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    // Starts from the session so coming back after the folder was saved shows
    // the start choice instead of creating a second backup config.
    let created_config = RwSignal::new(session.get_untracked().config_id);
    let missing_step = RwSignal::new(None::<SetupStep>);
    let starting = RwSignal::new(false);
    let start_error = RwSignal::new(None::<String>);

    // Finish setup and go Home (Later, Set up later, after a started backup).
    let finish = move || {
        is_unlocked.set(true);
        set_phase.set(AppPhase::Main(MainView::Dashboard));
    };

    let on_pick = move |_| {
        // The phone pick: the folder-access gate, then the picker, and a
        // `content://` answer is refused (see `folder_access`).
        spawn_local(async move {
            match pick_phone_folder().await {
                PickOutcome::Picked(path) => {
                    let _ = source_dir.try_set(path);
                }
                // The picker was closed without choosing: keep what was there.
                PickOutcome::Cancelled => {}
                // Setup has no explainer sheet: say where to allow access.
                PickOutcome::NeedsAccess(PickGate::Denied) => {
                    let _ = error.try_set(Some(FOLDER_ACCESS_DENIED.to_string()));
                }
                PickOutcome::NeedsAccess(_) => {
                    let _ = error.try_set(Some(FOLDER_ACCESS_SETTINGS_UNAVAILABLE.to_string()));
                }
                PickOutcome::Failed(message) => {
                    let _ = error.try_set(Some(message));
                }
            }
        });
    };

    let on_save = move |_| {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let (storage_id, device_id) = match first_config_ids(&session.get_untracked()) {
            Ok(ids) => ids,
            Err(step) => {
                missing_step.set(Some(step));
                return;
            }
        };
        saving.set(true);
        let dir = source_dir.get_untracked();
        spawn_local(async move {
            match create_first_config(storage_id, device_id, dir, set_session).await {
                Ok(id) => {
                    let _ = created_config.try_set(Some(id));
                }
                Err(message) => {
                    let _ = error.try_set(Some(message));
                }
            }
            let _ = saving.try_set(false);
        });
    };

    let on_start = move |_| {
        let Some(config_id) = created_config.get_untracked() else {
            return;
        };
        if starting.get_untracked() {
            return;
        }
        starting.set(true);
        start_error.set(None);
        spawn_local(async move {
            match start_backup(config_id, set_backup_progress).await {
                Ok(()) => finish(),
                Err(e) => {
                    let _ = start_error.try_set(Some(format!(
                        "Couldn't start the backup. {}",
                        e.user_message()
                    )));
                    let _ = starting.try_set(false);
                }
            }
        });
    };

    let saved = move || created_config.get().is_some();
    let back_target = Signal::derive(move || setup_back_step(SetupStep::BackupConfig, saved()));
    let on_back = Callback::new(move |()| {
        if let Some(target) = back_target.get_untracked() {
            set_phase.set(AppPhase::Setup(target));
        }
    });

    let title = Signal::derive(move || {
        if saved() {
            FIRST_BACKUP_TITLE
        } else {
            FOLDER_TITLE
        }
        .to_string()
    });
    let lead = Signal::derive(move || {
        if saved() {
            FIRST_BACKUP_LEAD
        } else {
            FOLDER_LEAD
        }
        .to_string()
    });

    let missing_view = move || {
        missing_step.get().and_then(|step| {
            missing_step_prompt(step).map(|(message, action)| {
                view! {
                    <div class="mob-card" role="alert" data-testid="mobile-folder-missing-step">
                        <p>{message}</p>
                        <button
                            type="button"
                            class="mob-btn mob-btn-secondary"
                            on:click=move |_| set_phase.set(AppPhase::Setup(step))
                        >
                            {action}
                        </button>
                    </div>
                }
            })
        })
    };

    view! {
        <FlowScreen
            title=title
            lead=lead
            step=setup_step_text(SetupStep::BackupConfig)
            testid="mobile-setup-folder"
            on_back=on_back
            show_back=Signal::derive(move || back_target.get().is_some())
            trailing=sign_out_action()
        >
            {move || if saved() {
                view! {
                    <div data-testid="first-backup-choice">
                        {move || start_error.get().map(|m| view! { <FlowError message=m /> })}
                    </div>
                }
                .into_any()
            } else {
                view! {
                    <div class="mob-field">
                        <p class="mob-label">{FOLDER_LABEL}</p>
                        <p class="mob-card mob-card-title" data-testid="mobile-folder-path">
                            {move || folder_text(&source_dir.get()).to_string()}
                        </p>
                        <button
                            type="button"
                            class="mob-btn mob-btn-secondary"
                            data-testid="mobile-folder-pick"
                            on:click=on_pick
                        >
                            {FOLDER_PICK}
                        </button>
                    </div>
                    <p class="mob-hint">{FOLDER_LATER_NOTE}</p>
                    {missing_view}
                    {move || saving.get().then(|| view! { <p class="mob-status" role="status">{FOLDER_SAVE_BUSY}</p> })}
                    {move || error.get().map(|m| view! { <FlowError message=m /> })}
                }
                .into_any()
            }}
            <FlowActions slot>
                {move || if saved() {
                    view! {
                        <button
                            type="button"
                            class="mob-btn mob-btn-primary"
                            data-testid="mobile-first-backup-start"
                            disabled=move || starting.get()
                            on:click=on_start
                        >
                            {move || if starting.get() { FIRST_BACKUP_BUSY } else { FIRST_BACKUP_START }}
                        </button>
                        <button
                            type="button"
                            class="mob-btn mob-btn-link"
                            data-testid="mobile-first-backup-later"
                            on:click=move |_| finish()
                        >
                            {FIRST_BACKUP_LATER}
                        </button>
                    }
                    .into_any()
                } else {
                    view! {
                        <button
                            type="button"
                            class="mob-btn mob-btn-primary"
                            data-testid="mobile-folder-save"
                            disabled=move || saving.get() || source_dir.get().is_empty()
                            on:click=on_save
                        >
                            {move || if saving.get() { FOLDER_SAVE_BUSY } else { FOLDER_SAVE }}
                        </button>
                        <button
                            type="button"
                            class="mob-btn mob-btn-link"
                            data-testid="mobile-folder-later"
                            on:click=move |_| finish()
                        >
                            {FOLDER_LATER}
                        </button>
                    }
                    .into_any()
                }}
            </FlowActions>
        </FlowScreen>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty path shows the desktop's "No folder selected"; a chosen path
    /// is shown as it is.
    #[test]
    fn folder_text_shows_the_path_or_none() {
        assert_eq!(folder_text(""), FOLDER_NONE);
        assert_eq!(
            folder_text("/storage/emulated/0/DCIM"),
            "/storage/emulated/0/DCIM"
        );
    }
}
