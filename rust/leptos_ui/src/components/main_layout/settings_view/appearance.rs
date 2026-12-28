//! Settings → Appearance and Date & Time: the theme choice and the 12/24-hour
//! clock. Moved out of `settings_view.rs` unchanged so the phone Appearance
//! screen can share its logic.

use super::*;

// ── Appearance Section ─────────────────────────────────────────────

/// The theme choices, in the order shown: the `shared_ui::theme` value and
/// its label. Shared by the desktop Appearance card and the phone screen.
pub(crate) const THEME_OPTIONS: &[(&str, &str)] =
    &[("auto", "Auto"), ("light", "Light"), ("dark", "Dark")];

/// localStorage key of the 12/24-hour preference; `components::common`
/// reads the same key when it formats times.
const DATE_FORMAT_24H_KEY: &str = "date_format_24h";

/// Whether times are shown with the 24-hour clock (default: 12-hour).
pub(crate) fn uses_24h_clock() -> bool {
    get_pref(DATE_FORMAT_24H_KEY, "false") == "true"
}

/// Saves the 12/24-hour preference (`true` = 24-hour).
pub(crate) fn set_24h_clock(on: bool) {
    set_pref(DATE_FORMAT_24H_KEY, clock_pref_value(on));
}

/// The stored value of the 12/24-hour preference.
fn clock_pref_value(on: bool) -> &'static str {
    if on { "true" } else { "false" }
}

#[component]
pub(super) fn AppearanceSection() -> impl IntoView {
    let (preference, set_preference) = signal(theme::get_theme_preference());

    let on_select = move |value: &'static str| {
        theme::set_theme(value);
        set_preference.set(value.to_string());
    };

    let btn_class = move |value: &str| {
        if preference.get() == value {
            "px-4 py-2 text-sm font-medium rounded-full bg-primary text-white transition-colors"
        } else {
            "px-4 py-2 text-sm font-medium rounded-full bg-surface-elevated text-text-secondary hover:text-text-primary transition-colors"
        }
    };

    view! {
        <div class="glass bg-elevation-3 border border-elevation-3-border shadow-elevation-3 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <circle cx="12" cy="12" r="5"/>
                        <path d="M12 1v2M12 21v2M4.22 4.22l1.42 1.42M18.36 18.36l1.42 1.42M1 12h2M21 12h2M4.22 19.78l1.42-1.42M18.36 5.64l1.42-1.42"/>
                    </svg>
                </div>
                <h3 class="text-lg font-semibold">"Appearance"</h3>
            </div>

            <div class="flex items-center justify-between">
                <div>
                    <p class="text-sm font-medium">"Theme"</p>
                    <p class="text-xs text-text-secondary">"Choose your preferred color scheme"</p>
                </div>
                <div class="flex gap-1 bg-bg rounded-full p-1">
                    {THEME_OPTIONS.iter().map(|&(value, label)| view! {
                        <button
                            class=move || btn_class(value)
                            on:click=move |_| on_select(value)
                        >
                            {label}
                        </button>
                    }).collect_view()}
                </div>
            </div>
        </div>
    }
}

// ── Date Format Section ────────────────────────────────────────────

#[component]
pub(super) fn DateFormatSection() -> impl IntoView {
    let (is_24h, set_is_24h) = signal(uses_24h_clock());

    let toggle = move |_| {
        let new_val = !is_24h.get_untracked();
        set_is_24h.set(new_val);
        set_24h_clock(new_val);
    };

    view! {
        <div class="glass bg-elevation-3 border border-elevation-3-border shadow-elevation-3 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <circle cx="12" cy="12" r="10"/>
                        <polyline points="12 6 12 12 16 14"/>
                    </svg>
                </div>
                <h3 class="text-lg font-semibold">"Date & Time"</h3>
            </div>

            <div class="flex items-center justify-between">
                <div>
                    <p class="text-sm font-medium">"Time format"</p>
                    <p class="text-xs text-text-secondary">"Choose 12-hour or 24-hour clock"</p>
                </div>
                <div class="flex gap-1 bg-bg rounded-full p-1">
                    <button
                        class=move || if !is_24h.get() {
                            "px-4 py-2 text-sm font-medium rounded-full bg-primary text-white transition-colors"
                        } else {
                            "px-4 py-2 text-sm font-medium rounded-full bg-surface-elevated text-text-secondary hover:text-text-primary transition-colors"
                        }
                        on:click=move |_| if is_24h.get_untracked() { toggle(()) }
                    >
                        "12h"
                    </button>
                    <button
                        class=move || if is_24h.get() {
                            "px-4 py-2 text-sm font-medium rounded-full bg-primary text-white transition-colors"
                        } else {
                            "px-4 py-2 text-sm font-medium rounded-full bg-surface-elevated text-text-secondary hover:text-text-primary transition-colors"
                        }
                        on:click=move |_| if !is_24h.get_untracked() { toggle(()) }
                    >
                        "24h"
                    </button>
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The theme choices are the three `shared_ui::theme` values, Auto first,
    /// with the labels the desktop card always showed.
    #[test]
    fn theme_options_are_auto_light_dark() {
        let values: Vec<&str> = THEME_OPTIONS.iter().map(|(v, _)| *v).collect();
        assert_eq!(values, ["auto", "light", "dark"]);
        let labels: Vec<&str> = THEME_OPTIONS.iter().map(|(_, l)| *l).collect();
        assert_eq!(labels, ["Auto", "Light", "Dark"]);
    }

    /// The 24-hour preference is stored as the strings `components::common`
    /// compares against ("true" means 24-hour).
    #[test]
    fn clock_preference_values_match_the_reader() {
        assert_eq!(clock_pref_value(true), "true");
        assert_eq!(clock_pref_value(false), "false");
        assert_eq!(DATE_FORMAT_24H_KEY, "date_format_24h");
    }
}
