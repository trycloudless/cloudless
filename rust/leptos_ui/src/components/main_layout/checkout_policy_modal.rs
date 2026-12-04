use crate::components::common::{tauri_invoke, tauri_invoke_no_args};
use crate::components::policy_content::PolicyContent;
use crate::state::SessionSignal;
use api_types::policy::{AcceptPolicyRequest, GetCheckoutPolicyResponse, PendingPolicyResponse};
use leptos::portal::Portal;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

/// What the checkout policy modal shows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CheckoutModalState<T> {
    /// Fetching the policy: a spinner with Cancel.
    Loading,
    /// Nothing to accept: close the modal and go straight to checkout.
    Proceed,
    /// Show this policy with "I Accept" and Cancel.
    Show(T),
    /// The policy could not be loaded: show the message with Retry and Close.
    Failed(String),
}

/// Map the `get_checkout_policy` result onto what the modal shows. A load error is
/// shown inside the modal (UX-PAY-01): it used to leave an invisible overlay with no
/// way to close it.
pub(crate) fn checkout_modal_view<T>(result: Result<Option<T>, String>) -> CheckoutModalState<T> {
    match result {
        Ok(None) => CheckoutModalState::Proceed,
        Ok(Some(policy)) => CheckoutModalState::Show(policy),
        Err(message) => {
            CheckoutModalState::Failed(format!("Couldn't load the refund policy. {message}"))
        }
    }
}

