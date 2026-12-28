//! Policy acceptance (04) on the phone: one policy at a time, with the full
//! text, the link to the website copy, Skip while skips are left, and
//! "I Accept". Loading and answering go through the desktop functions, so a
//! failed load never lets the user through.

use api_types::policy::PendingPolicyResponse;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::auth::policy_acceptance::{
    PolicyAnswer, PolicyGateStep, answer_policy, load_pending_policies, next_phase_after_policies,
    phase_after_policies, policy_url, skips_left,
};
use crate::components::policy_content::PolicyContent;
use crate::mobile::copy::*;
use crate::mobile::flow::{FlowActions, FlowError, FlowScreen};
use crate::state::*;

/// "Policy 2 of 3" above the title, or nothing when only one is pending.
/// proposed copy
pub fn policy_position_text(index: usize, total: usize) -> Option<String> {
    (total > 1).then(|| format!("Policy {} of {}", index + 1, total))
}

/// Label of the skip button. Same wording as the desktop.
pub fn skip_label(remaining: i32) -> String {
    format!("Skip for now ({remaining} left)")
}

/// What the screen shows.
#[derive(Clone)]
enum PolicyView {
    /// Fetching the list.
    Loading,
    /// The list failed to load: message, Retry and Sign out.
    Failed(String),
    /// Reviewing: the policies still pending, first one on screen.
    Review(Vec<PendingPolicyResponse>),
}

/// Policy acceptance screen (04).
#[component]
pub fn PolicyScreen() -> impl IntoView {
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let (session, _) = use_context::<SessionSignal>().unwrap();
    let session_controls = SessionControls::from_context();

    let (state, set_state) = signal(PolicyView::Loading);
    // Total at the start of the review, for "Policy n of N".
    let (total, set_total) = signal(0_usize);
    let (error, set_error) = signal(Option::<String>::None);
    let (processing, set_processing) = signal(false);

    let load = move || {
        set_state.set(PolicyView::Loading);
        set_error.set(None);
        spawn_local(async move {
            let result = load_pending_policies().await;
            match next_phase_after_policies(result, session.get_untracked().is_first_time_setup) {
                PolicyGateStep::Proceed(next) => set_phase.set(next),
                PolicyGateStep::Review(list) => {
                    let _ = set_total.try_set(list.len());
                    let _ = set_state.try_set(PolicyView::Review(list));
                }
                PolicyGateStep::Failed(message) => {
                    let _ = set_state.try_set(PolicyView::Failed(message));
                }
            }
        });
    };
    load();

    // Records the answer for the policy on screen, then shows the next one or
    // moves on once none are left.
    let answer = move |kind: PolicyAnswer, version_id: uuid::Uuid| {
        if processing.get_untracked() {
            return;
        }
        set_processing.set(true);
        set_error.set(None);
        let device = session.get_untracked().physical_device_id.clone();
        spawn_local(async move {
            match answer_policy(kind, version_id, device).await {
                Ok(()) => {
                    let mut done = false;
                    set_state.update(|s| {
                        if let PolicyView::Review(list) = s {
                            list.retain(|p| p.policy_version_id != version_id);
                            done = list.is_empty();
                        }
                    });
                    if done {
                        set_phase.set(phase_after_policies(
                            session.get_untracked().is_first_time_setup,
                        ));
                    }
                }
                Err(message) => {
                    let _ = set_error.try_set(Some(message));
                }
            }
            let _ = set_processing.try_set(false);
        });
    };

    let lead = Signal::derive(move || {
        if session.with(|s| s.is_first_time_setup) {
            POLICY_LEAD_NEW.to_string()
        } else {
            POLICY_LEAD_UPDATED.to_string()
        }
    });
    let current = move || match state.get() {
        PolicyView::Review(list) => list.first().cloned().map(|p| (p, list.len())),
        _ => None,
    };
    let step = Signal::derive(move || {
        current()
            .and_then(|(_, left)| {
                policy_position_text(total.get().saturating_sub(left), total.get())
            })
            .unwrap_or_default()
    });
    let sign_out = Callback::new(move |()| session_controls.sign_out());

    view! {
        <FlowScreen
            title=POLICY_TITLE
            lead=lead
            step=step
            testid="mobile-policy"
            trailing=(SIGN_OUT_LABEL, sign_out)
        >
            {move || match state.get() {
                PolicyView::Loading => view! {
                    <p class="mob-status" role="status">{POLICY_LOADING}</p>
                }.into_any(),
                PolicyView::Failed(message) => view! {
                    <FlowError message=message on_retry=Callback::new(move |()| load()) />
                }.into_any(),
                PolicyView::Review(_) => current().map(|(policy, _)| view! {
                    <section class="mob-card" data-testid="mobile-policy-card">
                        <h2 class="mob-card-title">{policy.policy_title.clone()}</h2>
                        <p class="mob-hint">{format!("Version {}", policy.version)}</p>
                        <PolicyContent content=policy.content.clone() />
                        {policy_url(&policy.policy_type).map(|url| view! {
                            <a class="mob-btn mob-btn-link" href=url target="_blank" rel="noopener noreferrer">
                                {POLICY_FULL_TEXT}
                            </a>
                        })}
                    </section>
                }).into_any(),
            }}
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            <FlowActions slot>
                {move || current().map(|(policy, _)| {
                    let id = policy.policy_version_id;
                    let skip = skips_left(&policy);
                    view! {
                        <button
                            type="button"
                            class="mob-btn mob-btn-primary"
                            data-testid="mobile-policy-accept"
                            disabled=move || processing.get()
                            on:click=move |_| answer(PolicyAnswer::Accept, id)
                        >
                            {POLICY_ACCEPT}
                        </button>
                        {skip.map(|left| view! {
                            <button
                                type="button"
                                class="mob-btn mob-btn-secondary"
                                data-testid="mobile-policy-skip"
                                disabled=move || processing.get()
                                on:click=move |_| answer(PolicyAnswer::Skip, id)
                            >
                                {skip_label(left)}
                            </button>
                        })}
                    }
                })}
            </FlowActions>
        </FlowScreen>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The position line counts from 1 and is left out for a single policy,
    /// where "Policy 1 of 1" would only be noise.
    #[test]
    fn position_text_counts_from_one() {
        assert_eq!(policy_position_text(0, 1), None);
        assert_eq!(policy_position_text(0, 3).as_deref(), Some("Policy 1 of 3"));
        assert_eq!(policy_position_text(2, 3).as_deref(), Some("Policy 3 of 3"));
    }

    /// The skip label says how many skips remain, as on the desktop.
    #[test]
    fn skip_label_shows_remaining() {
        assert_eq!(skip_label(2), "Skip for now (2 left)");
    }
}
