use crate::{
    display::{ErrorAlert, SuccessAlert},
    styles,
};
use leptos::prelude::*;

// ── SVG icons for password toggle ──────────────────────────────────

const EYE_ICON: &str = r#"<svg class="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/><circle cx="12" cy="12" r="3"/></svg>"#;

const EYE_OFF_ICON: &str = r#"<svg class="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M17.94 17.94A10.07 10.07 0 0112 20c-7 0-11-8-11-8a18.45 18.45 0 015.06-5.94M9.9 4.24A9.12 9.12 0 0112 4c7 0 11 8 11 8a18.5 18.5 0 01-2.16 3.19m-6.72-1.07a3 3 0 01-4.24-4.24"/><line x1="1" y1="1" x2="23" y2="23"/></svg>"#;

/// Value of `aria-invalid` for a form field: `Some("true")` while the field shows an
/// error, `None` (attribute removed) otherwise, so screen readers announce the
/// field as invalid only when it is (UX-A11Y-05).
pub fn aria_invalid(invalid: bool) -> Option<&'static str> {
    invalid.then_some("true")
}

/// Value of `aria-describedby` for a form field: the id of its error message while
/// the error is shown, so the message is read together with the field.
pub fn aria_describedby(invalid: bool, error_id: &'static str) -> Option<&'static str> {
    invalid.then_some(error_id)
}

/// Accessible name of the password visibility toggle. It names the action the
/// button performs next, and `aria-pressed` carries the current state (UX-A11Y-02).
pub fn password_toggle_label(visible: bool) -> &'static str {
    if visible {
        "Hide password"
    } else {
        "Show password"
    }
}

/// Reusable password input with a visibility toggle button.
///
/// The toggle is keyboard reachable (no `tabindex=-1`) and reports its state with
/// `aria-pressed`. When `invalid` is true the input gets `aria-invalid="true"` and,
/// if `error_id` is given, `aria-describedby` pointing at the caller's error text.
#[component]
pub fn PasswordInput(
    /// The `id` attribute for the input element.
    id: &'static str,
    /// The `name` attribute for native form submission.
    name: &'static str,
    /// Label text shown above the input.
    label: &'static str,
    /// Placeholder text.
    #[prop(default = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}")]
    placeholder: &'static str,
    /// Optional aria-label override; defaults to the label text.
    #[prop(optional, into)]
    aria_label: Option<String>,
    /// Optional input callback for parent-level validation.
    #[prop(optional)]
    on_input: Option<Callback<String>>,
    /// Whether the caller currently shows an error for this field.
    #[prop(optional, into)]
    invalid: Signal<bool>,
    /// Id of the caller's error message element, for `aria-describedby`.
    #[prop(optional)]
    error_id: Option<&'static str>,
) -> impl IntoView {
    let (visible, set_visible) = signal(false);
    let resolved_aria = aria_label.unwrap_or_else(|| label.to_string());

    view! {
        <div class="mb-5">
            <label class=styles::LABEL_CLASS for=id>{label}</label>
            <div class="relative">
                <input
                    type=move || if visible.get() { "text" } else { "password" }
                    id=id
                    name=name
                    aria-label=resolved_aria
                    aria-invalid=move || aria_invalid(invalid.get())
                    aria-describedby=move || error_id.and_then(|eid| aria_describedby(invalid.get(), eid))
                    placeholder=placeholder
                    class=styles::INPUT_CLASS
                    style="padding-right: 2.75rem;"
                    on:input=move |ev| {
                        if let Some(cb) = on_input.as_ref() {
                            cb.run(event_target_value(&ev));
                        }
                    }
                    required
                />
                <button
                    type="button"
                    class="absolute right-3 top-1/2 -translate-y-1/2 text-text-secondary hover:text-text-primary transition-colors"
                    aria-label=move || password_toggle_label(visible.get())
                    aria-pressed=move || if visible.get() { "true" } else { "false" }
                    on:click=move |ev: leptos::ev::MouseEvent| {
                        ev.prevent_default();
                        set_visible.update(|v| *v = !*v);
                    }
                >
                    <span inner_html=move || if visible.get() { EYE_OFF_ICON } else { EYE_ICON }></span>
                </button>
            </div>
        </div>
    }
    .into_any()
}

