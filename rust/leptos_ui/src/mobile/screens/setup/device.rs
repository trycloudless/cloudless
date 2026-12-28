//! "This phone" (08) and the device-limit replace (12b).
//!
//! In the setup wizard the phone is looked up first (`resolve_mobile_device`)
//! and the screen shows the step the app answers; after unlock the step comes
//! with the session. A failed lookup shows why with Retry and never falls
//! through to registering a new device.
//!
//! - `Proceed`: the account knows this phone; Continue uses it.
//! - `RegisterNew`: name the phone and register it.
//! - `ChooseNewOrReplace`: set up as a new phone, or pick the device it
//!   replaces.
//! - `MustReplace` (12b, device limit): only replacing is offered.
//! - `Retired`: restore only, or take the phone back from the device that
//!   replaced it.
//!
//! "This is my existing phone" is shown only on an active device of this
//! phone's platform and asks for a second confirmation in a sheet. Replacing
//! asks for confirmation with what it does; the server's refusal (for example
//! its replace cooldown) is shown as the server words it. Every action calls
//! the shared device functions the desktop step uses.

use api_types::app_info::AppInfoResponse;
use api_types::local_device::{
    DeviceStep, DeviceSummary, GetLocalDeviceByPhysicalIdResponse, GetOrCreateLocalDeviceResponse,
    ReplaceLocalDeviceResponse,
};
use leptos::prelude::*;
use shared_ui::dialog::Sheet;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::{setup_step_text, sign_out_action};
use crate::components::common::{format_local_date, tauri_invoke_no_args};
use crate::components::device_card::{last_backup_text, replace_device};
use crate::components::setup::device_registration::{
    confirm_existing_phone, continue_with_device, looked_up_device, navigate_after_registration,
    offers_existing_phone_pick, proceed_with_known_phone, record_registered_phone, register_device,
    resolve_phone_device,
};
use crate::mobile::copy::*;
use crate::mobile::flow::{FlowActions, FlowError, FlowField, FlowScreen};
use crate::state::*;

/// Whether `name` can be sent as the phone's name: anything but blank.
pub fn name_ready(name: &str) -> bool {
    !name.trim().is_empty()
}

/// Whether "The name can't be empty." shows under the name field: only once
/// the user has edited the field or tried to submit (`touched`) and the
/// current value is blank. The field is prefilled asynchronously with the
/// device model, so the message must never be decided before that or shown
/// next to a valid prefilled name.
pub fn name_empty_message_visible(value: &str, touched: bool) -> bool {
    touched && !name_ready(value)
}

/// The phone's name field with its empty-name message. `touched` turns true on
/// the first edit (input events bubble up from the field) and screens set it
/// when the user submits; the message then follows the current value.
#[component]
fn PhoneNameField(
    id: &'static str,
    name: RwSignal<String>,
    touched: RwSignal<bool>,
) -> impl IntoView {
    view! {
        <div on:input=move |_| touched.set(true)>
            <FlowField
                id=id
                label=DEVICE_NAME_LABEL
                value=name
                testid="mobile-device-name-input"
            />
            {move || name_empty_message_visible(&name.get(), touched.get()).then(|| view! {
                <p class="mob-hint" role="alert" data-testid="mobile-device-name-empty">
                    {DEVICE_NAME_HINT}
                </p>
            })}
        </div>
    }
}

/// The name a new phone's field starts with: the device model the device
/// plugin reports ("iPhone", "Pixel 8"), or the per-platform fallback
/// ([`default_phone_name`]) when the model is unknown, blank or the OS host
/// name "mobile-device".
pub fn suggested_phone_name(model: Option<&str>, platform: &str) -> String {
    match model.map(str::trim) {
        Some(model) if !model.is_empty() && model != "mobile-device" => model.to_string(),
        _ => default_phone_name(platform).to_string(),
    }
}

