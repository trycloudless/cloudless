use crate::components::common::{tauri_invoke, tauri_invoke_no_args};
use crate::components::policy_content::PolicyContent;
use crate::state::*;
use api_types::policy::{
    AcceptPolicyRequest, AcceptPolicyResponse, GetPendingPoliciesResponse, PendingPolicyResponse,
    PolicyType, SkipPolicyRequest, SkipPolicyResponse,
};
use leptos::prelude::*;
use shared_ui::display::ErrorAlert;
use wasm_bindgen_futures::spawn_local;

pub(crate) const WEBSITE_BASE_URL: &str = match option_env!("WEBSITE_BASE_URL") {
    Some(url) => url,
    None => "http://localhost:3000",
};

pub(crate) fn policy_slug(policy_type: &PolicyType) -> Option<&'static str> {
    match policy_type {
        PolicyType::TermsOfService => Some("terms-of-service"),
        PolicyType::PrivacyPolicy => Some("privacy-policy"),
        PolicyType::CookiePolicy => Some("cookie-policy"),
        PolicyType::AcceptableUse => Some("acceptable-use-policy"),
        PolicyType::RefundAndCancellation => Some("refund-and-cancellation-policy"),
        PolicyType::SecurityAndDataHandling => Some("security-and-data-handling"),
        PolicyType::Subprocessors => Some("subprocessors"),
        PolicyType::DataRetentionAndDeletion => Some("data-retention-and-deletion-policy"),
    }
}

/// What the policy gate does next, given the result of `get_pending_policies`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PolicyGateStep<T> {
    /// Nothing to review: move on to this phase.
    Proceed(AppPhase),
    /// Show these policies for review.
    Review(Vec<T>),
    /// Loading failed: stay on the gate with this message, Retry and Sign out.
    Failed(String),
}

/// Where to go once every pending policy is accepted or skipped: the setup wizard
/// for a new account, otherwise the recovery key reminder (which continues to the
/// dashboard straight away when a key exists).
pub(crate) fn phase_after_policies(is_first_time_setup: bool) -> AppPhase {
    if is_first_time_setup {
        AppPhase::Setup(SetupStep::EncryptionPassword)
    } else {
        AppPhase::RecoveryKeyReminder
    }
}

/// Decide the gate's next step. A failed load never lets the user through: the
/// server would otherwise never learn whether updated policies were accepted.
pub(crate) fn next_phase_after_policies<T>(
    result: Result<Vec<T>, String>,
    is_first_time_setup: bool,
) -> PolicyGateStep<T> {
    match result {
        Ok(list) if list.is_empty() => {
            PolicyGateStep::Proceed(phase_after_policies(is_first_time_setup))
        }
        Ok(list) => PolicyGateStep::Review(list),
        Err(message) => PolicyGateStep::Failed(format!(
            "Couldn't load the policies you need to review. {message}"
        )),
    }
}

/// The page on the website with the full text of this policy, when it has one.
pub(crate) fn policy_url(policy_type: &PolicyType) -> Option<String> {
    policy_slug(policy_type).map(|slug| format!("{WEBSITE_BASE_URL}/legal/{slug}"))
}

/// How many more times this policy may be skipped, or `None` when skipping is
/// not offered (never allowed, or the allowance is used up).
pub(crate) fn skips_left(policy: &PendingPolicyResponse) -> Option<i32> {
    (policy.max_skips > 0 && policy.times_skipped < policy.max_skips)
        .then(|| policy.max_skips - policy.times_skipped)
}

/// The two answers the gate can record for a policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PolicyAnswer {
    Accept,
    Skip,
}

/// Fetches the policies this account still has to review. `Err` carries the
/// error's user text for [`next_phase_after_policies`].
pub(crate) async fn load_pending_policies() -> Result<Vec<PendingPolicyResponse>, String> {
    tauri_invoke_no_args::<GetPendingPoliciesResponse>("get_pending_policies")
        .await
        .map(|r| r.list)
        .map_err(|e| e.user_message().to_string())
}

/// Records `answer` for one policy version from this device. `Err` carries the
/// full message to show ("Couldn't save your answer. ..."). Shared by the
/// desktop gate and the phone policy screen.
pub(crate) async fn answer_policy(
    answer: PolicyAnswer,
    policy_version_id: uuid::Uuid,
    physical_device_id: String,
) -> Result<(), String> {
    let result = match answer {
        PolicyAnswer::Accept => {
            let req = AcceptPolicyRequest {
                policy_version_id,
                ip_address: None,
                user_agent: None,
                physical_device_id: Some(physical_device_id),
            };
            tauri_invoke::<_, AcceptPolicyResponse>("accept_policy", "request", req)
                .await
                .map(|_| ())
        }
        PolicyAnswer::Skip => {
            let req = SkipPolicyRequest {
                policy_version_id,
                ip_address: None,
                user_agent: None,
                physical_device_id: Some(physical_device_id),
            };
            tauri_invoke::<_, SkipPolicyResponse>("skip_policy", "request", req)
                .await
                .map(|_| ())
        }
    };
    result.map_err(|e| answer_error_message(e.user_message()))
}

