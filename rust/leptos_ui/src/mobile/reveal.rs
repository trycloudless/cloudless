//! Scroll an inline panel into the visible part of a phone screen.
//!
//! Phone forms show some answers inline, below the button that asked for them:
//! the SFTP "Confirm server identity" panel, a test connection result, a form
//! error. On a long form that panel can open under the bottom tab bar, the
//! pinned screen actions or the keyboard, where the user can't see it and a tap
//! lands on whatever covers it (found on Android: "Use this server" opened under
//! the Files tab).
//!
//! [`reveal_when_shown`] scrolls the screen's `.mob-main` container just enough
//! to bring the panel into the band the user can actually see. The band is
//! measured, not assumed: it is the scroll container clipped by the sticky app
//! bar, the sticky screen actions, the flow action bar, the tab bar and the
//! visual viewport (which shrinks when the keyboard opens). Because the
//! keyboard is read from the visual viewport itself, this agrees with the
//! `--mob-kb` keyboard padding instead of fighting it.
//!
//! The arithmetic lives in the pure [`visible_band`] and [`reveal_delta`] so it
//! is unit tested; [`reveal_element`] is the thin DOM glue. `DomRect` and
//! `VisualViewport` are not enabled `web-sys` features, so both are read through
//! `js_sys::Reflect` (as in [`super::viewport`]).

use js_sys::{Function, Reflect};
use leptos::prelude::*;
use wasm_bindgen::{JsCast, JsValue};

/// Gap kept between a revealed panel and the edge of the visible band, in CSS
/// pixels, so the panel does not sit flush against the tab bar or keyboard.
pub const REVEAL_MARGIN_PX: f64 = 12.0;

/// Top and bottom of a box in viewport coordinates (CSS pixels), as
/// `getBoundingClientRect` reports them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    /// Distance from the top of the layout viewport to the box's top edge.
    pub top: f64,
    /// Distance from the top of the layout viewport to the box's bottom edge.
    pub bottom: f64,
}

/// The part of the screen where content can be seen and tapped.
///
/// Starts from the scroll container (`.mob-main`) and is cut by:
/// - `appbar`: a sticky app bar at the top of the container (its bottom edge);
/// - `covers`: anything that sits over the bottom of it (sticky screen actions,
///   the tab bar), by their top edge;
/// - `visual`: the visual viewport, which loses its bottom to the keyboard.
///
/// Returns `None` when nothing is left (a keyboard taller than the room), so
/// the caller leaves the scroll alone instead of jumping.
pub fn visible_band(
    container: Span,
    appbar: Option<Span>,
    covers: &[Span],
    visual: Option<Span>,
) -> Option<Span> {
    let mut top = container.top;
    let mut bottom = container.bottom;
    if let Some(bar) = appbar {
        top = top.max(bar.bottom);
    }
    for cover in covers {
        // Only something that starts inside the band can hide its bottom.
        // A cover above the band's top (e.g. a hidden element at 0) is ignored.
        if cover.top > top {
            bottom = bottom.min(cover.top);
        }
    }
    if let Some(v) = visual {
        top = top.max(v.top);
        bottom = bottom.min(v.bottom);
    }
    let finite = top.is_finite() && bottom.is_finite();
    (finite && bottom > top).then_some(Span { top, bottom })
}

/// How far to scroll the container (added to `scrollTop`) so `element` shows
/// inside `band`, keeping `margin` pixels from its edges.
///
/// - Already fully visible: 0, so a panel the user can see never moves.
/// - Taller than the band, or above it: align its top with the band's top, so
///   the heading of the panel is what the user sees first.
/// - Otherwise (below the band): scroll by just the overflow at the bottom.
pub fn reveal_delta(element: Span, band: Span, margin: f64) -> f64 {
    let top = band.top + margin;
    let bottom = band.bottom - margin;
    if bottom <= top {
        // The band is smaller than the margins: nothing sensible to do.
        return 0.0;
    }
    if element.top >= top && element.bottom <= bottom {
        return 0.0;
    }
    let taller = element.bottom - element.top > bottom - top;
    if taller || element.top < top {
        element.top - top
    } else {
        element.bottom - bottom
    }
}

/// Read a numeric property of a JS object, `None` if missing or not a number.
fn number(obj: &JsValue, key: &str) -> Option<f64> {
    Reflect::get(obj, &JsValue::from_str(key)).ok()?.as_f64()
}