/// Fills the name field with the device model once `get_app_info` answers,
/// but only while the field still holds the fallback name: a name the user
/// has started typing is never replaced. A failed call keeps the fallback.
fn prefill_model_name(name: RwSignal<String>, platform: String) {
    spawn_local(async move {
        let model = match tauri_invoke_no_args::<AppInfoResponse>("get_app_info").await {
            Ok(info) => info.model,
            Err(e) => {
                leptos::logging::warn!("get_app_info failed: {}", e);
                None
            }
        };
        let fallback = default_phone_name(&platform);
        let suggested = suggested_phone_name(model.as_deref(), &platform);
        let _ = name.try_update(|current| {
            if current == fallback {
                *current = suggested;
            }
        });
    });
}

/// The device step to show for the first render: the one the unlock flow
/// handed over, or `None` when the wizard has to look the phone up.
fn initial_lookup(step: Option<DeviceStep>) -> Lookup {
    match step {
        Some(step) => Lookup::Step(Box::new(step)),
        None => Lookup::Loading,
    }
}

/// What the screen shows while the phone's device step is known or not.
#[derive(Debug, Clone)]
enum Lookup {
    Loading,
    /// The lookup failed: the message, shown with Retry.
    Failed(String),
    Step(Box<DeviceStep>),
}

/// The step line: shown in the setup wizard, not after unlock (a returning
/// user isn't on "step 3 of 5").
fn step_line(in_wizard: bool) -> String {
    if in_wizard {
        setup_step_text(SetupStep::Device)
    } else {
        String::new()
    }
}

/// The device screen: looks the phone up when needed and shows its step.
#[component]
pub fn DeviceScreen() -> impl IntoView {
    let (session, _) = use_context::<SessionSignal>().unwrap();
    let handed_over = session.get_untracked().device_step;
    let in_wizard = handed_over.is_none();
    let state = RwSignal::new(initial_lookup(handed_over));

    let resolve = move || {
        state.set(Lookup::Loading);
        spawn_local(async move {
            let next = match resolve_phone_device().await {
                Ok(step) => Lookup::Step(Box::new(step)),
                Err(message) => Lookup::Failed(message),
            };
            let _ = state.try_set(next);
        });
    };
    if in_wizard {
        resolve();
    }

    move || {
        match state.get() {
        Lookup::Loading => view! {
            <FlowScreen
                title=DEVICE_LOOKUP_TITLE
                lead=DEVICE_LOOKUP_LEAD
                step=step_line(in_wizard)
                testid="mobile-device-loading"
                trailing=sign_out_action()
            >
                <p class="mob-status" role="status">{DEVICE_LOOKUP_LEAD}</p>
            </FlowScreen>
        }
        .into_any(),
        Lookup::Failed(message) => view! {
            <FlowScreen
                title=DEVICE_LOOKUP_FAILED_TITLE
                step=step_line(in_wizard)
                testid="mobile-device-failed"
                trailing=sign_out_action()
            >
                <FlowError message=for_phone(&message) on_retry=Callback::new(move |()| resolve()) />
            </FlowScreen>
        }
        .into_any(),
        Lookup::Step(step) => step_view(*step, in_wizard),
    }
    }
}

/// The view for one device step.
fn step_view(step: DeviceStep, in_wizard: bool) -> AnyView {
    match step {
        DeviceStep::Proceed { device } => {
            view! { <KnownPhone device=device in_wizard=in_wizard /> }.into_any()
        }
        DeviceStep::RegisterNew => view! { <NewPhone in_wizard=in_wizard /> }.into_any(),
        DeviceStep::ChooseNewOrReplace { replaceable } => view! {
            <ChooseDevice replaceable=replaceable allow_new=true in_wizard=in_wizard />
        }
        .into_any(),
        DeviceStep::MustReplace { replaceable } => view! {
            <ChooseDevice replaceable=replaceable allow_new=false in_wizard=in_wizard />
        }
        .into_any(),
        DeviceStep::Retired {
            device,
            replaced_by,
        } => view! { <RetiredPhone device=device replaced_by=replaced_by /> }.into_any(),
    }
}

