//! Settings → Appearance and Date & Time: the theme choice and the 12/24-hour
//! clock. Moved out of `settings_view.rs` unchanged so the phone Appearance
//! screen can share its logic.

use super::*;

// ── Appearance Section ─────────────────────────────────────────────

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
                    <button
                        class=move || btn_class("auto")
                        on:click=move |_| on_select("auto")
                    >
                        "Auto"
                    </button>
                    <button
                        class=move || btn_class("light")
                        on:click=move |_| on_select("light")
                    >
                        "Light"
                    </button>
                    <button
                        class=move || btn_class("dark")
                        on:click=move |_| on_select("dark")
                    >
                        "Dark"
                    </button>
                </div>
            </div>
        </div>
    }
}

// ── Date Format Section ────────────────────────────────────────────

#[component]
pub(super) fn DateFormatSection() -> impl IntoView {
    let stored = get_pref("date_format_24h", "false");
    let (is_24h, set_is_24h) = signal(stored == "true");

    let toggle = move |_| {
        let new_val = !is_24h.get_untracked();
        set_is_24h.set(new_val);
        set_pref("date_format_24h", if new_val { "true" } else { "false" });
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
