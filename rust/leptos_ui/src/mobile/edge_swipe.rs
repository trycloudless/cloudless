//! iOS left-edge swipe back (walk finding F-7).
//!
//! WKWebView's own back-forward gesture stays off (it would walk the
//! browser history the app uses as its back counter, and show a blank page
//! for entries it has no snapshot of). Instead the app watches touches
//! itself: a touch that starts within [`EDGE_START_PX`] of the left edge and
//! travels at least [`MIN_TRAVEL_PX`] to the right, mostly horizontally
//! (`|dx| > 2·|dy|`), runs the same action as the screen's visible Back
//! button, once per touch:
//!
//! - in the tab shell, with a sheet open: close the top sheet;
//! - in the tab shell, on a pushed screen: go back one screen;
//! - on a tab root: nothing (there is no Back button there);
//! - on a sign-in or setup screen with a Back button: that button's action;
//!   without one: nothing.
//!
//! Android keeps its system back button and gesture, so this only installs
//! on iOS. The decisions ([`classify`], [`swipe_back_action`]) are pure and
//! unit tested; the listener only feeds them touch coordinates.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use leptos::prelude::*;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::js_sys::Reflect;

use super::flow_back;
use super::restore_model::PhonePlatform;
use crate::state::{SessionInfo, SessionSignal};

/// A swipe must start this close to the left edge (CSS px).
pub const EDGE_START_PX: f64 = 20.0;
/// ... and travel at least this far to the right (CSS px).
pub const MIN_TRAVEL_PX: f64 = 60.0;

/// A touch position in CSS px (`clientX`, `clientY`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// What a touch is, so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Swipe {
    /// Not an edge swipe: ignore the rest of this touch.
    Ignore,
    /// Started at the edge, not far enough yet.
    Tracking,
    /// A back swipe: run Back now.
    Back,
}

/// Classify a touch from where it started and where it is now.
///
/// A touch starting further than [`EDGE_START_PX`] from the left edge is
/// never a swipe back (scrolling a list or a carousel must not navigate).
/// It becomes [`Swipe::Back`] once it has moved at least [`MIN_TRAVEL_PX`]
/// right and more than twice as far sideways as up or down.
pub fn classify(start: Point, now: Point) -> Swipe {
    if start.x > EDGE_START_PX {
        return Swipe::Ignore;
    }
    let dx = now.x - start.x;
    let dy = now.y - start.y;
    if dx >= MIN_TRAVEL_PX && dx.abs() > 2.0 * dy.abs() {
        Swipe::Back
    } else {
        Swipe::Tracking
    }
}

/// Where the app is, as far as a swipe back is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackContext {
    /// The tab shell: open sheets, and whether a screen is pushed on the
    /// active tab (`false` on a tab root).
    Shell { sheets: usize, pushed: bool },
    /// A sign-in or setup screen: whether it shows a Back button.
    Flow { has_back: bool },
}

/// What a recognised swipe back does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwipeBackAction {
    /// The shell's Back (`history.back()`, then `NavState::back`): closes the
    /// top sheet first, else pops the pushed screen.
    ShellBack,
    /// Run the flow screen's Back button.
    FlowBack,
    /// Nothing to go back to here.
    Nothing,
}

/// The visible Back of the current screen, which a swipe runs. On a tab root
/// the shell's back would switch to Home; there is no Back button there, so a
/// swipe does nothing.
pub fn swipe_back_action(ctx: BackContext) -> SwipeBackAction {
    match ctx {
        BackContext::Shell { sheets, pushed } if sheets > 0 || pushed => SwipeBackAction::ShellBack,
        BackContext::Shell { .. } => SwipeBackAction::Nothing,
        BackContext::Flow { has_back: true } => SwipeBackAction::FlowBack,
        BackContext::Flow { has_back: false } => SwipeBackAction::Nothing,
    }
}

/// The shell's answer to a swipe, registered while it is mounted.
type ShellSwipe = Rc<dyn Fn()>;

