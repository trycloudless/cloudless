//! On-screen keyboard height for the phone shell.
//!
//! When the keyboard opens, `window.visualViewport` shrinks while the layout
//! viewport keeps its height. The difference is published as the `--kb` CSS
//! variable on `<html>`, which `shared_ui/mobile.css` turns into
//! `--mob-kb` so sheets and the screen bottom can stay above the keyboard
//! (plan S1: CSS `env()` first; `--kb` is the keyboard seam).
//!
//! While the keyboard is open `<html>` also carries `data-kb="open"`, which
//! the phone CSS uses to hide the secondary links and hints of a form (walk
//! finding F-1: with the keyboard up only about 220 pt of form is left), and
//! the focused field is scrolled into the part of the screen above the pinned
//! actions and the keyboard ([`super::reveal::reveal_element`]).
//!
//! Android resizes the WebView itself when the keyboard opens (the layout
//! viewport shrinks with the visual one), so the inset above stays 0 there
//! and the bottom tab bar would sit on top of the keyboard, taking screen
//! height from the form. On Android `<html>` therefore carries
//! `data-tabbar="hidden"` while a text field has focus and the page is
//! clearly shorter than it was at this width ([`tab_bar_hidden`]); the phone
//! CSS hides the tab bar then. iOS keeps its own path: the keyboard covers
//! the tab bar there and nothing extra is set.
//!
//! `VisualViewport` is not among the `web-sys` features this crate enables, so
//! it is read through `js_sys::Reflect`.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use js_sys::Reflect;
use leptos::prelude::{request_animation_frame, window_event_listener};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

/// Set once the keyboard listeners are installed. The sign-in and setup
/// screens and the signed-in shell all ask for tracking; the page needs it
/// only once.
static TRACKING_INSTALLED: AtomicBool = AtomicBool::new(false);

/// Keyboard height in CSS pixels from the layout viewport height
/// (`window.innerHeight`) and the visual viewport's `height` and `offsetTop`.
///
/// Negative or tiny values (rounding, browser chrome) count as 0, so `--kb`
/// does not flicker while scrolling with the keyboard closed.
pub fn keyboard_inset(layout_height: f64, visual_height: f64, visual_offset_top: f64) -> f64 {
    /// Below this many pixels the difference is browser chrome, not a keyboard.
    const MIN_KEYBOARD_PX: f64 = 50.0;
    let inset = layout_height - visual_height - visual_offset_top;
    if inset.is_finite() && inset >= MIN_KEYBOARD_PX {
        inset.round()
    } else {
        0.0
    }
}

/// Attribute on `<html>` while the on-screen keyboard is open.
pub const KB_OPEN_ATTR: &str = "data-kb";
/// Its value while open (the attribute is removed when the keyboard closes).
pub const KB_OPEN_VALUE: &str = "open";

/// Whether a keyboard inset (from [`keyboard_inset`]) means the keyboard is
/// open. `keyboard_inset` already turns noise into 0.
pub fn keyboard_open(inset: f64) -> bool {
    inset > 0.0
}

/// Attribute on `<html>` while the tab bar is hidden for the keyboard
/// (Android only, see [`tab_bar_hidden`]).
pub const TABBAR_ATTR: &str = "data-tabbar";
/// Its value while hidden (the attribute is removed otherwise).
pub const TABBAR_HIDDEN: &str = "hidden";

/// How much shorter than its tallest height at this width the page must be
/// before Android counts the keyboard as open. Phone keyboards are well over
/// 200 CSS px; a suggestion strip or a system bar change is far less.
const ANDROID_KEYBOARD_MIN_PX: f64 = 150.0;

/// The layout viewport size (CSS px) the page reached, used as the "keyboard
/// closed" height on Android.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewSize {
    /// `window.innerWidth`.
    pub width: f64,
    /// `window.innerHeight`.
    pub height: f64,
}

/// The new "keyboard closed" size after a resize to `now`: the tallest height
/// seen at the same width, or `now` itself when the width changed (rotation,
/// split screen), since heights at another width can't be compared.
pub fn next_baseline(prev: Option<ViewSize>, now: ViewSize) -> ViewSize {
    match prev {
        Some(p) if p.width == now.width => ViewSize {
            width: now.width,
            height: p.height.max(now.height),
        },
        _ => now,
    }
}

