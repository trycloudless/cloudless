//! Small pieces shared by the "Recovery without CloudLess" card, the one-time
//! notice and the setup step: the on/off switch and the in-app guide.

use leptos::prelude::*;
use shared_ui::dialog::Modal;

use crate::components::recovery_export_copy::{
    FEATURE_TITLE, HOW_TO_RESTORE, HOW_TO_TURN_OFF, KEY_LOCATION_ADVICE, LIMITS, WHAT_IS_WRITTEN,
    WHAT_IT_REVEALS, WHY_IT_IS_WRITTEN,
};

/// Classes of the switch track for on/off (same look as the auto-backup switch).
fn track_class(on: bool) -> &'static str {
    if on {
        "relative inline-flex h-6 w-11 shrink-0 items-center rounded-full bg-primary transition-colors disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-primary"
    } else {
        "relative inline-flex h-6 w-11 shrink-0 items-center rounded-full bg-border transition-colors disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-primary"
    }
}

/// Classes of the switch knob for on/off.
fn knob_class(on: bool) -> &'static str {
    if on {
        "inline-block h-4 w-4 rounded-full bg-white transform transition-transform translate-x-6"
    } else {
        "inline-block h-4 w-4 rounded-full bg-white transform transition-transform translate-x-1"
    }
}

/// The "Recovery without CloudLess" on/off switch. It only reports clicks
/// (`on_toggle` gets the wanted value); the caller saves and updates `on`, so
/// the switch never shows a state that was not saved.
#[component]
pub fn RecoveryExportSwitch(
    /// The saved setting.
    #[prop(into)]
    on: Signal<bool>,
    /// A save is running: the switch is disabled.
    #[prop(into)]
    busy: Signal<bool>,
    /// Id of the element that names the switch (aria-labelledby).
    label_id: &'static str,
    /// Called with the new wanted value.
    on_toggle: Callback<bool>,
) -> impl IntoView {
    view! {
        <button
            type="button"
            role="switch"
            aria-labelledby=label_id
            aria-checked=move || if on.get() { "true" } else { "false" }
            data-testid="recovery-export-switch"
            class=move || track_class(on.get())
            disabled=move || busy.get()
            on:click=move |_| on_toggle.run(!on.get_untracked())
        >
            <span class=move || knob_class(on.get()) />
        </button>
    }
}

/// The in-app guide behind "Learn more": what is written, where, why, what it
/// reveals, the limits and how to turn it off or restore. Same text as
/// `docs/recovery-without-cloudless.md`, shortened.
#[component]
pub fn RecoveryGuideModal(on_close: Callback<()>) -> impl IntoView {
    view! {
        <Modal on_close=on_close title=FEATURE_TITLE max_width="max-w-lg">
            <div class="space-y-4 text-sm text-text-secondary" data-testid="recovery-guide">
                <section>
                    <h4 class="font-semibold text-text-primary mb-1">"What is written, and where"</h4>
                    <p>{WHAT_IS_WRITTEN}</p>
                </section>
                <section>
                    <h4 class="font-semibold text-text-primary mb-1">"Why"</h4>
                    <p>{WHY_IT_IS_WRITTEN}</p>
                </section>
                <section>
                    <h4 class="font-semibold text-text-primary mb-1">"What your storage provider can see"</h4>
                    <p>{WHAT_IT_REVEALS}</p>
                </section>
                <section>
                    <h4 class="font-semibold text-text-primary mb-1">"Limits"</h4>
                    <ul class="list-disc pl-5 space-y-1">
                        {LIMITS.iter().map(|l| view! { <li>{*l}</li> }).collect_view()}
                    </ul>
                </section>
                <section>
                    <h4 class="font-semibold text-text-primary mb-1">"Your recovery key"</h4>
                    <p>{KEY_LOCATION_ADVICE}</p>
                </section>
                <section>
                    <h4 class="font-semibold text-text-primary mb-1">"Turning it off"</h4>
                    <p>{HOW_TO_TURN_OFF}</p>
                </section>
                <section>
                    <h4 class="font-semibold text-text-primary mb-1">"Restoring without CloudLess"</h4>
                    <p>{HOW_TO_RESTORE}</p>
                </section>
                <div class="flex justify-end pt-2">
                    <button
                        type="button"
                        class="px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-bg transition-all"
                        on:click=move |_| on_close.run(())
                    >
                        "Close"
                    </button>
                </div>
            </div>
        </Modal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On and off use different track/knob classes, and the track keeps a
    /// visible focus ring either way.
    #[test]
    fn switch_classes_differ_and_keep_focus_ring() {
        assert_ne!(track_class(true), track_class(false));
        assert_ne!(knob_class(true), knob_class(false));
        for on in [true, false] {
            assert!(track_class(on).contains("focus-visible:ring-2 focus-visible:ring-primary"));
        }
    }
}
