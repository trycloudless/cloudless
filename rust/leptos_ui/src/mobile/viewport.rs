//! On-screen keyboard height for the phone shell.
//!
//! When the keyboard opens, `window.visualViewport` shrinks while the layout
//! viewport keeps its height. The difference is published as the `--kb` CSS
//! variable on `<html>`, which `shared_ui/mobile.css` turns into
//! `--mob-kb` so sheets and the screen bottom can stay above the keyboard
//! (plan S1: CSS `env()` first; `--kb` is the keyboard seam).
//!
//! `VisualViewport` is not among the `web-sys` features this crate enables, so
//! it is read through `js_sys::Reflect`.

use std::sync::atomic::{AtomicBool, Ordering};

use js_sys::Reflect;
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
    let value = kb_value(keyboard_inset(layout, height, offset));
    let root = window
        .document()
        .and_then(|d| d.document_element())
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
    if let Some(root) = root
        && let Err(e) = root.style().set_property("--kb", &value)
    {
        leptos::logging::error!("Couldn't publish the keyboard height: {e:?}");
    }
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

    /// The inset is rounded to whole pixels and written with a unit.
    #[test]
    fn kb_value_is_whole_pixels() {
        assert_eq!(kb_value(keyboard_inset(844.0, 543.6, 0.0)), "300px");
        assert_eq!(kb_value(0.0), "0px");
    }
}