/// Whether the bottom tab bar is hidden for the on-screen keyboard.
///
/// Android only (`platform` is the `data-platform` value): the keyboard is
/// open when it is reported as an inset (`kb_inset`, a WebView that overlays
/// it), or when a text field has focus and the page is at least
/// [`ANDROID_KEYBOARD_MIN_PX`] shorter than `baseline_height` (the WebView
/// was resized for it). Focus is required for the second case so a split
/// screen or a window resize never hides the tabs. Every other platform
/// returns false: on iOS the keyboard already covers the tab bar, and that
/// path stays as it is.
pub fn tab_bar_hidden(
    platform: Option<&str>,
    kb_inset: f64,
    baseline_height: f64,
    layout_height: f64,
    text_focused: bool,
) -> bool {
    if platform != Some("android") {
        return false;
    }
    let resized = text_focused && baseline_height - layout_height >= ANDROID_KEYBOARD_MIN_PX;
    keyboard_open(kb_inset) || resized
}

thread_local! {
    /// The "keyboard closed" layout size, see [`next_baseline`].
    static BASELINE: Cell<Option<ViewSize>> = const { Cell::new(None) };
}

/// Whether focusing an element of this tag (lower case) and `type` brings up
/// the on-screen keyboard, so it is worth scrolling into view above it.
/// Buttons, checkboxes, radios and pickers don't.
pub fn is_text_entry(tag: &str, input_type: Option<&str>) -> bool {
    match tag {
        "textarea" => true,
        "input" => !matches!(
            input_type.map(str::to_ascii_lowercase).as_deref(),
            Some(
                "button"
                    | "submit"
                    | "reset"
                    | "checkbox"
                    | "radio"
                    | "file"
                    | "range"
                    | "color"
                    | "hidden"
                    | "image"
            )
        ),
        _ => false,
    }
}

/// CSS value written to `--kb` for a keyboard inset.
pub fn kb_value(inset: f64) -> String {
    format!("{inset}px")
}

/// Read a numeric property of a JS object, `None` if missing or not a number.
fn number(obj: &JsValue, key: &str) -> Option<f64> {
    Reflect::get(obj, &JsValue::from_str(key)).ok()?.as_f64()
}

/// Recompute the keyboard inset and write it to `--kb` on `<html>`.
fn update_kb(viewport: &JsValue) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let layout = window.inner_height().ok().and_then(|v| v.as_f64());
    let (Some(layout), Some(height)) = (layout, number(viewport, "height")) else {
        return;
    };
    let offset = number(viewport, "offsetTop").unwrap_or(0.0);
    let inset = keyboard_inset(layout, height, offset);
    let value = kb_value(inset);
    let Some(root) = window.document().and_then(|d| d.document_element()) else {
        return;
    };
    let open = if keyboard_open(inset) {
        root.set_attribute(KB_OPEN_ATTR, KB_OPEN_VALUE)
    } else {
        root.remove_attribute(KB_OPEN_ATTR)
    };
    if let Err(e) = open {
        leptos::logging::error!("Couldn't mark the keyboard open: {e:?}");
    }
    update_tab_bar(&window, &root, layout, inset);
    if let Ok(root) = root.dyn_into::<web_sys::HtmlElement>()
        && let Err(e) = root.style().set_property("--kb", &value)
    {
        leptos::logging::error!("Couldn't publish the keyboard height: {e:?}");
    }
}

/// Records the layout size and sets or removes [`TABBAR_ATTR`] on `<html>`
/// from [`tab_bar_hidden`]. The platform comes from `data-platform`, which
/// the phone shell sets from the real platform.
fn update_tab_bar(window: &web_sys::Window, root: &web_sys::Element, layout: f64, inset: f64) {
    let width = window
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let now = ViewSize {
        width,
        height: layout,
    };
    let baseline = BASELINE.with(|b| {
        let next = next_baseline(b.get(), now);
        b.set(Some(next));
        next
    });
    let text_focused = focused_element().is_some_and(|el| {
        let tag = el.tag_name().to_ascii_lowercase();
        is_text_entry(&tag, el.get_attribute("type").as_deref())
    });
    let platform = root.get_attribute("data-platform");
    let hidden = tab_bar_hidden(
        platform.as_deref(),
        inset,
        baseline.height,
        layout,
        text_focused,
    );
    let set = if hidden {
        root.set_attribute(TABBAR_ATTR, TABBAR_HIDDEN)
    } else {
        root.remove_attribute(TABBAR_ATTR)
    };
    if let Err(e) = set {
        leptos::logging::error!("Couldn't update the tab bar for the keyboard: {e:?}");
    }
}

