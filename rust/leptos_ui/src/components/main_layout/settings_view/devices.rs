//! Settings → Devices: every device on the account, this one first, with
//! "Replace with this computer" for a replaced computer in restore-only mode.
//! Moved out of `settings_view.rs` unchanged so the phone Devices screen can
//! share its logic.

use super::*;

// ── Devices Section ────────────────────────────────────────────────

/// Loads every device on the account (`list_all_devices`). `Err` is the
/// message to show with Retry ("Couldn't load your devices. ..."), never an
/// empty list. Shared by the desktop Devices card and the phone Devices screen.
pub(crate) async fn load_all_devices() -> Result<Vec<DeviceSummary>, String> {
    match tauri_invoke_no_args::<ListAllDevicesResponse>("list_all_devices").await {
        Ok(resp) => Ok(resp.devices),
        Err(e) => {
            leptos::logging::warn!("Settings: failed to load devices: {e}");
            Err(format!("Couldn't load your devices. {}", e.user_message()))
        }
    }
}

/// Puts this device (`physical_device_id`) first; the others keep their order.
pub(crate) fn sort_current_first(list: &mut [DeviceSummary], physical_device_id: &str) {
    list.sort_by(|a, b| {
        let a_current = a.physical_device_id == physical_device_id;
        let b_current = b.physical_device_id == physical_device_id;
        b_current.cmp(&a_current)
    });
}

/// Whether this device may take over from `device` ("Replace with this ...").
/// DEV-1 / D3: only a replaced device (restore-only mode) can take over, never
/// from itself or from a device that is itself already replaced; an active
/// device can't replace another (the server refuses).
pub(crate) fn can_take_over(restore_only: bool, is_current: bool, device: &DeviceSummary) -> bool {
    restore_only && !is_current && device.retired_at.is_none()
}

#[component]
pub(super) fn DevicesSection() -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let (devices, set_devices) = signal(Vec::<DeviceSummary>::new());
    let (loading, set_loading) = signal(true);
    // Why the list failed to load; shown with Retry instead of "No devices
    // registered yet", which would be wrong after an error (UX-FAIL-01).
    let (load_error, set_load_error) = signal(Option::<String>::None);

    let load_devices = move || {
        let _ = set_loading.try_set(true);
        let _ = set_load_error.try_set(None);
        spawn_local(async move {
            match load_all_devices().await {
                Ok(list) => {
                    let _ = set_devices.try_set(list);
                }
                Err(message) => {
                    let _ = set_load_error.try_set(Some(message));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };
    load_devices();

    // The device being replaced by this computer (confirmation dialog open).
    let (confirm, set_confirm) = signal(Option::<DeviceSummary>::None);
    // This computer keeps its name when it becomes the active one again.
    let own_name = Signal::derive(move || {
        let s = session.get();
        device_name(s.device_display_name.as_deref(), &s.device_platform)
    });
    let on_replaced = Callback::new(
        move |response: api_types::local_device::ReplaceLocalDeviceResponse| {
            set_confirm.set(None);
            let device = response.device;
            set_session.update(|s| {
                s.use_device(
                    device.id,
                    device.physical_device_id,
                    device.display_name,
                    false,
                )
            });
            show_toast(
                shared_ui::display::ToastTone::Success,
                "This computer is your active computer again.",
            );
            load_devices();
        },
    );

    view! {
        <div class="glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M9.75 17L9 20l-1 1h8l-1-1-.75-3M3 13h18M5 17h14a2 2 0 002-2V5a2 2 0 00-2-2H5a2 2 0 00-2 2v10a2 2 0 002 2z" />
                    </svg>
                </div>
                <h3 class="text-lg font-semibold">"Devices"</h3>
            </div>

            {move || {
                if loading.get() {
                    return view! { <p class="text-text-secondary text-sm" role="status">"Loading..."</p> }.into_any();
                }
                if let Some(msg) = load_error.get() {
                    return view! {
                        <LoadError message=msg on_retry=Callback::new(move |_| load_devices()) />
                    }.into_any();
                }

                let physical_device_id = session.get().physical_device_id.clone();
                let mut list = devices.get();

                if list.is_empty() {
                    return view! { <p class="text-text-secondary text-sm">"No devices registered yet."</p> }.into_any();
                }

                sort_current_first(&mut list, &physical_device_id);

                // DEV-1 / D3: a replaced computer can take over from an active one
                // ("Make this my computer again" from Settings). An active computer
                // can't replace another (the server refuses), so the button only
                // appears in restore-only mode.
                let restore_only = session.get().restore_only;
                view! {
                    <div class="space-y-2">
                        {list.into_iter().map(|d| {
                            let is_current = d.physical_device_id == physical_device_id;
                            let can_take_over = can_take_over(restore_only, is_current, &d);
                            if !can_take_over {
                                return view! { <DeviceCard device=d is_current=is_current /> }.into_any();
                            }
                            let target = d.clone();
                            view! {
                                <DeviceCard device=d is_current=is_current>
                                    <button
                                        type="button"
                                        class="px-3 py-1.5 rounded-xl text-sm font-medium text-text-primary border border-border hover:bg-bg transition-all"
                                        data-testid="device-replace-with-this"
                                        on:click=move |_| set_confirm.set(Some(target.clone()))
                                    >
                                        "Replace with this computer"
                                    </button>
                                </DeviceCard>
                            }.into_any()
                        }).collect_view()}
                    </div>
                }.into_any()
            }}
            {move || confirm.get().map(|device| view! {
                <ReplaceComputerDialog
                    replaced=device
                    display_name=own_name
                    note=SETTINGS_TAKE_OVER_NOTE
                    on_replaced=on_replaced
                    on_cancel=Callback::new(move |_| set_confirm.set(None))
                />
            })}
        </div>
    }
}

/// D5: replacing back from Settings leaves this computer's folders paused.
const SETTINGS_TAKE_OVER_NOTE: &str =
    "This computer's folders stay paused until you turn them back on under Backups.";

#[cfg(test)]
mod tests {
    use super::*;

    /// A device summary with `physical_device_id`, replaced when `retired`.
    fn device(physical_device_id: &str, retired: bool) -> DeviceSummary {
        DeviceSummary {
            id: Uuid::now_v7(),
            physical_device_id: physical_device_id.to_string(),
            display_name: None,
            platform: "android".to_string(),
            created_at: chrono::Utc::now(),
            retired_at: retired.then(chrono::Utc::now),
            replaced_by_device_id: None,
            last_backup_at: None,
        }
    }

    /// This device moves to the top; the others keep the server's order.
    #[test]
    fn current_device_is_listed_first() {
        let mut list = vec![device("a", false), device("me", false), device("b", true)];
        sort_current_first(&mut list, "me");
        let order: Vec<&str> = list.iter().map(|d| d.physical_device_id.as_str()).collect();
        assert_eq!(order, ["me", "a", "b"]);
    }

    /// Only a replaced device (restore-only) can take over, and only from an
    /// active device that isn't itself.
    #[test]
    fn take_over_needs_restore_only_and_an_active_other_device() {
        let active = device("other", false);
        let replaced = device("old", true);
        assert!(can_take_over(true, false, &active));
        assert!(
            !can_take_over(false, false, &active),
            "active device can't replace"
        );
        assert!(!can_take_over(true, true, &active), "never from itself");
        assert!(
            !can_take_over(true, false, &replaced),
            "never from a replaced device"
        );
    }
}
