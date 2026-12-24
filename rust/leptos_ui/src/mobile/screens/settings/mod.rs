//! Settings tab root (wireframe 29) and its group screens (30–36).
//!
//! The phone Settings is a grouped list instead of the five desktop tabs.
//! Decision 16: the phone omits the desktop auto-backup section, the updater,
//! cleanup history, display density and the Device ID row; the lint test
//! (rule 14) keeps them out of the phone shell.
//!
//! The list itself needs no network: a row's subtitle is only what is
//! already loaded (the session's email, the saved appearance), else blank.
//! Each group screen loads its own data when it opens, through the same
//! functions as the desktop Settings sections (`settings_view`).

mod about;
mod account;
mod appearance;
mod devices;
mod retention;
mod security;
mod storage;

use leptos::prelude::*;
use shared_ui::mobile::{ListRow, ListRowProps};

use super::ScreenHeader;
use crate::components::main_layout::settings_view::{THEME_OPTIONS, uses_24h_clock};
use crate::mobile::copy::{
    APPEARANCE_CLOCK_OPTIONS, SETTINGS_GROUP_ACCOUNT, SETTINGS_GROUP_APP, SETTINGS_GROUP_BACKUP,
    TAB_LABELS,
};
use crate::mobile::nav::{Route, SettingsPage};
use crate::mobile::shell::MobileNav;
use crate::state::SessionSignal;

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

/// The theme label of a saved theme value ("auto" → "Auto"); `None` for a
/// value the app doesn't know.
pub(crate) fn theme_label(value: &str) -> Option<&'static str> {
    THEME_OPTIONS
        .iter()
        .find(|(v, _)| *v == value)
        .map(|(_, label)| *label)
}

/// Subtitle of a Settings row from data that is already loaded, without any
/// request: the account email and the saved appearance. Other rows have none
/// (their data loads when the screen opens).
pub(crate) fn settings_row_detail(
    page: SettingsPage,
    email: Option<&str>,
    theme: &str,
    clock_24h: bool,
) -> Option<String> {
    match page {
        SettingsPage::Account => email.filter(|e| !e.is_empty()).map(str::to_string),
        SettingsPage::Appearance => theme_label(theme).map(|label| {
            let clock = APPEARANCE_CLOCK_OPTIONS[usize::from(clock_24h)];
            format!("{label} \u{00b7} {clock}")
        }),
        SettingsPage::Storage
        | SettingsPage::Devices
        | SettingsPage::Security
        | SettingsPage::DataRetention
        | SettingsPage::About => None,
    }
}

/// A desktop dialog shown on the phone (change password, recovery key) that
/// the system back gesture closes: it registers with [`MobileNav`] like a
/// sheet while mounted. `on_close` must unmount it.
#[component]
pub(crate) fn BackClosable(on_close: Callback<()>, children: Children) -> impl IntoView {
    if let Some(nav) = use_context::<MobileNav>() {
        let id = nav.sheet_opened(on_close);
        on_cleanup(move || nav.sheet_closed(id));
    } else {
        leptos::logging::error!("BackClosable: MobileNav context missing");
    }
    children()
}

/// Settings tab root: the grouped list. Each row pushes its group screen on
/// the Settings stack.
#[component]
pub fn SettingsScreen() -> impl IntoView {
    let nav = use_context::<MobileNav>().unwrap();
    let email =
        use_context::<SessionSignal>().map(|(s, _)| s.with_untracked(|s| s.user_email.clone()));
    // Read once when the list opens: the Appearance screen writes them, and
    // the list is rebuilt when the user comes back to it.
    let theme = shared_ui::theme::get_theme_preference();
    let clock_24h = uses_24h_clock();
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
                                        let detail = settings_row_detail(
                                            page,
                                            email.as_deref(),
                                            &theme,
                                            clock_24h,
                                        );
                                        ListRow(ListRowProps {
                                            label: settings_page_title(page).to_string(),
                                            detail,
                                            chevron: true,
                                            tall: true,
                                            testid: settings_page_testid(page),
                                            on_select: Some(Callback::new(move |_| {
                                                nav.push(Route::Settings(page))
                                            })),
                                        })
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

/// A Settings group screen: title, back button and the group's content.
#[component]
pub fn SettingsPageScreen(page: SettingsPage) -> impl IntoView {
    let body = match page {
        SettingsPage::Storage => storage::StorageSettings().into_any(),
        SettingsPage::Devices => devices::DevicesSettings().into_any(),
        SettingsPage::Security => security::SecuritySettings().into_any(),
        SettingsPage::Account => account::AccountSettings().into_any(),
        SettingsPage::Appearance => appearance::AppearanceSettings().into_any(),
        SettingsPage::DataRetention => retention::RetentionSettings().into_any(),
        SettingsPage::About => about::AboutSettings().into_any(),
    };
    view! {
        <section class="mob-screen" data-testid=settings_page_testid(page)>
            <ScreenHeader title=settings_page_title(page) can_go_back=true />
            <div class="mob-content">{body}</div>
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

    /// The list's subtitles come only from what is already loaded: the email
    /// on Account and the saved appearance on Appearance. Rows whose data
    /// loads on open stay blank, so the list never waits for the network.
    #[test]
    fn row_details_use_loaded_data_only() {
        assert_eq!(
            settings_row_detail(SettingsPage::Account, Some("a@example.com"), "auto", false),
            Some("a@example.com".to_string())
        );
        // No email yet (or an empty one): blank, not a placeholder.
        assert_eq!(
            settings_row_detail(SettingsPage::Account, None, "auto", false),
            None
        );
        assert_eq!(
            settings_row_detail(SettingsPage::Account, Some(""), "auto", false),
            None
        );
        assert_eq!(
            settings_row_detail(SettingsPage::Appearance, None, "dark", true),
            Some("Dark \u{00b7} 24-hour".to_string())
        );
        assert_eq!(
            settings_row_detail(SettingsPage::Appearance, None, "light", false),
            Some("Light \u{00b7} 12-hour".to_string())
        );
        // An unknown stored theme shows nothing rather than a wrong label.
        assert_eq!(
            settings_row_detail(SettingsPage::Appearance, None, "sepia", false),
            None
        );
        for page in [
            SettingsPage::Storage,
            SettingsPage::Devices,
            SettingsPage::Security,
            SettingsPage::DataRetention,
            SettingsPage::About,
        ] {
            assert_eq!(
                settings_row_detail(page, Some("a@example.com"), "auto", true),
                None
            );
        }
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
