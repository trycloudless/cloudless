//! Root component of the phone shell: the active tab's screen above the
//! bottom tab bar, and the back handling.
//!
//! Back handling: [`NavState`] decides what a back press does; the shell keeps
//! one browser-history entry per step back the app can take ([`HistorySync`])
//! and treats every `popstate` as a back press. On Android the system back
//! button steps the WebView history, so it reaches the app the same way as the
//! in-app back buttons, which call `history.back()`. When the app has nothing
//! left to go back to there are no entries, and the OS default applies.

use leptos::prelude::*;
use shared_ui::mobile::{TabBar, TabItem};

use super::biometric_offer::BiometricOffer;
use super::copy::{TAB_GLYPHS, TAB_LABELS, TAB_TEST_IDS};
use super::history;
use super::nav::{BackAction, HistorySync, NavState, Route, SheetId, Tab};
use super::screens::backups::BackupsScreen;
use super::screens::files::FilesScreen;
use super::screens::home::{HomePlaceholderScreen, HomeScreen};
use super::screens::settings::{SettingsPageScreen, SettingsScreen};
use super::viewport;
use crate::state::SessionSignal;

/// Navigation handle the phone screens get from context: push screens, switch
/// tabs and register sheets so the back gesture closes them.
#[derive(Clone, Copy)]
pub struct MobileNav {
    state: RwSignal<NavState>,
    /// Close callbacks of open sheets, by id. Kept outside [`NavState`] so the
    /// state stays plain data.
    closers: StoredValue<Vec<(SheetId, Callback<()>)>, LocalStorage>,
    next_sheet: StoredValue<SheetId>,
}

impl MobileNav {
    /// Create the handle around a fresh navigation state (Home root).
    fn new() -> Self {
        Self {
            state: RwSignal::new(NavState::default()),
            closers: StoredValue::new_local(Vec::new()),
            next_sheet: StoredValue::new(1),
        }
    }

    /// Read-only view of the navigation state.
    pub fn state(&self) -> Signal<NavState> {
        self.state.into()
    }

    /// Open `route` on top of the active tab.
    pub fn push(&self, route: Route) {
        self.state.update(|s| s.push(route));
    }

    /// Handle a tab bar tap (switch, or back to the root on the active tab).
    pub fn select_tab(&self, tab: Tab) {
        self.state.update(|s| s.select_tab(tab));
    }

    /// Register a sheet that has just opened. `close` must unmount it; the
    /// shell calls it when a back press closes the sheet. Returns the id to
    /// pass to [`MobileNav::sheet_closed`] when the sheet closes by itself.
    pub fn sheet_opened(&self, close: Callback<()>) -> SheetId {
        let id = self.next_sheet.get_value();
        self.next_sheet.set_value(id + 1);
        self.closers.update_value(|c| c.push((id, close)));
        self.state.update(|s| s.open_sheet(id));
        id
    }

    /// Record that sheet `id` closed by itself (close button, drag, backdrop).
    pub fn sheet_closed(&self, id: SheetId) {
        self.closers.update_value(|c| c.retain(|(i, _)| *i != id));
        self.state.update(|s| s.close_sheet(id));
    }

    /// Answer one back press. A closed sheet is unmounted through its
    /// registered callback.
    fn back(&self) {
        let Some(action) = self.state.try_update(|s| s.back()) else {
            return;
        };
        if let BackAction::CloseSheet(id) = action {
            let mut close = None;
            self.closers.update_value(|c| {
                if let Some(pos) = c.iter().position(|(i, _)| *i == id) {
                    close = Some(c.remove(pos).1);
                }
            });
            match close {
                Some(close) => close.run(()),
                None => {
                    leptos::logging::warn!("Back closed sheet {id}, which had no close callback.")
                }
            }
        }
    }
}

/// The tab bar entries, from the phone copy tables.
fn tab_items() -> Vec<TabItem> {
    (0..TAB_LABELS.len())
        .map(|i| TabItem {
            label: TAB_LABELS[i],
            glyph: TAB_GLYPHS[i],
            testid: TAB_TEST_IDS[i],
        })
        .collect()
}

