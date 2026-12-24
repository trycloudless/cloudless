//! The one-time "unlock with biometrics?" sheet over Home (07).
//!
//! Shown once per account on this phone, after the first unlock with the
//! tabs on screen, when the phone has biometrics and the account hasn't turned
//! biometric unlock on yet. "Not Now" and a successful "Turn On" both record
//! that the offer was seen, so it never comes back for that account; it can
//! still be turned on later from Settings. A failed "Turn On" keeps the sheet
//! open with the error so the user can try again or decline.
//!
//! Enrolment itself is the existing `enable_biometric_unlock` command,
//! unchanged.

use leptos::prelude::*;
use shared_ui::dialog::Sheet;
use shared_ui::display::ToastTone;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::auth::unlock_form::BiometricStatusResponse;
use crate::components::common::{read_local_storage, tauri_invoke_no_args, write_local_storage};
use crate::mobile::copy::*;
use crate::mobile::flow::FlowError;
use crate::state::*;

/// Local storage key that records the offer was answered for `user_id`.
/// Per account, so a second account on the same phone still gets asked.
pub fn offer_seen_key(user_id: Uuid) -> String {
    format!("cloudless.biometric_offer_seen.{user_id}")
}

/// Whether to show the offer: the phone has biometrics, the account hasn't
/// enabled them, and the offer hasn't been answered before.
pub fn should_offer(available: bool, enabled: bool, seen: bool) -> bool {
    available && !enabled && !seen
}

/// The sheet. Renders nothing until the checks say to offer.
#[component]
pub fn BiometricOffer() -> impl IntoView {
    let (session, _) = use_context::<SessionSignal>().unwrap();
    let (open, set_open) = signal(false);
    let (busy, set_busy) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);

    let user_id = session.get_untracked().user_id;
    if let Some(user) = user_id {
        let seen = read_local_storage(&offer_seen_key(user)).is_some();
        if !seen {
            spawn_local(async move {
                // Any lookup error counts as "don't offer": the offer is a
                // convenience, and Settings still has the switch.
                let available =
                    match tauri_invoke_no_args::<BiometricStatusResponse>("is_biometric_available")
                        .await
                    {
                        Ok(status) => status.is_available,
                        Err(e) => {
                            leptos::logging::warn!("Biometric status check failed: {e:?}");
                            false
                        }
                    };
                let enabled = match tauri_invoke_no_args::<bool>("is_biometric_enabled").await {
                    Ok(enabled) => enabled,
                    Err(e) => {
                        leptos::logging::warn!("Biometric enrolment check failed: {e:?}");
                        true
                    }
                };
                let _ = set_open.try_set(should_offer(available, enabled, false));
            });
        }
    }

    // Records the answer for this account and closes the sheet.
    let finish = move || {
        if let Some(user) = user_id {
            write_local_storage(&offer_seen_key(user), "1");
        }
        set_open.set(false);
    };

    let on_accept = move |_| {
        if busy.get_untracked() {
            return;
        }
        set_busy.set(true);
        set_error.set(None);
        spawn_local(async move {
            match tauri_invoke_no_args::<()>("enable_biometric_unlock").await {
                Ok(()) => {
                    finish();
                    show_toast(ToastTone::Success, BIOMETRIC_OFFER_DONE);
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_busy.try_set(false);
        });
    };

    move || {
        open.get().then(|| {
            view! {
                <Sheet title=BIOMETRIC_OFFER_TITLE on_close=Callback::new(move |()| finish())>
                    <div class="mob-sheet-stack" data-testid="mobile-biometric-offer">
                        <p class="mob-flow-lead">{BIOMETRIC_OFFER_BODY}</p>
                        {move || error.get().map(|m| view! { <FlowError message=m /> })}
                        <button
                            type="button"
                            class="mob-btn mob-btn-primary"
                            data-testid="mobile-biometric-offer-accept"
                            disabled=move || busy.get()
                            on:click=on_accept
                        >
                            {move || if busy.get() { BIOMETRIC_OFFER_BUSY } else { BIOMETRIC_OFFER_ACCEPT }}
                        </button>
                        <button
                            type="button"
                            class="mob-btn mob-btn-secondary"
                            data-testid="mobile-biometric-offer-decline"
                            disabled=move || busy.get()
                            on:click=move |_| finish()
                        >
                            {BIOMETRIC_OFFER_DECLINE}
                        </button>
                    </div>
                </Sheet>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key names the account, so two accounts on one phone are asked
    /// separately.
    #[test]
    fn seen_key_is_per_account() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        assert_ne!(offer_seen_key(a), offer_seen_key(b));
        assert!(offer_seen_key(a).ends_with(&a.to_string()));
    }

    /// Offered only when everything lines up; once answered, never again.
    #[test]
    fn offer_rules() {
        assert!(should_offer(true, false, false));
        assert!(!should_offer(false, false, false), "no biometric hardware");
        assert!(!should_offer(true, true, false), "already turned on");
        assert!(!should_offer(true, false, true), "answered before");
    }
}
