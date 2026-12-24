//! Recovery key flow shared by the setup wizard, the unlock nudge and Settings.
//!
//! The desktop app generates the key and keeps it in memory only
//! (`begin_recovery_key`). The UI shows it once, asks the user to acknowledge that
//! CloudLess cannot recover the key or reset the encryption password, and then asks
//! them to type it back. Only `confirm_recovery_key`, which compares the typed value
//! in Rust, stores the key on the server. The secret never travels back from the UI
//! as "the key to store": the UI only sends what the user typed.
//!
//! Nothing is stored before confirmation, so cancelling (or closing the app) leaves
//! the account exactly as it was, including any existing recovery key.
//!
//! In the phone app (`phone_platform` set) the same flow uses the device
//! plugin, always through Rust commands. Copy goes through `copy_sensitive_text` (a sensitive, local-only clipboard entry
//! cleared after a short delay), "Save to Files / share" replaces "Download .txt"
//! (`share_text`, no file written by the app), and the privacy screen
//! (`set_privacy_screen`) is on while the key is shown or typed back. The phone
//! mode also turns on from the session's platform when a caller passes no
//! `phone_platform` (Settings), see [`flow_phone_platform`]. Key
//! creation, confirmation and storage are the same commands as on desktop.

use api_types::encryption::{
    BeginRecoveryKeyRequest, BeginRecoveryKeyResponse, ConfirmRecoveryKeyRequest, RecoveryKeyMode,
};
use leptos::prelude::*;
use leptos::wasm_bindgen::{JsCast, JsValue};
use shared_ui::display::ErrorAlert;
use shared_ui::forms::{aria_describedby, aria_invalid};
use wasm_bindgen_futures::{JsFuture, spawn_local};

use crate::components::common::{
    download_text_file, is_mobile_platform, tauri_invoke, tauri_invoke_no_args,
};
use crate::components::recovery_export_copy::KEY_LOCATION_ADVICE;
use crate::state::show_error_toast;

/// Id of the "typed key doesn't match" message, referenced by the textarea's
/// `aria-describedby` while the message is shown (UX-A11Y-05).
const CONFIRM_ERROR_ID: &str = "recovery-key-confirm-error";

/// Steps of the flow, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waiting for `begin_recovery_key`.
    Generating,
    /// Show the key, copy/download, and the two acknowledgements.
    Display,
    /// The user types the key back.
    Confirm,
    /// Stored on the server.
    Success,
}

/// Result of the last copy attempt, shown next to the copy button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyState {
    Idle,
    Copied,
    /// Phone copy: the clipboard is cleared after this many seconds.
    CopiedClears(u64),
    Failed,
}

/// The copy state once the phone's clear timer fires.
///
/// `timer_copy` is the copy count when the timer was started and `latest_copy`
/// the count now. The note goes back to [`CopyState::Idle`] (just the Copy
/// button) only if no newer copy started its own timer, so a second tap is not
/// cut short by the first tap's timer. Any other state (a later failure, the
/// desktop `Copied` note) is left alone.
fn copy_state_after_clear(state: CopyState, timer_copy: u32, latest_copy: u32) -> CopyState {
    match state {
        CopyState::CopiedClears(_) if timer_copy == latest_copy => CopyState::Idle,
        other => other,
    }
}

/// The note after a phone copy (wireframe 10): "Copied. Clears in 60 s".
pub(crate) fn copied_clears_text(secs: u64) -> String {
    format!("Copied. Clears in {secs} s")
}

/// The note when the copy failed. The phone has no download, so it points
/// at Save to Files / share instead.
pub(crate) fn copy_failed_text(phone: bool) -> &'static str {
    if phone {
        // proposed copy
        "Couldn't copy to the clipboard. Select the key and copy it by hand, or use Save to Files / share."
    } else {
        "Couldn't copy to the clipboard. Select the key and copy it by hand, or download it."
    }
}