/// `getBoundingClientRect()` of `el` as a [`Span`], through `Reflect`.
fn rect(el: &web_sys::Element) -> Option<Span> {
    let f = Reflect::get(el, &JsValue::from_str("getBoundingClientRect")).ok()?;
    let f = f.dyn_into::<Function>().ok()?;
    let r = f.call0(el).ok()?;
    Some(Span {
        top: number(&r, "top")?,
        bottom: number(&r, "bottom")?,
    })
}

/// A non-empty rect of `sel` inside `root`, `None` if missing or not laid out
/// (`display: none` reports a zero-height rect at 0).
fn rect_of(root: &web_sys::Element, sel: &str) -> Option<Span> {
    let el = root.query_selector(sel).ok().flatten()?;
    rect(&el).filter(|s| s.bottom > s.top)
}

/// The visual viewport (what is left above the keyboard) as a [`Span`] in the
/// same coordinates as `getBoundingClientRect`.
fn visual_viewport(window: &web_sys::Window) -> Option<Span> {
    let vv = Reflect::get(window, &JsValue::from_str("visualViewport")).ok()?;
    if vv.is_undefined() || vv.is_null() {
        return None;
    }
    let top = number(&vv, "offsetTop").unwrap_or(0.0);
    Some(Span {
        top,
        bottom: top + number(&vv, "height")?,
    })
}

