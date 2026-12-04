use leptos::prelude::*;

#[component]
pub fn StatusBadge(status: String) -> impl IntoView {
    let (class, icon) = match status.as_str() {
        "completed" => (
            "bg-success-tint text-success",
            r#"<svg class="w-3 h-3 flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M22 11.08V12a10 10 0 11-5.93-9.14"/><polyline points="22 4 12 14.01 9 11.01"/></svg>"#,
        ),
        "failed" => (
            "bg-error-tint text-error",
            r#"<svg class="w-3 h-3 flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><line x1="15" y1="9" x2="9" y2="15"/><line x1="9" y1="9" x2="15" y2="15"/></svg>"#,
        ),
        _ => (
            "bg-warning-tint text-warning",
            r#"<svg class="w-3 h-3 flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/></svg>"#,
        ),
    };

    view! {
        <span class={format!("inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-xs font-medium {}", class)}>
            <span inner_html=icon></span>
            {status}
        </span>
    }
}

#[component]
pub fn StatRow(label: &'static str, value: String) -> impl IntoView {
    view! {
        <div class="flex justify-between py-2 border-b border-border">
            <span class="text-text-secondary text-sm">{label}</span>
            <span class="text-sm">{value}</span>
        </div>
    }
}

#[component]
pub fn EmptyState(
    message: &'static str,
    #[prop(optional)] icon: Option<&'static str>,
    #[prop(optional)] action_label: Option<&'static str>,
    #[prop(optional)] on_action: Option<Callback<()>>,
) -> impl IntoView {
    view! {
        <div class="glass bg-surface border border-border rounded-2xl p-6 md:p-8 text-center">
            {icon.map(|svg| view! {
                <div class="flex justify-center mb-3">
                    <div class="w-12 h-12 rounded-xl bg-primary-tint flex items-center justify-center" inner_html=svg></div>
                </div>
            })}
            <p class="text-text-secondary">{message}</p>
            {action_label.map(|label| {
                let cb = on_action.clone();
                view! {
                    <button
                        class="mt-4 px-5 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                        on:click=move |_| { if let Some(ref cb) = cb { cb.run(()); } }
                    >
                        {label}
                    </button>
                }
            })}
        </div>
    }
}

/// Classes of the standard error box. Only [`ErrorAlert`] and [`LoadError`] use it;
/// everything else renders `ErrorAlert` (UX-A11Y-05) so screen readers announce it.
pub const ERROR_BOX_CLASS: &str = "bg-error-tint border border-error-border text-error rounded-[var(--radius-base)] px-4 py-3 text-sm";

/// Error message box, announced to screen readers (`role="alert"`). `class` adds
/// layout classes such as a margin (default `mb-5`, the historical spacing).
#[component]
pub fn ErrorAlert(
    #[prop(into)] message: String,
    #[prop(optional, into)] class: Option<String>,
    /// Optional id, so a form field can point at this message with `aria-describedby`.
    #[prop(optional, into)]
    id: Option<String>,
) -> impl IntoView {
    let class = format!(
        "{ERROR_BOX_CLASS} {}",
        class.unwrap_or_else(|| "mb-5".to_string())
    );
    view! {
        <div role="alert" id=id class=class>
            {message}
        </div>
    }
}

/// Text of the Retry button in [`LoadError`].
pub const LOAD_ERROR_RETRY_LABEL: &str = "Retry";

/// Shown in place of a list or panel whose data failed to load (UX-SAFE-05).
///
/// Use it instead of an empty state after an error: "No files yet" after a network
/// failure tells the user their backup is empty when it is not. `message` should say
/// what failed to load; the Retry button calls `on_retry`.
#[component]
pub fn LoadError(message: String, on_retry: Callback<()>) -> impl IntoView {
    view! {
        <div
            role="alert"
            class=format!("{ERROR_BOX_CLASS} mb-5 flex items-center justify-between gap-4")
        >
            <span>{message}</span>
            <button
                type="button"
                class="flex-shrink-0 px-3 py-1.5 rounded-lg border border-error-border font-medium hover:bg-error-tint transition-all"
                on:click=move |_| on_retry.run(())
            >
                {LOAD_ERROR_RETRY_LABEL}
            </button>
        </div>
    }
}

/// Success message box, announced politely (`role="status"`). Uses the success
/// tokens (the old accent-light text was about 1.9:1 on its tint, UX-A11Y-03).
#[component]
pub fn SuccessAlert(
    #[prop(into)] message: String,
    #[prop(optional, into)] class: Option<String>,
) -> impl IntoView {
    let class = format!(
        "bg-success-tint border border-success text-success rounded-[var(--radius-base)] px-4 py-3 text-sm {}",
        class.unwrap_or_else(|| "mb-5".to_string())
    );
    view! {
        <div role="status" class=class>
            {message}
        </div>
    }
}

/// How a toast looks: errors are announced as alerts, the rest politely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastTone {
    Error,
    Success,
    Info,
}

/// One toast message (UX-FAIL-01). `id` lets the stack dismiss the right one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastItem {
    pub id: u64,
    pub tone: ToastTone,
    pub message: String,
}

/// ARIA role for a toast: errors interrupt (`alert`), others wait (`status`).
pub fn toast_role(tone: ToastTone) -> &'static str {
    match tone {
        ToastTone::Error => "alert",
        ToastTone::Success | ToastTone::Info => "status",
    }
}

/// Stack of toasts in the bottom-right corner, used for errors from actions that
/// have no inline place to show them (a failed open, refresh or delete). Each toast
/// has a labelled Dismiss button; the app decides when toasts expire.
#[component]
pub fn ToastStack(
    #[prop(into)] toasts: Signal<Vec<ToastItem>>,
    on_dismiss: Callback<u64>,
) -> impl IntoView {
    view! {
        <div class="fixed bottom-4 right-4 z-[60] flex flex-col gap-2 max-w-sm w-[calc(100%-2rem)] pointer-events-none">
            <For
                each=move || toasts.get()
                key=|t| t.id
                children=move |t: ToastItem| {
                    let tone_class = match t.tone {
                        ToastTone::Error => "bg-error-tint border-error-border text-error",
                        ToastTone::Success => "bg-success-tint border-success text-success",
                        ToastTone::Info => "bg-surface border-border text-text-primary",
                    };
                    let id = t.id;
                    view! {
                        <div
                            role=toast_role(t.tone)
                            class=format!("pointer-events-auto border rounded-[var(--radius-base)] px-4 py-3 text-sm shadow-lg flex items-start gap-3 bg-surface {tone_class}")
                        >
                            <span class="flex-1">{t.message}</span>
                            <button
                                type="button"
                                aria-label="Dismiss"
                                class="opacity-70 hover:opacity-100"
                                on:click=move |_| on_dismiss.run(id)
                            >
                                "✕"
                            </button>
                        </div>
                    }
                }
            />
        </div>
    }
}

#[cfg(test)]
mod toast_tests {
    use super::*;

    /// Errors interrupt screen readers; success and info wait their turn.
    #[test]
    fn toast_roles_follow_tone() {
        assert_eq!(toast_role(ToastTone::Error), "alert");
        assert_eq!(toast_role(ToastTone::Success), "status");
        assert_eq!(toast_role(ToastTone::Info), "status");
    }
}