/// `Proceed`: the account already knows this phone. Unlike the desktop
/// component, which carries on by itself, the phone shows the device and
/// waits for Continue, so Back from Storage doesn't bounce straight forward.
#[component]
fn KnownPhone(device: GetLocalDeviceByPhysicalIdResponse, in_wizard: bool) -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();
    let returning_user = session.get_untracked().returning_user;
    let name = phone_device_name(device.display_name.as_deref(), &device.platform);

    let on_continue = move |_| {
        proceed_with_known_phone(&device, returning_user, set_session, set_phase, is_unlocked)
    };

    view! {
        <FlowScreen
            title=DEVICE_KNOWN_TITLE
            lead=DEVICE_KNOWN_LEAD
            step=step_line(in_wizard)
            testid="mobile-device-known"
            trailing=sign_out_action()
        >
            <div class="mob-card">
                <p class="mob-card-title" data-testid="mobile-device-name">{name}</p>
            </div>
            <FlowActions slot>
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-device-continue"
                    on:click=on_continue
                >
                    {CONTINUE_LABEL}
                </button>
            </FlowActions>
        </FlowScreen>
    }
}

/// `RegisterNew`: a phone the account doesn't know. The name starts as the
/// device model, or "My iPhone" / "My Android phone" when it is unknown
/// (never "mobile-device"), stays editable and can't be blank.
#[component]
fn NewPhone(in_wizard: bool) -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();
    let returning_user = session.get_untracked().returning_user;
    let platform = session.get_untracked().device_platform;
    let name = RwSignal::new(default_phone_name(&platform).to_string());
    prefill_model_name(name, platform.clone());
    let touched = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let loading = RwSignal::new(false);

    let on_register = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        touched.set(true);
        let display_name = name.get_untracked().trim().to_string();
        if loading.get_untracked() || !name_ready(&display_name) {
            return;
        }
        loading.set(true);
        error.set(None);
        spawn_local(async move {
            match register_device(display_name).await {
                Ok(resp) => {
                    record_registered_phone(set_session, &resp);
                    navigate_after_registration(returning_user, &set_phase, is_unlocked);
                    return;
                }
                Err(e) => {
                    let _ = error.try_set(Some(for_phone(&e.ui_message(DEVICE_REGISTER_FAILED))));
                }
            }
            let _ = loading.try_set(false);
        });
    };

    view! {
        <FlowScreen
            title=DEVICE_NEW_TITLE
            lead=DEVICE_NEW_LEAD
            step=step_line(in_wizard)
            testid="mobile-device-new"
            trailing=sign_out_action()
        >
            <form id="mobile-device-new-form" class="mob-form" on:submit=on_register>
                <PhoneNameField id="mobile-device-name" name=name touched=touched />
            </form>
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            <FlowActions slot>
                <button
                    type="submit"
                    form="mobile-device-new-form"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-device-register"
                    disabled=move || loading.get() || !name_ready(&name.get())
                >
                    {move || if loading.get() { DEVICE_REGISTER_BUSY } else { DEVICE_REGISTER_ACTION }}
                </button>
            </FlowActions>
        </FlowScreen>
    }
}

/// The sheet open on the choose step, if any.
#[derive(Debug, Clone)]
enum Confirming {
    /// "This is my existing phone" on this device.
    Existing(DeviceSummary),
    /// "This phone replaces it" on this device.
    Replace(DeviceSummary),
}

