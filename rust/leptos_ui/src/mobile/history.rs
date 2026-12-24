//! Browser side of the back handling: the thin layer between [`HistoryOp`]
//! and `window.history`.
//!
//! `History` is not among the `web-sys` features this crate enables, and adding
//! one is a dependency change, so the calls go through `js_sys::Reflect`
//! instead. All decisions are made in `nav.rs`; this file only performs them.

use js_sys::{Function, Reflect};
use wasm_bindgen::{JsCast, JsValue};

use super::nav::HistoryOp;

/// Look up `window.history.<method>` as a callable function, with `history` as
/// the receiver. `None` outside a browser or if the method is missing.
fn history_method(method: &str) -> Option<(JsValue, Function)> {
    let window = web_sys::window()?;
    let history = Reflect::get(&window, &JsValue::from_str("history")).ok()?;
    let f = Reflect::get(&history, &JsValue::from_str(method))
        .ok()?
        .dyn_into::<Function>()
        .ok()?;
    Some((history, f))
}

/// Perform `op` on the browser history. Entries are pushed with no URL, so the
/// page address never changes and a reload always starts the app afresh.
/// Failures are logged: back handling then falls back to the OS default, which
/// is not data-affecting.
pub fn apply(op: HistoryOp) {
    let result = match op {
        HistoryOp::None => return,
        HistoryOp::Push(n) => history_method("pushState").map(|(history, push)| {
            (0..n).try_for_each(|_| {
                push.call2(&history, &JsValue::NULL, &JsValue::from_str(""))
                    .map(|_| ())
            })
        }),
        HistoryOp::GoBack(n) => history_method("go").map(|(history, go)| {
            let delta = -(i32::try_from(n).unwrap_or(i32::MAX));
            go.call1(&history, &JsValue::from(delta)).map(|_| ())
        }),
    };
    match result {
        Some(Ok(())) => {}
        Some(Err(e)) => leptos::logging::error!("Couldn't update the back history: {e:?}"),
        None => leptos::logging::error!("The back history is not available."),
    }
}

/// Step back once, as the system back button would. Used by the in-app back
/// buttons so they take the same path (popstate, then `NavState::back`).
pub fn back() {
    match history_method("back") {
        Some((history, back)) => {
            if let Err(e) = back.call0(&history) {
                leptos::logging::error!("Couldn't go back: {e:?}");
            }
        }
        None => leptos::logging::error!("The back history is not available."),
    }
}