/// Shared login form that works in both SSR (native form POST) and CSR (callback) modes.
///
/// - For SSR (website): pass `action` and `method`, use `name` attributes on inputs
/// - For CSR (leptos_ui): pass `on_submit` callback, use `on:input` signals
#[component]
pub fn LoginFormView(
    /// Form action URL for native HTML submission (SSR mode)
    #[prop(optional, into)]
    action: Option<String>,
    /// Title text above the form
    #[prop(default = "Welcome Back")]
    title: &'static str,
    /// Subtitle text
    #[prop(default = "Log in to manage your private backups")]
    subtitle: &'static str,
    /// Error message to display
    #[prop(optional, into)]
    error: MaybeProp<String>,
    /// Whether the form is in a loading state
    #[prop(optional)]
    loading: Signal<bool>,
    /// Button label
    #[prop(default = "Log In")]
    button_text: &'static str,
    /// Button label while loading
    #[prop(default = "Logging in...")]
    button_loading_text: &'static str,
    /// Children rendered inside the form (for extra fields or custom submit handling)
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    let form_method = action.as_ref().map(|_| "POST");

    view! {
        <form method=form_method action=action>
            <h2 class="text-3xl md:text-4xl font-display font-bold gradient-text mb-2">{title}</h2>
            <p class="text-text-secondary mb-6 md:mb-8">{subtitle}</p>

            <div class="mb-5">
                <label class=styles::LABEL_CLASS for="login-email">"Email"</label>
                <input
                    type="email"
                    id="login-email"
                    name="email"
                    aria-label="Login Email"
                    placeholder="john@example.com"
                    class=styles::INPUT_CLASS
                    required
                />
            </div>

            <PasswordInput id="login-password" name="password" label="Password" aria_label="Login Password".to_string() />

            {move || error.get().map(|e| view! { <ErrorAlert message=e /> })}

            {children.map(|c| c())}

            <button
                type="submit"
                class=styles::BTN_PRIMARY_CLASS
                disabled=move || loading.get()
            >
                {move || if loading.get() { button_loading_text } else { button_text }}
            </button>
        </form>
    }
}

/// What a password reset does and doesn't do (D12, UX-AUTH-03): users must not
/// expect it to recover encrypted files.
pub const RESET_SCOPE_NOTE: &str = "This resets your account password only. It doesn't change your encryption password or unlock your encrypted files.";

/// Shared forgot password form that works in both SSR and CSR modes.
#[component]
pub fn ForgotPasswordFormView(
    /// Form action URL for native HTML submission (SSR mode)
    #[prop(optional, into)]
    action: Option<String>,
    /// Title text
    #[prop(default = "Forgot Password")]
    title: &'static str,
    /// Subtitle text
    #[prop(default = "Enter your email and we'll send you a reset link.")]
    subtitle: &'static str,
    /// Error message to display
    #[prop(optional, into)]
    error: MaybeProp<String>,
    /// Success message to display
    #[prop(optional, into)]
    success: MaybeProp<String>,
    /// Whether the form is in a loading state
    #[prop(optional)]
    loading: Signal<bool>,
    /// Button label
    #[prop(default = "Send Reset Link")]
    button_text: &'static str,
    /// Button label while loading
    #[prop(default = "Sending...")]
    button_loading_text: &'static str,
    /// Children rendered inside the form (e.g. "Back to login" link)
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    let form_method = action.as_ref().map(|_| "POST");

    view! {
        <form method=form_method action=action>
            <h2 class="text-3xl md:text-4xl font-display font-bold gradient-text mb-2">{title}</h2>
            <p class="text-text-secondary mb-3">{subtitle}</p>
            <p class="text-xs text-text-secondary mb-6 md:mb-8" data-testid="reset-scope-note">{RESET_SCOPE_NOTE}</p>

            {move || success.get().map(|msg| view! { <SuccessAlert message=msg /> })}

            {move || error.get().map(|e| view! { <ErrorAlert message=e /> })}

            <div class="mb-5">
                <label class=styles::LABEL_CLASS for="forgot-email">"Email"</label>
                <input
                    type="email"
                    id="forgot-email"
                    name="email"
                    aria-label="Forgot Email"
                    placeholder="john@example.com"
                    class=styles::INPUT_CLASS
                    required
                />
            </div>

            <button
                type="submit"
                class=styles::BTN_PRIMARY_CLASS
                disabled=move || loading.get()
            >
                {move || if loading.get() { button_loading_text } else { button_text }}
            </button>

            {children.map(|c| c())}
        </form>
    }
}

