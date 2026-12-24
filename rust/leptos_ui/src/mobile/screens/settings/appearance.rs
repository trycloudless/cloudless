//! Settings › Appearance (wireframe 34): theme and 12/24-hour time, saved
//! through the same functions as the desktop. Display density is desktop-only
//! (decision 16).

use leptos::prelude::*;
use shared_ui::mobile::SegmentedControl;

use crate::components::main_layout::settings_view::{THEME_OPTIONS, set_24h_clock, uses_24h_clock};
use crate::mobile::copy::{
    APPEARANCE_CLOCK_LABEL, APPEARANCE_CLOCK_OPTIONS, APPEARANCE_THEME_LABEL,
};

/// Position of the saved theme in [`THEME_OPTIONS`]; an unknown value shows
/// as the first choice (Auto), which is also what the theme code applies.
pub(crate) fn theme_index(value: &str) -> usize {
    THEME_OPTIONS
        .iter()
        .position(|(v, _)| *v == value)
        .unwrap_or(0)
}

/// Settings › Appearance screen body.
#[component]
pub(super) fn AppearanceSettings() -> impl IntoView {
    let theme = RwSignal::new(theme_index(&shared_ui::theme::get_theme_preference()));
    let clock = RwSignal::new(usize::from(uses_24h_clock()));

    let on_theme = Callback::new(move |i: usize| {
        if let Some((value, _)) = THEME_OPTIONS.get(i) {
            shared_ui::theme::set_theme(value);
            theme.set(i);
        }
    });
    let on_clock = Callback::new(move |i: usize| {
        set_24h_clock(i == 1);
        clock.set(i);
    });

    view! {
        <div class="mob-card" data-testid="mobile-settings-theme">
            <SegmentedControl
                label=APPEARANCE_THEME_LABEL
                options=THEME_OPTIONS.iter().map(|(_, label)| *label).collect()
                selected=theme
                on_select=on_theme
            />
        </div>
        <div class="mob-card" data-testid="mobile-settings-clock">
            <SegmentedControl
                label=APPEARANCE_CLOCK_LABEL
                options=APPEARANCE_CLOCK_OPTIONS.to_vec()
                selected=clock
                on_select=on_clock
            />
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The saved theme selects its segment; anything unknown selects Auto.
    #[test]
    fn theme_index_maps_saved_values() {
        assert_eq!(theme_index("auto"), 0);
        assert_eq!(theme_index("light"), 1);
        assert_eq!(theme_index("dark"), 2);
        assert_eq!(theme_index("sepia"), 0);
    }
}
