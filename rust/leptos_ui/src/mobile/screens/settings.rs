//! Settings tab root (wireframe 29) and its group screens, placeholders.
//!
//! The phone Settings is a grouped list instead of the five desktop tabs.
//! Decision 16: the phone omits the desktop auto-backup section, the updater,
//! cleanup history, display density and the Device ID row; the lint test
//! (rule 14) keeps them out of the phone shell.

use leptos::prelude::*;
use shared_ui::mobile::ListRow;

use super::{PreviewNotice, ScreenHeader};
use crate::mobile::copy::{
    SETTINGS_GROUP_ACCOUNT, SETTINGS_GROUP_APP, SETTINGS_GROUP_BACKUP, TAB_LABELS,
};
use crate::mobile::nav::{Route, SettingsPage};
use crate::mobile::shell::MobileNav;

/// Row label (and screen title) of a Settings group (wireframe 29).
pub fn settings_page_title(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::Storage => "Storage",
        SettingsPage::Devices => "Devices",
        SettingsPage::Security => "Security",
        SettingsPage::Account => "Account",
        SettingsPage::Appearance => "Appearance",
        SettingsPage::DataRetention => "Data retention",
        SettingsPage::About => "About",
    }
}

/// `data-testid` of a Settings row.
pub fn settings_page_testid(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::Storage => "settings-storage",
        SettingsPage::Devices => "settings-devices",
        SettingsPage::Security => "settings-security",
        SettingsPage::Account => "settings-account",
        SettingsPage::Appearance => "settings-appearance",
        SettingsPage::DataRetention => "settings-data-retention",
        SettingsPage::About => "settings-about",
    }
}

/// The Settings groups and their rows, in wireframe order.
pub const SETTINGS_GROUPS: [(&str, &[SettingsPage]); 3] = [
    (
        SETTINGS_GROUP_BACKUP,
        &[SettingsPage::Storage, SettingsPage::Devices],
    ),
    (
        SETTINGS_GROUP_ACCOUNT,
        &[SettingsPage::Security, SettingsPage::Account],
    ),
    (
        SETTINGS_GROUP_APP,
        &[
            SettingsPage::Appearance,
            SettingsPage::DataRetention,
            SettingsPage::About,
        ],
    ),
];

/// Settings tab root: the grouped list. Each row pushes its group screen on
/// the Settings stack.
#[component]
pub fn SettingsScreen() -> impl IntoView {
    let nav = use_context::<MobileNav>().unwrap();
    view! {
        <section class="mob-screen" data-testid="mobile-settings">
            <ScreenHeader title=TAB_LABELS[3] />
            <div class="mob-content mob-content-flush">
                {SETTINGS_GROUPS
                    .iter()
                    .map(|(heading, pages)| {
                        view! {
                            <h2 class="mob-list-head">{*heading}</h2>
                            <div class="mob-list">
                                {pages
                                    .iter()
                                    .map(|page| {
                                        let page = *page;
                                        view! {
                                            <ListRow
                                                label=settings_page_title(page)
                                                chevron=true
                                                tall=true
                                                testid=settings_page_testid(page)
                                                on_select=Callback::new(move |_| {
                                                    nav.push(Route::Settings(page))
                                                })
                                            />
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                    })
                    .collect_view()}
            </div>
        </section>
    }
}

/// A Settings group screen. Placeholder: title, back button and the preview
/// notice; the content comes in S5.
#[component]
pub fn SettingsPageScreen(page: SettingsPage) -> impl IntoView {
    view! {
        <section class="mob-screen" data-testid=settings_page_testid(page)>
            <ScreenHeader title=settings_page_title(page) can_go_back=true />
            <div class="mob-content">
                <PreviewNotice />
            </div>
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The groups hold every Settings page exactly once, in the order of
    /// wireframe 29: Backup (Storage, Devices), Account (Security, Account),
    /// App (Appearance, Data retention, About).
    #[test]
    fn groups_match_the_wireframe() {
        let titles: Vec<(&str, Vec<&str>)> = SETTINGS_GROUPS
            .iter()
            .map(|(h, pages)| (*h, pages.iter().map(|p| settings_page_title(*p)).collect()))
            .collect();
        assert_eq!(
            titles,
            vec![
                ("Backup", vec!["Storage", "Devices"]),
                ("Account", vec!["Security", "Account"]),
                ("App", vec!["Appearance", "Data retention", "About"]),
            ]
        );
    }

    /// Every row has its own test id.
    #[test]
    fn row_test_ids_are_unique() {
        let mut ids: Vec<&str> = SETTINGS_GROUPS
            .iter()
            .flat_map(|(_, pages)| pages.iter().map(|p| settings_page_testid(*p)))
            .collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }
}
