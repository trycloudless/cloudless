//! The frame shared by the phone screens shown before the tabs: sign-in,
//! sign-up, verification, reset, policies, unlock and the setup steps.
//!
//! Every flow screen has the same parts, so each screen only fills in its
//! fields and actions:
//! - an app bar with an optional back button and an optional trailing button
//!   (e.g. "Sign out");
//! - a scrolling body with the title, the lead line and the fields;
//! - an action bar pinned to the bottom of the screen, above the safe area and
//!   the on-screen keyboard (`--mob-kb`), so the primary action stays in the
//!   bottom third and is never hidden by the keyboard;
//! - an offline banner while the phone has no network;
//! - the Android back button, which runs the same back as the app bar button
//!   and, on a screen without one, leaves the app ([`super::flow_back`]).
//!
//! The fields here bind to signals with `prop:value`, so clearing a signal
//! also clears what is on screen ([`clear_secrets_when_hidden`]).

use js_sys::Reflect;
use leptos::prelude::*;
use shared_ui::forms::password_toggle_label;
use wasm_bindgen::JsValue;

use super::copy::{BACK_LABEL, OFFLINE_NOTICE};
use super::edge_swipe;
use super::flow_back;
use super::viewport;

/// Buttons pinned to the bottom of a [`FlowScreen`]. Put the primary action
/// first; it is the one closest to the thumb.
#[slot]
pub struct FlowActions {
    /// The buttons.
    children: Children,
}

