use crate::components::common::{tauri_invoke, tauri_invoke_no_args};
use crate::components::main_layout::backup_outcome_panel::start_backup;
use crate::state::*;
use api_types::backup_config::{CreateBackupConfigResponse, CreateBackupConfigUiRequest};
use leptos::prelude::*;
use shared_ui::display::ErrorAlert;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

/// Message and button label for an earlier step whose result is missing
/// (UX-SETUP-04: a button to the step instead of "Please go back").
pub(crate) fn missing_step_prompt(step: SetupStep) -> Option<(&'static str, &'static str)> {
    match step {
        SetupStep::RemoteStorage => Some(("No storage is connected yet.", "Choose storage")),
        SetupStep::Device => Some(("This device isn't registered yet.", "Register this device")),
        SetupStep::EncryptionPassword | SetupStep::RecoveryKey | SetupStep::BackupConfig => None,
    }
}

/// The storage and device the first folder is saved against, or the earlier
/// step whose result is missing (storage is checked first).
pub(crate) fn first_config_ids(session: &SessionInfo) -> Result<(Uuid, Uuid), SetupStep> {
    let storage_id = session.storage_id.ok_or(SetupStep::RemoteStorage)?;
    let device_id = session.local_device_id.ok_or(SetupStep::Device)?;
    Ok((storage_id, device_id))
}

/// Saves the first folder to protect as a backup config named "Default
/// Backup" and records it in the session. Returns the new config id; `Err` is
/// the message to show. Shared by the desktop step and the phone screen.
pub(crate) async fn create_first_config(
    storage_id: Uuid,
    local_device_id: Uuid,
    source_directory: String,
    set_session: WriteSignal<SessionInfo>,
) -> Result<Uuid, String> {
    let req = CreateBackupConfigUiRequest {
        storage_id,
        display_name: "Default Backup".to_string(),
        local_device_id,
        source_directory,
        cleanup_type: Default::default(),
        exclusion_config: Default::default(),
    };
    let resp =
        tauri_invoke::<_, CreateBackupConfigResponse>("create_backup_config", "request", req)
            .await
            .map_err(|e| format!("Couldn't save this folder. {}", e.user_message()))?;
    let _ = set_session.try_update(|s| {
        s.config_id = Some(resp.id);
        s.storage_configured = true;
    });
    Ok(resp.id)
}

/// Opens the system folder picker. `Ok(None)` means the user closed it without
/// choosing; `Err` is the message to show.
pub(crate) async fn pick_folder_path() -> Result<Option<String>, String> {
    tauri_invoke_no_args::<Option<String>>("pick_directory")
        .await
        .map_err(|e| format!("Couldn't open the folder picker. {}", e.user_message()))
}

