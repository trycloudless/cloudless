use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::tauri_invoke_no_args;
use crate::state::*;

// ── SVG Icons ──────────────────────────────────────────────────────

const ICON_LOCK: &str = r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="11" width="18" height="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0110 0v4"/></svg>"#;

const ICON_INFO: &str = r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><line x1="12" y1="16" x2="12" y2="12"/><line x1="12" y1="8" x2="12.01" y2="8"/></svg>"#;

const ICON_ALERT_TRIANGLE: &str = r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.29 3.86L1.82 18a2 2 0 001.71 3h16.94a2 2 0 001.71-3L13.71 3.86a2 2 0 00-3.42 0z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/></svg>"#;

// ── Facts ──────────────────────────────────────────────────────────

/// Title of the summary (UX-SEC-01). Describes, rather than scores, the protection.
pub(crate) const SECURITY_SUMMARY_TITLE: &str = "How your data is protected";

/// Where the encryption key lives. The password-protected copy of the key is kept
/// on the server (it is what lets you unlock on a new device), so "local device
/// only" was wrong. Shared with the Settings Security tab.
pub(crate) const KEY_STORAGE_FACT: &str =
    "Stored on our servers only in encrypted form; unlocked on this device";

/// What the dashboard knows about the account's recovery key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecoveryKeyKnown {
    /// `has_recovery_key` has not answered yet.
    Checking,
    /// The account has a recovery key.
    Saved,
    /// The account has no recovery key.
    NotCreated,
    /// The check failed; never shown as "Not created" or "Saved".
    Unknown,
}

/// One row of the summary. `needs_attention` rows get a warning icon; the rest a
/// neutral info icon, so nothing is shown as "verified" that the app didn't check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SecurityRow {
    pub label: &'static str,
    pub detail: &'static str,
    pub needs_attention: bool,
}

/// The rows of the summary for the current state. Two rows reflect real state (the
/// recovery key and whether this device is unlocked); the rest are fixed facts
/// about how CloudLess encrypts.
pub(crate) fn security_rows(recovery: RecoveryKeyKnown, unlocked: bool) -> Vec<SecurityRow> {
    let fact = |label, detail| SecurityRow {
        label,
        detail,
        needs_attention: false,
    };
    let recovery_row = match recovery {
        RecoveryKeyKnown::Checking => fact("Recovery key", "Checking..."),
        RecoveryKeyKnown::Saved => fact("Recovery key", "Saved"),
        RecoveryKeyKnown::NotCreated => SecurityRow {
            label: "Recovery key",
            detail: "Not created",
            needs_attention: true,
        },
        RecoveryKeyKnown::Unknown => SecurityRow {
            label: "Recovery key",
            detail: "Couldn't check",
            needs_attention: true,
        },
    };
    vec![
        fact("Encryption", "AES-256-GCM, on this device before upload"),
        fact("Encryption key", KEY_STORAGE_FACT),
        recovery_row,
        SecurityRow {
            label: "This device",
            detail: if unlocked { "Unlocked" } else { "Locked" },
            needs_attention: !unlocked,
        },
    ]
}

// ── Security Summary ───────────────────────────────────────────────