/// The line under the key on a phone saying what the privacy screen does.
/// Honest per platform: Android blocks screenshots and the app switcher
/// preview (`FLAG_SECURE`); iOS can only hide the key in the app switcher,
/// it cannot block screenshots. `None` off a phone.
pub(crate) fn privacy_note(platform: &str) -> Option<&'static str> {
    match platform {
        // proposed copy (wireframe 10)
        "android" => {
            Some("Screenshots and the app switcher preview are blocked while the key is shown.")
        }
        // proposed copy
        "ios" => Some(
            "The key is hidden in the app switcher while it is shown. Screenshots can't be blocked on iPhone, so don't take one.",
        ),
        _ => None,
    }
}

/// The `phone_platform` prop for a platform name from the session: the
/// name on Android and iOS, `None` elsewhere (desktop, or the phone build
/// run on a desktop for development, where the device commands refuse).
/// Only the phone screens (the `mobile` build) call it.
#[cfg_attr(not(feature = "mobile"), allow(dead_code))]
pub(crate) fn phone_platform_for(platform: &str) -> Option<String> {
    is_mobile_platform(platform).then(|| platform.to_string())
}

/// The phone platform the flow runs with: the caller's `phone_platform`
/// prop when given, else the session's platform when it is Android or iOS.
///
/// The fallback is what makes the privacy screen and the share action
/// reach every entry point. Settings > Security reuses the desktop
/// `RecoveryKeyModal`, which never passed the prop, so on iOS the new key
/// was readable in the app switcher (F-9) and "Download .txt" was shown
/// (F-10). The desktop build passes no session platform (see
/// [`session_phone_platform`]), so it keeps the desktop behaviour.
pub(crate) fn flow_phone_platform(
    prop: Option<String>,
    session_platform: Option<&str>,
) -> Option<String> {
    prop.or_else(|| session_platform.and_then(phone_platform_for))
}

/// The session's platform name in the phone build, `None` in the desktop
/// build or without a session in context.
fn session_platform_name() -> Option<String> {
    #[cfg(feature = "mobile")]
    {
        use_context::<crate::state::SessionSignal>()
            .map(|(s, _)| s.with_untracked(|s| s.device_platform.clone()))
    }
    #[cfg(not(feature = "mobile"))]
    {
        None
    }
}

/// The phone platform from the session, for screens that show or type a
/// recovery key outside [`RecoveryKeyFlow`] (the unlock screen's recovery
/// step). `None` on desktop.
#[cfg_attr(not(feature = "mobile"), allow(dead_code))]
pub(crate) fn session_phone_platform() -> Option<String> {
    flow_phone_platform(None, session_platform_name().as_deref())
}

/// Keep the phone's privacy screen on while `wanted` is true, and turn it
/// off when the calling component goes away (done, cancel, sign-out, lock).
/// Does nothing unless `phone` is set. The one place every recovery key
/// screen turns the cover on and off, so they cannot drift apart.
pub(crate) fn privacy_screen_while(phone: bool, wanted: Signal<bool>) {
    if !phone {
        return;
    }
    let privacy_on = RwSignal::new(false);
    Effect::new(move || {
        let want = wanted.get();
        if want != privacy_on.get_untracked() {
            privacy_on.set(want);
            set_privacy_screen(want);
        }
    });
    on_cleanup(move || {
        if privacy_on.try_get_untracked().unwrap_or(false) {
            set_privacy_screen(false);
        }
    });
}

/// Label of the "save the key" button. On a phone it is the share sheet
/// (`share_text`), because neither WKWebView nor the Android WebView saves a
/// `blob:` download: the desktop "Download .txt" silently did nothing there.
/// Every recovery key screen takes the label from here.
fn save_action_label(phone: bool) -> &'static str {
    if phone {
        "Save to Files / share"
    } else {
        "Download .txt"
    }
}

/// Whether the privacy screen should be on in `phase`: while the key is
/// shown and while it is typed back (the typed text is the key too). Off
/// while generating and once it is saved.
fn privacy_wanted(phase: Phase) -> bool {
    matches!(phase, Phase::Display | Phase::Confirm)
}

