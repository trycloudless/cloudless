//! The note shown above a versions list when the account's `history_days`
//! limit hides older versions.
//!
//! Without it, a user who sees only recent versions would think the older ones
//! are gone. The server only hides versions older than the limit from listings
//! (each file's newest version is always listed) and never deletes them because
//! of it, so the note can say they are kept. The wording is neutral on purpose:
//! no upgrade, purchase or price wording and no link.
//!
//! Pure function plus a presentational component with no desktop-only imports,
//! so the desktop app and the mobile shell can both use it.

use leptos::prelude::*;

/// The note's text for a `history_days` limit, or `None` when history is
/// unlimited (no note at all).
///
/// `Some(0)` means only each file's newest version is listed, so it gets its own
/// sentence instead of "the last 0 days".
pub fn history_limit_note(history_days: Option<u32>) -> Option<String> {
    let shown = match history_days? {
        0 => "Your plan shows only the newest version of each file.".to_string(),
        1 => "Your plan shows the last 1 day of versions.".to_string(),
        n => format!("Your plan shows the last {n} days of versions."),
    };
    Some(format!("{shown} Older versions are kept."))
}

/// Small neutral note above a versions list. Renders nothing while
/// `history_days` is `None` (unlimited, or not known yet / failed to load), so it
/// never makes a claim it can't back. `class` replaces the default spacing.
#[component]
pub fn HistoryLimitNote(
    /// The account's `history_days` limit; `None` hides the note.
    #[prop(into)]
    history_days: Signal<Option<u32>>,
    /// Layout classes (padding/margin); defaults to the list's side padding.
    #[prop(optional, into)]
    class: Option<String>,
) -> impl IntoView {
    let class = format!(
        "{} text-xs text-text-secondary",
        class.unwrap_or_else(|| "px-4 md:px-5 pt-3 pb-2".to_string())
    );
    move || {
        history_limit_note(history_days.get()).map(|text| {
            view! {
                <p class=class.clone() data-testid="history-limit-note">{text}</p>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words that would turn the note into a sales message. Rohit's decision
    /// (22 Dec): the note informs only, with no upgrade or purchase wording.
    const FORBIDDEN_WORDS: &[&str] = &[
        "upgrade",
        "plan page",
        "buy",
        "purchase",
        "price",
        "subscribe",
    ];

    /// Unlimited history (the self-hosted default) shows no note at all.
    #[test]
    fn no_note_when_history_is_unlimited() {
        assert_eq!(history_limit_note(None), None);
    }

    /// A multi-day limit names the number of days and says older versions are
    /// kept (they are only hidden from the list, never deleted for the limit).
    #[test]
    fn note_names_the_days_and_says_older_versions_are_kept() {
        assert_eq!(
            history_limit_note(Some(7)).as_deref(),
            Some("Your plan shows the last 7 days of versions. Older versions are kept.")
        );
    }

    /// One day is singular: "1 day", not "1 days".
    #[test]
    fn one_day_is_singular() {
        let note = history_limit_note(Some(1)).expect("note");
        assert!(note.contains("the last 1 day of versions"), "{note}");
        assert!(!note.contains("1 days"), "{note}");
    }

    /// Zero days means only the newest version of each file is listed (the
    /// server always keeps that one visible), so the note says exactly that.
    #[test]
    fn zero_days_says_only_the_newest_version_is_shown() {
        assert_eq!(
            history_limit_note(Some(0)).as_deref(),
            Some("Your plan shows only the newest version of each file. Older versions are kept.")
        );
    }

    /// Lint: whatever the limit, the note never contains sales wording.
    #[test]
    fn note_has_no_upgrade_or_purchase_wording() {
        for days in [0, 1, 2, 7, 30, 365, u32::MAX] {
            let note = history_limit_note(Some(days))
                .expect("a limit always has a note")
                .to_lowercase();
            for word in FORBIDDEN_WORDS {
                assert!(
                    !note.contains(word),
                    "history note for {days} days contains `{word}`: {note}"
                );
            }
        }
    }
}
