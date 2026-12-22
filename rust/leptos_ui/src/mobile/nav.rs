//! Navigation model of the phone shell: four tabs, a stack of screens per tab,
//! open sheets, and what the system back gesture does.
//!
//! Everything here is plain data with no browser access, so the rules are unit
//! tested. The shell (`shell.rs`) holds a [`NavState`] in a signal and mirrors
//! its depth into the browser history (see [`HistorySync`]), which is how the
//! Android back button and the in-app back buttons reach it.
//!
//! Back order (plan S1):
//! 1. close the top sheet, if one is open;
//! 2. otherwise pop the active tab's stack;
//! 3. otherwise, on the root of a tab other than Home, go to Home;
//! 4. otherwise (Home root) let the OS handle it: the app goes to the background.
//!
//! Tapping the active tab again returns it to its root. Switching tabs keeps
//! every tab's stack, so coming back to a tab shows the screen you left.

/// The four bottom tabs, left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Home,
    Files,
    Backups,
    Settings,
}

impl Tab {
    /// All tabs in tab-bar order.
    pub const ALL: [Tab; 4] = [Tab::Home, Tab::Files, Tab::Backups, Tab::Settings];

    /// Position of the tab in the tab bar, also its index in [`Tab::ALL`].
    pub fn index(self) -> usize {
        match self {
            Tab::Home => 0,
            Tab::Files => 1,
            Tab::Backups => 2,
            Tab::Settings => 3,
        }
    }

    /// The tab at `index` in the tab bar. `None` for an index past the end.
    pub fn from_index(index: usize) -> Option<Tab> {
        Tab::ALL.get(index).copied()
    }
}

/// A Settings group screen, opened from a row of the Settings tab root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsPage {
    Storage,
    Devices,
    Security,
    Account,
    Appearance,
    DataRetention,
    About,
}

/// A screen pushed on top of a tab's root. Tab roots themselves are not
/// routes: an empty stack means the tab shows its root screen.
///
/// Not `Copy`: a folder route carries the path of the opened sub-folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Route {
    /// A Settings group (Storage, Devices, ...).
    Settings(SettingsPage),
    /// One backup job's report (wireframe 27), opened from Home's activity
    /// list or its failed status. A placeholder until S5.
    BackupReport(uuid::Uuid),
    /// One restore job's report (wireframe 27), from Home's activity list.
    /// A placeholder until S5.
    RestoreReport(uuid::Uuid),
    /// The running backup's detail (wireframe 14), from Home's running card.
    /// A placeholder until S5.
    ActiveJob,
    /// Back up now (wireframe 25). `Some` is the folder whose Run Now was
    /// tapped (Backups tab); `None` comes from Home and lets the screen pick
    /// among this phone's folders. A placeholder until S5's run screens.
    BackUpNow(Option<uuid::Uuid>),
    /// Add a folder of this phone (wireframe 23), from the Backups tab.
    AddFolder,
    /// One folder's settings (wireframe 24), from a Backups tab row.
    FolderSettings(uuid::Uuid),
    /// Rename a folder, pushed from its settings.
    FolderRename(uuid::Uuid),
    /// A folder's local cleanup policy, pushed from its settings.
    FolderCleanup(uuid::Uuid),
    /// A folder's exclusion rules and their preview, pushed from its settings.
    FolderExclusions(uuid::Uuid),
    /// Folders that can't be read with this account's key (wireframe 28),
    /// from the banner on the Backups tab.
    UnreadableFolders,
    /// The interrupted restore (wireframe 20), from the banner on Home and
    /// on the Files tab.
    InterruptedRestore,
    /// The running (or just finished) restore (wireframe 19), pushed after
    /// "Confirm & Restore" and opened from the Files tab's restore banner.
    RestoreProgress,
    /// One level of a backed-up folder (wireframe 16), from the Files tab.
    /// `path` names the opened sub-folders from the backup's root; each
    /// level is its own screen, so back goes up one folder.
    Folder {
        config_id: uuid::Uuid,
        path: Vec<String>,
    },
    /// A backed-up folder's Bin (wireframe 21).
    Bin(uuid::Uuid),
}

/// Identity of an open sheet, handed out by the shell.
pub type SheetId = u64;

/// What one system back press did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackAction {
    /// Closed this sheet; the shell unmounts it.
    CloseSheet(SheetId),
    /// Popped the top screen of the active tab.
    Pop,
    /// Left a tab root for Home.
    GoHome,
    /// Nothing left to go back to: the OS takes over.
    Exit,
}

