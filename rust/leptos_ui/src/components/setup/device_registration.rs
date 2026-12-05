use crate::components::auth::unlock_form::load_configs_and_navigate;
use crate::components::common::{
    DeviceResolutionResult, format_local_date, tauri_invoke, tauri_invoke_no_args,
};
use crate::components::device_card::{
    DeviceCard, ReplaceComputerDialog, device_name, retired_headline,
};
use crate::state::*;
use api_types::local_device::{
    DeviceStep, DeviceSummary, GetLocalDeviceByPhysicalIdResponse, GetOrCreateLocalDeviceResponse,
    RETIRED_DEVICE_MESSAGE, ReplaceLocalDeviceResponse,
};
use leptos::prelude::*;
use shared_ui::display::ErrorAlert;
use wasm_bindgen_futures::spawn_local;

/// Represents the resolution state for mobile device registration.
#[derive(Debug, Clone)]
enum MobileResolutionState {
    Loading,
    MultipleFound(Vec<DeviceSummary>),
    /// No device found, or user chose "This is a new device" from the picker.
    NoneFound,
}

/// Navigates to the correct phase after device registration completes.
/// Returning users go to Dashboard; new users continue the setup wizard.
fn navigate_after_registration(
    returning_user: bool,
    set_phase: &WriteSignal<AppPhase>,
    is_unlocked: IsUnlockedSignal,
) {
    if returning_user {
        is_unlocked.set(true);
        set_phase.set(AppPhase::Main(MainView::Dashboard));
    } else {
        set_phase.set(AppPhase::Setup(SetupStep::RemoteStorage));
    }
}

/// Helper to update session state after a device is resolved.
fn apply_device_to_session(set_session: &WriteSignal<SessionInfo>, device: &DeviceSummary) {
    let device = device.clone();
    set_session.update(|s| {
        s.device_display_name = device.display_name;
        s.local_device_id = Some(device.id);
        s.physical_device_id = device.physical_device_id;
        s.device_registered = true;
        s.encryption_ready_banner = false;
    });
}

fn is_mobile_platform(platform: &str) -> bool {
    platform == "android" || platform == "ios"
}

#[component]
pub fn DeviceRegistration() -> impl IntoView {
    let (session, _) = use_context::<SessionSignal>().unwrap();
    let platform = session.get_untracked().device_platform.clone();

    let body = if is_mobile_platform(&platform) {
        MobileDeviceRegistration().into_any()
    } else {
        match session.get_untracked().device_step {
            // DEV-1: after unlock on a computer the account doesn't know yet, or one
            // that was replaced.
            Some(DeviceStep::ChooseNewOrReplace { replaceable }) => {
                view! { <ReplaceComputerStep replaceable=replaceable allow_new=true /> }.into_any()
            }
            Some(DeviceStep::MustReplace { replaceable }) => {
                view! { <ReplaceComputerStep replaceable=replaceable allow_new=false /> }.into_any()
            }
            Some(DeviceStep::Retired {
                device,
                replaced_by,
            }) => {
                view! { <RetiredComputerStep device=device replaced_by=replaced_by /> }.into_any()
            }
            // First-run setup wizard (and the two steps the unlock flow handles itself).
            Some(DeviceStep::Proceed { .. }) | Some(DeviceStep::RegisterNew) | None => {
                DesktopDeviceRegistration().into_any()
            }
        }
    };

    view! {
        {move || session.get().encryption_ready_banner.then(|| view! {
            <div class="mb-4 rounded-xl border border-success-tint bg-success-tint px-4 py-3 text-sm text-success">
                "Encryption is ready on this device."
            </div>
        })}
        {body}
    }
}

