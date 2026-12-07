use crate::components::common::{tauri_invoke, tauri_invoke_no_args};
use crate::components::policy_content::PolicyContent;
use crate::state::SessionSignal;
use api_types::policy::{AcceptPolicyRequest, GetCheckoutPolicyResponse, PendingPolicyResponse};
use api_types::subscription::SubscriptionTier;
use leptos::portal::Portal;
use leptos::prelude::*;
use shared_ui::dialog::Modal;
use shared_ui::display::ErrorAlert;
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

/// Heading naming the plan being bought (UX-PAY-03), so the dialog says what
/// the user is about to pay for. No price here: checkout shows it (D9.7).
pub(crate) fn upgrade_heading(tier: SubscriptionTier) -> String {
    format!("Upgrade to {}", tier.display_name())
}
/// Title of the modal when the policy could not be loaded.
const FAILED_TITLE: &str = "Couldn't open checkout";

/// Shown before checkout opens. Fetches the Refund & Cancellation policy for the user:
/// - If already accepted: calls `on_close(true)` immediately (no UI shown).
/// - If pending: shows the policy with "I Accept" and "Cancel" buttons.
/// - "I Accept" writes to user_policy_acceptances, then calls `on_close(true)`.
/// - "Cancel", the close button, Escape or a backdrop click call `on_close(false)`.
/// - While loading, Cancel (or Escape) closes; on a load error, Retry and Close are shown.
///
/// Every state renders through [`Modal`] (UX-A11Y-01), so it has dialog semantics,
/// a focus trap, Escape and focus return.
#[component]
pub fn CheckoutPolicyModal(
    /// Plan the user is upgrading to; named in the dialog.
    tier: SubscriptionTier,
    /// `true` = accepted (proceed to checkout), `false` = cancelled.
    on_close: Callback<bool>,
) -> impl IntoView {
    let Some((session, _)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("CheckoutPolicyModal rendered without SessionSignal context");
        return ().into_any();
    };

    let (state, set_state) = signal(CheckoutModalState::<PendingPolicyResponse>::Loading);
    let (accepting, set_accepting) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);
    // Close without accepting: what Cancel, Close, Escape and the backdrop do.
    let dismiss = Callback::new(move |_: ()| on_close.run(false));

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
                    let _ = set_error.try_set(Some(format!(
                        "Couldn't save your acceptance. {}",
                        e.user_message()
                    )));
                    let _ = set_accepting.try_set(false);
                }
            }
        });
    };

    // Rendered into <body> via a portal: the Settings cards use `backdrop-filter`
    // (`.glass`), which makes `position: fixed` relative to the card instead of
    // the viewport, so an in-place overlay would be clipped and covered by later cards.
    view! {
        <Portal>
        {move || match state.get() {
            CheckoutModalState::Loading | CheckoutModalState::Proceed => view! {
                <Modal on_close=dismiss title=upgrade_heading(tier) max_width="max-w-md">
                    <div class="flex items-center justify-between gap-4">
                        <span role="status" class="text-text-secondary text-sm">"Loading…"</span>
                        <button
                            type="button"
                            class="px-3 py-1.5 rounded-xl text-sm text-text-secondary border border-border hover:bg-bg transition-all"
                            on:click=move |_| dismiss.run(())
                        >
                            "Cancel"
                        </button>
                    </div>
                </Modal>
            }.into_any(),
            CheckoutModalState::Failed(message) => view! {
                <Modal on_close=dismiss title=FAILED_TITLE close_on_backdrop=true max_width="max-w-md">
                    <ErrorAlert message=message class="mb-4" />
                    <div class="flex items-center justify-end gap-3">
                        <button
                            type="button"
                            class="px-4 py-2 rounded-xl text-sm text-text-secondary border border-border hover:bg-bg transition-all"
                            on:click=move |_| dismiss.run(())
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
                </Modal>
            }.into_any(),
            CheckoutModalState::Show(p) => {
                let version_id = p.policy_version_id;
                view! {
                    <Modal on_close=dismiss title=p.policy_title.clone() close_on_backdrop=true>
                        <p class="font-medium mb-1" data-testid="checkout-upgrade-heading">{upgrade_heading(tier)}</p>
                        <p class="text-sm text-text-secondary mb-4">
                            "Please review our Refund & Cancellation policy before upgrading."
                        </p>

                        {move || error.get().map(|e| view! { <ErrorAlert message=e class="mb-4" /> })}

                        <PolicyContent content=p.content.clone() />

                        <div class="flex items-center justify-end gap-3 pt-5">
                            <button
                                type="button"
                                class="px-4 py-2 rounded-xl text-sm text-text-secondary border border-border hover:bg-bg transition-all disabled:opacity-50"
                                disabled=move || accepting.get()
                                on:click=move |_| dismiss.run(())
                            >
                                "Cancel"
                            </button>
                            <button
                                type="button"
                                class="btn-gradient text-white px-6 py-2 rounded-xl font-semibold shadow-lg shadow-primary-tint hover:shadow-xl transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                                disabled=move || accepting.get()
                                on:click=move |_| on_accept(version_id)
                            >
                                {move || if accepting.get() { "Accepting…" } else { "I Accept" }}
                            </button>
                        </div>
                    </Modal>
                }.into_any()
            }
        }}
        </Portal>
    }
    .into_any()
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

    /// UX-A11Y-01: every state has a non-empty dialog title, which `Modal` uses as
    /// the accessible name.
    #[test]
    fn modal_titles_are_not_empty() {
        assert!(!upgrade_heading(SubscriptionTier::Starter).trim().is_empty());
        assert!(!FAILED_TITLE.trim().is_empty());
    }

    /// UX-PAY-03: the dialog names the plan being bought, and shows no price
    /// (the checkout page owns prices, D9.7).
    #[test]
    fn heading_names_the_plan_without_a_price() {
        // `starter` is sold as Plus and `lifetime` as Plus Lifetime (PRICE-1).
        assert_eq!(
            upgrade_heading(SubscriptionTier::Starter),
            "Upgrade to Plus"
        );
        assert_eq!(
            upgrade_heading(SubscriptionTier::Lifetime),
            "Upgrade to Plus Lifetime"
        );
        let heading = upgrade_heading(SubscriptionTier::Starter);
        assert!(!heading.contains('$') && !heading.contains('€'));
    }
}