/// Id of the signup email field's error text (target of `aria-describedby`).
pub const SIGNUP_EMAIL_ERROR_ID: &str = "signup-email-error";
/// Id of the signup password field's error text (target of `aria-describedby`).
pub const SIGNUP_PASSWORD_ERROR_ID: &str = "signup-password-error";

/// Whether the signup form shows "Name is required": only once the user has
/// touched the field (typed or left it) and it is still blank. Showing it on
/// first render read as an error before the user did anything (UX-COPY-05).
pub fn name_error_visible(value: &str, touched: bool) -> bool {
    touched && value.trim().is_empty()
}

/// Shared signup form that works in both SSR and CSR modes.
#[component]
pub fn SignupFormView(
    /// Form action URL for native HTML submission (SSR mode)
    #[prop(optional, into)]
    action: Option<String>,
    /// Title text
    #[prop(default = "Create Account")]
    title: &'static str,
    /// Subtitle text
    #[prop(default = "Create your account to start private backup")]
    subtitle: &'static str,
    /// Error message to display
    #[prop(optional, into)]
    error: MaybeProp<String>,
    /// Whether the form is in a loading state (also changes button text to button_loading_text).
    #[prop(optional)]
    loading: Signal<bool>,
    /// Extra disabled condition that disables the button without changing its text.
    /// Use this for prerequisite gates (e.g. consent checkbox) so button text stays readable.
    #[prop(optional)]
    extra_disabled: Signal<bool>,
    /// Button label
    #[prop(default = "Sign Up")]
    button_text: &'static str,
    /// Button label while loading
    #[prop(default = "Creating...")]
    button_loading_text: &'static str,
    /// Children rendered inside the form
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    let form_method = action.as_ref().map(|_| "POST");
    let (name_value, set_name_value) = signal(String::new());
    let (email_value, set_email_value) = signal(String::new());
    let (password_value, set_password_value) = signal(String::new());
    let (name_touched, set_name_touched) = signal(false);
    let name_invalid = move || name_error_visible(&name_value.get(), name_touched.get());
    let email_invalid = move || {
        let email = email_value.get();
        !email.is_empty() && !(email.contains('@') && email.contains('.'))
    };
    let password_invalid =
        move || !password_value.get().is_empty() && password_value.get().len() < 8;

    view! {
        <form method=form_method action=action>
            <h2 class="text-3xl md:text-4xl font-display font-bold gradient-text mb-2">{title}</h2>
            <p class="text-text-secondary mb-6 md:mb-8">{subtitle}</p>

            <div class="mb-5">
                <label class=styles::LABEL_CLASS for="signup-name">"Name"</label>
                <input
                    type="text"
                    id="signup-name"
                    name="name"
                    aria-label="Signup Name"
                    placeholder="John Doe"
                    class=styles::INPUT_CLASS
                    on:input=move |ev| {
                        set_name_touched.set(true);
                        set_name_value.set(event_target_value(&ev));
                    }
                    on:blur=move |_| set_name_touched.set(true)
                    required
                />
                {move || name_invalid().then(|| view! {
                    <p class="text-xs text-text-secondary mt-1" data-testid="signup-name-required">"Name is required"</p>
                })}
            </div>

            <div class="mb-5">
                <label class=styles::LABEL_CLASS for="signup-email">"Email"</label>
                <input
                    type="email"
                    id="signup-email"
                    name="email"
                    aria-label="Signup Email"
                    aria-invalid=move || aria_invalid(email_invalid())
                    aria-describedby=move || aria_describedby(email_invalid(), SIGNUP_EMAIL_ERROR_ID)
                    placeholder="john@example.com"
                    class=styles::INPUT_CLASS
                    on:input=move |ev| set_email_value.set(event_target_value(&ev))
                    required
                />
                {move || email_invalid().then(|| view! {
                    <p id=SIGNUP_EMAIL_ERROR_ID class="text-xs text-error mt-1">"Enter a valid email address"</p>
                })}
            </div>

            <PasswordInput
                id="signup-password"
                name="password"
                label="Password"
                aria_label="Signup Password".to_string()
                on_input=Callback::new(move |value| set_password_value.set(value))
                invalid=Signal::derive(password_invalid)
                error_id=SIGNUP_PASSWORD_ERROR_ID
            />
            {move || password_invalid().then(|| view! {
                <p id=SIGNUP_PASSWORD_ERROR_ID class="text-xs text-error -mt-3 mb-5">"Use at least 8 characters"</p>
            })}

            {move || error.get().map(|e| view! { <ErrorAlert message=e /> })}

            {children.map(|c| c())}

            <button
                type="submit"
                class=styles::BTN_PRIMARY_CLASS
                disabled=move || loading.get() || extra_disabled.get()
            >
                {move || if loading.get() { button_loading_text } else { button_text }}
            </button>
        </form>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D12 / UX-AUTH-03: the reset page says the reset covers the account
    /// password only and can't unlock encrypted files.
    #[test]
    fn reset_scope_note_wording() {
        assert!(RESET_SCOPE_NOTE.contains("account password only"));
        assert!(RESET_SCOPE_NOTE.contains("doesn't change your encryption password"));
        assert!(RESET_SCOPE_NOTE.contains("unlock your encrypted files"));
    }

    /// A field without an error has no `aria-invalid` attribute at all (not
    /// "false"), and one with an error is marked "true".
    #[test]
    fn aria_invalid_only_when_invalid() {
        assert_eq!(aria_invalid(false), None);
        assert_eq!(aria_invalid(true), Some("true"));
    }

    /// `aria-describedby` points at the error text only while it is shown; a
    /// dangling id would make screen readers read nothing or the wrong thing.
    #[test]
    fn aria_describedby_only_when_invalid() {
        assert_eq!(aria_describedby(false, SIGNUP_EMAIL_ERROR_ID), None);
        assert_eq!(
            aria_describedby(true, SIGNUP_EMAIL_ERROR_ID),
            Some("signup-email-error")
        );
    }

    /// UX-A11Y-02: the toggle's name says what pressing it will do.
    #[test]
    fn password_toggle_label_names_the_next_action() {
        assert_eq!(password_toggle_label(false), "Show password");
        assert_eq!(password_toggle_label(true), "Hide password");
    }

    /// UX-COPY-05: "Name is required" is hidden on first render (untouched),
    /// shown once the user leaves the field blank, and hidden again once a
    /// name is typed. Whitespace alone still counts as blank.
    #[test]
    fn name_error_only_after_the_field_is_touched() {
        assert!(!name_error_visible("", false));
        assert!(name_error_visible("", true));
        assert!(name_error_visible("   ", true));
        assert!(!name_error_visible("Ada", true));
    }

    /// The error ids are distinct so two fields never describe each other.
    #[test]
    fn signup_error_ids_are_distinct() {
        assert_ne!(SIGNUP_EMAIL_ERROR_ID, SIGNUP_PASSWORD_ERROR_ID);
    }
}
