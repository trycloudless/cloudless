//! Settings → Bin Retention: how long Bin items are kept before cleanup
//! deletes them. Moved out of `settings_view.rs` unchanged so the phone Data
//! retention screen can share its logic.

use super::*;

// ── Retention Settings Section ─────────────────────────────────────

/// Bin retention choices. The server accepts 7 to 30 days only
/// (`api_server` `gc::application::update_retention_settings`); longer options
/// used to be offered and were always rejected.
const RETENTION_OPTIONS: &[(i32, &str)] = &[
    (7, "7 days"),
    (14, "14 days"),
    (21, "21 days"),
    (30, "30 days"),
];

/// Warning shown while the chosen retention is shorter than the saved one
/// (UX-SAFE-12): the next cleanup deletes items the old setting still kept.
/// `None` when the setting isn't lowered or the saved value is unknown.
pub(crate) fn retention_lowering_warning(saved: Option<i32>, chosen: i32) -> Option<String> {
    match saved {
        Some(saved) if chosen < saved => Some(format!(
            "Lowering the retention to {chosen} days means the next cleanup permanently \
             deletes Bin items older than {chosen} days, including items the current \
             {saved}-day setting would keep."
        )),
        _ => None,
    }
}

/// Loads the Bin retention in days (`get_retention_settings`). `Err` is the
/// message to show ("Couldn't load the Bin settings ..."). Shared by the
/// desktop Bin Retention card and the phone Data retention screen.
pub(crate) async fn load_bin_retention_days() -> Result<i32, String> {
    tauri_invoke_no_args::<GetRetentionSettingsResponse>("get_retention_settings")
        .await
        .map(|resp| resp.bin_retention_days)
        .map_err(|e| e.ui_message("Couldn't load the Bin settings"))
}

#[component]
pub(super) fn RetentionSettingsSection(saved_days: RwSignal<Option<i32>>) -> impl IntoView {
    let loading = RwSignal::new(true);
    let saving = RwSignal::new(false);
    let error = RwSignal::new(Option::<String>::None);
    let retention_days = RwSignal::new(30i32);
    // "Saved" confirmation after a successful save; cleared on the next change.
    let saved_notice = RwSignal::new(false);

    spawn_local(async move {
        match load_bin_retention_days().await {
            Ok(days) => {
                let _ = retention_days.try_set(days);
                let _ = saved_days.try_set(Some(days));
            }
            Err(message) => {
                let _ = error.try_set(Some(message));
            }
        }
        let _ = loading.try_set(false);
    });

    let on_save = move |_| {
        saving.set(true);
        error.set(None);
        saved_notice.set(false);
        let days = retention_days.get_untracked();

        spawn_local(async move {
            match tauri_invoke::<_, ()>("update_retention_settings", "bin_retention_days", days)
                .await
            {
                Ok(()) => {
                    let _ = saved_days.try_set(Some(days));
                    let _ = saved_notice.try_set(true);
                }
                Err(e) => {
                    let _ = error.try_set(Some(e.ui_message("Couldn't save the Bin settings")));
                }
            }
            let _ = saving.try_set(false);
        });
    };

    view! {
        <div class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <circle cx="12" cy="12" r="10" />
                        <polyline points="12 6 12 12 16 14" />
                    </svg>
                </div>
                <div>
                    <h3 class="text-lg font-semibold">"Bin Retention"</h3>
                    <p class="text-xs text-text-secondary">"How long deleted versions stay in the bin before permanent removal"</p>
                </div>
            </div>

            {move || loading.get().then(|| view! {
                <p class="text-text-secondary text-sm">"Loading..."</p>
            })}

            {move || (!loading.get()).then(|| {
                let current_days = retention_days.get();
                let options = RETENTION_OPTIONS.iter().copied();
                view! {
                    <div class="space-y-4">
                        <div>
                            <label for="bin-retention-select" class="block text-sm font-medium text-text-secondary mb-1.5">"Retention period"</label>
                            <div class="flex items-center gap-3">
                                <select
                                    id="bin-retention-select"
                                    class="flex-1 bg-input border border-border rounded-xl px-4 py-2.5 text-text-primary text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                                    on:change=move |ev| {
                                        let val: i32 = event_target_value(&ev).parse().unwrap_or(30);
                                        retention_days.set(val);
                                        saved_notice.set(false);
                                    }
                                >
                                    {options.into_iter().map(|(days, label)| {
                                        let selected = days == current_days;
                                        view! { <option value={days.to_string()} selected=selected>{label}</option> }
                                    }).collect_view()}
                                </select>
                                <button
                                    class="px-4 py-2.5 rounded-xl text-sm font-medium bg-primary-tint text-primary border border-primary-glow hover:bg-primary hover:text-white transition-all disabled:opacity-50"
                                    on:click=on_save
                                    disabled=move || saving.get()
                                >
                                    {move || if saving.get() { "Saving..." } else { "Save" }}
                                </button>
                            </div>
                        </div>

                        <p class="text-xs text-text-secondary">
                            "Versions moved to the Bin are permanently deleted after this period, the next time cleanup runs."
                        </p>

                        {move || retention_lowering_warning(saved_days.get(), retention_days.get()).map(|w| view! {
                            <p role="status" data-testid="retention-lowering-warning" class="text-xs text-warning">{w}</p>
                        })}

                        {move || saved_notice.get().then(|| view! {
                            <SuccessAlert message="Saved" class="" />
                        })}

                        {move || error.get().map(|e| view! {
                            <ErrorAlert message=e class="" />
                        })}
                    </div>
                }
            })}
        </div>
    }
}

#[cfg(test)]
mod retention_tests {
    use super::*;

    /// UX-SAFE-12: lowering the retention warns before saving; keeping or raising
    /// it, or not knowing the saved value yet, shows nothing.
    #[test]
    fn lowering_retention_warns() {
        let warning = retention_lowering_warning(Some(30), 7).expect("lowered");
        assert!(warning.contains("7 days"), "{warning}");
        assert!(warning.contains("30-day"), "{warning}");
        assert_eq!(retention_lowering_warning(Some(14), 14), None);
        assert_eq!(retention_lowering_warning(Some(14), 30), None);
        assert_eq!(retention_lowering_warning(None, 7), None);
    }

    /// The offered retention choices stay inside the 7–30 days the server accepts.
    #[test]
    fn retention_options_match_server_bounds() {
        assert!(RETENTION_OPTIONS.iter().all(|(d, _)| (7..=30).contains(d)));
    }
}