/// Scroll `el` above the pinned actions and the keyboard if it is a text
/// field of a phone screen (see [`is_text_entry`]).
fn reveal_if_text_entry(el: &web_sys::Element) {
    let tag = el.tag_name().to_ascii_lowercase();
    let input_type = el.get_attribute("type");
    if is_text_entry(&tag, input_type.as_deref()) {
        super::reveal::reveal_element(el);
    }
}

/// The focused element, if any.
fn focused_element() -> Option<web_sys::Element> {
    web_sys::window()?.document()?.active_element()
}

/// Keep the focused field visible: when a field gets focus (the keyboard may
/// already be up, moving between fields), and when the keyboard finishes
/// opening or changes height (`visualViewport` resize). Waits one frame so the
/// links hidden by `data-kb` are gone before measuring.
fn install_focus_reveal(target: &web_sys::EventTarget) {
    let on_resize = Closure::<dyn Fn()>::new(|| {
        request_animation_frame(|| {
            if let Some(el) = focused_element() {
                reveal_if_text_entry(&el);
            }
        });
    });
    // Resize only, not scroll: the user scrolling the page must not be
    // pulled back to the field.
    if let Err(e) =
        target.add_event_listener_with_callback("resize", on_resize.as_ref().unchecked_ref())
    {
        leptos::logging::error!("Couldn't keep the focused field visible: {e:?}");
    }
    on_resize.forget();
    let on_focus = window_event_listener(leptos::ev::focusin, |e| {
        if let Some(el) = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        {
            request_animation_frame(move || reveal_if_text_entry(&el));
        }
    });
    // Dropping the handle does not detach the listener; it lives for the page.
    drop(on_focus);
}