/// `ChooseNewOrReplace` (`allow_new`) and `MustReplace` (12b, device limit):
/// set up as a new phone (when allowed), or pick a device from the list.
#[component]
fn ChooseDevice(
    replaceable: Vec<DeviceSummary>,
    allow_new: bool,
    in_wizard: bool,
) -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let platform = session.get_untracked().device_platform;
    let name = RwSignal::new(default_phone_name(&platform).to_string());
    prefill_model_name(name, platform.clone());
    let touched = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let loading = RwSignal::new(false);
    let confirming = RwSignal::new(None::<Confirming>);
    let set_error = error.write_only();
    let set_loading = loading.write_only();

    // "Set up as a new phone": the server still enforces the plan's device
    // limit and says so if it is reached.
    let on_new = move |_| {
        touched.set(true);
        let display_name = name.get_untracked().trim().to_string();
        if loading.get_untracked() || !name_ready(&display_name) {
            return;
        }
        loading.set(true);
        error.set(None);
        spawn_local(async move {
            match register_device(display_name).await {
                Ok(device) => {
                    continue_with_device(device, set_session, set_phase, set_error, set_loading)
                        .await;
                }
                Err(e) => {
                    let _ = error.try_set(Some(for_phone(&e.ui_message(DEVICE_NEW_FAILED))));
                    let _ = loading.try_set(false);
                }
            }
        });
    };

    // Second confirmation of "This is my existing phone" (MOB-DEV-1).
    let on_existing = Callback::new(move |physical_device_id: String| {
        confirming.set(None);
        loading.set(true);
        error.set(None);
        spawn_local(async move {
            match confirm_existing_phone(physical_device_id).await {
                Ok(device) => {
                    continue_with_device(device, set_session, set_phase, set_error, set_loading)
                        .await;
                }
                Err(message) => {
                    let _ = error.try_set(Some(for_phone(&message)));
                    let _ = loading.try_set(false);
                }
            }
        });
    });

    let on_replaced = Callback::new(move |response: ReplaceLocalDeviceResponse| {
        confirming.set(None);
        loading.set(true);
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
    let on_cancel = Callback::new(move |()| confirming.set(None));

    let cards = replaceable
        .into_iter()
        .map(|device| {
            let can_be_this_phone = offers_existing_phone_pick(&device, true, &platform);
            let for_existing = device.clone();
            let for_replace = device.clone();
            view! {
                <PhoneDeviceCard device=device>
                    {can_be_this_phone.then(|| view! {
                        <button
                            type="button"
                            class="mob-btn mob-btn-secondary"
                            data-testid="mobile-device-existing-pick"
                            disabled=move || loading.get()
                            on:click=move |_| confirming.set(Some(Confirming::Existing(for_existing.clone())))
                        >
                            {DEVICE_EXISTING_PICK}
                        </button>
                    })}
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-device-replace-pick"
                        disabled=move || loading.get() || !name_ready(&name.get())
                        on:click=move |_| confirming.set(Some(Confirming::Replace(for_replace.clone())))
                    >
                        {DEVICE_REPLACE_PICK}
                    </button>
                </PhoneDeviceCard>
            }
        })
        .collect_view();

    let (title, lead, list_heading) = choose_texts(allow_new);
    let display_name = Signal::derive(move || name.get().trim().to_string());

    view! {
        <FlowScreen
            title=title
            lead=lead
            step=step_line(in_wizard)
            testid=if allow_new { "mobile-device-choose" } else { "mobile-device-limit" }
            trailing=sign_out_action()
        >
            <PhoneNameField id="mobile-device-step-name" name=name touched=touched />
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            <p class="mob-label">{list_heading}</p>
            <div class="mob-list">{cards}</div>
            {move || confirming.get().map(|c| match c {
                Confirming::Existing(device) => view! {
                    <ExistingPhoneSheet device=device on_confirm=on_existing on_cancel=on_cancel />
                }
                .into_any(),
                Confirming::Replace(device) => view! {
                    <ReplaceSheet
                        replaced=device
                        display_name=display_name
                        note=replace_sheet_note(ReplaceFrom::NewPhone)
                        on_replaced=on_replaced
                        on_cancel=on_cancel
                    />
                }
                .into_any(),
            })}
            <FlowActions slot>
                {allow_new.then(|| view! {
                    <button
                        type="button"
                        class="mob-btn mob-btn-primary"
                        data-testid="mobile-device-new-phone"
                        disabled=move || loading.get() || !name_ready(&name.get())
                        on:click=on_new
                    >
                        {move || if loading.get() { DEVICE_NEW_BUSY } else { DEVICE_NEW_ACTION }}
                    </button>
                })}
            </FlowActions>
        </FlowScreen>
    }
}

/// Title, lead and list heading of the choose step: with room on the plan
/// both choices are offered; at the device limit (12b) only replacing is,
/// without any purchase wording.
pub fn choose_texts(allow_new: bool) -> (&'static str, &'static str, &'static str) {
    if allow_new {
        (DEVICE_CHOOSE_TITLE, DEVICE_CHOOSE_LEAD, DEVICE_LIST_HEADING)
    } else {
        (
            DEVICE_LIMIT_TITLE,
            DEVICE_LIMIT_LEAD,
            DEVICE_LIST_HEADING_LIMIT,
        )
    }
}

/// A device on the account: name, platform and last backup, with actions.
#[component]
pub(crate) fn PhoneDeviceCard(device: DeviceSummary, children: Children) -> impl IntoView {
    let name = phone_device_name(device.display_name.as_deref(), &device.platform);
    let last_backup = last_backup_text(
        device
            .last_backup_at
            .as_ref()
            .map(format_local_date)
            .as_deref(),
    );
    view! {
        <div class="mob-card" data-testid="mobile-device-card">
            <p class="mob-card-title">{name}</p>
            <p class="mob-hint">{format!("{} \u{00b7} {}", device.platform, last_backup)}</p>
            <div class="mob-card-actions">{children()}</div>
        </div>
    }
}

/// Second confirmation before "This is my existing phone" is used: this phone
/// then carries on as `device`. Nothing is sent until Yes.
#[component]
fn ExistingPhoneSheet(
    device: DeviceSummary,
    on_confirm: Callback<String>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let name = phone_device_name(device.display_name.as_deref(), &device.platform);
    let physical_device_id = device.physical_device_id;
    view! {
        <Sheet title=DEVICE_EXISTING_CONFIRM_TITLE on_close=on_cancel>
            <div class="mob-sheet-stack" data-testid="mobile-device-existing-sheet">
                <p class="mob-card-title">{name}</p>
                <p class="mob-flow-lead">{DEVICE_EXISTING_CONFIRM_BODY}</p>
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-device-existing-confirm"
                    on:click=move |_| on_confirm.run(physical_device_id.clone())
                >
                    {DEVICE_EXISTING_CONFIRM_ACTION}
                </button>
                <button type="button" class="mob-btn mob-btn-secondary" on:click=move |_| on_cancel.run(())>
                    {CANCEL_LABEL}
                </button>
            </div>
        </Sheet>
    }
}

/// Where a replace sheet is opened from, which decides its extra line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplaceFrom {
    /// Choose-device flow: this phone has no device record yet, so the server
    /// creates one and the phone starts with no folders.
    NewPhone,
    /// "Make this my phone again" (retired screen or Settings > Devices): the
    /// server reactivates this phone's own record, folders included (paused).
    TakeBack,
}