/// Navigation state of the phone shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavState {
    active: Tab,
    /// Screens above each tab's root, indexed by [`Tab::index`]. Last is on top.
    stacks: [Vec<Route>; 4],
    /// Open sheets, last on top.
    sheets: Vec<SheetId>,
}

impl Default for NavState {
    /// The app opens on the Home root with nothing stacked or open.
    fn default() -> Self {
        Self {
            active: Tab::Home,
            stacks: Default::default(),
            sheets: Vec::new(),
        }
    }
}

impl NavState {
    /// The active tab.
    pub fn active(&self) -> Tab {
        self.active
    }

    /// The screen on top of `tab`'s stack. `None` when the tab shows its root.
    pub fn top(&self, tab: Tab) -> Option<Route> {
        self.stacks[tab.index()].last().cloned()
    }

    /// The screen shown in the active tab. `None` for its root.
    pub fn current(&self) -> Option<Route> {
        self.top(self.active)
    }

    /// Open sheets, bottom first.
    pub fn sheets(&self) -> &[SheetId] {
        &self.sheets
    }

    /// Open `route` on top of the active tab.
    pub fn push(&mut self, route: Route) {
        self.stacks[self.active.index()].push(route);
    }

    /// Handle a tap on a tab: switch to it, keeping every stack as it is, or,
    /// when it is already active, return it to its root.
    pub fn select_tab(&mut self, tab: Tab) {
        if tab == self.active {
            self.stacks[tab.index()].clear();
        } else {
            self.active = tab;
        }
    }

    /// Record that sheet `id` is open, on top of any others.
    pub fn open_sheet(&mut self, id: SheetId) {
        if !self.sheets.contains(&id) {
            self.sheets.push(id);
        }
    }

    /// Record that sheet `id` closed (by its own close button, a drag or a
    /// backdrop tap). Unknown ids are ignored.
    pub fn close_sheet(&mut self, id: SheetId) {
        self.sheets.retain(|s| *s != id);
    }

    /// Apply one system back press, in the order given in the module docs.
    pub fn back(&mut self) -> BackAction {
        if let Some(id) = self.sheets.pop() {
            return BackAction::CloseSheet(id);
        }
        if self.stacks[self.active.index()].pop().is_some() {
            return BackAction::Pop;
        }
        if self.active != Tab::Home {
            self.active = Tab::Home;
            return BackAction::GoHome;
        }
        BackAction::Exit
    }

    /// How many back presses the app itself answers before the OS takes over.
    /// The shell keeps this many entries in the browser history, so the
    /// Android back button goes through the app until it reaches Home.
    pub fn depth(&self) -> usize {
        let to_home = usize::from(self.active != Tab::Home);
        self.sheets.len() + self.stacks[self.active.index()].len() + to_home
    }
}

/// What the shell must do to the browser history so its length matches
/// [`NavState::depth`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryOp {
    /// Nothing: history already matches.
    None,
    /// Call `history.pushState` this many times.
    Push(usize),
    /// Call `history.go(-n)` once with this `n`.
    GoBack(usize),
}

/// Keeps the number of history entries the app pushed in step with the
/// navigation depth.
///
/// The browser history is only used as a back-press counter: every state the
/// app can step back from has one entry, and a `popstate` means "back was
/// pressed". When the depth drops without a back press (a tab re-tap, a switch
/// to a shallower tab, a sheet closed by its own button), the extra entries are
/// removed with `history.go(-n)`. That fires a `popstate` of its own, which
/// must not be taken for a back press, so it is counted in `pending_pops`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistorySync {
    /// Entries the app has pushed and not yet seen popped.
    pushed: usize,
    /// `popstate` events still to come from the app's own `history.go` calls.
    pending_pops: usize,
}

impl HistorySync {
    /// Work out the history change that brings it to `depth`, and record it as
    /// done. The caller performs the returned operation.
    pub fn plan(&mut self, depth: usize) -> HistoryOp {
        use std::cmp::Ordering;
        match depth.cmp(&self.pushed) {
            Ordering::Equal => HistoryOp::None,
            Ordering::Greater => {
                let n = depth - self.pushed;
                self.pushed = depth;
                HistoryOp::Push(n)
            }
            Ordering::Less => {
                let n = self.pushed - depth;
                self.pushed = depth;
                self.pending_pops += 1;
                HistoryOp::GoBack(n)
            }
        }
    }