/// Start tracking the keyboard. Safe to call from every phone screen that
/// mounts: only the first call installs the listener, which lives as long as
/// the page. Without `visualViewport` (old WebViews) nothing is installed and
/// `--kb` stays unset, which the CSS treats as 0.
pub fn install_keyboard_tracking() {
    if !first_install(&TRACKING_INSTALLED) {
        return;
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(viewport) = Reflect::get(&window, &JsValue::from_str("visualViewport")) else {
        return;
    };
    if viewport.is_undefined() || viewport.is_null() {
        leptos::logging::warn!("visualViewport is not available; keyboard inset stays 0.");
        return;
    }
    let Ok(target) = viewport.clone().dyn_into::<web_sys::EventTarget>() else {
        return;
    };
    let vp = viewport.clone();
    let on_resize = Closure::<dyn Fn()>::new(move || update_kb(&vp));
    for event in ["resize", "scroll"] {
        if let Err(e) =
            target.add_event_listener_with_callback(event, on_resize.as_ref().unchecked_ref())
        {
            leptos::logging::error!("Couldn't track the keyboard ({event}): {e:?}");
        }
    }
    // The page-long listener owns the closure from here on.
    on_resize.forget();
    install_focus_reveal(&target);
    update_kb(&viewport);
}

/// True for the first caller only; later calls see the flag already set.
fn first_install(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the first install goes through, so screens that each ask for
    /// keyboard tracking don't stack duplicate listeners.
    #[test]
    fn tracking_installs_once() {
        let flag = AtomicBool::new(false);
        assert!(first_install(&flag));
        assert!(!first_install(&flag));
        assert!(!first_install(&flag));
    }

    /// A keyboard covering the bottom 300 px yields a 300 px inset.
    #[test]
    fn keyboard_open_gives_its_height() {
        assert_eq!(keyboard_inset(844.0, 544.0, 0.0), 300.0);
    }

    /// When the visual viewport is scrolled down inside the layout viewport,
    /// the scrolled part is not keyboard.
    #[test]
    fn offset_top_is_not_keyboard() {
        assert_eq!(keyboard_inset(844.0, 544.0, 100.0), 200.0);
    }

    /// Closed keyboard, small chrome differences and nonsense values give 0.
    #[test]
    fn closed_or_noise_gives_zero() {
        assert_eq!(keyboard_inset(844.0, 844.0, 0.0), 0.0);
        assert_eq!(keyboard_inset(844.0, 820.0, 0.0), 0.0);
        assert_eq!(keyboard_inset(844.0, 900.0, 0.0), 0.0);
        assert_eq!(keyboard_inset(f64::NAN, 500.0, 0.0), 0.0);
    }

    /// The keyboard counts as open for any inset left after the noise filter,
    /// so the form's secondary links hide exactly while `--kb` is non-zero.
    #[test]
    fn keyboard_open_follows_the_inset() {
        assert!(keyboard_open(keyboard_inset(844.0, 544.0, 0.0)));
        assert!(!keyboard_open(keyboard_inset(844.0, 820.0, 0.0)));
        assert!(!keyboard_open(0.0));
    }

    /// Text fields bring up the keyboard and are scrolled into view; buttons,
    /// checkboxes and the like are not (tapping them must not scroll).
    #[test]
    fn only_text_fields_are_revealed_on_focus() {
        assert!(
            is_text_entry("input", None),
            "an input without type is text"
        );
        assert!(is_text_entry("input", Some("password")));
        assert!(is_text_entry("input", Some("email")));
        assert!(is_text_entry("input", Some("text")));
        assert!(is_text_entry("textarea", None));
        assert!(!is_text_entry("input", Some("checkbox")));
        assert!(
            !is_text_entry("input", Some("Submit")),
            "type is case-insensitive"
        );
        assert!(!is_text_entry("button", None));
        assert!(!is_text_entry("select", None));
    }

    /// The "keyboard closed" height is the tallest seen at this width; a new
    /// width (rotation, split screen) starts over, because heights at two
    /// widths can't be compared.
    #[test]
    fn baseline_keeps_the_tallest_height_per_width() {
        let size = |width, height| ViewSize { width, height };
        assert_eq!(next_baseline(None, size(412.0, 915.0)), size(412.0, 915.0));
        // The keyboard opens: the page gets shorter, the baseline stays.
        assert_eq!(
            next_baseline(Some(size(412.0, 915.0)), size(412.0, 600.0)),
            size(412.0, 915.0)
        );
        // A taller page at the same width raises it.
        assert_eq!(
            next_baseline(Some(size(412.0, 900.0)), size(412.0, 915.0)),
            size(412.0, 915.0)
        );
        // Rotated: start again at the new size.
        assert_eq!(
            next_baseline(Some(size(412.0, 915.0)), size(915.0, 380.0)),
            size(915.0, 380.0)
        );
    }

    /// Android hides the tab bar while the keyboard is open: when the
    /// WebView shrank by a keyboard's height with a text field focused
    /// (the usual Android case), or when the keyboard is reported as an
    /// inset. It stays when nothing is focused (split screen), when the
    /// page shrank only a little, and when the page is back to full height.
    #[test]
    fn android_hides_the_tab_bar_while_typing() {
        let android = Some("android");
        // Pixel 7a: 915 px tall, about 330 px of keyboard.
        assert!(tab_bar_hidden(android, 0.0, 915.0, 585.0, true));
        assert!(
            tab_bar_hidden(android, 300.0, 915.0, 915.0, false),
            "an overlaid keyboard counts too"
        );
        assert!(
            !tab_bar_hidden(android, 0.0, 915.0, 585.0, false),
            "no text field focused: a split screen, not the keyboard"
        );
        assert!(
            !tab_bar_hidden(android, 0.0, 915.0, 860.0, true),
            "a 55 px change is not a keyboard"
        );
        assert!(
            !tab_bar_hidden(android, 0.0, 915.0, 915.0, true),
            "keyboard closed with the field still focused"
        );
    }

    /// iOS keeps its own behaviour (the keyboard covers the tab bar, nothing
    /// is hidden by the app), and so does every other platform, whatever
    /// the sizes say.
    #[test]
    fn other_platforms_never_hide_the_tab_bar() {
        for platform in [Some("ios"), Some("macos"), None] {
            assert!(
                !tab_bar_hidden(platform, 300.0, 844.0, 544.0, true),
                "{platform:?}"
            );
            assert!(
                !tab_bar_hidden(platform, 0.0, 844.0, 500.0, true),
                "{platform:?}"
            );
        }
    }

    /// The phone CSS hides the tab bar while `data-tabbar="hidden"` is set,
    /// and the attribute name matches the one written here.
    #[test]
    fn css_hides_the_tab_bar_on_the_attribute() {
        let css = include_str!("../../input-mobile.css");
        let rule = format!(r#"html[{TABBAR_ATTR}="{TABBAR_HIDDEN}"] .mob-tabbar"#);
        let start = css.find(&rule).expect("the tab bar rule exists");
        let body = &css[start..start + css[start..].find('}').expect("rule ends")];
        assert!(body.contains("display: none"));
    }

    /// The inset is rounded to whole pixels and written with a unit.
    #[test]
    fn kb_value_is_whole_pixels() {
        assert_eq!(kb_value(keyboard_inset(844.0, 543.6, 0.0)), "300px");
        assert_eq!(kb_value(0.0), "0px");
    }
}
