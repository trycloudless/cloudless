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

use api_types::encryption::{
    BeginRecoveryKeyRequest, BeginRecoveryKeyResponse, ConfirmRecoveryKeyRequest, RecoveryKeyMode,
};
use leptos::prelude::*;
use leptos::wasm_bindgen::{JsCast, JsValue};
use shared_ui::display::ErrorAlert;
use shared_ui::forms::{aria_describedby, aria_invalid};
use wasm_bindgen_futures::{JsFuture, spawn_local};

use crate::components::common::{download_text_file, tauri_invoke, tauri_invoke_no_args};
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
    Failed,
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
async fn copy_text_to_clipboard(text: &str) -> bool {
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
#[component]
pub fn RecoveryKeyFlow(
    mode: RecoveryKeyMode,
    on_done: Callback<()>,
    #[prop(optional)] on_cancel: Option<Callback<()>>,
    #[prop(default = "Cancel")] cancel_label: &'static str,
) -> impl IntoView {
    let (phase, set_phase) = signal(Phase::Generating);
    let (recovery_key, set_recovery_key) = signal(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (copy_state, set_copy_state) = signal(CopyState::Idle);
    let (ack_recover, set_ack_recover) = signal(false);
    let (ack_reset, set_ack_reset) = signal(false);
    let (typed, set_typed) = signal(String::new());
    let (confirm_error, set_confirm_error) = signal(Option::<String>::None);
    let (busy, set_busy) = signal(false);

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
                                        let ok = copy_text_to_clipboard(&text).await;
                                        let _ = set_copy_state.try_set(if ok { CopyState::Copied } else { CopyState::Failed });
                                    });
                                }
                            >
                                "Copy to Clipboard"
                            </button>
                            <button
                                type="button"
                                class="px-4 py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                                aria-label="Download recovery key as text file"
                                on:click=move |_| download_text_file("cloudless-recovery-key.txt", &key_for_download)
                            >
                                "Download .txt"
                            </button>
                        </div>
                        {move || match copy_state.get() {
                            CopyState::Idle => ().into_any(),
                            CopyState::Copied => view! {
                                <p role="status" class="text-xs text-success">"Copied. Paste it somewhere safe, then clear your clipboard."</p>
                            }.into_any(),
                            CopyState::Failed => view! {
                                <p role="alert" class="text-xs text-error">"Couldn't copy to the clipboard. Select the key and copy it by hand, or download it."</p>
                            }.into_any(),
                        }}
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
                    {move || confirm_error.get().map(|e| view! {
                        <ErrorAlert message=e id=CONFIRM_ERROR_ID class="" />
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
