//! Settings › Devices (wireframe 31).
//!
//! Every device on the account (`list_all_devices`), this phone first, with
//! "This phone" and "Replaced" tags. A replaced phone (restore-only) can take
//! over from an active device with "Replace with this phone", through the
//! same replace flow and confirm sheet as the setup step (S2). Renaming a
//! device is not offered: it needs a server route that doesn't exist yet.

use api_types::local_device::{DeviceSummary, ReplaceLocalDeviceResponse};
use leptos::prelude::*;
use shared_ui::display::ToastTone;
use wasm_bindgen_futures::spawn_local;

use crate::components::main_layout::settings_view::{
    can_take_over, load_all_devices, sort_current_first,
};
use crate::mobile::copy::*;
use crate::mobile::flow::FlowError;
use crate::mobile::screens::setup::device::{
    PhoneDeviceCard, ReplaceFrom, ReplaceSheet, replace_sheet_note,
};
use crate::state::{LoadState, SessionSignal, show_toast};

/// The tag shown on a device row: this phone, a replaced device, or none.
pub(crate) fn device_tag(is_current: bool, device: &DeviceSummary) -> Option<&'static str> {
    if is_current {
        Some(SETTINGS_DEVICE_THIS_PHONE)
    } else if device.retired_at.is_some() {
        Some(SETTINGS_DEVICE_REPLACED)
    } else {
        None
    }
}

/// Settings › Devices screen body.
#[component]
pub(super) fn DevicesSettings() -> impl IntoView {
    let Some((session, set_session)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("DevicesSettings rendered without SessionSignal");
        return ().into_any();
    };
    let state = RwSignal::new(LoadState::<Vec<DeviceSummary>>::Loading);
    let replacing = RwSignal::new(None::<DeviceSummary>);

    let load = move || {
        state.set(LoadState::Loading);
        spawn_local(async move {
            let physical_device_id = session.with_untracked(|s| s.physical_device_id.clone());
            let result = load_all_devices().await.map(|mut list| {
                sort_current_first(&mut list, &physical_device_id);
                list
            });
            let _ = state.try_set(LoadState::from_result(result));
        });
    };
    load();

    // The name this phone keeps when it takes over.
    let this_name = Signal::derive(move || {
        session.with(|s| phone_device_name(s.device_display_name.as_deref(), &s.device_platform))
    });

    // Took over: this phone is the active device again (as on the desktop).
    let on_replaced = Callback::new(move |response: ReplaceLocalDeviceResponse| {
        replacing.set(None);
        let device = response.device;
        set_session.update(|s| {
            s.use_device(
                device.id,
                device.physical_device_id,
                device.display_name,
                false,
            )
        });
        show_toast(ToastTone::Success, SETTINGS_DEVICE_TAKEN_OVER);
        load();
    });

    let list_view = move || match state.get() {
        LoadState::Loading => view! {
            <div class="mob-skeleton-card" aria-busy="true">
                <span class="mob-skeleton-line"></span>
                <span class="mob-skeleton-line mob-skeleton-short"></span>
            </div>
        }
        .into_any(),
        LoadState::Failed(message) => {
            view! { <FlowError message=message on_retry=Callback::new(move |()| load()) /> }
                .into_any()
        }
        LoadState::Ready(list) if list.is_empty() => {
            view! { <p class="mob-hint">{SETTINGS_DEVICES_EMPTY}</p> }.into_any()
        }
        LoadState::Ready(list) => {
            let (physical_device_id, restore_only) =
                session.with_untracked(|s| (s.physical_device_id.clone(), s.restore_only));
            list.into_iter()
                .map(|device| {
                    let is_current = device.physical_device_id == physical_device_id;
                    let tag = device_tag(is_current, &device);
                    let offer = can_take_over(restore_only, is_current, &device);
                    let target = device.clone();
                    view! {
                        <PhoneDeviceCard device=device>
                            {tag.map(|t| view! { <span class="mob-pill mob-pill-neutral">{t}</span> })}
                            {offer.then(|| view! {
                                <button
                                    type="button"
                                    class="mob-btn mob-btn-primary"
                                    data-testid="mobile-settings-device-replace"
                                    on:click=move |_| replacing.set(Some(target.clone()))
                                >
                                    {SETTINGS_DEVICE_REPLACE_ACTION}
                                </button>
                            })}
                        </PhoneDeviceCard>
                    }
                })
                .collect_view()
                .into_any()
        }
    };

    view! {
        <div class="mob-list" data-testid="mobile-settings-devices">{list_view}</div>
        {move || replacing.get().map(|device| view! {
            <ReplaceSheet
                replaced=device
                display_name=this_name
                note=replace_sheet_note(ReplaceFrom::TakeBack)
                on_replaced=on_replaced
                on_cancel=Callback::new(move |()| replacing.set(None))
            />
        })}
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    /// A device; `retired` marks it replaced.
    fn device(retired: bool) -> DeviceSummary {
        DeviceSummary {
            id: Uuid::now_v7(),
            physical_device_id: "phys".to_string(),
            display_name: Some("Pixel".to_string()),
            platform: "android".to_string(),
            created_at: Utc::now(),
            retired_at: retired.then(Utc::now),
            replaced_by_device_id: retired.then(Uuid::now_v7),
            last_backup_at: None,
        }
    }

    /// This phone is tagged "This phone" even when it was replaced (it is
    /// still the phone in the user's hand); other replaced devices say
    /// "Replaced"; active other devices have no tag.
    #[test]
    fn tags_name_this_phone_and_replaced_devices() {
        assert_eq!(device_tag(true, &device(false)), Some("This phone"));
        assert_eq!(device_tag(true, &device(true)), Some("This phone"));
        assert_eq!(device_tag(false, &device(true)), Some("Replaced"));
        assert_eq!(device_tag(false, &device(false)), None);
    }
}