/// Shown before checkout opens. Fetches the Refund & Cancellation policy for the user:
/// - If already accepted: calls `on_close(true)` immediately (no UI shown).
/// - If pending: shows the policy with "I Accept" and "Cancel" buttons.
/// - "I Accept" writes to user_policy_acceptances, then calls `on_close(true)`.
/// - "Cancel" / backdrop click calls `on_close(false)`.
/// - While loading, Cancel closes; on a load error, Retry and Close are shown.
#[component]
pub fn CheckoutPolicyModal(
    /// `true` = accepted (proceed to checkout), `false` = cancelled.
    on_close: Callback<bool>,
) -> impl IntoView {
    let (session, _) = use_context::<SessionSignal>().unwrap();

    let (state, set_state) = signal(CheckoutModalState::<PendingPolicyResponse>::Loading);
    let (accepting, set_accepting) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);

    // Fetch the policy (on mount and on Retry).
    let load_policy = move || {
        set_state.set(CheckoutModalState::Loading);
        spawn_local(async move {
            let result = tauri_invoke_no_args::<GetCheckoutPolicyResponse>("get_checkout_policy")
                .await
                .map(|resp| resp.policy)
                .map_err(|e| e.user_message().to_string());
            match checkout_modal_view(result) {
                // Already accepted: skip the modal and proceed.
                CheckoutModalState::Proceed => on_close.run(true),
                next => {
                    let _ = set_state.try_set(next);
                }
            }
        });
    };
    load_policy();

    let on_accept = move |policy_version_id: uuid::Uuid| {
        set_accepting.set(true);
        set_error.set(None);
        let physical_device_id = session.get_untracked().physical_device_id.clone();

        spawn_local(async move {
            let req = AcceptPolicyRequest {
                policy_version_id,
                ip_address: None,
                user_agent: None,
                physical_device_id: Some(physical_device_id),
            };
            match tauri_invoke::<_, api_types::policy::AcceptPolicyResponse>(
                "accept_policy",
                "request",
                req,
            )
            .await
            {
                Ok(_) => on_close.run(true),
                Err(e) => {
                    set_error.set(Some(format!(
                        "Couldn't save your acceptance. {}",
                        e.user_message()
                    )));
                    set_accepting.set(false);
                }
            }
        });
    };

    // Rendered into <body> via a portal: the Settings cards use `backdrop-filter`
    // (`.glass`), which makes `position: fixed` relative to the card instead of
    // the viewport, so an in-place overlay would be clipped and covered by later cards.
    view! {
        <Portal>
        {move || {
            let p = match state.get() {
                CheckoutModalState::Loading | CheckoutModalState::Proceed => {
                    return view! {
                        <div class="fixed inset-0 bg-black/60 backdrop-blur-sm z-50 flex items-center justify-center p-4">
                            <div role="status" class="glass bg-surface border border-border rounded-2xl p-5 flex items-center gap-4">
                                <span class="text-text-secondary text-sm">"Loading…"</span>
                                <button
                                    type="button"
                                    class="px-3 py-1.5 rounded-xl text-sm text-text-secondary border border-border hover:bg-bg transition-all"
                                    on:click=move |_| on_close.run(false)
                                >
                                    "Cancel"
                                </button>
                            </div>
                        </div>
                    }.into_any();
                }
                CheckoutModalState::Failed(message) => {
                    return view! {
                        <div
                            class="fixed inset-0 bg-black/60 backdrop-blur-sm z-50 flex items-center justify-center p-4"
                            on:click=move |_| on_close.run(false)
                        >
                            <div
                                role="alertdialog"
                                aria-modal="true"
                                aria-label="Couldn't open checkout"
                                class="glass bg-surface border border-border rounded-2xl w-full max-w-md p-5 animate-slide-up"
                                on:click=move |ev: leptos::ev::MouseEvent| ev.stop_propagation()
                            >
                                <h3 class="text-lg font-semibold mb-3">"Couldn't open checkout"</h3>
                                <div role="alert" class="bg-error-tint border border-error-border text-error rounded-xl px-4 py-3 text-sm mb-4">
                                    {message}
                                </div>
                                <div class="flex items-center justify-end gap-3">
                                    <button
                                        type="button"
                                        class="px-4 py-2 rounded-xl text-sm text-text-secondary border border-border hover:bg-bg transition-all"
                                        on:click=move |_| on_close.run(false)
                                    >
                                        "Close"
                                    </button>
                                    <button
                                        type="button"
                                        class="btn-gradient text-white px-6 py-2 rounded-xl font-semibold"
                                        on:click=move |_| load_policy()
                                    >
                                        "Retry"
                                    </button>
                                </div>
                            </div>
                        </div>
                    }.into_any();
                }
                CheckoutModalState::Show(p) => p,
            };

            let version_id = p.policy_version_id;

            view! {
                <div
                    class="fixed inset-0 bg-black/60 backdrop-blur-sm z-50 flex items-center justify-center p-4"
                    on:click=move |_| on_close.run(false)
                >
                    <div
                        class="glass bg-surface border border-border rounded-2xl w-full max-w-lg animate-slide-up"
                        on:click=move |ev: leptos::ev::MouseEvent| ev.stop_propagation()
                    >
                        // Header
                        <div class="flex items-center justify-between p-5 border-b border-border">
                            <h3 class="text-lg font-semibold">{p.policy_title.clone()}</h3>
                            <button
                                class="text-text-secondary hover:text-text-primary transition-colors"
                                aria-label="Close"
                                on:click=move |_| on_close.run(false)
                            >
                                <svg class="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2">
                                    <path stroke-linecap="round" stroke-linejoin="round" d="M6 18L18 6M6 6l12 12" />
                                </svg>
                            </button>
                        </div>

                        // Policy content
                        <div class="p-5">
                            <p class="text-sm text-text-secondary mb-4">
                                "Please review our Refund & Cancellation policy before upgrading."
                            </p>

                            {error.get().map(|e| view! {
                                <div class="bg-error-tint border border-error-border text-error rounded-xl px-4 py-3 text-sm mb-4">
                                    {e}
                                </div>
                            })}

                            <PolicyContent content=p.content.clone() />
                        </div>

                        // Footer
                        <div class="flex items-center justify-end gap-3 p-5 border-t border-border">
                            <button
                                class="px-4 py-2 rounded-xl text-sm text-text-secondary border border-border hover:bg-bg transition-all disabled:opacity-50"
                                disabled=move || accepting.get()
                                on:click=move |_| on_close.run(false)
                            >
                                "Cancel"
                            </button>
                            <button
                                class="btn-gradient text-white px-6 py-2 rounded-xl font-semibold shadow-lg shadow-primary-tint hover:shadow-xl transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                                disabled=move || accepting.get()
                                on:click=move |_| on_accept(version_id)
                            >
                                {move || if accepting.get() { "Accepting…" } else { "I Accept" }}
                            </button>
                        </div>
                    </div>
                </div>
            }.into_any()
        }}
        </Portal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No pending policy: go straight to checkout.
    #[test]
    fn no_policy_proceeds() {
        assert_eq!(
            checkout_modal_view::<u8>(Ok(None)),
            CheckoutModalState::Proceed
        );
    }

    /// A pending policy is shown.
    #[test]
    fn pending_policy_is_shown() {
        assert_eq!(
            checkout_modal_view(Ok(Some(7u8))),
            CheckoutModalState::Show(7)
        );
    }

    /// UX-PAY-01: a load error becomes a visible error state (with Retry and Close in
    /// the view), never an empty overlay.
    #[test]
    fn load_error_is_visible() {
        match checkout_modal_view::<u8>(Err("Can't reach CloudLess".to_string())) {
            CheckoutModalState::Failed(m) => assert!(m.contains("Can't reach CloudLess")),
            other => panic!("expected Failed, got {other:?}"),
        }
    }
}