/// Dashboard card that states how the user's data is protected: fixed facts about
/// the encryption, plus the account's recovery key and this device's lock state.
/// It deliberately shows no score or always-green shield (UX-SEC-01).
#[component]
pub fn SecurityStatusSummary() -> impl IntoView {
    let Some(is_unlocked) = use_context::<IsUnlockedSignal>() else {
        leptos::logging::error!("SecurityStatusSummary rendered without IsUnlockedSignal context");
        return ().into_any();
    };
    let (expanded, set_expanded) = signal(false);
    let (recovery, set_recovery) = signal(RecoveryKeyKnown::Checking);

    // Ask once whether the account has a recovery key. An error shows
    // "Couldn't check", never "Not created".
    spawn_local(async move {
        let known = match tauri_invoke_no_args::<bool>("has_recovery_key").await {
            Ok(true) => RecoveryKeyKnown::Saved,
            Ok(false) => RecoveryKeyKnown::NotCreated,
            Err(e) => {
                leptos::logging::warn!("SecurityStatusSummary: has_recovery_key failed: {}", e);
                RecoveryKeyKnown::Unknown
            }
        };
        let _ = set_recovery.try_set(known);
    });

    view! {
        <div
            class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-4 md:p-5 mb-6"
            data-testid="security-summary"
        >
            // Header — always visible
            <button
                type="button"
                class="w-full flex items-center justify-between md:cursor-default"
                on:click=move |_| set_expanded.update(|v| *v = !*v)
                aria-expanded=move || expanded.get().to_string()
            >
                <div class="flex items-center gap-3">
                    <div class="w-9 h-9 rounded-lg bg-primary-tint flex items-center justify-center text-primary"
                        inner_html=ICON_LOCK
                    ></div>
                    <div class="text-sm font-semibold text-left">{SECURITY_SUMMARY_TITLE}</div>
                </div>
                // Chevron — visible on mobile only
                <svg
                    class=move || format!(
                        "w-4 h-4 text-text-secondary md:hidden transition-transform {}",
                        if expanded.get() { "rotate-180" } else { "" }
                    )
                    fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2"
                >
                    <polyline points="6 9 12 15 18 9" />
                </svg>
            </button>

            // Detail rows — always visible on desktop, toggle on mobile
            <div class=move || format!(
                "mt-3 pt-3 border-t border-elevation-1-border space-y-2 {} md:block",
                if expanded.get() { "block" } else { "hidden" }
            )>
                {move || {
                    security_rows(recovery.get(), is_unlocked.get())
                        .into_iter()
                        .map(|row| view! { <SecurityRowView row=row /> })
                        .collect_view()
                }}
            </div>
        </div>
    }
    .into_any()
}

/// One labelled row; rows needing attention get a warning icon.
#[component]
fn SecurityRowView(row: SecurityRow) -> impl IntoView {
    let (icon, color) = if row.needs_attention {
        (ICON_ALERT_TRIANGLE, "text-warning")
    } else {
        (ICON_INFO, "text-text-secondary")
    };
    view! {
        <div class="flex items-start justify-between gap-4 py-1">
            <div class="flex items-center gap-2 flex-shrink-0">
                <span class=color inner_html=icon aria-hidden="true"></span>
                <span class="text-sm text-text-secondary">{row.label}</span>
            </div>
            <span class="text-sm font-medium text-right">{row.detail}</span>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finds the detail text of the row called `label`.
    fn detail(rows: &[SecurityRow], label: &str) -> &'static str {
        rows.iter()
            .find(|r| r.label == label)
            .map(|r| r.detail)
            .unwrap_or_else(|| panic!("no row {label}"))
    }

    /// UX-SEC-01: an account without a recovery key is told so, with a warning,
    /// instead of a green "verified" row.
    #[test]
    fn missing_recovery_key_says_not_created() {
        let rows = security_rows(RecoveryKeyKnown::NotCreated, true);
        assert_eq!(detail(&rows, "Recovery key"), "Not created");
        assert!(
            rows.iter()
                .any(|r| r.label == "Recovery key" && r.needs_attention)
        );
    }

    /// A saved key says "Saved"; a failed check never claims either way.
    #[test]
    fn recovery_row_reflects_the_check() {
        assert_eq!(
            detail(
                &security_rows(RecoveryKeyKnown::Saved, true),
                "Recovery key"
            ),
            "Saved"
        );
        assert_eq!(
            detail(
                &security_rows(RecoveryKeyKnown::Unknown, true),
                "Recovery key"
            ),
            "Couldn't check"
        );
    }

    /// The lock row follows the real unlock state.
    #[test]
    fn device_row_shows_locked_or_unlocked() {
        assert_eq!(
            detail(&security_rows(RecoveryKeyKnown::Saved, true), "This device"),
            "Unlocked"
        );
        assert_eq!(
            detail(
                &security_rows(RecoveryKeyKnown::Saved, false),
                "This device"
            ),
            "Locked"
        );
    }

    /// The key-storage row states the server keeps an encrypted copy; the old
    /// "Local Device Only" claim was false.
    #[test]
    fn key_storage_row_is_accurate() {
        let rows = security_rows(RecoveryKeyKnown::Saved, true);
        assert_eq!(detail(&rows, "Encryption key"), KEY_STORAGE_FACT);
        assert!(!KEY_STORAGE_FACT.contains("Local Device Only"));
        assert!(KEY_STORAGE_FACT.contains("encrypted form"));
    }
}
