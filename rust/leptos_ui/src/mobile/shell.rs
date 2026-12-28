//! Root component of the phone shell: the active tab's screen above the
//! bottom tab bar, and the back handling.
//!
//! Back handling: [`NavState`] decides what a back press does; the shell keeps
//! one browser-history entry per step back the app can take ([`HistorySync`])
//! and treats every `popstate` as a back press. On Android the system back
//! button steps the WebView history, so it reaches the app the same way as the
//! in-app back buttons, which call `history.back()`. When the app has nothing
//! left to go back to there are no entries, and the OS default applies.

use std::rc::Rc;

use leptos::prelude::*;
use shared_ui::dialog::{Sheet, SheetSnap};
use shared_ui::mobile::{TabBar, TabItem};

use super::backups_store::BackupsStore;
use super::biometric_offer::BiometricOffer;
use super::copy::{TAB_GLYPHS, TAB_LABELS, TAB_TEST_IDS};
use super::diagnostics::{DiagnosticsConsent, DiagnosticsOffer};
use super::edge_swipe;
use super::files_store::FilesStore;
use super::flow_back;
use super::history;
use super::keep_awake::KeepAwake;
use super::nav::{BackAction, HistorySync, NavState, Route, SheetId, Tab};
use super::screens::add_folder::AddFolderScreen;
use super::screens::backups::BackupsScreen;
use super::screens::bin::BinScreen;
use super::screens::files::FilesScreen;
use super::screens::folder::FolderScreen;
use super::screens::folder_settings::{
    FolderCleanupScreen, FolderExclusionsScreen, FolderRenameScreen, FolderSettingsScreen,
};
use super::screens::home::HomeScreen;
use super::screens::interrupted_restore::InterruptedRestoreScreen;
use super::screens::reports::{BackupReportScreen, RestoreReportScreen};
use super::screens::restore_progress::RestoreProgressScreen;
use super::screens::run::{ActiveJobScreen, BackUpNowScreen, CancelControl, PhoneCancelSheetHost};
use super::screens::settings::{SettingsPageScreen, SettingsScreen};
use super::screens::unreadable::UnreadableScreen;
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

/// A [`Sheet`] that the system back gesture closes: it registers with
/// [`MobileNav`] while mounted. `on_close` must unmount it (the caller's
/// "is open" signal); it runs for the close button, a drag, the backdrop and
/// a back press alike.
#[component]
pub fn PhoneSheet(
    /// Sheet title (every sheet has one, lint rule 15).
    #[prop(into)]
    title: String,
    /// Unmounts the sheet.
    on_close: Callback<()>,
    /// Where the sheet opens (half height unless set).
    #[prop(default = SheetSnap::Half)]
    initial_snap: SheetSnap,
    /// Actions pinned under the scrolling body (see [`Sheet`]).
    #[prop(optional, into)]
    footer: Option<ViewFn>,
    /// Sheet body.
    children: Children,
) -> impl IntoView {
    if let Some(nav) = use_context::<MobileNav>() {
        let id = nav.sheet_opened(on_close);
        // Closed by itself (or already by back): drop the registration.
        on_cleanup(move || nav.sheet_closed(id));
    } else {
        leptos::logging::error!("PhoneSheet: MobileNav context missing");
    }
    view! {
        <Sheet title=title on_close=on_close initial_snap=initial_snap footer=footer>
            {children()}
        </Sheet>
    }
}