/// The extra line under the replace consequences for `from`. Kept in one
/// place so the two take-back entry points can't drift apart and the
/// "starts with no folders" line can't appear on a take-back.
pub(crate) fn replace_sheet_note(from: ReplaceFrom) -> &'static str {
    match from {
        ReplaceFrom::NewPhone => DEVICE_REPLACE_NEW_PHONE_NOTE,
        ReplaceFrom::TakeBack => DEVICE_TAKE_BACK_NOTE,
    }
}

/// Confirm sheet for "replace `replaced` with this phone" (12b): says what
/// replacing does and only replaces on the explicit confirm. A refusal (the
/// replace cooldown, a device that is already active) is shown as the server
/// words it and the sheet stays open.
#[component]
pub(crate) fn ReplaceSheet(
    replaced: DeviceSummary,
    /// The name this phone gets (or keeps).
    #[prop(into)]
    display_name: Signal<String>,
    /// Extra line under the consequences (taking a phone back).
    #[prop(optional)]
    note: Option<&'static str>,
    on_replaced: Callback<ReplaceLocalDeviceResponse>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let old_name = phone_device_name(replaced.display_name.as_deref(), &replaced.platform);
    let replaced_id: Uuid = replaced.id;
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let on_confirm = move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        let name = display_name.get_untracked();
        spawn_local(async move {
            match replace_device(replaced_id, name).await {
                Ok(response) => on_replaced.run(response),
                Err(e) => {
                    // The server's own wording (e.g. when the next replace is
                    // allowed), unchanged.
                    let _ = error.try_set(Some(e.ui_message(DEVICE_REPLACE_FAILED)));
                    let _ = busy.try_set(false);
                }
            }
        });
    };

    view! {
        <Sheet title=replace_phone_title(&old_name) on_close=on_cancel>
            <div class="mob-sheet-stack" data-testid="mobile-device-replace-sheet">
                <p class="mob-flow-lead">{replace_phone_consequences(&old_name)}</p>
                {note.map(|n| view! { <p class="mob-hint">{n}</p> })}
                {move || error.get().map(|m| view! { <FlowError message=m /> })}
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-device-replace-confirm"
                    disabled=move || busy.get()
                    on:click=on_confirm
                >
                    {move || if busy.get() { DEVICE_REPLACE_BUSY } else { DEVICE_REPLACE_CONFIRM }}
                </button>
                <button
                    type="button"
                    class="mob-btn mob-btn-secondary"
                    disabled=move || busy.get()
                    on:click=move |_| on_cancel.run(())
                >
                    {CANCEL_LABEL}
                </button>
            </div>
        </Sheet>
    }
}