/// Desktop device registration — same as the original flow.
/// Shows a form with hostname pre-filled, user clicks Register.
#[component]
fn DesktopDeviceRegistration() -> impl IntoView {
    let (_, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let _is_unlocked = use_context::<IsUnlockedSignal>().unwrap();

    let (display_name, set_display_name) = signal(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);

    // Auto-fetch hostname as default display name
    spawn_local({
        async move {
            match tauri_invoke_no_args::<String>("get_hostname").await {
                Ok(name) => {
                    let _ = set_display_name.try_set(name);
                }
                // The field just stays empty for the user to fill in.
                Err(e) => leptos::logging::warn!("Couldn't read the computer name: {e:?}"),
            }
        }
    });

    let on_register = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_loading.set(true);
        set_error.set(None);

        spawn_local(async move {
            match tauri_invoke::<_, GetOrCreateLocalDeviceResponse>(
                "get_or_create_device",
                "display_name",
                display_name.get_untracked(),
            )
            .await
            {
                Ok(resp) => {
                    set_session.update(|s| {
                        s.device_display_name = resp.display_name.clone();
                        s.local_device_id = Some(resp.id);
                        s.device_registered = true;
                        s.encryption_ready_banner = false;
                    });
                    set_phase.set(AppPhase::Setup(SetupStep::RemoteStorage));
                    return;
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.ui_message("Couldn't register this device")));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    view! {
        <form on:submit=on_register>
            <h2 class="text-3xl font-display font-bold gradient-text mb-2">"Register Device"</h2>
            <p class="text-text-secondary mb-6">"Register this device to start backing up"</p>

            <div class="mb-5">
                <label class="block text-sm font-medium text-text-secondary mb-2" for="device-name">"Device Name"</label>
                <input
                    type="text"
                    id="device-name"
                    aria-label="Device Name"
                    class="w-full bg-input border border-border rounded-xl px-4 py-3 text-text-primary focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                    prop:value=move || display_name.try_get().unwrap_or_default()
                    on:input=move |ev| set_display_name.set(event_target_value(&ev))
                    required
                />
            </div>

            {move || error.try_get().flatten().map(|e| view! {
                <ErrorAlert message=e />
            })}

            <button
                type="submit"
                class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                disabled=move || loading.try_get().unwrap_or(false)
            >
                {move || if loading.try_get().unwrap_or(false) { "Registering..." } else { "Register Device" }}
            </button>
        </form>
    }
}

/// Intro text of the desktop "Replace a computer" step. With room on the plan the
/// user may also set this computer up as an extra one; at the limit replacing is
/// the only way to back it up.
fn replace_step_intro(allow_new: bool) -> &'static str {
    if allow_new {
        "This account already backs up other computers. Set this one up as a new computer, \
         or choose the computer it replaces (for example, one you no longer use)."
    } else {
        "Your plan covers the computers you already have. To back up this one, choose the \
         computer it replaces. That computer's backups are kept and can still be restored here."
    }
}

/// After the device step picked a device: make it this session's device and
/// continue like a normal unlock (configs, tray, policy gate).
async fn continue_with_device(
    device: GetOrCreateLocalDeviceResponse,
    set_session: WriteSignal<SessionInfo>,
    set_phase: WriteSignal<AppPhase>,
    set_error: WriteSignal<Option<String>>,
    set_loading: WriteSignal<bool>,
) {
    let restore_only = device.retired_at.is_some();
    set_session.update(|s| {
        s.use_device(
            device.id,
            device.physical_device_id.clone(),
            device.display_name.clone(),
            restore_only,
        )
    });
    load_configs_and_navigate(
        device.physical_device_id,
        set_session,
        set_phase,
        set_error,
        set_loading,
    )
    .await;
}

/// Small "Sign out" link for the device step: the way out when the user doesn't
/// want to replace anything on this computer.
#[component]
fn DeviceStepSignOut() -> impl IntoView {
    let session_controls = SessionControls::from_context();
    view! {
        <button
            type="button"
            class="mt-4 w-full text-sm text-text-secondary hover:text-text-primary transition-colors"
            on:click=move |_| session_controls.sign_out()
        >
            "Sign out"
        </button>
    }
}

/// Desktop device step for a computer the account doesn't know yet (DEV-1, plan
/// option D): pick the computer this one replaces, or (when `allow_new`) set it
/// up as a new computer. Replacing asks for confirmation first.
#[component]
fn ReplaceComputerStep(replaceable: Vec<DeviceSummary>, allow_new: bool) -> impl IntoView {
    let (_, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();

    let (display_name, set_display_name) = signal(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    let (confirm, set_confirm) = signal(Option::<DeviceSummary>::None);

    spawn_local(async move {
        match tauri_invoke_no_args::<String>("get_hostname").await {
            Ok(name) => {
                let _ = set_display_name.try_set(name);
            }
            // The field just stays empty for the user to fill in.
            Err(e) => leptos::logging::warn!("Couldn't read the computer name: {e:?}"),
        }
    });

    // "Set up as a new computer": the server still enforces the plan's limit and
    // says so if it's reached.
    let on_new = move |_| {
        set_loading.set(true);
        set_error.set(None);
        spawn_local(async move {
            match tauri_invoke::<_, GetOrCreateLocalDeviceResponse>(
                "get_or_create_device",
                "display_name",
                display_name.get_untracked(),
            )
            .await
            {
                Ok(device) => {
                    continue_with_device(device, set_session, set_phase, set_error, set_loading)
                        .await;
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.ui_message("Couldn't set up this computer")));
                    let _ = set_loading.try_set(false);
                }
            }
        });
    };

    let on_replaced = Callback::new(move |response: ReplaceLocalDeviceResponse| {
        set_confirm.set(None);
        set_loading.set(true);
        spawn_local(async move {
            continue_with_device(
                response.device,
                set_session,
                set_phase,
                set_error,
                set_loading,
            )
            .await;
        });
    });

    let cards = replaceable
        .into_iter()
        .map(|device| {
            let for_confirm = device.clone();
            view! {
                <DeviceCard device=device>
                    <button
                        type="button"
                        class="px-4 py-2 rounded-xl text-sm font-medium text-text-primary border border-border hover:bg-bg transition-all disabled:opacity-50"
                        data-testid="replace-computer-pick"
                        disabled=move || loading.get() || display_name.get().trim().is_empty()
                        on:click=move |_| set_confirm.set(Some(for_confirm.clone()))
                    >
                        "This computer replaces it"
                    </button>
                </DeviceCard>
            }
        })
        .collect_view();

    view! {
        <div data-testid="device-step-replace">
            <h2 class="text-3xl font-display font-bold gradient-text mb-2">
                {if allow_new { "New computer?" } else { "Replace a computer" }}
            </h2>
            <p class="text-text-secondary mb-6">{replace_step_intro(allow_new)}</p>

            <div class="mb-5">
                <label class="block text-sm font-medium text-text-secondary mb-2" for="device-step-name">"Name for this computer"</label>
                <input
                    type="text"
                    id="device-step-name"
                    class="w-full bg-input border border-border rounded-xl px-4 py-3 text-text-primary focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                    prop:value=move || display_name.try_get().unwrap_or_default()
                    on:input=move |ev| set_display_name.set(event_target_value(&ev))
                    required
                />
            </div>

            {move || error.try_get().flatten().map(|e| view! { <ErrorAlert message=e /> })}

            {allow_new.then(|| view! {
                <button
                    type="button"
                    class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                    data-testid="device-step-new"
                    disabled=move || loading.get() || display_name.get().trim().is_empty()
                    on:click=on_new
                >
                    {move || if loading.get() { "Setting up\u{2026}" } else { "Set up as a new computer" }}
                </button>
                <p class="text-sm font-medium text-text-secondary mt-6 mb-3">"Or choose the computer this one replaces:"</p>
            })}

            <div class="space-y-3">{cards}</div>

            {move || confirm.get().map(|device| view! {
                <ReplaceComputerDialog
                    replaced=device
                    display_name=display_name
                    on_replaced=on_replaced
                    on_cancel=Callback::new(move |_| set_confirm.set(None))
                />
            })}

            <DeviceStepSignOut />
        </div>
    }
}

/// Desktop device step for a computer that was replaced by another one (DEV-1):
/// explains what happened and offers restore-only access, "Make this my computer
/// again" (replace the computer that replaced it) and Sign out.
#[component]
fn RetiredComputerStep(
    device: GetLocalDeviceByPhysicalIdResponse,
    replaced_by: Option<DeviceSummary>,
) -> impl IntoView {
    let (_, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();

    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    let (confirming, set_confirming) = signal(false);

    let headline = retired_headline(
        replaced_by
            .as_ref()
            .map(|d| device_name(d.display_name.as_deref(), &d.platform))
            .as_deref(),
        device.retired_at.as_ref().map(format_local_date).as_deref(),
    );
    // Keeps this computer's own name when it becomes the active one again.
    let own_name = Signal::stored(device_name(
        device.display_name.as_deref(),
        &device.platform,
    ));
    // Only an active successor can be replaced back.
    let take_back_from = replaced_by.filter(|d| d.retired_at.is_none());

    let restore_device = GetOrCreateLocalDeviceResponse {
        id: device.id,
        physical_device_id: device.physical_device_id.clone(),
        display_name: device.display_name.clone(),
        platform: device.platform.clone(),
        created_at: device.created_at,
        was_created: false,
        retired_at: device.retired_at,
        replaced_by_device_id: device.replaced_by_device_id,
    };
    let on_restore_only = move |_| {
        set_loading.set(true);
        set_error.set(None);
        let device = restore_device.clone();
        spawn_local(async move {
            continue_with_device(device, set_session, set_phase, set_error, set_loading).await;
        });
    };

    let on_replaced = Callback::new(move |response: ReplaceLocalDeviceResponse| {
        set_confirming.set(false);
        set_loading.set(true);
        spawn_local(async move {
            continue_with_device(
                response.device,
                set_session,
                set_phase,
                set_error,
                set_loading,
            )
            .await;
        });
    });

    view! {
        <div data-testid="device-step-retired">
            <h2 class="text-3xl font-display font-bold gradient-text mb-2">"This computer was replaced"</h2>
            <p class="text-text-primary mb-2">{headline}</p>
            <p class="text-text-secondary mb-6">{RETIRED_DEVICE_MESSAGE}</p>

            {move || error.try_get().flatten().map(|e| view! { <ErrorAlert message=e /> })}

            <button
                type="button"
                class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                data-testid="device-step-restore-only"
                disabled=move || loading.get()
                on:click=on_restore_only
            >
                "Browse and restore files"
            </button>

            {take_back_from.clone().map(|successor| view! {
                <button
                    type="button"
                    class="mt-3 w-full px-4 py-3 rounded-xl font-medium text-text-primary border border-border hover:bg-bg transition-all disabled:opacity-50"
                    data-testid="device-step-take-back"
                    disabled=move || loading.get()
                    on:click=move |_| set_confirming.set(true)
                >
                    "Make this my computer again"
                </button>
                {move || confirming.get().then(|| view! {
                    <ReplaceComputerDialog
                        replaced=successor.clone()
                        display_name=own_name
                        note=TAKE_BACK_NOTE
                        on_replaced=on_replaced
                        on_cancel=Callback::new(move |_| set_confirming.set(false))
                    />
                })}
            })}

            <DeviceStepSignOut />
        </div>
    }
}

/// D5: taking a computer back doesn't turn its folders back on by itself.
const TAKE_BACK_NOTE: &str =
    "This computer's folders stay paused until you turn them back on in Settings \u{203a} Backups.";

/// Mobile device registration — interactive resolution flow.
/// Automatically resolves the device if possible, otherwise shows a picker or new-device form.
#[component]
fn MobileDeviceRegistration() -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();

    let (state, set_state) = signal(MobileResolutionState::Loading);
    let (error, set_error) = signal(Option::<String>::None);

    let returning_user = session.get_untracked().returning_user;

    // On mount, call resolve_mobile_device
    spawn_local({
        async move {
            match tauri_invoke_no_args::<DeviceResolutionResult>("resolve_mobile_device").await {
                Ok(DeviceResolutionResult::Resolved { device }) => {
                    apply_device_to_session(&set_session, &device);
                    navigate_after_registration(returning_user, &set_phase, is_unlocked);
                }
                Ok(DeviceResolutionResult::MultipleFound { devices }) => {
                    set_state.set(MobileResolutionState::MultipleFound(devices));
                }
                Ok(DeviceResolutionResult::NoneFound) => {
                    set_state.set(MobileResolutionState::NoneFound);
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.ui_message("Couldn't look up this device")));
                    set_state.set(MobileResolutionState::NoneFound);
                }
            }
        }
    });

    view! {
        {move || error.try_get().flatten().map(|e| view! {
            <ErrorAlert message=e />
        })}

        {move || match state.get() {
            MobileResolutionState::Loading => {
                view! {
                    <div class="text-center py-8">
                        <h2 class="text-3xl font-display font-bold gradient-text mb-2">"Detecting Device"</h2>
                        <p class="text-text-secondary">"Looking up your device..."</p>
                    </div>
                }.into_any()
            }
            MobileResolutionState::MultipleFound(ref devices) => {
                let devices = devices.clone();
                view! {
                    <MobileDevicePicker devices=devices set_parent_state=set_state />
                }.into_any()
            }
            MobileResolutionState::NoneFound => {
                view! {
                    <MobileNewDeviceForm />
                }.into_any()
            }
        }}
    }
}