/// Scroll the phone screen so `el` is inside the visible band.
///
/// Does nothing when `el` is not inside a `.mob-main` scroll container (the
/// desktop layout, or a test DOM), or is inside a bottom sheet, which has its
/// own scroll and keyboard handling.
pub fn reveal_element(el: &web_sys::Element) {
    let Ok(Some(main)) = el.closest(".mob-main") else {
        return;
    };
    if matches!(el.closest(".mob-sheet"), Ok(Some(_))) {
        return;
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    let (Some(container), Some(element)) = (rect(&main), rect(el)) else {
        return;
    };
    // The app bar and screen actions are sticky inside `.mob-main`; the tab
    // bar is the shell's sibling of it. Look each up from the closest root.
    let appbar = rect_of(&main, ".mob-appbar");
    let mut covers = Vec::new();
    covers.extend(rect_of(&main, ".mob-screen-actions"));
    if let Some(doc) = window.document().and_then(|d| d.document_element()) {
        covers.extend(rect_of(&doc, ".mob-tabbar"));
        // The pinned action bar of sign-in and setup screens sits after
        // `.mob-main`, not inside it.
        covers.extend(rect_of(&doc, ".mob-flow-actions"));
    }
    let Some(band) = visible_band(container, appbar, &covers, visual_viewport(&window)) else {
        return;
    };
    let delta = reveal_delta(element, band, REVEAL_MARGIN_PX);
    if delta != 0.0 {
        main.set_scroll_top(main.scroll_top() + delta.round() as i32);
    }
}

/// Reveal the element behind `node_ref` every time it is (re)mounted: when an
/// inline panel such as an error or a confirmation appears, it scrolls into the
/// visible band. Waits one animation frame so the panel has been laid out.
///
/// Call from the component body that renders the panel; the effect is owned by
/// that component and goes away with it.
pub fn reveal_when_shown(node_ref: NodeRef<leptos::html::Div>) {
    Effect::new(move |_| {
        if let Some(el) = node_ref.get() {
            let el: web_sys::Element = el.into();
            request_animation_frame(move || reveal_element(&el));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shorthand for a span.
    fn span(top: f64, bottom: f64) -> Span {
        Span { top, bottom }
    }

    /// The Android report: a 2400px screen, the tab bar from 2199, and the
    /// "Use this server" button starting at 2216. The band must end at the tab
    /// bar and the panel must be scrolled up past it.
    #[test]
    fn panel_under_the_tab_bar_is_scrolled_above_it() {
        let band = visible_band(
            span(0.0, 2400.0),
            Some(span(0.0, 140.0)),
            &[span(2199.0, 2338.0)],
            Some(span(0.0, 2400.0)),
        )
        .expect("band");
        assert_eq!(band, span(140.0, 2199.0));
        // Panel 1900..2300: overflows the band bottom (2199 - 12) by 113px.
        let delta = reveal_delta(span(1900.0, 2300.0), band, REVEAL_MARGIN_PX);
        assert_eq!(delta, 2300.0 - (2199.0 - REVEAL_MARGIN_PX));
    }

    /// A panel the user can already see must not move the screen.
    #[test]
    fn visible_panel_does_not_scroll() {
        let band = span(100.0, 800.0);
        assert_eq!(
            reveal_delta(span(300.0, 500.0), band, REVEAL_MARGIN_PX),
            0.0
        );
    }

    /// A panel taller than the band is aligned by its top, so its heading
    /// shows rather than its last line.
    #[test]
    fn tall_panel_aligns_its_top() {
        let band = span(100.0, 500.0);
        let delta = reveal_delta(span(700.0, 1400.0), band, REVEAL_MARGIN_PX);
        assert_eq!(delta, 700.0 - (100.0 + REVEAL_MARGIN_PX));
    }

    /// A panel hidden under the sticky app bar scrolls down (negative delta)
    /// until it is just below the bar.
    #[test]
    fn panel_above_the_band_scrolls_back() {
        let band = span(100.0, 800.0);
        let delta = reveal_delta(span(60.0, 200.0), band, REVEAL_MARGIN_PX);
        assert_eq!(delta, 60.0 - 112.0);
        assert!(delta < 0.0);
    }

    /// With the keyboard open the visual viewport ends above the tab bar, and
    /// the band follows the keyboard: the reveal lands above the keyboard,
    /// matching the `--mob-kb` padding instead of fighting it.
    #[test]
    fn keyboard_limits_the_band() {
        let band = visible_band(
            span(0.0, 2199.0),
            None,
            &[span(2199.0, 2338.0)],
            Some(span(0.0, 1300.0)),
        )
        .expect("band");
        assert_eq!(band, span(0.0, 1300.0));
    }

    /// Sticky screen actions pinned at the bottom hide content too; the
    /// higher of the actions and the tab bar wins.
    #[test]
    fn highest_bottom_cover_wins() {
        let band = visible_band(
            span(0.0, 2199.0),
            None,
            &[span(2000.0, 2199.0), span(2199.0, 2338.0)],
            None,
        )
        .expect("band");
        assert_eq!(band.bottom, 2000.0);
    }

    /// A cover that is above the band top (a stale or collapsed element) does
    /// not shrink the band to nothing.
    #[test]
    fn cover_above_the_band_is_ignored() {
        let band = visible_band(span(100.0, 900.0), None, &[span(0.0, 50.0)], None).expect("band");
        assert_eq!(band, span(100.0, 900.0));
    }

    /// No room left (keyboard covers everything below the app bar): no band,
    /// so the caller leaves the scroll alone.
    #[test]
    fn empty_band_is_none() {
        assert!(
            visible_band(
                span(0.0, 900.0),
                Some(span(0.0, 200.0)),
                &[],
                Some(span(0.0, 150.0))
            )
            .is_none()
        );
    }

    /// A band smaller than both margins gives no scroll rather than a jump.
    #[test]
    fn band_smaller_than_margins_does_not_scroll() {
        assert_eq!(
            reveal_delta(span(500.0, 600.0), span(100.0, 110.0), REVEAL_MARGIN_PX),
            0.0
        );
    }

    /// The inline panels found under the tab bar must stay wired to the
    /// reveal helper: the SFTP fingerprint confirm, verified message and
    /// error, the phone S3 probe result, every phone `FlowError`, and the
    /// recovery key confirm error. A refactor that drops a `node_ref` would
    /// silently bring the bug back, so check the sources.
    #[test]
    fn inline_panels_are_wired_to_the_reveal_helper() {
        let sftp = include_str!("../components/storage/sftp_storage_form.rs");
        for hook in [
            "node_ref=fingerprint_panel",
            "node_ref=verified_panel",
            "node_ref=error_panel",
            "reveal_on_phone(panel)",
        ] {
            assert!(sftp.contains(hook), "SFTP form lost `{hook}`");
        }
        let flow = include_str!("flow.rs");
        assert!(
            flow.contains("reveal_when_shown(panel)") && flow.contains("node_ref=panel"),
            "FlowError no longer reveals itself"
        );
        let s3 = include_str!("screens/setup/storage.rs");
        assert!(
            s3.contains("reveal_when_shown(probe_panel)") && s3.contains("node_ref=probe_panel"),
            "S3 probe result no longer revealed"
        );
        let recovery = include_str!("../components/recovery_key_flow.rs");
        assert!(
            recovery.contains("reveal_on_phone(confirm_error_panel)")
                && recovery.contains("node_ref=confirm_error_panel"),
            "recovery confirm error no longer revealed"
        );
    }
}