/// A confirmation in a [`PhoneSheet`]: the question, then the confirm and
/// Cancel buttons stacked full width, as the phone wireframes show them.
#[component]
pub fn PhoneConfirmSheet(
    /// The question ("Move to Bin?").
    #[prop(into)]
    title: String,
    /// What will happen.
    #[prop(into)]
    body: String,
    /// The confirm button's text.
    confirm_label: &'static str,
    /// Style the confirm button as dangerous.
    #[prop(optional)]
    destructive: bool,
    /// Disables both buttons while the confirmed action runs.
    #[prop(optional, into)]
    busy: Signal<bool>,
    /// The dismiss button's text; "Cancel" when not given.
    #[prop(optional)]
    cancel_label: Option<&'static str>,
    on_confirm: Callback<()>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let confirm_class = if destructive {
        "mob-btn mob-btn-danger"
    } else {
        "mob-btn mob-btn-primary"
    };
    view! {
        <PhoneSheet title=title on_close=on_cancel>
            <div class="mob-sheet-stack">
                <p class="mob-flow-lead">{body}</p>
                <button
                    type="button"
                    class=confirm_class
                    data-testid="mobile-confirm"
                    disabled=move || busy.get()
                    on:click=move |_| on_confirm.run(())
                >
                    {confirm_label}
                </button>
                <button
                    type="button"
                    class="mob-btn mob-btn-secondary"
                    disabled=move || busy.get()
                    on:click=move |_| on_cancel.run(())
                >
                    {cancel_label.unwrap_or(super::copy::CANCEL_LABEL)}
                </button>
            </div>
        </PhoneSheet>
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
    // One Files store for the session, so drilling into sub-folders and
    // coming back does not reload the folder.
    FilesStore::new().provide();
    // The Backups tab's own data (unreadable folders, protected counts).
    provide_context(BackupsStore::new());
    // The diagnostics consent sheet: a failed run's outcome card or report
    // offers that failure; the sheet itself offers a crash of the previous run.
    DiagnosticsOffer::provide();
    // Keep-awake for a whole backup run: held here, not by Back up now, so
    // leaving that screen doesn't turn the screen off mid-run; released when
    // the run stops or this shell unmounts (Lock, Sign out).
    KeepAwake::provide();
    // "Cancel backup" state and its "Stop this backup?" sheet: held here, as
    // the screens rebuild their Cancel buttons on every progress event.
    CancelControl::provide();

    // Keep the browser history as deep as the navigation, so the next back
    // press always arrives as a popstate while the app can still go back.
    // The counter is shared with the sign-in and setup screens: the entry the
    // last of them pushed may still be on its way out, and its popstate must
    // not be taken for a back press here.
    flow_back::set_shell_active(true);
    Effect::new(move |_| {
        let depth = nav.state.with(NavState::depth);
        history::apply(flow_back::with_history_sync(|h| h.plan(depth)));
    });
    let popstate = window_event_listener(leptos::ev::popstate, move |_| {
        if flow_back::with_history_sync(HistorySync::on_popstate) {
            nav.back();
        }
    });
    // iOS left-edge swipe: the same as the screen's Back button, which
    // goes through the history (`history::back`, then `nav.back` above), so
    // the top sheet closes first; nothing on a tab root.
    edge_swipe::install();
    edge_swipe::set_shell_handler(Some(Rc::new(move || {
        let ctx = nav
            .state
            .with_untracked(|s| edge_swipe::BackContext::Shell {
                sheets: s.sheets().len(),
                pushed: s.current().is_some(),
            });
        if edge_swipe::swipe_back_action(ctx) == edge_swipe::SwipeBackAction::ShellBack {
            history::back();
        }
    })));
    on_cleanup(move || {
        popstate.remove();
        flow_back::set_shell_active(false);
        edge_swipe::set_shell_handler(None);
    });

    viewport::install_keyboard_tracking();

    let active = Signal::derive(move || nav.state.with(|s| s.active().index()));
    let on_select = Callback::new(move |i: usize| {
        if let Some(tab) = Tab::from_index(i) {
            nav.select_tab(tab);
        }
    });

    let screen = Memo::new(move |_| nav.state.with(|s| (s.active(), s.current())));

    view! {
        <div class="mob-shell" data-testid="mobile-shell">
            <main class="mob-main">
                {move || {
                    // Only a change of screen re-renders; opening or closing a
                    // sheet changes the state too and must not remount it.
                    let (tab, top) = screen.get();
                    match (tab, top) {
                        (_, Some(Route::Settings(page))) => {
                            view! { <SettingsPageScreen page=page /> }.into_any()
                        }
                        (_, Some(Route::Folder { config_id, path })) => {
                            view! { <FolderScreen config_id=config_id path=path /> }.into_any()
                        }
                        (_, Some(Route::Bin(config_id))) => {
                            view! { <BinScreen config_id=config_id /> }.into_any()
                        }
                        (_, Some(Route::RestoreProgress)) => {
                            view! { <RestoreProgressScreen /> }.into_any()
                        }
                        (_, Some(Route::InterruptedRestore)) => {
                            view! { <InterruptedRestoreScreen /> }.into_any()
                        }
                        (_, Some(Route::AddFolder)) => view! { <AddFolderScreen /> }.into_any(),
                        (_, Some(Route::FolderSettings(id))) => {
                            view! { <FolderSettingsScreen config_id=id /> }.into_any()
                        }
                        (_, Some(Route::FolderRename(id))) => {
                            view! { <FolderRenameScreen config_id=id /> }.into_any()
                        }
                        (_, Some(Route::FolderCleanup(id))) => {
                            view! { <FolderCleanupScreen config_id=id /> }.into_any()
                        }
                        (_, Some(Route::FolderExclusions(id))) => {
                            view! { <FolderExclusionsScreen config_id=id /> }.into_any()
                        }
                        (_, Some(Route::UnreadableFolders)) => {
                            view! { <UnreadableScreen /> }.into_any()
                        }
                        (_, Some(Route::BackUpNow(id))) => {
                            view! { <BackUpNowScreen config_id=id /> }.into_any()
                        }
                        (_, Some(Route::ActiveJob)) => view! { <ActiveJobScreen /> }.into_any(),
                        (_, Some(Route::BackupReport(id))) => {
                            view! { <BackupReportScreen id=id /> }.into_any()
                        }
                        (_, Some(Route::RestoreReport(id))) => {
                            view! { <RestoreReportScreen id=id /> }.into_any()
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
            <DiagnosticsConsent />
            <PhoneCancelSheetHost />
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