/// Value for the `data-platform` attribute on `<html>`, from the platform
/// string the Rust side reports (`get_platform`, i.e. `std::env::consts::OS`).
///
/// Only `"android"` and `"ios"` map to a value; anything else returns `None` and
/// the attribute is left as the page set it. The phone shell sets the attribute
/// from the real platform because the desktop page guesses it from the user
/// agent, which calls every Mac "ios" (decision D7: fix it in the phone shell
/// only, so the desktop stays unchanged).
pub fn platform_attr(platform: &str) -> Option<&'static str> {
    match platform {
        "android" => Some("android"),
        "ios" => Some("ios"),
        _ => None,
    }
}

/// Root of the signed-in phone app. Rendered by `App` in place of `MainLayout`
/// when the `mobile` feature is on.
#[component]
pub fn MobileShell() -> impl IntoView {
    let (session, _) = use_context::<SessionSignal>().unwrap();

    // Publish the real platform for the platform token overrides in tokens.css.
    Effect::new(move |_| {
        let platform = session.with(|s| platform_attr(&s.device_platform));
        let Some(value) = platform else { return };
        if let Some(root) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.document_element())
            && let Err(e) = root.set_attribute("data-platform", value)
        {
            leptos::logging::error!("Couldn't set the platform attribute: {e:?}");
        }
    });

    let nav = MobileNav::new();
    provide_context(nav);

    // Keep the browser history as deep as the navigation, so the next back
    // press always arrives as a popstate while the app can still go back.
    let sync = StoredValue::new(HistorySync::default());
    Effect::new(move |_| {
        let depth = nav.state.with(NavState::depth);
        let mut op = None;
        sync.update_value(|h| op = Some(h.plan(depth)));
        if let Some(op) = op {
            history::apply(op);
        }
    });
    let popstate = window_event_listener(leptos::ev::popstate, move |_| {
        let mut is_back_press = false;
        sync.update_value(|h| is_back_press = h.on_popstate());
        if is_back_press {
            nav.back();
        }
    });
    on_cleanup(move || popstate.remove());

    viewport::install_keyboard_tracking();

    let active = Signal::derive(move || nav.state.with(|s| s.active().index()));
    let on_select = Callback::new(move |i: usize| {
        if let Some(tab) = Tab::from_index(i) {
            nav.select_tab(tab);
        }
    });

    view! {
        <div class="mob-shell" data-testid="mobile-shell">
            <main class="mob-main">
                {move || {
                    let (tab, top) = nav.state.with(|s| (s.active(), s.current()));
                    match (tab, top) {
                        (_, Some(Route::Settings(page))) => {
                            view! { <SettingsPageScreen page=page /> }.into_any()
                        }
                        (_, Some(route)) => {
                            view! { <HomePlaceholderScreen route=route /> }.into_any()
                        }
                        (Tab::Home, None) => view! { <HomeScreen /> }.into_any(),
                        (Tab::Files, None) => view! { <FilesScreen /> }.into_any(),
                        (Tab::Backups, None) => view! { <BackupsScreen /> }.into_any(),
                        (Tab::Settings, None) => view! { <SettingsScreen /> }.into_any(),
                    }
                }}
            </main>
            <TabBar items=tab_items() active=active on_select=on_select />
            <BiometricOffer />
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two phone platforms map to the attribute values tokens.css styles.
    #[test]
    fn phone_platforms_map_to_their_attribute() {
        assert_eq!(platform_attr("android"), Some("android"));
        assert_eq!(platform_attr("ios"), Some("ios"));
    }

    /// The tab bar shows the four tabs in order, each with its glyph and id.
    #[test]
    fn tab_items_follow_the_tab_order() {
        let items = tab_items();
        assert_eq!(items.len(), Tab::ALL.len());
        for tab in Tab::ALL {
            assert_eq!(items[tab.index()].label, TAB_LABELS[tab.index()]);
        }
        assert_eq!(items[1].testid, "tab-files");
    }

    /// Desktop platforms (and an empty string before `get_platform` answers)
    /// leave the attribute alone instead of guessing.
    #[test]
    fn other_platforms_leave_the_attribute_alone() {
        for p in ["macos", "windows", "linux", ""] {
            assert_eq!(platform_attr(p), None, "{p}");
        }
    }
}
