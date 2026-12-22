//! Settings → Account: name, email, user id, plan row, Lock and Sign out.
//! Moved out of `settings_view.rs` unchanged so the phone Account screen can
//! share its logic.

use super::*;

// ── Account Section ────────────────────────────────────────────────

/// Loads the account's capabilities and plan display (`get_capabilities`).
/// `Err` is the message to show next to Retry. Shared by the desktop Account
/// card and the phone Account screen (which shows the plan read-only).
pub(crate) async fn load_capabilities() -> Result<CapabilitiesResponse, String> {
    tauri_invoke_no_args::<CapabilitiesResponse>("get_capabilities")
        .await
        .map_err(|e| {
            leptos::logging::warn!("Settings: failed to load capabilities: {e}");
            e.user_message().to_string()
        })
}

#[component]
pub(super) fn AccountSection() -> impl IntoView {
    let Some((session, _)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("AccountSection rendered without SessionSignal context");
        return ().into_any();
    };

    let (capabilities, set_capabilities) = signal(Option::<CapabilitiesResponse>::None);
    // Why the plan couldn't be loaded (UX-PAY-02); the plan row offers Retry.
    let (plan_error, set_plan_error) = signal(Option::<String>::None);
    let (portal_error, set_portal_error) = signal(Option::<String>::None);
    let (confirm_sign_out, set_confirm_sign_out) = signal(false);

    let load_plan = move || {
        let _ = set_plan_error.try_set(None);
        spawn_local(async move {
            match load_capabilities().await {
                Ok(resp) => {
                    let _ = set_capabilities.try_set(Some(resp));
                }
                Err(message) => {
                    let _ = set_plan_error.try_set(Some(message));
                }
            }
        });
    };
    load_plan();

    // D8: locking only asks for the password again, so it needs no confirmation.
    let session_controls = SessionControls::from_context();
    let on_lock = move |_: leptos::ev::MouseEvent| session_controls.lock();

    // D8: signing out stops scheduled backups, so ask first.
    let on_logout = move |_: leptos::ev::MouseEvent| set_confirm_sign_out.set(true);

    view! {
        <div class="glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl p-6">
            <h3 class="text-lg font-semibold mb-4">"Account"</h3>
            <div class="space-y-3">
                <div class="flex justify-between py-2 border-b border-border">
                    <span class="text-text-secondary text-sm">"Name"</span>
                    <span class="text-sm">{move || {
                        let s = session.get();
                        if s.user_name.is_empty() { "\u{2014}".to_string() } else { s.user_name.clone() }
                    }}</span>
                </div>
                <div class="flex justify-between py-2 border-b border-border">
                    <span class="text-text-secondary text-sm">"Email"</span>
                    <span class="text-sm">{move || {
                        let s = session.get();
                        if s.user_email.is_empty() { "\u{2014}".to_string() } else { s.user_email.clone() }
                    }}</span>
                </div>
                <div class="flex justify-between py-2 border-b border-border">
                    <span class="text-text-secondary text-sm">"User ID"</span>
                    <div class="flex items-center gap-1.5 text-sm font-mono">
                        {move || match session.get().user_id {
                            None => view! {
                                <span>"\u{2014}"</span>
                            }.into_any(),
                            Some(id) => {
                                let full_id = id.to_string();
                                let display = masked_uuid(&id);
                                view! {
                                    <span>{display}</span>
                                    <button
                                        class="text-text-secondary/60 hover:text-text-primary transition-colors"
                                        title="Copy full user ID"
                                        aria-label="Copy full user ID"
                                        on:click=move |_| copy_to_clipboard(&full_id)
                                    >
                                        <svg class="w-3 h-3" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"/><path d="M5 15H4a2 2 0 01-2-2V4a2 2 0 012-2h9a2 2 0 012 2v1"/></svg>
                                    </button>
                                }.into_any()
                            }
                        }}
                    </div>
                </div>
                // The plan row appears only when the server describes a plan
                // (label or plan pages) or the check failed. Self-hosted servers
                // send no plan, so the row is hidden there. The label, if any, is
                // the server's own wording; the app never names a plan or price.
                {move || {
                    if let Some(detail) = plan_error.get() {
                        return view! {
                            <div class="flex justify-between items-center py-2 border-b border-border">
                                <span class="text-text-secondary text-sm">"Plan"</span>
                                <span class="text-sm text-warning" role="alert" title=detail>
                                    {PLAN_UNKNOWN_MESSAGE}" "
                                    <button
                                        type="button"
                                        class="text-sm text-primary-light hover:underline"
                                        on:click=move |_| load_plan()
                                    >
                                        {shared_ui::display::LOAD_ERROR_RETRY_LABEL}
                                    </button>
                                </span>
                            </div>
                        }.into_any();
                    }
                    let Some(plan) = capabilities.get().and_then(|c| c.plan) else {
                        return ().into_any();
                    };
                    let has_upgrade = plan.upgrade_url.is_some();
                    let has_manage = plan.manage_url.is_some();
                    view! {
                        <div class="flex justify-between items-center py-2 border-b border-border" data-testid="plan-row">
                            <span class="text-text-secondary text-sm">"Plan"</span>
                            <div class="flex items-center gap-2">
                                <span class="text-sm font-medium">{plan.label.unwrap_or_else(|| "\u{2014}".to_string())}</span>
                                {has_upgrade.then(|| view! {
                                    <button
                                        type="button"
                                        class="text-xs text-primary-light hover:underline"
                                        data-testid="plan-upgrade"
                                        on:click=move |_| open_upgrade_page()
                                    >
                                        "Upgrade"
                                    </button>
                                })}
                                {has_manage.then(|| view! {
                                    <button
                                        type="button"
                                        class="text-xs text-primary-light hover:underline"
                                        data-testid="plan-manage"
                                        on:click=move |_| {
                                            set_portal_error.set(None);
                                            spawn_local(async move {
                                                if let Err(e) = tauri_invoke::<_, ()>("open_plan_page", "page", "manage").await {
                                                    let _ = set_portal_error.try_set(Some(
                                                        e.ui_message("Couldn't open your plan page"),
                                                    ));
                                                }
                                            });
                                        }
                                    >
                                        "Manage plan"
                                    </button>
                                })}
                            </div>
                        </div>
                    }.into_any()
                }}
            </div>
            {move || portal_error.get().map(|e| view! {
                <ErrorAlert message=e class="mt-2 mb-0" />
            })}
            {move || confirm_sign_out.get().then(|| view! {
                <ConfirmDialog
                    title="Sign out?"
                    body=SIGN_OUT_CONFIRM_BODY
                    confirm_label="Sign out"
                    on_confirm=Callback::new(move |_| {
                        session_controls.sign_out();
                        set_confirm_sign_out.set(false);
                    })
                    on_cancel=Callback::new(move |_| set_confirm_sign_out.set(false))
                />
            })}

            // Lock & Sign Out actions
            <div class="mt-6 pt-4 border-t border-border flex flex-wrap gap-3">
                <button
                    class="flex items-center gap-2 px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                    on:click=on_lock
                >
                    <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <rect x="3" y="11" width="18" height="11" rx="2" ry="2"/>
                        <path d="M7 11V7a5 5 0 0110 0v4"/>
                    </svg>
                    "Lock"
                </button>
                <button
                    class="flex items-center gap-2 px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-error-tint hover:text-error hover:border-error-border transition-all"
                    on:click=on_logout
                >
                    <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M9 21H5a2 2 0 01-2-2V5a2 2 0 012-2h4"/>
                        <polyline points="16 17 21 12 16 7"/>
                        <line x1="21" y1="12" x2="9" y2="12"/>
                    </svg>
                    "Sign Out"
                </button>
            </div>
        </div>
    }
    .into_any()
}

/// Body of the "Sign out?" dialog (D8).
const SIGN_OUT_CONFIRM_BODY: &str =
    "Scheduled backups stop until you sign in again on this device.";