/// `Retired`: this phone was replaced. Restore-only access, or "Make this my
/// phone again" when the device that replaced it is still active.
#[component]
fn RetiredPhone(
    device: GetLocalDeviceByPhysicalIdResponse,
    replaced_by: Option<DeviceSummary>,
) -> impl IntoView {
    let (_, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let error = RwSignal::new(None::<String>);
    let loading = RwSignal::new(false);
    let confirming = RwSignal::new(false);
    let set_error = error.write_only();
    let set_loading = loading.write_only();

    let headline = phone_retired_headline(
        replaced_by
            .as_ref()
            .map(|d| phone_device_name(d.display_name.as_deref(), &d.platform))
            .as_deref(),
        device.retired_at.as_ref().map(format_local_date).as_deref(),
    );
    // The phone keeps its own name when it becomes the active device again.
    let own_name = Signal::stored(phone_device_name(
        device.display_name.as_deref(),
        &device.platform,
    ));
    // Only an active successor can be replaced back.
    let take_back_from = replaced_by.filter(|d| d.retired_at.is_none());
    let can_take_back = take_back_from.is_some();

    let restore_device: GetOrCreateLocalDeviceResponse = looked_up_device(&device);
    let on_restore_only = move |_| {
        if loading.get_untracked() {
            return;
        }
        loading.set(true);
        error.set(None);
        let device = restore_device.clone();
        spawn_local(async move {
            continue_with_device(device, set_session, set_phase, set_error, set_loading).await;
        });
    };

    let on_replaced = Callback::new(move |response: ReplaceLocalDeviceResponse| {
        confirming.set(false);
        loading.set(true);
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
        <FlowScreen
            title=PHONE_RETIRED_TITLE
            lead=headline
            testid="mobile-device-retired"
            trailing=sign_out_action()
        >
            <p class="mob-hint">{PHONE_RETIRED_MESSAGE}</p>
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            {take_back_from.map(|successor| move || confirming.get().then(|| view! {
                <ReplaceSheet
                    replaced=successor.clone()
                    display_name=own_name
                    note=replace_sheet_note(ReplaceFrom::TakeBack)
                    on_replaced=on_replaced
                    on_cancel=Callback::new(move |()| confirming.set(false))
                />
            }))}
            <FlowActions slot>
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-device-restore-only"
                    disabled=move || loading.get()
                    on:click=on_restore_only
                >
                    {DEVICE_RESTORE_ONLY_ACTION}
                </button>
                {can_take_back.then(|| view! {
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-device-take-back"
                        disabled=move || loading.get()
                        on:click=move |_| confirming.set(true)
                    >
                        {DEVICE_TAKE_BACK_ACTION}
                    </button>
                })}
            </FlowActions>
        </FlowScreen>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A blank or whitespace-only name can't be sent; anything else can.
    #[test]
    fn name_must_not_be_blank() {
        assert!(!name_ready(""));
        assert!(!name_ready("   "));
        assert!(name_ready("My iPhone"));
        assert!(name_ready(" Pixel "));
    }

    /// The empty-name message never shows before the user touched the field,
    /// even while the value is blank (the model prefill may still be on its
    /// way), and never next to a valid name such as the prefilled "Pixel 8".
    /// After an edit or a submit it follows the current value.
    #[test]
    fn empty_name_message_only_after_touch_and_only_when_blank() {
        // Untouched: hidden whatever the value (fallback, prefill, or blank).
        assert!(!name_empty_message_visible("", false));
        assert!(!name_empty_message_visible("My Android phone", false));
        assert!(!name_empty_message_visible("Pixel 8", false));
        // Touched: shown only while the value is blank or whitespace.
        assert!(name_empty_message_visible("", true));
        assert!(name_empty_message_visible("   ", true));
        assert!(!name_empty_message_visible("Pixel 8", true));
        // The user cleared the field and typed a name again: hidden again.
        assert!(!name_empty_message_visible("Rohit's phone", true));
    }

    /// Screen 08's name starts as the device model; an unknown, blank or
    /// host-name answer falls back to the per-platform name.
    #[test]
    fn suggested_name_is_the_model_or_the_fallback() {
        assert_eq!(suggested_phone_name(Some("Pixel 8"), "android"), "Pixel 8");
        assert_eq!(suggested_phone_name(Some(" iPhone "), "ios"), "iPhone");
        assert_eq!(suggested_phone_name(None, "ios"), "My iPhone");
        assert_eq!(
            suggested_phone_name(Some("  "), "android"),
            "My Android phone"
        );
        assert_eq!(
            suggested_phone_name(Some("mobile-device"), "android"),
            "My Android phone"
        );
    }

    /// The wizard looks the phone up first; a step handed over by unlock is
    /// shown straight away.
    #[test]
    fn handed_over_step_skips_the_lookup() {
        assert!(matches!(initial_lookup(None), Lookup::Loading));
        assert!(matches!(
            initial_lookup(Some(DeviceStep::RegisterNew)),
            Lookup::Step(step) if matches!(*step, DeviceStep::RegisterNew)
        ));
    }

    /// The step line is shown only in the wizard.
    #[test]
    fn step_line_only_in_the_wizard() {
        assert_eq!(step_line(true), "Step 3 of 5 \u{2014} Device");
        assert_eq!(step_line(false), "");
    }

    /// A new phone replacing a device is told it starts with no folders; a
    /// phone taken back is told its own folders stay paused instead, because
    /// the server reactivates its own record rather than creating a new one.
    #[test]
    fn replace_note_depends_on_where_the_sheet_opens() {
        assert_eq!(
            replace_sheet_note(ReplaceFrom::NewPhone),
            DEVICE_REPLACE_NEW_PHONE_NOTE
        );
        assert_eq!(
            replace_sheet_note(ReplaceFrom::TakeBack),
            DEVICE_TAKE_BACK_NOTE
        );
    }

    /// At the device limit the texts only talk about replacing; with room
    /// they offer both. Neither says "computer" or mentions buying anything.
    #[test]
    fn choose_texts_match_the_choice() {
        let (title, lead, heading) = choose_texts(true);
        assert_eq!(title, DEVICE_CHOOSE_TITLE);
        assert!(lead.contains("new device"));
        assert!(heading.starts_with("Or"));
        let (title, lead, heading) = choose_texts(false);
        assert_eq!(title, DEVICE_LIMIT_TITLE);
        assert!(!lead.contains("new device"));
        assert!(lead.contains("backups are kept"));
        assert!(!heading.starts_with("Or"));
        for text in [lead, DEVICE_CHOOSE_LEAD] {
            let lower = text.to_lowercase();
            assert!(!lower.contains("computer"));
            assert!(!lower.contains("upgrade"));
            assert!(!lower.contains("buy"));
        }
    }
}