/// Dropdown picker for selecting from multiple matching devices.
/// Includes a "This is a new device" option.
#[component]
fn MobileDevicePicker(
    devices: Vec<DeviceSummary>,
    set_parent_state: WriteSignal<MobileResolutionState>,
) -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();

    let returning_user = session.get_untracked().returning_user;
    let (selected, set_selected) = signal(String::new());
    let (loading, set_loading) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);

    let devices_for_lookup = devices.clone();

    let device_options = devices
        .iter()
        .map(|d| {
            let id = d.id.to_string();
            let label = d.display_name.clone().unwrap_or_else(|| {
                format!("{} ({})", d.platform, format_local_date(&d.created_at))
            });
            view! {
                <option value={id}>{label}</option>
            }
        })
        .collect_view();

    let on_confirm = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let selected_id = selected.get_untracked();

        if selected_id == "__new__" {
            // Transition parent state to NoneFound, which renders the new device form
            set_parent_state.set(MobileResolutionState::NoneFound);
            return;
        }

        let device = devices_for_lookup
            .iter()
            .find(|d| d.id.to_string() == selected_id)
            .cloned();

        let Some(device) = device else {
            let _ = set_error.try_set(Some("Please select a device".to_string()));
            return;
        };

        set_loading.set(true);
        set_error.set(None);

        spawn_local(async move {
            match tauri_invoke::<_, ()>(
                "confirm_mobile_device",
                "physical_device_id",
                device.physical_device_id.clone(),
            )
            .await
            {
                Ok(()) => {
                    apply_device_to_session(&set_session, &device);
                    navigate_after_registration(returning_user, &set_phase, is_unlocked);
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.ui_message("Couldn't confirm this device")));
                    let _ = set_loading.try_set(false);
                }
            }
        });
    };

    view! {
        <form on:submit=on_confirm>
            <h2 class="text-3xl font-display font-bold gradient-text mb-2">"Select Device"</h2>
            <p class="text-text-secondary mb-6">"Multiple devices found on this platform. Please select yours."</p>

            <div class="mb-5">
                <label class="block text-sm font-medium text-text-secondary mb-2">"Your Device"</label>
                <select
                    class="w-full bg-input border border-border rounded-xl px-4 py-3 text-text-primary focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                    on:change=move |ev| set_selected.set(event_target_value(&ev))
                    required
                >
                    <option value="" disabled selected>"Choose a device..."</option>
                    {device_options}
                    <option value="__new__">"This is a new device"</option>
                </select>
            </div>

            {move || error.try_get().flatten().map(|e| view! {
                <ErrorAlert message=e />
            })}

            <button
                type="submit"
                class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                disabled=move || loading.try_get().unwrap_or(false)
            >
                {move || if loading.try_get().unwrap_or(false) { "Confirming..." } else { "Continue" }}
            </button>
        </form>
    }
}