/// Turn the phone's privacy screen on or off (`set_privacy_screen`). A
/// failure is logged and shown as a toast: the user should know the key is
/// not protected, but the flow itself carries on.
fn set_privacy_screen(enabled: bool) {
    spawn_local(async move {
        if let Err(e) = tauri_invoke::<_, ()>("set_privacy_screen", "enabled", enabled).await {
            leptos::logging::warn!("set_privacy_screen({enabled}) failed: {e}");
            if enabled {
                // proposed copy
                show_error_toast(format!(
                    "Couldn't turn on the privacy screen. {}",
                    e.user_message()
                ));
            }
        }
    });
}

/// Whether the user may submit the typed key.
///
/// Both acknowledgements must be ticked ("CloudLess cannot recover this key" and
/// "CloudLess cannot reset my encryption password") and something must have been
/// typed. Whether the typed value is *right* is decided by the desktop app, not here.
pub(crate) fn recovery_ack_complete(
    ack_cannot_recover: bool,
    ack_cannot_reset: bool,
    typed_nonempty: bool,
) -> bool {
    ack_cannot_recover && ack_cannot_reset && typed_nonempty
}

/// Whether the typed text counts as "something typed". Whitespace alone does not.
pub(crate) fn typed_key_present(typed: &str) -> bool {
    !typed.trim().is_empty()
}

/// Write `text` to the clipboard and wait for the browser to confirm.
///
/// Returns `false` if the Clipboard API is missing or the write is rejected, so the
/// UI can tell the user to copy by hand instead of claiming success.
///
/// Also used by the phone's path sheet (`mobile::path_label`) for text that
/// is not a secret, so nothing clears it later.
pub(crate) async fn copy_text_to_clipboard(text: &str) -> bool {
    let Some(window) = leptos::web_sys::window() else {
        return false;
    };
    let promise = js_sys::Reflect::get(&window, &JsValue::from_str("navigator"))
        .and_then(|nav| js_sys::Reflect::get(&nav, &JsValue::from_str("clipboard")))
        .and_then(|clipboard| {
            let write_fn = js_sys::Reflect::get(&clipboard, &JsValue::from_str("writeText"))?;
            let write_fn: js_sys::Function = write_fn.dyn_into()?;
            write_fn.call1(&clipboard, &JsValue::from_str(text))
        })
        .and_then(|p| p.dyn_into::<js_sys::Promise>());
    match promise {
        Ok(p) => JsFuture::from(p).await.is_ok(),
        Err(_) => false,
    }
}

/// Read a checkbox's checked state from its change event.
fn checkbox_checked(ev: &leptos::ev::Event) -> bool {
    ev.target()
        .and_then(|t| t.dyn_into::<leptos::web_sys::HtmlInputElement>().ok())
        .map(|i| i.checked())
        .unwrap_or(false)
}