/// Last setup step: choose the first folder to protect, then offer to start the
/// first backup right away ("Start first backup now") or "Later" (D10). Before
/// this, setup ended on the dashboard with no backup started and no prompt.
#[component]
pub fn BackupConfigSetup() -> impl IntoView {
    let Some((session, set_session)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("BackupConfigSetup: SessionSignal context missing");
        return ().into_any();
    };
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("BackupConfigSetup: PhaseSignal context missing");
        return ().into_any();
    };
    let Some(is_unlocked) = use_context::<IsUnlockedSignal>() else {
        leptos::logging::error!("BackupConfigSetup: IsUnlockedSignal context missing");
        return ().into_any();
    };
    let Some((_, set_backup_progress)) = use_context::<BackupProgressSignal>() else {
        leptos::logging::error!("BackupConfigSetup: BackupProgressSignal context missing");
        return ().into_any();
    };

    let (source_dir, set_source_dir) = signal(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    // Set once the backup config is created; switches the step to the
    // "Start first backup now" / "Later" choice.
    // Starts from the session so returning to this step after the folder was
    // saved shows the start choice again instead of creating a second config.
    let created_config = RwSignal::new(session.get_untracked().config_id);
    // Set when an earlier step's result is missing; shows a button to that step.
    let missing_step = RwSignal::new(None::<SetupStep>);
    let starting = RwSignal::new(false);
    let start_error = RwSignal::new(None::<String>);

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_loading.set(true);
        set_error.set(None);

        let (storage_id, device_id) = match first_config_ids(&session.get_untracked()) {
            Ok(ids) => ids,
            Err(step) => {
                missing_step.set(Some(step));
                set_loading.set(false);
                return;
            }
        };

        spawn_local(async move {
            match create_first_config(
                storage_id,
                device_id,
                source_dir.get_untracked(),
                set_session,
            )
            .await
            {
                Ok(id) => {
                    let _ = created_config.try_set(Some(id));
                }
                Err(message) => {
                    let _ = set_error.try_set(Some(message));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    let readonly_input_class = "flex-1 bg-input border border-border rounded-xl px-4 py-3 text-text-primary cursor-default select-all focus:outline-none";
    let label_class = "block text-sm font-medium text-text-secondary mb-2";

    let on_set_up_later = move |_: leptos::ev::MouseEvent| {
        is_unlocked.set(true);
        set_phase.set(AppPhase::Main(MainView::Dashboard));
    };

    let pick_folder = move |_: leptos::ev::MouseEvent| {
        spawn_local(async move {
            match pick_folder_path().await {
                Ok(Some(path)) => set_source_dir.set(path),
                // The user closed the picker without choosing a folder.
                Ok(None) => {}
                Err(message) => {
                    let _ = set_error.try_set(Some(message));
                }
            }
        });
    };

    // "Start first backup now": start the backup, then go to the dashboard where
    // its progress shows. On failure stay here and show why; "Later" still works.
    let on_start_now = move |_: leptos::ev::MouseEvent| {
        let Some(config_id) = created_config.get_untracked() else {
            return;
        };
        starting.set(true);
        start_error.set(None);
        spawn_local(async move {
            match start_backup(config_id, set_backup_progress).await {
                Ok(()) => {
                    is_unlocked.set(true);
                    set_phase.set(AppPhase::Main(MainView::Dashboard));
                }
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

    // "Later": finish setup without starting a backup; the dashboard then says
    // the first backup is ready to start.
    let on_later = move |_: leptos::ev::MouseEvent| {
        is_unlocked.set(true);
        set_phase.set(AppPhase::Main(MainView::Dashboard));
    };

    (move || {
        if created_config.get().is_some() {
            return view! {
                <div data-testid="first-backup-choice">
                    <h2 class="text-2xl md:text-3xl font-display font-bold gradient-text mb-2">"Your folder is ready to back up"</h2>
                    <p class="text-text-secondary mb-6 text-sm md:text-base">
                        "Start the first backup now, or later from the dashboard. Nothing is protected until the first backup finishes."
                    </p>
                    {move || start_error.get().map(|e| view! { <ErrorAlert message=e /> })}
                    <button
                        type="button"
                        class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                        disabled=move || starting.get()
                        on:click=on_start_now
                    >
                        {move || if starting.get() { "Starting..." } else { "Start first backup now" }}
                    </button>
                    <div class="mt-4 text-center">
                        <button
                            type="button"
                            class="text-sm text-text-secondary hover:text-text-primary transition-colors"
                            disabled=move || starting.get()
                            on:click=on_later
                        >
                            "Later"
                        </button>
                    </div>
                </div>
            }
            .into_any();
        }
        view! {
        <div>
            <form on:submit=on_submit>
                <h2 class="text-2xl md:text-3xl font-display font-bold gradient-text mb-2">"Choose what to protect"</h2>
                <p class="text-text-secondary mb-6 text-sm md:text-base">
                    "Choose the folder CloudLess should protect first. You can add more folders later."
                </p>

                <div class="mb-5">
                    <label class=label_class for="source-directory">"Folder to protect"</label>
                    <div class="flex gap-2">
                        // Read-only display — path is only set via the folder picker.
                        // on:input is retained so that E2E tests can set the value
                        // programmatically via dispatchEvent; the `readonly` attribute
                        // prevents direct user typing.
                        <input
                            type="text"
                            id="source-directory"
                            aria-label="Folder to protect"
                            data-testid="source-directory-input"
                            class=readonly_input_class
                            placeholder="No folder selected"
                            readonly
                            prop:value=move || source_dir.get()
                            on:input=move |ev| set_source_dir.set(event_target_value(&ev))
                        />
                        <button
                            type="button"
                            class="flex-shrink-0 px-4 py-3 bg-primary-tint border border-primary-glow rounded-xl text-primary text-sm font-medium hover:bg-primary-tint/80 transition-all focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                            on:click=pick_folder
                        >
                            "Choose Folder"
                        </button>
                    </div>
                </div>

                {move || error.try_get().flatten().map(|e| view! { <ErrorAlert message=e /> })}
                {move || missing_step.get().and_then(|step| missing_step_prompt(step).map(|(message, label)| view! {
                    <div class="mb-4" data-testid="missing-setup-step">
                        <ErrorAlert message=message.to_string() />
                        <button
                            type="button"
                            class="w-full py-2.5 rounded-xl text-sm font-medium border border-border text-text-primary hover:bg-bg transition-all"
                            on:click=move |_| set_phase.set(AppPhase::Setup(step))
                        >
                            {label}
                        </button>
                    </div>
                }))}

                <button
                    type="submit"
                    class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                    disabled=move || loading.try_get().unwrap_or(false) || source_dir.get().is_empty()
                >
                    {move || if loading.try_get().unwrap_or(false) { "Setting up..." } else { "Complete Setup" }}
                </button>
            </form>

            <div class="mt-4 text-center">
                <button
                    type="button"
                    class="text-sm text-text-secondary hover:text-text-primary transition-colors"
                    on:click=on_set_up_later
                >
                    "Set up later"
                </button>
                <p class="text-xs text-text-secondary mt-1">
                    "You can finish setup without choosing a folder, but backup will not start until one is selected."
                </p>
            </div>
        </div>
    }
        .into_any()
    })
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A missing storage or device leads to a button for that step; the
    /// one-way steps never get a "go back" button.
    #[test]
    fn missing_step_prompt_offers_a_button() {
        assert_eq!(
            missing_step_prompt(SetupStep::RemoteStorage),
            Some(("No storage is connected yet.", "Choose storage"))
        );
        assert_eq!(
            missing_step_prompt(SetupStep::Device).map(|(_, label)| label),
            Some("Register this device")
        );
        assert_eq!(missing_step_prompt(SetupStep::EncryptionPassword), None);
        assert_eq!(missing_step_prompt(SetupStep::RecoveryKey), None);
    }

    /// The first folder needs both earlier results. Storage is reported first
    /// when both are missing, matching the order of the wizard's steps.
    #[test]
    fn first_config_ids_reports_the_missing_step() {
        let mut session = SessionInfo::default();
        assert_eq!(first_config_ids(&session), Err(SetupStep::RemoteStorage));
        let storage = Uuid::now_v7();
        session.storage_id = Some(storage);
        assert_eq!(first_config_ids(&session), Err(SetupStep::Device));
        let device = Uuid::now_v7();
        session.local_device_id = Some(device);
        assert_eq!(first_config_ids(&session), Ok((storage, device)));
    }
}
