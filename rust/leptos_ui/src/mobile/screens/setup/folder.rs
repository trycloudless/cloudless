//! First backup folder (12), then the "start the first backup now" choice.
//!
//! Same steps and shared functions as the desktop folder step
//! ([`first_config_ids`], [`create_first_config`],
//! [`start_backup`]); only the layout and the folder pick
//! ([`pick_phone_folder`]) differ.
//!
//! When Android's "All files access" is off the step shows a note with Open
//! settings. The note is its own state, not an error: it clears once a check
//! on returning to the app finds access granted, after a successful pick, and
//! whenever a folder is chosen.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use super::{setup_back_step, setup_step_text, sign_out_action};
use crate::components::setup::backup_config::{
    create_first_config, first_config_ids, missing_step_prompt,
};
use crate::mobile::copy::*;
use crate::mobile::flow::{FlowActions, FlowError, FlowScreen};
use crate::mobile::folder_access::{
    FolderAccess, PickGate, PickOutcome, folder_access_status, open_folder_access_settings,
    pick_phone_folder, should_recheck_access,
};
use crate::mobile::folder_readable::{FolderUnreadableNote, StartRefused, start_phone_backup};
use crate::mobile::restore_model::PhonePlatform;
use crate::state::*;

/// The text in the folder field: the chosen folder as the Files app names
/// it ([`friendly_location`]), or "No folder selected".
pub fn folder_text(path: &str, platform: PhonePlatform) -> String {
    if path.is_empty() {
        FOLDER_NONE.to_string()
    } else {
        friendly_location(path, platform)
    }
}

/// The "All files access" note to show, if any. `note` is the gate the last
/// pick or permission check stopped at; a chosen folder hides it (access was
/// evidently there when it was picked).
pub fn access_note_shown(note: Option<PickGate>, folder_chosen: bool) -> Option<PickGate> {
    if folder_chosen { None } else { note }
}

/// The note after the permission was checked again (on returning to the
/// app): granted clears it, declined after the system screen shows the denied
/// note, and "not asked" keeps whatever was shown.
pub fn access_note_after_recheck(
    current: Option<PickGate>,
    access: FolderAccess,
) -> Option<PickGate> {
    match access {
        FolderAccess::Allowed => None,
        FolderAccess::Denied => Some(PickGate::Denied),
        FolderAccess::NotAsked => current,
    }
}

/// The note's text: the denied wording after the user declined in Settings,
/// otherwise where to turn the setting on (setup has no explainer sheet).
pub fn access_note_text(gate: PickGate) -> &'static str {
    match gate {
        PickGate::Denied => FOLDER_ACCESS_DENIED,
        PickGate::Explain | PickGate::OpenPicker => FOLDER_ACCESS_SETTINGS_UNAVAILABLE,
    }
}

