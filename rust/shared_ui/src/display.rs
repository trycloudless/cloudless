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
                let cb = on_action;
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
    /// Optional button next to the message, e.g. "Undo" after a move to the Bin
    /// (UX-SAFE-11). Clicking it runs the action and dismisses the toast.
    pub action: Option<ToastAction>,
}

/// A labelled button inside a toast. Equality compares the label only, because
/// closures can't be compared; that is enough for list diffing and tests.
///
/// The handler is a plain `Arc` closure rather than a `Callback`, because toasts
/// are often created after an `.await`, where no reactive owner exists to hold
/// a `Callback`'s stored value.
#[derive(Clone)]
pub struct ToastAction {
    pub label: &'static str,
    pub on_click: std::sync::Arc<dyn Fn() + Send + Sync>,
}

impl ToastAction {
    /// A toast button labelled `label` that runs `on_click`.
    pub fn new(label: &'static str, on_click: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            label,
            on_click: std::sync::Arc::new(on_click),
        }
    }
}

impl std::fmt::Debug for ToastAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToastAction")
            .field("label", &self.label)
            .finish()
    }
}

impl PartialEq for ToastAction {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label
    }
}

impl Eq for ToastAction {}

/// ARIA role for a toast: errors interrupt (`alert`), others wait (`status`).
pub fn toast_role(tone: ToastTone) -> &'static str {
    match tone {
        ToastTone::Error => "alert",
        ToastTone::Success | ToastTone::Info => "status",
    }
}

/// Stable `data-tone` value of a toast. It carries no desktop style; the phone
/// stylesheet (`shared_ui/mobile.css`) keys each tone's opaque background on
/// it, so the phone does not depend on Tailwind utility class names.
pub fn toast_tone_name(tone: ToastTone) -> &'static str {
    match tone {
        ToastTone::Error => "error",
        ToastTone::Success => "success",
        ToastTone::Info => "info",
    }
}

/// Stack of toasts in the bottom-right corner, used for errors from actions that
/// have no inline place to show them (a failed open, refresh or delete). Each toast
/// has a labelled Dismiss button; the app decides when toasts expire.
///
/// `cl-toast-stack`, `cl-toast` and `data-tone` are hooks for the phone
/// stylesheet only (opaque backgrounds, placement above the tab bar and the
/// keyboard). The desktop stylesheet does not style them.
#[component]
pub fn ToastStack(
    #[prop(into)] toasts: Signal<Vec<ToastItem>>,
    on_dismiss: Callback<u64>,
) -> impl IntoView {
    view! {
        <div class="cl-toast-stack fixed bottom-4 right-4 z-[60] flex flex-col gap-2 max-w-sm w-[calc(100%-2rem)] pointer-events-none">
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
                            data-tone=toast_tone_name(t.tone)
                            class=format!("cl-toast pointer-events-auto border rounded-[var(--radius-base)] px-4 py-3 text-sm shadow-lg flex items-start gap-3 bg-surface {tone_class}")
                        >
                            <span class="flex-1">{t.message}</span>
                            {t.action.map(|action| {
                                let label = action.label;
                                view! {
                                    <button
                                        type="button"
                                        class="font-semibold underline underline-offset-2 hover:no-underline"
                                        on:click=move |_| {
                                            (action.on_click)();
                                            on_dismiss.run(id);
                                        }
                                    >
                                        {label}
                                    </button>
                                }
                            })}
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

/// Clamps a progress value to 0-100 for the bar width and `aria-valuenow`.
/// NaN (for example 0/0 from a job with no files) becomes 0, so the bar never
/// renders an invalid width or overflows its track.
pub fn clamp_percent(value: f64) -> f64 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 100.0)
    }
}

/// Horizontal progress bar with `role="progressbar"` (UX-A11Y-06), so screen
/// readers announce the name and percentage instead of an empty box.
#[component]
pub fn ProgressBar(
    /// Percent complete; clamped to 0-100.
    value: f64,
    /// Accessible name, e.g. "Backup progress".
    #[prop(into)]
    label: String,
    /// Track height class.
    #[prop(default = "h-3")]
    height_class: &'static str,
    /// Fill colour and effect classes.
    #[prop(
        default = "bg-gradient-to-r from-accent to-accent-light progress-glow transition-all duration-500"
    )]
    fill_class: &'static str,
) -> impl IntoView {
    let pct = clamp_percent(value);
    view! {
        <div
            class=format!("{height_class} bg-input border border-border rounded-full overflow-hidden")
            role="progressbar"
            aria-label=label
            aria-valuemin="0"
            aria-valuemax="100"
            aria-valuenow=format!("{}", pct.round() as u32)
        >
            <div class=format!("h-full rounded-full {fill_class}") style:width=format!("{pct}%")></div>
        </div>
    }
}

#[cfg(test)]
mod toast_tests {
    use super::*;

    /// Each tone has its own `data-tone` value. The phone stylesheet styles
    /// `.cl-toast[data-tone="..."]` with these exact strings, so renaming one
    /// here would leave that tone see-through on the phone.
    #[test]
    fn toast_tone_names_are_the_phone_css_hooks() {
        assert_eq!(toast_tone_name(ToastTone::Error), "error");
        assert_eq!(toast_tone_name(ToastTone::Success), "success");
        assert_eq!(toast_tone_name(ToastTone::Info), "info");
    }

    /// Errors interrupt screen readers; success and info wait their turn.
    #[test]
    fn toast_roles_follow_tone() {
        assert_eq!(toast_role(ToastTone::Error), "alert");
        assert_eq!(toast_role(ToastTone::Success), "status");
        assert_eq!(toast_role(ToastTone::Info), "status");
    }

    /// Toast actions compare by label (closures can't be compared) and run their
    /// handler when called.
    #[test]
    fn toast_action_equality_and_run() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        let undo = ToastAction::new("Undo", move || flag.store(true, Ordering::SeqCst));
        assert_eq!(undo, ToastAction::new("Undo", || {}));
        assert_ne!(undo, ToastAction::new("Retry", || {}));
        (undo.on_click)();
        assert!(ran.load(Ordering::SeqCst));
    }
}

#[cfg(test)]
mod progress_bar_tests {
    use super::*;

    /// Values outside 0-100 (rounding drift, a file that grew while being read)
    /// and NaN from 0/0 are pinned to the track, never wider or invalid.
    #[test]
    fn progress_value_is_clamped() {
        assert_eq!(clamp_percent(42.5), 42.5);
        assert_eq!(clamp_percent(-3.0), 0.0);
        assert_eq!(clamp_percent(130.0), 100.0);
        assert_eq!(clamp_percent(f64::NAN), 0.0);
        assert_eq!(clamp_percent(f64::INFINITY), 100.0);
    }
}