/// Form for registering a brand new mobile device.
#[component]
fn MobileNewDeviceForm() -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();

    let returning_user = session.get_untracked().returning_user;
    let (display_name, set_display_name) = signal(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);

    let on_register = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_loading.set(true);
        set_error.set(None);

        spawn_local(async move {
            match tauri_invoke::<_, GetOrCreateLocalDeviceResponse>(
                "get_or_create_device",
                "display_name",
                display_name.get_untracked(),
            )
            .await
            {
                Ok(resp) => {
                    set_session.update(|s| {
                        s.device_display_name = resp.display_name.clone();
                        s.local_device_id = Some(resp.id);
                        s.physical_device_id = resp.physical_device_id.clone();
                        s.device_registered = true;
                    });
                    navigate_after_registration(returning_user, &set_phase, is_unlocked);
                    return;
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.ui_message("Couldn't register this device")));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    view! {
        <form on:submit=on_register>
            <h2 class="text-3xl font-display font-bold gradient-text mb-2">"New Device"</h2>
            <p class="text-text-secondary mb-6">"Give this device a name to identify it"</p>

            <div class="mb-5">
                <label class="block text-sm font-medium text-text-secondary mb-2" for="new-device-name">"Device Name"</label>
                <input
                    type="text"
                    id="new-device-name"
                    placeholder="e.g. My iPhone"
                    class="w-full bg-input border border-border rounded-xl px-4 py-3 text-text-primary focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                    prop:value=move || display_name.try_get().unwrap_or_default()
                    on:input=move |ev| set_display_name.set(event_target_value(&ev))
                    required
                />
            </div>

            {move || error.try_get().flatten().map(|e| view! {
                <ErrorAlert message=e />
            })}

            <button
                type="submit"
                class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                disabled=move || loading.try_get().unwrap_or(false)
            >
                {move || if loading.try_get().unwrap_or(false) { "Registering..." } else { "Register Device" }}
            </button>
        </form>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The intro tells a user at the plan's limit that replacing is the way to
    /// back up this computer, and otherwise offers both choices.
    #[test]
    fn replace_step_intro_matches_the_choice() {
        assert!(replace_step_intro(true).contains("Set this one up as a new computer"));
        let at_limit = replace_step_intro(false);
        assert!(at_limit.contains("choose the computer it replaces"));
        assert!(at_limit.contains("backups are kept"));
        assert!(!at_limit.contains("new computer"));
    }

    /// D5: the take-back dialog says the folders stay paused.
    #[test]
    fn take_back_note_says_folders_stay_paused() {
        assert!(TAKE_BACK_NOTE.contains("stay paused"));
    }
}