thread_local! {
    /// Set by the shell while mounted (see [`set_shell_handler`]).
    static SHELL_HANDLER: RefCell<Option<ShellSwipe>> = const { RefCell::new(None) };
    /// Whether the touch listeners are installed (once per page).
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
}

/// Called by the tab shell on mount (`Some`) and unmount (`None`): what a
/// swipe does while the shell shows. The handler decides with
/// [`swipe_back_action`] and runs the shell's Back.
pub fn set_shell_handler(handler: Option<ShellSwipe>) {
    SHELL_HANDLER.with(|h| *h.borrow_mut() = handler);
}

/// Run the swipe back for the screen on show.
fn run_swipe_back() {
    let shell = SHELL_HANDLER.with(|h| h.borrow().clone());
    if let Some(shell) = shell {
        shell();
        return;
    }
    let flow = flow_back::visible_back();
    match swipe_back_action(BackContext::Flow {
        has_back: flow.is_some(),
    }) {
        SwipeBackAction::FlowBack => {
            if let Some(cb) = flow {
                cb.run(());
            }
        }
        SwipeBackAction::ShellBack | SwipeBackAction::Nothing => {}
    }
}

/// The first touch of a touch event, or `None` for a multi-finger touch
/// (pinch, two-finger scroll) or an event without touches.
fn single_touch(event: &JsValue, list: &str) -> Option<Point> {
    let touches = Reflect::get(event, &JsValue::from_str(list)).ok()?;
    let len = Reflect::get(&touches, &JsValue::from_str("length"))
        .ok()?
        .as_f64()?;
    if list == "touches" && len != 1.0 {
        return None;
    }
    let first = Reflect::get(&touches, &JsValue::from_f64(0.0)).ok()?;
    let x = Reflect::get(&first, &JsValue::from_str("clientX"))
        .ok()?
        .as_f64()?;
    let y = Reflect::get(&first, &JsValue::from_str("clientY"))
        .ok()?
        .as_f64()?;
    Some(Point { x, y })
}

/// Whether the session runs on iOS. Read at touch time: the platform is
/// fetched when the app starts and may not be known yet when the first screen
/// mounts.
fn session_is_ios(session: ReadSignal<SessionInfo>) -> bool {
    session
        .try_with_untracked(|s| PhonePlatform::from_name(&s.device_platform) == PhonePlatform::Ios)
        .unwrap_or(false)
}