/// A phone flow screen: app bar, scrolling body and bottom action bar.
#[component]
pub fn FlowScreen(
    /// Large title at the top of the body.
    #[prop(into)]
    title: Signal<String>,
    /// Line under the title.
    #[prop(optional, into)]
    lead: Option<Signal<String>>,
    /// Small line above the title, e.g. "Step 2 of 5 — Recovery key".
    #[prop(optional, into)]
    step: Option<Signal<String>>,
    /// Shows a back button in the app bar that runs this.
    #[prop(optional)]
    on_back: Option<Callback<()>>,
    /// When set, the back button shows only while this is true (for screens
    /// where going back depends on their state).
    #[prop(optional, into)]
    show_back: Option<Signal<bool>>,
    /// `data-testid` of the screen root.
    #[prop(into)]
    testid: String,
    /// Trailing app bar button: label and action (e.g. Sign out).
    #[prop(optional)]
    trailing: Option<(&'static str, Callback<()>)>,
    /// Bottom action bar.
    #[prop(optional)]
    flow_actions: Option<FlowActions>,
    /// Fields and text of the screen.
    children: Children,
) -> impl IntoView {
    // The action bar follows the keyboard, which needs the inset published.
    viewport::install_keyboard_tracking();
    // iOS left-edge swipe runs this screen's back button.
    edge_swipe::install();
    let online = online_signal();
    if let Some(cb) = on_back {
        route_system_back(cb, show_back);
    }

    // Callback is Copy, so the button can be rebuilt whenever `show_back` changes.
    let back = on_back.map(|cb| {
        move || {
            show_back.is_none_or(|shown| shown.get()).then(|| {
                view! {
                    <button
                        type="button"
                        class="mob-icon-btn"
                        aria-label=BACK_LABEL
                        data-testid="mobile-flow-back"
                        on:click=move |_| cb.run(())
                    >
                        <span aria-hidden="true">"‹"</span>
                    </button>
                }
            })
        }
    });
    let trailing = trailing.map(|(label, cb)| {
        view! {
            <button
                type="button"
                class="mob-btn-link mob-appbar-trailing"
                data-testid="mobile-flow-trailing"
                on:click=move |_| cb.run(())
            >
                {label}
            </button>
        }
    });

    view! {
        <div class="mob-shell" data-testid=testid>
            <header class="mob-appbar">{back}{trailing}</header>
            <main class="mob-main">
                <div class="mob-flow-body">
                    {move || (!online.get()).then(|| view! {
                        <p class="mob-offline" role="status" data-testid="mobile-offline">
                            {OFFLINE_NOTICE}
                        </p>
                    })}
                    // An empty step line (a screen shown outside the wizard) isn't drawn.
                    {step.map(|s| move || {
                        let text = s.get();
                        (!text.is_empty()).then(|| view! { <p class="mob-step">{text}</p> })
                    })}
                    <h1 class="mob-flow-title">{move || title.get()}</h1>
                    {lead.map(|l| view! { <p class="mob-flow-lead">{move || l.get()}</p> })}
                    {children()}
                </div>
            </main>
            {flow_actions.map(|a| view! { <div class="mob-flow-actions">{(a.children)()}</div> })}
        </div>
    }
}

/// Make the Android back button run `on_back` while this screen shows its
/// back button (always, or while `show_back` is true), and stop when the
/// screen goes away. A screen whose back is hidden registers nothing, so a
/// back press there leaves the app like on the first screen.
fn route_system_back(on_back: Callback<()>, show_back: Option<Signal<bool>>) {
    let registered = StoredValue::new(None::<u64>);
    Effect::new(move |_| {
        let shown = show_back.is_none_or(|s| s.get());
        let current = registered.get_value();
        match (shown, current) {
            (true, None) => registered.set_value(Some(flow_back::register(on_back))),
            (false, Some(id)) => {
                flow_back::unregister(id);
                registered.set_value(None);
            }
            _ => {}
        }
    });
    on_cleanup(move || {
        if let Some(id) = registered.try_get_value().flatten() {
            flow_back::unregister(id);
        }
    });
}

/// A labelled text field bound to `value`.
#[component]
pub fn FlowField(
    /// Element id; the label points at it.
    id: &'static str,
    /// Visible label.
    label: &'static str,
    /// The field's text.
    value: RwSignal<String>,
    /// `type` attribute (`text`, `email`, ...).
    #[prop(default = "text")]
    input_type: &'static str,
    /// `autocomplete` attribute.
    #[prop(default = "off")]
    autocomplete: &'static str,
    /// `inputmode` attribute, so the phone shows the right keyboard.
    #[prop(default = "text")]
    inputmode: &'static str,
    /// Placeholder text.
    #[prop(optional)]
    placeholder: &'static str,
    /// `maxlength`, when the value has a fixed size (e.g. a 6-digit code).
    #[prop(optional)]
    maxlength: Option<u32>,
    /// Hint under the field.
    #[prop(optional)]
    hint: Option<&'static str>,
    /// `data-testid` of the input.
    #[prop(optional)]
    testid: &'static str,
) -> impl IntoView {
    view! {
        <div class="mob-field">
            <label class="mob-label" for=id>{label}</label>
            <input
                id=id
                class="mob-input"
                data-testid=testid
                type=input_type
                autocomplete=autocomplete
                inputmode=inputmode
                autocapitalize="off"
                spellcheck="false"
                placeholder=placeholder
                maxlength=maxlength.map(|m| m.to_string())
                required
                prop:value=move || value.get()
                on:input=move |ev| value.set(event_target_value(&ev))
            />
            {hint.map(|h| view! { <p class="mob-hint">{h}</p> })}
        </div>
    }
}

/// A labelled password field with a show/hide button, bound to `value`.
///
/// The value lives only in `value`; screens pass the signal to
/// [`clear_secrets_when_hidden`] so it is wiped when the app goes to the
/// background.
#[component]
pub fn SecretField(
    /// Element id; the label points at it.
    id: &'static str,
    /// Visible label.
    label: &'static str,
    /// The secret.
    value: RwSignal<String>,
    /// `autocomplete` attribute (`current-password`, `new-password`, `off`).
    #[prop(default = "current-password")]
    autocomplete: &'static str,
    /// Placeholder text.
    #[prop(optional)]
    placeholder: &'static str,
    /// Hint under the field.
    #[prop(optional)]
    hint: Option<&'static str>,
    /// `data-testid` of the input.
    #[prop(optional)]
    testid: &'static str,
) -> impl IntoView {
    let visible = RwSignal::new(false);
    view! {
        <div class="mob-field">
            <label class="mob-label" for=id>{label}</label>
            <div class="mob-secret">
                <input
                    id=id
                    class="mob-input"
                    type=move || if visible.get() { "text" } else { "password" }
                    autocomplete=autocomplete
                    autocapitalize="off"
                    spellcheck="false"
                    placeholder=placeholder
                    data-testid=testid
                    required
                    prop:value=move || value.get()
                    on:input=move |ev| value.set(event_target_value(&ev))
                />
                <button
                    type="button"
                    class="mob-btn-link mob-secret-toggle"
                    aria-label=move || password_toggle_label(visible.get())
                    aria-pressed=move || visible.get().to_string()
                    on:click=move |_| visible.update(|v| *v = !*v)
                >
                    {move || if visible.get() { "Hide" } else { "Show" }}
                </button>
            </div>
            {hint.map(|h| view! { <p class="mob-hint">{h}</p> })}
        </div>
    }
}

/// An error line with an optional Retry button. Uses `role="alert"` so a
/// screen reader announces it.
///
/// Errors usually appear below the form that caused them, so the line scrolls
/// itself into the visible band when it appears ([`super::reveal`]); otherwise
/// it can open under the tab bar or the keyboard.
#[component]
pub fn FlowError(
    /// The message, shown as is.
    #[prop(into)]
    message: String,
    /// Shows a Retry button that runs this.
    #[prop(optional)]
    on_retry: Option<Callback<()>>,
) -> impl IntoView {
    let panel = NodeRef::<leptos::html::Div>::new();
    super::reveal::reveal_when_shown(panel);
    view! {
        <div class="mob-status mob-status-error" role="alert" data-testid="mobile-flow-error" node_ref=panel>
            <p>{message}</p>
            {on_retry.map(|cb| view! {
                <button
                    type="button"
                    class="mob-btn mob-btn-secondary"
                    data-testid="mobile-flow-retry"
                    on:click=move |_| cb.run(())
                >
                    {super::copy::RETRY_LABEL}
                </button>
            })}
        </div>
    }
}

/// Whether the page reports itself as hidden for this `visibilityState`.
/// Only `"hidden"` counts; `"visible"` and anything unknown keep the fields.
pub fn is_hidden_state(state: &str) -> bool {
    state == "hidden"
}

/// Empties every signal in `secrets` whenever the app goes to the background
/// (`visibilitychange` to hidden), so a typed password or recovery key isn't
/// left on screen in the app switcher or for whoever picks up the phone. The
/// listener is removed with the screen.
pub fn clear_secrets_when_hidden(secrets: Vec<RwSignal<String>>) {
    let handle = window_event_listener_untyped("visibilitychange", move |_| {
        let state = document()
            .visibility_state_str()
            .unwrap_or_else(|| "visible".to_string());
        if is_hidden_state(&state) {
            for secret in &secrets {
                // The screen may already be gone; nothing to clear then.
                let _ = secret.try_set(String::new());
            }
        }
    });
    on_cleanup(move || handle.remove());
}

/// `document.visibilityState` without the `VisibilityState` web-sys feature.
trait VisibilityStateStr {
    /// The state as a string, `None` when it can't be read.
    fn visibility_state_str(&self) -> Option<String>;
}

impl VisibilityStateStr for web_sys::Document {
    fn visibility_state_str(&self) -> Option<String> {
        Reflect::get(self, &JsValue::from_str("visibilityState"))
            .ok()?
            .as_string()
    }
}

/// Whether `navigator.onLine` says the phone has a network. Unknown counts as
/// online, so a WebView without the property never shows a false banner.
fn navigator_online() -> bool {
    let Some(window) = web_sys::window() else {
        return true;
    };
    Reflect::get(&window, &JsValue::from_str("navigator"))
        .and_then(|nav| Reflect::get(&nav, &JsValue::from_str("onLine")))
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// A signal that follows the `online` / `offline` events. The listeners are
/// removed with the screen that asked for it.
pub fn online_signal() -> ReadSignal<bool> {
    let (online, set_online) = signal(navigator_online());
    let on = window_event_listener_untyped("online", move |_| {
        let _ = set_online.try_set(true);
    });
    let off = window_event_listener_untyped("offline", move |_| {
        let _ = set_online.try_set(false);
    });
    on_cleanup(move || {
        on.remove();
        off.remove();
    });
    online
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a hidden page clears the secrets. "visible" (back in the
    /// foreground) and unknown states leave what the user typed alone.
    #[test]
    fn only_hidden_clears() {
        assert!(is_hidden_state("hidden"));
        assert!(!is_hidden_state("visible"));
        assert!(!is_hidden_state("prerender"));
        assert!(!is_hidden_state(""));
    }
}