/// The recovery key flow body (no modal chrome; callers wrap it as needed).
///
/// - `mode`: `Create` refuses to overwrite an existing key; `Replace` swaps the key
///   only after confirmation.
/// - `on_done`: called when the user clicks Done after the key was stored.
/// - `on_cancel`: when given, a cancel button is shown (labelled `cancel_label`). The
///   pending in-memory key is dropped before the callback runs. The setup wizard
///   passes `None` because that step cannot be skipped.
/// - `phone_platform`: `Some("android" | "ios")` in the phone app, for the
///   sensitive clipboard, Save to Files / share and the privacy screen. `None`
///   (desktop) keeps the web clipboard and "Download .txt".
#[component]
pub fn RecoveryKeyFlow(
    mode: RecoveryKeyMode,
    on_done: Callback<()>,
    #[prop(optional)] on_cancel: Option<Callback<()>>,
    #[prop(default = "Cancel")] cancel_label: &'static str,
    #[prop(default = None)] phone_platform: Option<String>,
) -> impl IntoView {
    let (phase, set_phase) = signal(Phase::Generating);
    let (recovery_key, set_recovery_key) = signal(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (copy_state, set_copy_state) = signal(CopyState::Idle);
    // Counts phone copies so only the newest copy's clear timer resets the note.
    let copy_count = StoredValue::new(0u32);
    let (ack_recover, set_ack_recover) = signal(false);
    let (ack_reset, set_ack_reset) = signal(false);
    let (typed, set_typed) = signal(String::new());
    let (confirm_error, set_confirm_error) = signal(Option::<String>::None);
    let (busy, set_busy) = signal(false);
    let share_error = RwSignal::new(None::<String>);
    let phone_platform = flow_phone_platform(phone_platform, session_platform_name().as_deref());
    let phone = phone_platform.is_some();
    let privacy_text = phone_platform.as_deref().and_then(privacy_note);

    // Phone: the privacy screen follows the phase, and is turned off when
    // the flow goes away (done, cancel, sign-out or lock).
    privacy_screen_while(phone, Signal::derive(move || privacy_wanted(phase.get())));

    // Ask the desktop app for a new key. It is held in memory there; nothing is stored.
    let begin = move || {
        set_error.set(None);
        set_phase.set(Phase::Generating);
        spawn_local(async move {
            let req = BeginRecoveryKeyRequest { mode };
            match tauri_invoke::<_, BeginRecoveryKeyResponse>("begin_recovery_key", "request", req)
                .await
            {
                Ok(resp) => {
                    let _ = set_recovery_key.try_set(resp.recovery_key);
                    let _ = set_phase.try_set(Phase::Display);
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.user_message().to_string()));
                }
            }
        });
    };
    begin();

    // Drop the pending key in the desktop app, then let the caller close the flow.
    let cancel = move || {
        if let Some(cb) = on_cancel {
            spawn_local(async move {
                if let Err(e) = tauri_invoke_no_args::<()>("cancel_recovery_key").await {
                    leptos::logging::warn!("cancel_recovery_key failed: {e}");
                    // Nothing was stored (only confirm stores), but say so rather
                    // than fail silently (UX-FAIL-01).
                    show_error_toast(format!(
                        "Couldn't discard the unsaved recovery key. Nothing was saved. {}",
                        e.user_message()
                    ));
                }
            });
            cb.run(());
        }
    };

    // Send the typed key; the desktop app compares it and stores only on a match.
    let submit = move || {
        let value = typed.get_untracked();
        set_busy.set(true);
        set_confirm_error.set(None);
        spawn_local(async move {
            let req = ConfirmRecoveryKeyRequest {
                recovery_key: value,
            };
            match tauri_invoke::<_, ()>("confirm_recovery_key", "request", req).await {
                Ok(()) => {
                    let _ = set_phase.try_set(Phase::Success);
                }
                Err(e) => {
                    let _ = set_confirm_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_busy.try_set(false);
        });
    };

    let cancel_button = move || {
        on_cancel.is_some().then(|| {
            view! {
                <button
                    type="button"
                    class="flex-1 py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-bg transition-all"
                    on:click=move |_| cancel()
                >
                    {cancel_label}
                </button>
            }
        })
    };

    // The confirm error opens below the typed key; on the phone it scrolls
    // into view so the tab bar or keyboard does not hide it.
    let confirm_error_panel = NodeRef::<leptos::html::Div>::new();
    crate::components::common::reveal_on_phone(confirm_error_panel);

    view! {
        <div class="space-y-4">
            {move || error.get().map(|e| view! {
                <div class="space-y-3">
                    <ErrorAlert message=e class="" />
                    <div class="flex gap-3">
                        {cancel_button()}
                        <button
                            type="button"
                            class="flex-1 btn-gradient text-white py-2.5 rounded-xl font-medium text-sm"
                            on:click=move |_| begin()
                        >
                            "Try again"
                        </button>
                    </div>
                </div>
            })}

            {move || (phase.get() == Phase::Generating && error.get().is_none()).then(|| view! {
                <div class="flex items-center justify-center py-8">
                    <div class="text-center">
                        <div class="animate-spin w-8 h-8 border-2 border-primary border-t-transparent rounded-full mx-auto mb-3"></div>
                        <p role="status" class="text-sm text-text-secondary">"Generating recovery key..."</p>
                    </div>
                </div>
            })}

            {move || (phase.get() == Phase::Display).then(|| {
                let key = recovery_key.get();
                let key_for_copy = key.clone();
                let key_for_download = key.clone();
                view! {
                    <div class="space-y-4">
                        <p class="text-sm text-text-secondary">
                            "Your recovery key unlocks your backup if you forget your encryption password. Save it somewhere safe, away from this device. You will type it back in the next step."
                        </p>
                        <p class="text-sm text-text-secondary" data-testid="recovery-key-location-advice">
                            {KEY_LOCATION_ADVICE}
                        </p>
                        <div class="bg-bg border border-border rounded-xl p-4">
                            <pre
                                data-testid="recovery-key-value"
                                class="font-mono text-sm text-text-primary whitespace-pre-wrap break-all leading-relaxed select-all"
                            >{key}</pre>
                        </div>
                        <div class="flex gap-2">
                            <button
                                type="button"
                                class="flex-1 py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                                on:click=move |_| {
                                    let text = key_for_copy.clone();
                                    spawn_local(async move {
                                        let state = if phone {
                                            // Sensitive, local-only, cleared after a delay.
                                            match tauri_invoke::<_, u64>("copy_sensitive_text", "text", text).await {
                                                Ok(secs) => CopyState::CopiedClears(secs),
                                                Err(e) => {
                                                    leptos::logging::warn!("copy_sensitive_text failed: {}", e.user_message());
                                                    CopyState::Failed
                                                }
                                            }
                                        } else if copy_text_to_clipboard(&text).await {
                                            CopyState::Copied
                                        } else {
                                            CopyState::Failed
                                        };
                                        let _ = set_copy_state.try_set(state);
                                        // The phone clears the clipboard after `secs`;
                                        // drop the "Clears in" note at the same time.
                                        if let CopyState::CopiedClears(secs) = state {
                                            let Some(this_copy) = copy_count
                                                .try_update_value(|n| {
                                                    *n = n.wrapping_add(1);
                                                    *n
                                                })
                                            else {
                                                return;
                                            };
                                            set_timeout(
                                                move || {
                                                    let Some(latest) = copy_count.try_get_value() else {
                                                        return;
                                                    };
                                                    let _ = set_copy_state.try_update(|s| {
                                                        *s = copy_state_after_clear(*s, this_copy, latest);
                                                    });
                                                },
                                                std::time::Duration::from_secs(secs),
                                            );
                                        }
                                    });
                                }
                            >
                                "Copy to Clipboard"
                            </button>
                            {if phone {
                                view! {
                                    <button
                                        type="button"
                                        class="px-4 py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                                        data-testid="recovery-key-share"
                                        on:click=move |_| {
                                            let text = key_for_download.clone();
                                            share_error.set(None);
                                            spawn_local(async move {
                                                if let Err(e) = tauri_invoke::<_, ()>("share_text", "text", text).await {
                                                    leptos::logging::warn!("share_text failed: {}", e.user_message());
                                                    let _ = share_error.try_set(Some(e.user_message().to_string()));
                                                }
                                            });
                                        }
                                    >
                                        {save_action_label(true)}
                                    </button>
                                }
                                .into_any()
                            } else {
                                view! {
                                    <button
                                        type="button"
                                        class="px-4 py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                                        aria-label="Download recovery key as text file"
                                        on:click=move |_| download_text_file("cloudless-recovery-key.txt", &key_for_download)
                                    >
                                        {save_action_label(false)}
                                    </button>
                                }
                                .into_any()
                            }}
                        </div>
                        {move || match copy_state.get() {
                            CopyState::Idle => ().into_any(),
                            CopyState::Copied => view! {
                                <p role="status" class="text-xs text-success">"Copied. Paste it somewhere safe, then clear your clipboard."</p>
                            }.into_any(),
                            CopyState::CopiedClears(secs) => view! {
                                <p role="status" class="text-xs text-success">{copied_clears_text(secs)}</p>
                            }.into_any(),
                            CopyState::Failed => view! {
                                <p role="alert" class="text-xs text-error">{copy_failed_text(phone)}</p>
                            }.into_any(),
                        }}
                        {move || share_error.get().map(|e| view! { <ErrorAlert message=e class="" /> })}
                        {privacy_text.map(|note| view! {
                            <p class="text-xs text-text-secondary" data-testid="recovery-key-privacy-note">{note}</p>
                        })}
                        <div class="flex items-start gap-2 p-3 bg-warning-tint border border-warning-border rounded-xl">
                            <p class="text-xs text-warning">
                                "If you forget your encryption password and lose this recovery key, nobody can decrypt your backup. Not even CloudLess."
                            </p>
                        </div>
                        <label class="flex items-start gap-3 cursor-pointer">
                            <input
                                type="checkbox"
                                aria-label="I understand that CloudLess cannot recover this key"
                                class="mt-0.5 w-4 h-4 rounded border-border text-primary cursor-pointer"
                                prop:checked=move || ack_recover.get()
                                on:change=move |ev| set_ack_recover.set(checkbox_checked(&ev))
                            />
                            <span class="text-sm text-text-secondary">"I understand that CloudLess cannot recover this key."</span>
                        </label>
                        <label class="flex items-start gap-3 cursor-pointer">
                            <input
                                type="checkbox"
                                aria-label="I understand that CloudLess cannot reset my encryption password"
                                class="mt-0.5 w-4 h-4 rounded border-border text-primary cursor-pointer"
                                prop:checked=move || ack_reset.get()
                                on:change=move |ev| set_ack_reset.set(checkbox_checked(&ev))
                            />
                            <span class="text-sm text-text-secondary">"I understand that CloudLess cannot reset my encryption password."</span>
                        </label>
                        <div class="flex gap-3">
                            {cancel_button()}
                            <button
                                type="button"
                                class="flex-1 btn-gradient text-white py-2.5 rounded-xl font-medium text-sm disabled:opacity-50 disabled:cursor-not-allowed"
                                disabled=move || !(ack_recover.get() && ack_reset.get())
                                on:click=move |_| {
                                    set_typed.set(String::new());
                                    set_confirm_error.set(None);
                                    set_phase.set(Phase::Confirm);
                                }
                            >
                                "I've saved it, continue"
                            </button>
                        </div>
                    </div>
                }
            })}

            {move || (phase.get() == Phase::Confirm).then(|| view! {
                <form
                    class="space-y-4"
                    on:submit=move |ev: leptos::ev::SubmitEvent| {
                        ev.prevent_default();
                        if recovery_ack_complete(ack_recover.get_untracked(), ack_reset.get_untracked(), typed_key_present(&typed.get_untracked())) {
                            submit();
                        }
                    }
                >
                    <label class="block text-sm text-text-secondary" for="recovery-key-confirm">
                        "Type your recovery key to confirm you saved it correctly."
                    </label>
                    <textarea
                        id="recovery-key-confirm"
                        aria-label="Confirm recovery key"
                        aria-invalid=move || aria_invalid(confirm_error.get().is_some())
                        aria-describedby=move || aria_describedby(confirm_error.get().is_some(), CONFIRM_ERROR_ID)
                        class="w-full bg-input border border-border rounded-xl px-4 py-3 text-text-primary text-sm font-mono focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all resize-none"
                        rows=3
                        placeholder="CLRK-XXXX-XXXX-..."
                        prop:value=move || typed.get()
                        on:input=move |ev| {
                            set_typed.set(event_target_value(&ev));
                            set_confirm_error.set(None);
                        }
                    ></textarea>
                    // Wrapped so the phone can scroll the error into view above
                    // its tab bar and keyboard; the wrapper adds no spacing.
                    {move || confirm_error.get().map(|e| view! {
                        <div node_ref=confirm_error_panel>
                            <ErrorAlert message=e id=CONFIRM_ERROR_ID class="" />
                        </div>
                    })}
                    <div class="flex gap-3">
                        <button
                            type="button"
                            class="flex-1 py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-bg transition-all"
                            on:click=move |_| set_phase.set(Phase::Display)
                        >
                            "Back"
                        </button>
                        <button
                            type="submit"
                            class="flex-1 btn-gradient text-white py-2.5 rounded-xl font-medium text-sm disabled:opacity-50 disabled:cursor-not-allowed"
                            disabled=move || busy.get() || !recovery_ack_complete(ack_recover.get(), ack_reset.get(), typed_key_present(&typed.get()))
                        >
                            {move || if busy.get() { "Saving..." } else { "Confirm and save" }}
                        </button>
                    </div>
                </form>
            })}

            {move || (phase.get() == Phase::Success).then(|| view! {
                <div class="space-y-4 text-center py-4">
                    <h4 class="text-lg font-semibold">"Recovery key saved"</h4>
                    <p class="text-sm text-text-secondary">
                        {match mode {
                            RecoveryKeyMode::Create => "Keep it safe. You can use it to unlock your backup if you forget your encryption password.",
                            RecoveryKeyMode::Replace => "Your previous recovery key no longer works. Keep the new one safe.",
                        }}
                    </p>
                    <button
                        type="button"
                        class="w-full btn-gradient text-white py-2.5 rounded-xl font-medium text-sm"
                        on:click=move |_| on_done.run(())
                    >
                        "Done"
                    </button>
                </div>
            })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The confirm button stays disabled until both acknowledgements are ticked and
    /// something was typed. Any one missing keeps it disabled.
    #[test]
    fn ack_complete_requires_all_three() {
        assert!(recovery_ack_complete(true, true, true));
        assert!(!recovery_ack_complete(false, true, true));
        assert!(!recovery_ack_complete(true, false, true));
        assert!(!recovery_ack_complete(true, true, false));
        assert!(!recovery_ack_complete(false, false, false));
    }

    /// The phone copy note names the clear delay the Rust side chose.
    #[test]
    fn phone_copy_note_names_the_delay() {
        assert_eq!(copied_clears_text(60), "Copied. Clears in 60 s");
        assert_eq!(copied_clears_text(10), "Copied. Clears in 10 s");
    }

    /// Walkthrough bug: "Copied. Clears in 60 s" stayed after the 60 s. When the
    /// clear timer of the newest copy fires, the note goes back to the plain Copy
    /// button (Idle).
    #[test]
    fn clear_timer_resets_the_phone_copy_note() {
        assert_eq!(
            copy_state_after_clear(CopyState::CopiedClears(60), 1, 1),
            CopyState::Idle
        );
    }

    /// A second copy restarts the countdown: the first copy's timer (copy 1)
    /// must not hide the note of copy 2, whose own timer resets it later.
    #[test]
    fn older_clear_timer_keeps_a_newer_copy_note() {
        assert_eq!(
            copy_state_after_clear(CopyState::CopiedClears(60), 1, 2),
            CopyState::CopiedClears(60)
        );
        assert_eq!(
            copy_state_after_clear(CopyState::CopiedClears(60), 2, 2),
            CopyState::Idle
        );
    }

    /// The timer only clears the phone note: a failure shown since then, the
    /// desktop "Copied" note and Idle stay as they are.
    #[test]
    fn clear_timer_leaves_other_states_alone() {
        assert_eq!(
            copy_state_after_clear(CopyState::Failed, 1, 1),
            CopyState::Failed
        );
        assert_eq!(
            copy_state_after_clear(CopyState::Copied, 1, 1),
            CopyState::Copied
        );
        assert_eq!(
            copy_state_after_clear(CopyState::Idle, 1, 1),
            CopyState::Idle
        );
    }

    /// The copy failure points at what exists on each platform: download
    /// on desktop (unchanged wording), Save to Files / share on a phone.
    #[test]
    fn copy_failure_points_at_the_platform_fallback() {
        assert!(copy_failed_text(false).ends_with("or download it."));
        assert!(copy_failed_text(true).contains("Save to Files / share"));
    }

    /// The privacy note is honest per platform: only Android claims to block
    /// screenshots; iOS says it can't. Desktop shows none.
    #[test]
    fn privacy_note_is_honest_per_platform() {
        let android = privacy_note("android").expect("android note");
        assert!(android.contains("Screenshots"));
        assert!(android.contains("blocked"));
        let ios = privacy_note("ios").expect("ios note");
        assert!(ios.contains("can't be blocked"));
        assert_eq!(privacy_note("macos"), None);
        assert_eq!(privacy_note(""), None);
    }

    /// Only Android and iOS get the phone behaviour; desktop names and an
    /// unknown platform keep the desktop copy and download.
    #[test]
    fn phone_mode_is_for_android_and_ios_only() {
        assert_eq!(phone_platform_for("android").as_deref(), Some("android"));
        assert_eq!(phone_platform_for("ios").as_deref(), Some("ios"));
        assert_eq!(phone_platform_for("macos"), None);
        assert_eq!(phone_platform_for(""), None);
    }

    /// The privacy screen is on while the key is on screen or typed back,
    /// and off while it is generated and after it is saved.
    #[test]
    fn privacy_screen_covers_display_and_confirm_only() {
        assert!(!privacy_wanted(Phase::Generating));
        assert!(privacy_wanted(Phase::Display));
        assert!(privacy_wanted(Phase::Confirm));
        assert!(!privacy_wanted(Phase::Success));
    }

    /// Entry points: each one that shows a key gets the phone behaviour on a
    /// phone, whether or not it passes the prop.
    /// - setup and the unlock nudge pass `phone_platform` explicitly;
    /// - Settings > Security (the shared `RecoveryKeyModal`) passes nothing
    ///   and relies on the session platform: this was F-9 / F-10;
    /// - the desktop build has no session platform here and stays desktop.
    #[test]
    fn every_entry_point_gets_the_phone_flow_on_a_phone() {
        // Setup / unlock nudge on iOS: prop given.
        assert_eq!(
            flow_phone_platform(Some("ios".into()), Some("ios")).as_deref(),
            Some("ios")
        );
        // Settings replace / create on iOS and Android: no prop, session says phone.
        assert_eq!(
            flow_phone_platform(None, Some("ios")).as_deref(),
            Some("ios")
        );
        assert_eq!(
            flow_phone_platform(None, Some("android")).as_deref(),
            Some("android")
        );
        // Desktop: no prop, desktop or missing platform.
        assert_eq!(flow_phone_platform(None, Some("macos")), None);
        assert_eq!(flow_phone_platform(None, None), None);
    }

    /// The flow resolves its platform through `flow_phone_platform` and
    /// turns the cover on through the shared `privacy_screen_while`, so a
    /// new entry point cannot skip either.
    #[test]
    fn flow_uses_the_shared_platform_and_privacy_helpers() {
        let src = include_str!("recovery_key_flow.rs");
        let body = src
            .split("pub fn RecoveryKeyFlow(")
            .nth(1)
            .expect("component");
        assert!(body.contains("flow_phone_platform(phone_platform, session_platform_name()"));
        assert!(body.contains(
            "privacy_screen_while(phone, Signal::derive(move || privacy_wanted(phase.get())))"
        ));
    }

    /// Phone screens offer the share sheet; desktop keeps its download.
    #[test]
    fn save_action_is_share_on_a_phone_and_download_on_desktop() {
        assert_eq!(save_action_label(true), "Save to Files / share");
        assert_eq!(save_action_label(false), "Download .txt");
    }

    /// Whitespace-only input is not a typed key; anything else is (the desktop app
    /// decides whether it matches).
    #[test]
    fn typed_key_present_ignores_whitespace_only() {
        assert!(!typed_key_present(""));
        assert!(!typed_key_present("  \n\t"));
        assert!(typed_key_present("CLRK-ABCD"));
        assert!(typed_key_present("  x  "));
    }
}