    /// Account for one `popstate` event. Returns `true` when it was a real back
    /// press the app must answer, `false` when it came from the app's own
    /// `history.go` call.
    pub fn on_popstate(&mut self) -> bool {
        if self.pending_pops > 0 {
            self.pending_pops -= 1;
            return false;
        }
        self.pushed = self.pushed.saturating_sub(1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORAGE: Route = Route::Settings(SettingsPage::Storage);
    const ABOUT: Route = Route::Settings(SettingsPage::About);

    /// The app starts on Home with nothing to go back to.
    #[test]
    fn starts_on_home_root() {
        let nav = NavState::default();
        assert_eq!(nav.active(), Tab::Home);
        assert_eq!(nav.current(), None);
        assert_eq!(nav.depth(), 0);
    }

    /// Tab indexes round-trip and match the tab-bar order.
    #[test]
    fn tab_index_round_trips() {
        for (i, tab) in Tab::ALL.into_iter().enumerate() {
            assert_eq!(tab.index(), i);
            assert_eq!(Tab::from_index(i), Some(tab));
        }
        assert_eq!(Tab::from_index(4), None);
    }

    /// Pushing stacks screens on the active tab; back pops them one at a time.
    #[test]
    fn push_then_back_pops_in_order() {
        let mut nav = NavState::default();
        nav.select_tab(Tab::Settings);
        nav.push(STORAGE);
        nav.push(ABOUT);
        assert_eq!(nav.current(), Some(ABOUT));
        assert_eq!(nav.back(), BackAction::Pop);
        assert_eq!(nav.current(), Some(STORAGE));
        assert_eq!(nav.back(), BackAction::Pop);
        assert_eq!(nav.current(), None);
        assert_eq!(nav.active(), Tab::Settings);
    }

    /// Back from the root of a non-Home tab goes to Home; back on the Home root
    /// is left to the OS.
    #[test]
    fn back_from_tab_root_goes_home_then_exits() {
        let mut nav = NavState::default();
        nav.select_tab(Tab::Files);
        assert_eq!(nav.back(), BackAction::GoHome);
        assert_eq!(nav.active(), Tab::Home);
        assert_eq!(nav.back(), BackAction::Exit);
        assert_eq!(nav.active(), Tab::Home);
    }

    /// A sheet closes before anything else, even with screens on the stack.
    #[test]
    fn back_closes_top_sheet_first() {
        let mut nav = NavState::default();
        nav.select_tab(Tab::Settings);
        nav.push(STORAGE);
        nav.open_sheet(1);
        nav.open_sheet(2);
        assert_eq!(nav.back(), BackAction::CloseSheet(2));
        assert_eq!(nav.back(), BackAction::CloseSheet(1));
        assert_eq!(nav.current(), Some(STORAGE), "the stack is untouched");
        assert_eq!(nav.back(), BackAction::Pop);
    }

    /// Re-tapping the active tab returns it to its root.
    #[test]
    fn retap_active_tab_pops_to_root() {
        let mut nav = NavState::default();
        nav.select_tab(Tab::Settings);
        nav.push(STORAGE);
        nav.push(ABOUT);
        nav.select_tab(Tab::Settings);
        assert_eq!(nav.current(), None);
        assert_eq!(nav.active(), Tab::Settings);
    }

    /// Switching tabs keeps each tab's stack: coming back shows the screen the
    /// user left.
    #[test]
    fn switching_tabs_keeps_stacks() {
        let mut nav = NavState::default();
        nav.select_tab(Tab::Settings);
        nav.push(STORAGE);
        nav.select_tab(Tab::Files);
        assert_eq!(nav.current(), None);
        assert_eq!(nav.top(Tab::Settings), Some(STORAGE));
        nav.select_tab(Tab::Settings);
        assert_eq!(nav.current(), Some(STORAGE));
    }

    /// A sheet closed by its own button is dropped from the list, and closing
    /// an unknown or already-closed sheet does nothing.
    #[test]
    fn close_sheet_by_id() {
        let mut nav = NavState::default();
        nav.open_sheet(1);
        nav.open_sheet(1);
        assert_eq!(nav.sheets(), &[1], "opening twice records it once");
        nav.close_sheet(7);
        nav.close_sheet(1);
        assert!(nav.sheets().is_empty());
        assert_eq!(nav.back(), BackAction::Exit);
    }

    /// Depth counts exactly the back presses the app answers itself.
    #[test]
    fn depth_counts_app_back_presses() {
        let mut nav = NavState::default();
        nav.select_tab(Tab::Settings);
        nav.push(STORAGE);
        nav.open_sheet(9);
        assert_eq!(nav.depth(), 3);
        let mut presses = 0;
        while nav.back() != BackAction::Exit {
            presses += 1;
        }
        assert_eq!(presses, 3);
    }

    /// Going deeper pushes one history entry per level; nothing changes when
    /// the depth is unchanged.
    #[test]
    fn history_pushes_when_deeper() {
        let mut h = HistorySync::default();
        assert_eq!(h.plan(0), HistoryOp::None);
        assert_eq!(h.plan(2), HistoryOp::Push(2));
        assert_eq!(h.plan(2), HistoryOp::None);
        assert_eq!(h.plan(3), HistoryOp::Push(1));
    }

    /// A user back press pops one entry; the app then answers it and the new
    /// depth already matches, so no further history change is made.
    #[test]
    fn user_back_press_is_answered_without_extra_history_ops() {
        let mut nav = NavState::default();
        let mut h = HistorySync::default();
        nav.select_tab(Tab::Settings);
        nav.push(STORAGE);
        assert_eq!(h.plan(nav.depth()), HistoryOp::Push(2));
        assert!(h.on_popstate(), "a real back press");
        assert_eq!(nav.back(), BackAction::Pop);
        assert_eq!(h.plan(nav.depth()), HistoryOp::None);
    }

    /// When the depth drops without a back press (tab re-tap), the extra
    /// entries are removed in one `go(-n)`, and the popstate that call fires is
    /// not mistaken for a back press.
    #[test]
    fn own_history_go_is_not_a_back_press() {
        let mut nav = NavState::default();
        let mut h = HistorySync::default();
        nav.select_tab(Tab::Settings);
        nav.push(STORAGE);
        nav.push(ABOUT);
        assert_eq!(h.plan(nav.depth()), HistoryOp::Push(3));
        nav.select_tab(Tab::Settings);
        assert_eq!(h.plan(nav.depth()), HistoryOp::GoBack(2));
        assert!(!h.on_popstate(), "our own go(-2)");
        assert!(h.on_popstate(), "the next one is the user again");
        assert_eq!(nav.back(), BackAction::GoHome);
        assert_eq!(h.plan(nav.depth()), HistoryOp::None);
    }

    /// A popstate with nothing pushed (e.g. a preview browser with older
    /// history) never underflows.
    #[test]
    fn popstate_with_nothing_pushed_saturates() {
        let mut h = HistorySync::default();
        assert!(h.on_popstate());
        assert_eq!(h.plan(0), HistoryOp::None);
    }

    /// A report opened from Home sits on Home's stack, and back returns to
    /// the Home root (wireframe 13 -> 27 -> back).
    #[test]
    fn home_report_is_pushed_on_home_and_popped_by_back() {
        let mut nav = NavState::default();
        let id = uuid::Uuid::now_v7();
        nav.push(Route::BackupReport(id));
        assert_eq!(nav.current(), Some(Route::BackupReport(id)));
        assert_eq!(nav.top(Tab::Home), Some(Route::BackupReport(id)));
        assert_eq!(nav.back(), BackAction::Pop);
        assert_eq!(nav.current(), None, "back on the Home root");
    }

    /// Each opened sub-folder is its own screen on the Files stack, so the
    /// back gesture goes up one folder at a time, then to the folder list
    /// (wireframe 16).
    #[test]
    fn back_goes_up_one_folder_at_a_time() {
        let mut nav = NavState::default();
        nav.select_tab(Tab::Files);
        let config_id = uuid::Uuid::now_v7();
        let root = Route::Folder {
            config_id,
            path: Vec::new(),
        };
        let scans = Route::Folder {
            config_id,
            path: vec!["Scans".to_string()],
        };
        nav.push(root.clone());
        nav.push(scans.clone());
        assert_eq!(nav.current(), Some(scans));
        assert_eq!(nav.back(), BackAction::Pop);
        assert_eq!(nav.current(), Some(root), "up one folder");
        assert_eq!(nav.back(), BackAction::Pop);
        assert_eq!(nav.current(), None, "the folder list");
        assert_eq!(nav.active(), Tab::Files);
    }
}