/// Install the edge-swipe listeners once per page (from the tab shell and
/// the sign-in and setup screens). They act on iOS only; elsewhere a touch is
/// dropped at its start. The listeners are passive (they never block
/// scrolling) and live for the page.
pub fn install() {
    if INSTALLED.with(|i| i.replace(true)) {
        return;
    }
    let Some((session, _)) = use_context::<SessionSignal>() else {
        leptos::logging::warn!("Edge swipe back not installed: no session.");
        INSTALLED.with(|i| i.set(false));
        return;
    };
    // Start of the current touch; `None` once it fired or was ruled out.
    let start = Rc::new(Cell::new(None::<Point>));

    let on_start = {
        let start = start.clone();
        move |e: leptos::ev::TouchEvent| {
            if !session_is_ios(session) {
                start.set(None);
                return;
            }
            let p = single_touch(e.unchecked_ref(), "touches");
            start.set(p.filter(|p| classify(*p, *p) != Swipe::Ignore));
        }
    };
    let on_move_or_end = {
        let start = start.clone();
        move |e: JsValue, list: &str| {
            let Some(from) = start.get() else { return };
            let Some(now) = single_touch(&e, list) else {
                start.set(None);
                return;
            };
            match classify(from, now) {
                Swipe::Back => {
                    // Once per touch.
                    start.set(None);
                    run_swipe_back();
                }
                Swipe::Ignore => start.set(None),
                Swipe::Tracking => {}
            }
        }
    };
    let on_move = {
        let f = on_move_or_end.clone();
        move |e: leptos::ev::TouchEvent| f(e.into(), "touches")
    };
    let on_end = {
        let start = start.clone();
        move |e: leptos::ev::TouchEvent| {
            // The lifted finger is in `changedTouches`.
            on_move_or_end(e.into(), "changedTouches");
            start.set(None);
        }
    };
    let on_cancel = move |_: leptos::ev::TouchEvent| start.set(None);

    // The handles are dropped without being removed: dropping them does not
    // detach the listeners, which are meant to live as long as the page.
    let _ = window_event_listener(leptos::ev::touchstart, on_start);
    let _ = window_event_listener(leptos::ev::touchmove, on_move);
    let _ = window_event_listener(leptos::ev::touchend, on_end);
    let _ = window_event_listener(leptos::ev::touchcancel, on_cancel);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    /// A touch from the edge that travels 60 px right, mostly sideways, is a
    /// back swipe; short of 60 px it is still being tracked.
    #[test]
    fn an_edge_swipe_of_sixty_px_goes_back() {
        assert_eq!(classify(p(5.0, 300.0), p(65.0, 310.0)), Swipe::Back);
        assert_eq!(classify(p(20.0, 300.0), p(80.0, 300.0)), Swipe::Back);
        assert_eq!(classify(p(5.0, 300.0), p(64.0, 300.0)), Swipe::Tracking);
        assert_eq!(classify(p(5.0, 300.0), p(5.0, 300.0)), Swipe::Tracking);
    }

    /// A touch starting more than 20 px from the edge never goes back, so a
    /// sideways scroll inside the page can't navigate.
    #[test]
    fn a_touch_away_from_the_edge_is_ignored() {
        assert_eq!(classify(p(21.0, 300.0), p(200.0, 300.0)), Swipe::Ignore);
        assert_eq!(classify(p(150.0, 300.0), p(300.0, 300.0)), Swipe::Ignore);
    }

    /// Mostly vertical (scrolling from the edge) is not a back swipe: |dx|
    /// must be more than twice |dy|, exactly twice is not enough.
    #[test]
    fn a_mostly_vertical_drag_is_not_back() {
        assert_eq!(classify(p(5.0, 300.0), p(85.0, 340.0)), Swipe::Tracking);
        assert_eq!(classify(p(5.0, 300.0), p(85.0, 339.0)), Swipe::Back);
        assert_eq!(classify(p(5.0, 300.0), p(70.0, 500.0)), Swipe::Tracking);
    }

    /// Leftwards is never back.
    #[test]
    fn a_leftward_drag_is_not_back() {
        assert_eq!(classify(p(15.0, 300.0), p(-60.0, 300.0)), Swipe::Tracking);
    }

    /// The swipe does what the screen's Back button does: closes the top
    /// sheet first, pops a pushed screen, and does nothing on a tab root
    /// (which has no Back button).
    #[test]
    fn shell_swipe_matches_the_visible_back() {
        let shell = |sheets, pushed| swipe_back_action(BackContext::Shell { sheets, pushed });
        assert_eq!(
            shell(1, false),
            SwipeBackAction::ShellBack,
            "sheet on a tab root"
        );
        assert_eq!(
            shell(2, true),
            SwipeBackAction::ShellBack,
            "sheet over a pushed screen"
        );
        assert_eq!(shell(0, true), SwipeBackAction::ShellBack, "pushed screen");
        assert_eq!(shell(0, false), SwipeBackAction::Nothing, "tab root");
    }

    /// Sign-in and setup screens: their Back button if they show one.
    #[test]
    fn flow_swipe_runs_the_flow_back_button_only_if_shown() {
        assert_eq!(
            swipe_back_action(BackContext::Flow { has_back: true }),
            SwipeBackAction::FlowBack
        );
        assert_eq!(
            swipe_back_action(BackContext::Flow { has_back: false }),
            SwipeBackAction::Nothing
        );
    }
}