/// The message shown when an accept or skip could not be saved.
pub(crate) fn answer_error_message(reason: &str) -> String {
    format!("Couldn't save your answer. {reason}")
}

/// Policy gate shown after every unlock and after sign-up. Loads pending policies and
/// continues when none are pending; on a load error it stays put with Retry and Sign
/// out rather than skipping the check.
#[component]
pub fn PolicyAcceptance() -> impl IntoView {
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("PolicyAcceptance rendered without PhaseSignal context");
        return ().into_any();
    };
    let Some((session, _)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("PolicyAcceptance rendered without SessionSignal context");
        return ().into_any();
    };

    let navigate_after_policies = move || {
        set_phase.set(phase_after_policies(
            session.get_untracked().is_first_time_setup,
        ));
    };

    let (policies, set_policies) = signal(Vec::<PendingPolicyResponse>::new());
    let (loading, set_loading) = signal(true);
    let (error, set_error) = signal(Option::<String>::None);
    // True when the list itself failed to load (as opposed to an accept/skip error).
    let (load_failed, set_load_failed) = signal(false);
    let (processing, set_processing) = signal(false);

    // Fetch pending policies (on mount and on Retry).
    let load_policies = move || {
        set_loading.set(true);
        set_error.set(None);
        set_load_failed.set(false);
        spawn_local(async move {
            let result = load_pending_policies().await;
            match next_phase_after_policies(result, session.get_untracked().is_first_time_setup) {
                PolicyGateStep::Proceed(next) => set_phase.set(next),
                PolicyGateStep::Review(list) => {
                    let _ = set_policies.try_set(list);
                    let _ = set_loading.try_set(false);
                }
                PolicyGateStep::Failed(message) => {
                    let _ = set_error.try_set(Some(message));
                    let _ = set_load_failed.try_set(true);
                    let _ = set_loading.try_set(false);
                }
            }
        });
    };
    load_policies();

    // Sign out from the gate: same as everywhere else (D8), so the backend also
    // forgets the login tokens. No confirmation: nothing is running yet.
    let session_controls = SessionControls::from_context();
    let on_sign_out = move |_: leptos::ev::MouseEvent| session_controls.sign_out();

    let on_accept = move |policy_version_id: uuid::Uuid| {
        set_processing.set(true);
        set_error.set(None);
        let physical_device_id = session.get_untracked().physical_device_id.clone();

        spawn_local(async move {
            match answer_policy(PolicyAnswer::Accept, policy_version_id, physical_device_id).await {
                Ok(()) => {
                    set_policies.update(|list| {
                        list.retain(|p| p.policy_version_id != policy_version_id);
                    });
                    if policies.get_untracked().is_empty() {
                        navigate_after_policies();
                    }
                }
                Err(message) => set_error.set(Some(message)),
            }
            set_processing.set(false);
        });
    };

    let on_skip = move |policy_version_id: uuid::Uuid| {
        set_processing.set(true);
        set_error.set(None);
        let physical_device_id = session.get_untracked().physical_device_id.clone();

        spawn_local(async move {
            match answer_policy(PolicyAnswer::Skip, policy_version_id, physical_device_id).await {
                Ok(()) => {
                    set_policies.update(|list| {
                        list.retain(|p| p.policy_version_id != policy_version_id);
                    });
                    if policies.get_untracked().is_empty() {
                        navigate_after_policies();
                    }
                }
                Err(message) => set_error.set(Some(message)),
            }
            set_processing.set(false);
        });
    };

    view! {
        <div class="min-h-screen flex items-center justify-center bg-bg p-6">
            <div class="w-full max-w-2xl">
                <h2 class="text-3xl font-display font-bold gradient-text mb-2 text-center">
                    "Before you continue"
                </h2>
                <p class="text-text-secondary mb-8 text-center">
                    {move || if session.get().is_first_time_setup {
                        "To complete your account setup, please review and accept the following policies."
                    } else {
                        "Our policies have been updated. Please review and accept them to continue using CloudLess."
                    }}
                </p>

                {move || error.get().map(|e| view! {
                    <ErrorAlert message=e />
                })}

                {move || load_failed.get().then(|| view! {
                    <div class="flex items-center justify-center gap-3 mb-5">
                        <button
                            type="button"
                            class="px-4 py-2 rounded-xl text-sm text-text-secondary border border-border hover:bg-bg transition-all"
                            on:click=on_sign_out
                        >
                            "Sign out"
                        </button>
                        <button
                            type="button"
                            class="btn-gradient text-white px-6 py-2 rounded-xl font-semibold"
                            on:click=move |_| load_policies()
                        >
                            "Retry"
                        </button>
                    </div>
                })}

                {move || {
                    if loading.get() {
                        view! {
                            <div role="status" class="text-center text-text-secondary">"Loading policies..."</div>
                        }.into_any()
                    } else if load_failed.get() {
                        ().into_any()
                    } else {
                        let current_policies = policies.get();
                        view! {
                            <div class="space-y-6">
                                {current_policies.into_iter().map(|policy| {
                                    let version_id = policy.policy_version_id;
                                    let skips_left = skips_left(&policy);
                                    let can_skip = skips_left.is_some();
                                    let remaining = skips_left.unwrap_or(0);

                                    view! {
                                        <div class="bg-surface border border-border rounded-2xl p-6">
                                            <div class="flex items-center justify-between mb-4">
                                                <h3 class="text-xl font-semibold text-text-primary">
                                                    {policy.policy_title.clone()}
                                                </h3>
                                                <span class="text-sm text-text-secondary">
                                                    {format!("Version {}", policy.version)}
                                                </span>
                                            </div>

                                            <PolicyContent content=policy.content.clone() class="mb-4" />

                                            {if let Some(url) = policy_url(&policy.policy_type) {
                                                view! {
                                                    <div class="mb-3">
                                                        <a
                                                            href=url
                                                            target="_blank"
                                                            rel="noopener noreferrer"
                                                            class="text-xs text-primary-light hover:text-text-primary transition-colors"
                                                        >
                                                            "View full policy ↗"
                                                        </a>
                                                    </div>
                                                }.into_any()
                                            } else {
                                                view! { <span /> }.into_any()
                                            }}

                                            <div class="flex items-center gap-3 justify-end">
                                                {if can_skip {
                                                    view! {
                                                        <button
                                                            class="px-4 py-2 rounded-xl text-sm text-text-secondary border border-border hover:bg-bg transition-all disabled:opacity-50"
                                                            disabled=move || processing.get()
                                                            on:click=move |_| on_skip(version_id)
                                                        >
                                                            {format!("Skip for now ({} left)", remaining)}
                                                        </button>
                                                    }.into_any()
                                                } else {
                                                    view! { <span /> }.into_any()
                                                }}
                                                <button
                                                    class="btn-gradient text-white px-6 py-2 rounded-xl font-semibold shadow-lg shadow-primary-tint hover:shadow-xl transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                                                    disabled=move || processing.get()
                                                    on:click={
                                                        move |_| on_accept(version_id)
                                                    }
                                                >
                                                    "I Accept"
                                                </button>
                                            </div>
                                        </div>
                                    }
                                }).collect::<Vec<_>>()}
                            </div>
                        }.into_any()
                    }
                }}
            </div>
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pending policy with the given skip counters, for the skip tests.
    fn policy(max_skips: i32, times_skipped: i32) -> PendingPolicyResponse {
        PendingPolicyResponse {
            policy_version_id: uuid::Uuid::nil(),
            policy_type: PolicyType::TermsOfService,
            policy_title: "Terms".to_string(),
            version: 1,
            content: String::new(),
            max_skips,
            times_skipped,
        }
    }

    /// Skip is offered only while the allowance lasts, and says how many are left.
    #[test]
    fn skips_left_counts_down_and_stops_at_zero() {
        assert_eq!(skips_left(&policy(0, 0)), None, "never skippable");
        assert_eq!(skips_left(&policy(3, 0)), Some(3));
        assert_eq!(skips_left(&policy(3, 2)), Some(1));
        assert_eq!(skips_left(&policy(3, 3)), None, "allowance used up");
    }

    /// The full-policy link points at the website's legal page for that policy.
    #[test]
    fn policy_url_uses_the_legal_slug() {
        let url = policy_url(&PolicyType::PrivacyPolicy).unwrap_or_default();
        assert!(url.ends_with("/legal/privacy-policy"), "{url}");
    }

    /// Accept/skip errors keep the fixed lead-in and the reason.
    #[test]
    fn answer_error_names_the_reason() {
        assert_eq!(
            answer_error_message("Can't reach CloudLess."),
            "Couldn't save your answer. Can't reach CloudLess."
        );
    }

    /// No pending policies: a returning user goes to the recovery key reminder
    /// (which passes straight through when a key exists), a new account goes to setup.
    #[test]
    fn empty_list_proceeds_to_the_right_phase() {
        assert_eq!(
            next_phase_after_policies::<u8>(Ok(vec![]), false),
            PolicyGateStep::Proceed(AppPhase::RecoveryKeyReminder)
        );
        assert_eq!(
            next_phase_after_policies::<u8>(Ok(vec![]), true),
            PolicyGateStep::Proceed(AppPhase::Setup(SetupStep::EncryptionPassword))
        );
    }

    /// Pending policies are shown for review.
    #[test]
    fn pending_policies_are_reviewed() {
        assert_eq!(
            next_phase_after_policies(Ok(vec![1u8, 2]), false),
            PolicyGateStep::Review(vec![1, 2])
        );
    }

    /// UX-AUTH-02: a load error keeps the user on the gate with a message. It used to
    /// be ignored, letting the user straight into the app.
    #[test]
    fn load_error_stays_on_the_gate() {
        match next_phase_after_policies::<u8>(Err("Can't reach CloudLess".to_string()), false) {
            PolicyGateStep::Failed(message) => assert!(message.contains("Can't reach CloudLess")),
            other => panic!("expected Failed, got {other:?}"),
        }
    }
}
