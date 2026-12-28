//! The Android back button on the screens shown before the tabs (sign-in,
//! sign-up, verification, reset, policies, unlock and the setup steps).
//!
//! These screens are not inside [`super::MobileShell`], so the shell's back
//! handling does not reach them. Each [`super::flow::FlowScreen`] that shows a
//! back button registers it here; while one is registered the app keeps one
//! entry in the browser history, so a system back press arrives as a
//! `popstate` and runs that screen's back. On a screen with no back (the first
//! screen of the flow) there is no entry, so a back press leaves the app as the
//! OS does by default.
//!
//! The history counter ([`HistorySync`]) is the one the shell uses, held here
//! for the whole page, because the entry a flow screen pushed can still be
//! being removed when the shell mounts: sharing the counter means the shell
//! knows that `popstate` is not a back press.
//!
//! The decisions are in [`FlowBack`], which has no browser code and is unit
//! tested; the functions below only wire it to `window`.

use std::cell::RefCell;

use leptos::prelude::*;

use super::history;
use super::nav::{HistoryOp, HistorySync};

/// Which flow back button a system back press runs, and whether the shell has
/// taken over the history.
///
/// `H` is the back action; the app uses `Callback<()>`, the tests a number.
#[derive(Debug)]
pub struct FlowBack<H> {
    /// The back button of the screen on show, with the id it registered under.
    /// Only the latest registration counts: when a new screen mounts before
    /// the old one is cleaned up, the old one's unregister must not clear it.
    handler: Option<(u64, H)>,
    /// Id handed to the next registration.
    next_id: u64,
    /// True while the tab shell is mounted: it then owns the history and its
    /// own listener answers back presses.
    shell_active: bool,
}

impl<H> Default for FlowBack<H> {
    fn default() -> Self {
        Self {
            handler: None,
            next_id: 0,
            shell_active: false,
        }
    }
}

impl<H: Clone> FlowBack<H> {
    /// Make `handler` the back that a system back press runs. Returns the id
    /// to pass to [`Self::unregister`].
    pub fn register(&mut self, handler: H) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.handler = Some((id, handler));
        id
    }

    /// Drop the back registered under `id`, if it is still the current one.
    pub fn unregister(&mut self, id: u64) {
        if self.handler.as_ref().is_some_and(|(cur, _)| *cur == id) {
            self.handler = None;
        }
    }

    /// Record whether the tab shell is mounted.
    pub fn set_shell_active(&mut self, active: bool) {
        self.shell_active = active;
    }

    /// How many history entries the flow screens want: one while a back
    /// button is registered, none on a first screen. `None` while the shell
    /// is mounted, as the shell then decides the history.
    pub fn depth(&self) -> Option<usize> {
        (!self.shell_active).then(|| usize::from(self.handler.is_some()))
    }

    /// The back to run for a `popstate` that `sync` counted as a real back
    /// press. `None` while the shell is mounted (its own listener answers) or
    /// when no screen has a back button.
    pub fn on_back_press(&self) -> Option<H> {
        if self.shell_active {
            return None;
        }
        self.handler.as_ref().map(|(_, h)| h.clone())
    }
}

/// The page-wide back state: the flow registry, the shared history counter
/// and whether the page `popstate` listener is installed.
#[derive(Default)]
struct PageBack {
    flow: FlowBack<Callback<()>>,
    sync: HistorySync,
    listening: bool,
}

thread_local! {
    /// One per page. The WebView runs a single thread, so a thread-local is
    /// the whole app.
    static PAGE_BACK: RefCell<PageBack> = RefCell::new(PageBack::default());
}

/// Run `f` on the history counter the shell and the flow screens share.
pub fn with_history_sync<R>(f: impl FnOnce(&mut HistorySync) -> R) -> R {
    PAGE_BACK.with(|p| f(&mut p.borrow_mut().sync))
}

/// Tell the flow back handling the tab shell mounted (`true`) or unmounted.
pub fn set_shell_active(active: bool) {
    PAGE_BACK.with(|p| p.borrow_mut().flow.set_shell_active(active));
    if !active {
        schedule_reconcile();
    }
}

/// Make `on_back` the system back of the screen on show. Returns the id to
/// pass to [`unregister`].
pub fn register(on_back: Callback<()>) -> u64 {
    install_listener();
    let id = PAGE_BACK.with(|p| p.borrow_mut().flow.register(on_back));
    schedule_reconcile();
    id
}

/// Drop the system back registered under `id` (the screen went away or hid
/// its back button).
pub fn unregister(id: u64) {
    PAGE_BACK.with(|p| p.borrow_mut().flow.unregister(id));
    schedule_reconcile();
}

/// The back button of the sign-in or setup screen on show, for the iOS edge
/// swipe ([`super::edge_swipe`]). `None` while the tab shell is mounted or
/// when the screen shows no back button.
pub fn visible_back() -> Option<Callback<()>> {
    PAGE_BACK.with(|p| p.borrow().flow.on_back_press())
}