/// The step error to show under the form. When Open settings fails, its
/// message ("Open Android Settings › Apps › CloudLess…") is the very text of
/// the "All files access" note still on screen, so the error is left out
/// rather than shown twice. Any other error, or the same text once the note
/// is gone, still shows.
pub fn step_error_shown(error: Option<String>, note: Option<PickGate>) -> Option<String> {
    let note_text = note.map(access_note_text);
    error.filter(|message| Some(message.as_str()) != note_text)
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
    // The "All files access" note (see [`access_note_shown`]).
    let access_note = RwSignal::new(None::<PickGate>);
    // Set when Open settings sent the user to the system screen, so a return
    // without granting counts as declined.
    let awaiting_settings = RwSignal::new(false);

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
                    // Access was there for this pick: drop any stale note or error.
                    let _ = access_note.try_set(None);
                    let _ = error.try_set(None);
                    let _ = source_dir.try_set(path);
                }
                // The picker was closed without choosing: keep what was there.
                PickOutcome::Cancelled => {}
                // Setup has no explainer sheet: a note with Open settings.
                PickOutcome::NeedsAccess(gate) => {
                    let _ = access_note.try_set(Some(gate));
                }
                PickOutcome::Failed(message) => {
                    let _ = error.try_set(Some(message));
                }
            }
        });
    };

    // Back in the app (from Open settings, or from Settings opened by hand):
    // check the permission again while the note is up.
    let visibility = window_event_listener(leptos::ev::visibilitychange, move |_| {
        let state = if document().hidden() {
            "hidden"
        } else {
            "visible"
        };
        if should_recheck_access(access_note.get_untracked().is_some(), state) {
            let after_settings = awaiting_settings.get_untracked();
            awaiting_settings.set(false);
            spawn_local(async move {
                let access = folder_access_status(after_settings).await;
                let _ =
                    access_note.try_update(|note| *note = access_note_after_recheck(*note, access));
            });
        }
    });
    on_cleanup(move || visibility.remove());

    let open_settings = move |_| {
        awaiting_settings.set(true);
        spawn_local(async move {
            if let Err(message) = open_folder_access_settings().await {
                let _ = awaiting_settings.try_set(false);
                let _ = error.try_set(Some(message));
            }
        });
    };

    let note_view = move || {
        access_note_shown(access_note.get(), !source_dir.get().is_empty()).map(|gate| {
            view! {
                <div class="mob-card" role="alert" data-testid="mobile-folder-access-note">
                    <p>{access_note_text(gate)}</p>
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-folder-access-open"
                        on:click=open_settings
                    >
                        {FOLDER_ACCESS_OPEN}
                    </button>
                </div>
            }
        })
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

    let start_unreadable = RwSignal::new(false);
    let on_start = move |_| {
        let Some(config_id) = created_config.get_untracked() else {
            return;
        };
        if starting.get_untracked() {
            return;
        }
        starting.set(true);
        start_error.set(None);
        start_unreadable.set(false);
        let dir = source_dir.get_untracked();
        spawn_local(async move {
            match start_phone_backup(config_id, &dir, set_backup_progress).await {
                Ok(()) => finish(),
                // Fix H: never start (and report "up to date") on a folder
                // the phone can't read.
                Err(StartRefused::Unreadable) => {
                    let _ = start_unreadable.try_set(true);
                    let _ = starting.try_set(false);
                }
                Err(StartRefused::Failed(e)) => {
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
                        {move || start_unreadable.get().then(|| view! {
                            <FolderUnreadableNote
                                testid="mobile-first-backup-unreadable"
                                source_dir=source_dir.get_untracked()
                                on_recheck=Callback::new(move |_| start_unreadable.set(false))
                            />
                        })}
                        {move || start_error.get().map(|m| view! { <FlowError message=m /> })}
                    </div>
                }
                .into_any()
            } else {
                view! {
                    <div class="mob-field">
                        <p class="mob-label">{FOLDER_LABEL}</p>
                        <p class="mob-card mob-card-title mob-wrap" data-testid="mobile-folder-path">
                            {move || folder_text(&source_dir.get(), session_platform())}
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
                    {note_view}
                    <p class="mob-hint">{FOLDER_LATER_NOTE}</p>
                    {missing_view}
                    {move || saving.get().then(|| view! { <p class="mob-status" role="status">{FOLDER_SAVE_BUSY}</p> })}
                    {move || {
                        let note = access_note_shown(access_note.get(), !source_dir.get().is_empty());
                        step_error_shown(error.get(), note).map(|m| view! { <FlowError message=m /> })
                    }}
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
    /// is shown the way the phone's Files app names it (F-2).
    #[test]
    fn folder_text_shows_the_friendly_location_or_none() {
        assert_eq!(folder_text("", PhonePlatform::Android), FOLDER_NONE);
        assert_eq!(
            folder_text("/storage/emulated/0/DCIM", PhonePlatform::Android),
            "Internal storage \u{203a} DCIM"
        );
        assert_eq!(
            folder_text(
                "/private/var/mobile/Containers/Shared/AppGroup/0F6B/File Provider Storage/CloudlessIOS",
                PhonePlatform::Ios
            ),
            "On My iPhone \u{203a} CloudlessIOS"
        );
    }

    /// The walkthrough bug: the note stayed after access was granted and a
    /// folder picked. A chosen folder always hides it; with no folder it shows
    /// whatever gate the last pick or check stopped at.
    #[test]
    fn access_note_hidden_once_a_folder_is_chosen() {
        assert_eq!(access_note_shown(Some(PickGate::Explain), true), None);
        assert_eq!(access_note_shown(Some(PickGate::Denied), true), None);
        assert_eq!(
            access_note_shown(Some(PickGate::Denied), false),
            Some(PickGate::Denied)
        );
        assert_eq!(access_note_shown(None, false), None);
    }

    /// Returning to the app re-checks the permission: granted clears the note,
    /// declined after the system screen turns it into the denied note, and a
    /// plain "not granted yet" leaves it as it was.
    #[test]
    fn recheck_clears_the_note_when_granted() {
        for current in [None, Some(PickGate::Explain), Some(PickGate::Denied)] {
            assert_eq!(
                access_note_after_recheck(current, FolderAccess::Allowed),
                None
            );
            assert_eq!(
                access_note_after_recheck(current, FolderAccess::Denied),
                Some(PickGate::Denied)
            );
            assert_eq!(
                access_note_after_recheck(current, FolderAccess::NotAsked),
                current
            );
        }
    }

    /// A failed Open settings doesn't repeat the note's text as the step
    /// error; anything that adds information still shows.
    #[test]
    fn step_error_not_repeated_under_the_access_note() {
        let failed = Some(FOLDER_ACCESS_SETTINGS_UNAVAILABLE.to_string());
        // Walkthrough bug: Open settings failed while the note was up, and
        // "Open Android Settings › Apps › CloudLess…" showed twice.
        assert_eq!(
            step_error_shown(failed.clone(), Some(PickGate::Explain)),
            None
        );
        // The denied note has other words: the instruction is new, so it shows.
        assert_eq!(
            step_error_shown(failed.clone(), Some(PickGate::Denied)),
            failed
        );
        // No note on screen (e.g. a folder was chosen since): it shows.
        assert_eq!(step_error_shown(failed.clone(), None), failed);
        // Other errors always show; no error, nothing.
        let other = Some("Couldn't save the folder.".to_string());
        assert_eq!(
            step_error_shown(other.clone(), Some(PickGate::Explain)),
            other
        );
        assert_eq!(step_error_shown(None, Some(PickGate::Explain)), None);
    }

    /// Declined shows the denied wording; otherwise the note says where the
    /// setting is (the text the walkthrough saw).
    #[test]
    fn access_note_text_per_gate() {
        assert_eq!(access_note_text(PickGate::Denied), FOLDER_ACCESS_DENIED);
        assert_eq!(
            access_note_text(PickGate::Explain),
            FOLDER_ACCESS_SETTINGS_UNAVAILABLE
        );
    }
}