/// Bring the history in line with the flow screens on the next turn of the
/// event loop. Deferred so a screen swap (old one cleaned up, new one mounted
/// in the same update) settles first and doesn't remove and re-add the entry.
fn schedule_reconcile() {
    set_timeout(reconcile, std::time::Duration::ZERO);
}

/// Push or remove the flow's history entry so it matches [`FlowBack::depth`].
fn reconcile() {
    let op = PAGE_BACK.with(|p| {
        let mut p = p.borrow_mut();
        match p.flow.depth() {
            Some(depth) => p.sync.plan(depth),
            None => HistoryOp::None,
        }
    });
    history::apply(op);
}

/// Install the page `popstate` listener once. It stays for the life of the
/// page; while the shell is mounted it only does nothing.
fn install_listener() {
    let first = PAGE_BACK.with(|p| {
        let mut p = p.borrow_mut();
        !std::mem::replace(&mut p.listening, true)
    });
    if !first {
        return;
    }
    // The handle is dropped without being removed: dropping it does not
    // detach the listener, which is meant to live as long as the page.
    let _ = window_event_listener(leptos::ev::popstate, |_| {
        let back = PAGE_BACK.with(|p| {
            let mut p = p.borrow_mut();
            if p.flow.shell_active {
                return None;
            }
            if !p.sync.on_popstate() {
                return None;
            }
            p.flow.on_back_press()
        });
        // Run outside the borrow: the back swaps the screen, which registers
        // and unregisters here.
        if let Some(cb) = back {
            cb.run(());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen with a back button wants one history entry, so the system
    /// back press reaches the app instead of closing it.
    #[test]
    fn a_screen_with_back_keeps_one_entry() {
        let mut fb = FlowBack::default();
        assert_eq!(fb.depth(), Some(0));
        fb.register(1);
        assert_eq!(fb.depth(), Some(1));
        assert_eq!(fb.on_back_press(), Some(1));
    }

    /// The first screen of the flow has no back button, so no entry is kept
    /// and a back press leaves the app.
    #[test]
    fn the_first_screen_lets_back_leave_the_app() {
        let mut fb = FlowBack::default();
        let id = fb.register(1);
        fb.unregister(id);
        assert_eq!(fb.depth(), Some(0));
        assert_eq!(fb.on_back_press(), None);
    }

    /// Swapping screens can mount the new one before the old one is cleaned
    /// up. The old screen's unregister must not drop the new screen's back.
    #[test]
    fn a_late_unregister_keeps_the_newer_back() {
        let mut fb = FlowBack::default();
        let old = fb.register(1);
        fb.register(2);
        fb.unregister(old);
        assert_eq!(fb.on_back_press(), Some(2));
        assert_eq!(fb.depth(), Some(1));
    }

    /// Once signed in the tab shell owns the history: the flow neither asks
    /// for entries nor answers back presses, even if a flow back is still
    /// registered for a moment.
    #[test]
    fn the_shell_takes_over_the_history() {
        let mut fb = FlowBack::default();
        fb.register(1);
        fb.set_shell_active(true);
        assert_eq!(fb.depth(), None);
        assert_eq!(fb.on_back_press(), None);
        fb.set_shell_active(false);
        assert_eq!(fb.depth(), Some(1));
    }

    /// Walk through sign-in → forgot password → back, with the shared
    /// history counter: the back press runs the screen's back, the entry is
    /// pushed again only if the next screen also has a back, and the removal
    /// of the entry is not mistaken for another back press.
    #[test]
    fn a_back_press_steps_back_one_screen() {
        let mut fb = FlowBack::default();
        let mut sync = HistorySync::default();

        // Forgot-password screen with a back: one entry pushed.
        let forgot = fb.register("to-sign-in");
        assert_eq!(sync.plan(fb.depth().unwrap_or(0)), HistoryOp::Push(1));

        // System back: a real press, so the screen's back runs.
        assert!(sync.on_popstate());
        assert_eq!(fb.on_back_press(), Some("to-sign-in"));

        // The sign-in screen has no back: nothing left to remove, the next
        // press leaves the app.
        fb.unregister(forgot);
        assert_eq!(sync.plan(fb.depth().unwrap_or(0)), HistoryOp::None);
    }

    /// The in-app back button leaves the entry in place; when the next screen
    /// has no back the entry is removed, and the `popstate` that removal
    /// causes is not run as a back press.
    #[test]
    fn the_in_app_back_button_removes_the_entry_quietly() {
        let mut fb = FlowBack::default();
        let mut sync = HistorySync::default();
        let id = fb.register("to-sign-in");
        assert_eq!(sync.plan(fb.depth().unwrap_or(0)), HistoryOp::Push(1));

        // Tapped the on-screen back: the screen goes, no popstate yet.
        fb.unregister(id);
        assert_eq!(sync.plan(fb.depth().unwrap_or(0)), HistoryOp::GoBack(1));
        assert!(!sync.on_popstate(), "own history.go is not a back press");
    }
}
