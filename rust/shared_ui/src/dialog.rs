//! Accessible modal dialogs shared by the desktop UI, and the bottom sheet the
//! phone shell uses in their place ([`Sheet`]).
//!
//! [`Modal`] is the one place that renders a full-screen overlay. It provides what
//! every dialog needs and the hand-written overlays lacked:
//! - `role="dialog"`, `aria-modal="true"` and `aria-labelledby` pointing at its title;
//! - a close button with an accessible label;
//! - Escape closes it;
//! - Tab and Shift+Tab stay inside it (focus trap);
//! - focus moves into it on open and returns to the element that opened it on close;
//! - it is rendered through a [`Portal`] into `document.body`, so it is always
//!   positioned against the window.
//!
//! Why the portal: a `position: fixed` overlay is placed against the window only
//! while none of its ancestors has `backdrop-filter`, `filter`, `transform`,
//! `perspective`, `will-change` of those, or `contain: paint`. Any of those makes the
//! ancestor the containing block of fixed descendants. The settings cards use
//! `.glass` (`backdrop-filter: blur`), and the expanded file rows keep a `transform`
//! from their animation, so a dialog mounted inside them was centred on the card
//! and could run past the bottom of a small window. Mounting at the body makes the
//! window the containing block wherever the dialog is opened from.
//!
//! The caller decides when the dialog exists: mount `<Modal>` while it should be
//! open and unmount it to close (usually inside `{move || open.get().then(...)}`).
//! Unmounting runs the cleanup that removes the key listener and restores focus.
//!
//! DOM access happens only in Effects, cleanups and event handlers, which never run
//! during server rendering, so the component is safe to use from SSR crates. The
//! portal renders nothing on the server; a dialog only appears once the client
//! mounts it. The
//! focus trap needs extra `web-sys` types and is compiled only with the `theme`
//! feature (enabled by the desktop UI); without it Escape still closes the dialog.

use std::sync::atomic::{AtomicUsize, Ordering};

use leptos::portal::Portal;
use leptos::prelude::*;

/// CSS selector for elements that can receive keyboard focus inside a dialog.
pub const FOCUSABLE_SELECTOR: &str = "a[href], button:not([disabled]), \
     textarea:not([disabled]), input:not([disabled]):not([type=hidden]), \
     select:not([disabled]), [tabindex]:not([tabindex='-1'])";

const CLOSE_ICON: &str = r#"<svg class="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>"#;

/// Classes of the full-window backdrop. `fixed inset-0` covers the window only
/// because [`Modal`] mounts it at the body (see the module docs).
pub const MODAL_BACKDROP_CLASS: &str =
    "fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm p-4";

/// Counter for unique title ids, so several dialogs never share an id.
static NEXT_DIALOG_ID: AtomicUsize = AtomicUsize::new(1);

/// Build the DOM id of a dialog's title from a sequence number.
pub fn dialog_title_id(n: usize) -> String {
    format!("cl-dialog-title-{n}")
}

/// Decide where Tab should move focus inside a dialog, given the index of the
/// currently focused element among the dialog's `len` focusable elements.
///
/// Returns `Some(index)` when the dialog must move focus itself (wrapping from the
/// last element to the first, or the first to the last with Shift+Tab, or pulling
/// focus back in when it is outside the dialog). Returns `None` when the browser's
/// normal Tab behaviour already keeps focus inside, or when there is nothing
/// focusable (the caller then keeps focus on the dialog panel).
pub fn wrap_focus_target(current: Option<usize>, len: usize, backwards: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let last = len - 1;
    match current {
        None => Some(if backwards { last } else { 0 }),
        Some(0) if backwards => Some(last),
        Some(i) if !backwards && i >= last => Some(0),
        Some(_) => None,
    }
}

/// Wire up what every dialog panel needs while it is mounted: with the `theme`
/// feature, focus moves in, Tab stays inside, Escape closes and focus returns to
/// the opener on unmount; without it, only Escape closes. Shared by [`Modal`] and
/// [`Sheet`] so both behave the same.
fn install_dialog_behaviour(
    panel_ref: NodeRef<leptos::html::Div>,
    on_close: Callback<()>,
    can_dismiss: bool,
) {
    #[cfg(feature = "theme")]
    dom::install(panel_ref, on_close, can_dismiss);
    #[cfg(not(feature = "theme"))]
    {
        let _ = panel_ref;
        let handle = window_event_listener(leptos::ev::keydown, move |e| {
            if can_dismiss && e.key() == "Escape" {
                on_close.run(());
            }
        });
        on_cleanup(move || handle.remove());
    }
}

/// Accessible modal dialog. Mount it while open; see the module docs.
#[component]
pub fn Modal(
    /// Called when the user asks to close: close button, Escape, or (if enabled) a
    /// click on the backdrop. The caller unmounts the modal in response.
    on_close: Callback<()>,
    /// Dialog title, also used as its accessible name.
    #[prop(into)]
    title: String,
    /// Close when the dark backdrop is clicked. Off by default: dialogs that hold
    /// unsaved input or a one-time secret must not close on a stray click.
    #[prop(optional)]
    close_on_backdrop: bool,
    /// Hide the close button and ignore Escape, for steps the user must finish
    /// (for example, confirming a recovery key during setup).
    #[prop(optional)]
    dismissible_disabled: bool,
    /// Tailwind max-width class for the panel.
    #[prop(default = "max-w-lg")]
    max_width: &'static str,
    children: Children,
) -> impl IntoView {
    let title_id = dialog_title_id(NEXT_DIALOG_ID.fetch_add(1, Ordering::Relaxed));
    let heading_id = title_id.clone();
    let panel_ref = NodeRef::<leptos::html::Div>::new();
    let can_dismiss = !dismissible_disabled;

    install_dialog_behaviour(panel_ref, on_close, can_dismiss);

    let on_backdrop = move |ev: leptos::ev::MouseEvent| {
        // Only a click on the backdrop itself, not one that bubbled from the panel.
        if close_on_backdrop && can_dismiss && ev.target() == ev.current_target() {
            on_close.run(());
        }
    };

    // `Portal` wants children it can call more than once, but `children` can be
    // called only once. The portal builds its content once per mount, so the
    // children are handed over on that first call; a later call (none is expected)
    // renders the panel without them rather than panicking.
    let children = StoredValue::new_local(Some(children));
    let panel_class = format!(
        "bg-surface border border-border rounded-2xl shadow-2xl w-full {max_width} max-h-[90vh] overflow-y-auto focus:outline-none"
    );

    view! {
        <Portal>
            {
                let title_id = title_id.clone();
                let heading_id = heading_id.clone();
                let title = title.clone();
                let panel_class = panel_class.clone();
                let mut body = None;
                children.update_value(|c| body = c.take());
                view! {
                    <div
                        class=MODAL_BACKDROP_CLASS
                        on:click=on_backdrop
                    >
                        <div
                            node_ref=panel_ref
                            role="dialog"
                            aria-modal="true"
                            aria-labelledby=title_id
                            tabindex="-1"
                            class=panel_class
                        >
                            <div class="flex items-center justify-between p-6 pb-0">
                                <h3 id=heading_id class="text-lg font-semibold">{title}</h3>
                                {can_dismiss.then(|| view! {
                                    <button
                                        type="button"
                                        aria-label="Close"
                                        class="w-8 h-8 rounded-lg flex items-center justify-center text-text-secondary hover:bg-bg hover:text-text-primary transition-all"
                                        on:click=move |_| on_close.run(())
                                        inner_html=CLOSE_ICON
                                    ></button>
                                })}
                            </div>
                            <div class="p-6">{body.map(|render| render())}</div>
                        </div>
                    </div>
                }
            }
        </Portal>
    }
}

/// Yes/no confirmation built on [`Modal`]. The cancel button gets focus first, so
/// pressing Enter straight away never triggers a destructive action.
#[component]
pub fn ConfirmDialog(
    #[prop(into)] title: String,
    /// Explanation of what will happen.
    #[prop(into)]
    body: String,
    #[prop(into)] confirm_label: String,
    /// Style the confirm button as dangerous (red).
    #[prop(optional)]
    destructive: bool,
    /// Disable both buttons while the confirmed action runs.
    #[prop(optional, into)]
    busy: Signal<bool>,
    on_confirm: Callback<()>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let confirm_class = if destructive {
        "flex-1 py-2.5 rounded-xl text-sm font-medium bg-error text-white hover:opacity-90 transition-all disabled:opacity-50"
    } else {
        "flex-1 btn-gradient text-white py-2.5 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
    };
    view! {
        <Modal on_close=on_cancel title=title max_width="max-w-md">
            <p class="text-sm text-text-secondary">{body}</p>
            <div class="flex gap-3 pt-5">
                <button
                    type="button"
                    class="flex-1 py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-bg transition-all disabled:opacity-50"
                    disabled=move || busy.get()
                    on:click=move |_| on_cancel.run(())
                >
                    "Cancel"
                </button>
                <button
                    type="button"
                    class=confirm_class
                    disabled=move || busy.get()
                    on:click=move |_| on_confirm.run(())
                >
                    {confirm_label}
                </button>
            </div>
        </Modal>
    }
}

/// How far up a [`Sheet`] is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetSnap {
    /// About half the screen; the page stays visible above it.
    Half,
    /// Nearly the full screen, for long content.
    Full,
}

impl SheetSnap {
    /// Value of the panel's `data-snap` attribute, which the phone stylesheet
    /// uses to set the panel height.
    pub fn attr(self) -> &'static str {
        match self {
            SheetSnap::Half => "half",
            SheetSnap::Full => "full",
        }
    }

    /// The other snap point: what a tap on the grab handle switches to.
    pub fn toggled(self) -> SheetSnap {
        match self {
            SheetSnap::Half => SheetSnap::Full,
            SheetSnap::Full => SheetSnap::Half,
        }
    }
}

/// What a finished drag on a [`Sheet`]'s handle does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetDrag {
    /// Settle at this snap point.
    Snap(SheetSnap),
    /// Close the sheet (dragged down from half height).
    Close,
}

/// Distance in CSS pixels a drag must travel before it changes the snap
/// point. Shorter drags spring back, so a shaky tap never closes a sheet.
pub const SHEET_DRAG_THRESHOLD_PX: f64 = 80.0;

/// Decide where a sheet settles after the user drags its handle by `dy` CSS
/// pixels (positive is down) starting from `start`.
///
/// Down past the threshold steps one level down (full to half, half to
/// closed); up past it opens fully. Anything shorter keeps the start point.
pub fn sheet_drag_outcome(start: SheetSnap, dy: f64) -> SheetDrag {
    if dy > SHEET_DRAG_THRESHOLD_PX {
        match start {
            SheetSnap::Full => SheetDrag::Snap(SheetSnap::Half),
            SheetSnap::Half => SheetDrag::Close,
        }
    } else if dy < -SHEET_DRAG_THRESHOLD_PX {
        SheetDrag::Snap(SheetSnap::Full)
    } else {
        SheetDrag::Snap(start)
    }
}

/// Inline `transform` that makes the panel follow the finger during a drag.
/// Only downward movement is shown; an upward drag snaps on release instead
/// of pulling the panel off its bottom edge.
pub fn sheet_drag_transform(dy: f64) -> String {
    format!("translateY({}px)", dy.max(0.0))
}

/// `aria-expanded` of the sheet's drag handle: `"true"` at full height, so a
/// screen reader says which snap point the handle button moves the sheet to.
pub fn sheet_handle_expanded(snap: SheetSnap) -> &'static str {
    match snap {
        SheetSnap::Half => "false",
        SheetSnap::Full => "true",
    }
}

/// Accessible bottom sheet for the phone shell, the phone counterpart of
/// [`Modal`]. Mount it while open, unmount to close, as with `Modal`.
///
/// It has a required title (its accessible name), opens at half height or
/// full height, closes on a drag down from half height, on a tap on the dimmed
/// backdrop and on Escape, and returns focus to the element that opened it.
/// Like `Modal` it renders through a [`Portal`] so no ancestor can capture its
/// fixed backdrop. Its look comes from the `mob-sheet*` classes in
/// `shared_ui/mobile.css`, which only the phone stylesheet includes.
///
/// The phone shell also closes the top sheet on the system back gesture; it
/// does that by calling the same `on_close`.
#[component]
pub fn Sheet(
    /// Called when the user asks to close: drag down, backdrop tap, the close
    /// button or Escape. The caller unmounts the sheet in response.
    on_close: Callback<()>,
    /// Sheet title, also used as its accessible name. Required: an unlabelled
    /// sheet is announced as just "dialog".
    #[prop(into)]
    title: String,
    /// Where the sheet opens. Half height unless set.
    #[prop(default = SheetSnap::Half)]
    initial_snap: SheetSnap,
    /// Actions pinned under the body (`mob-sheet-foot`), outside the part
    /// that scrolls: they show at any height, however long the body is.
    /// Takes the `Option` as is, so a wrapper can pass its own through.
    #[prop(optional_no_strip)]
    footer: Option<ViewFn>,
    children: Children,
) -> impl IntoView {
    let title_id = dialog_title_id(NEXT_DIALOG_ID.fetch_add(1, Ordering::Relaxed));
    let heading_id = title_id.clone();
    let panel_ref = NodeRef::<leptos::html::Div>::new();
    let snap = RwSignal::new(initial_snap);
    // Pointer y where the current drag started, and how far it has moved.
    let drag_start = RwSignal::new(None::<f64>);
    let drag_dy = RwSignal::new(0.0_f64);

    install_dialog_behaviour(panel_ref, on_close, true);

    let on_backdrop = move |ev: leptos::ev::MouseEvent| {
        // Only a tap on the backdrop itself, not one that bubbled from the panel.
        if ev.target() == ev.current_target() {
            on_close.run(());
        }
    };
    let on_pointer_down = move |ev: leptos::ev::PointerEvent| {
        drag_start.set(Some(f64::from(ev.client_y())));
        drag_dy.set(0.0);
    };
    let on_pointer_move = move |ev: leptos::ev::PointerEvent| {
        if let Some(start) = drag_start.get_untracked() {
            drag_dy.set(f64::from(ev.client_y()) - start);
        }
    };
    let on_pointer_end = move |_: leptos::ev::PointerEvent| {
        if drag_start.get_untracked().is_none() {
            return;
        }
        drag_start.set(None);
        let dy = drag_dy.get_untracked();
        drag_dy.set(0.0);
        match sheet_drag_outcome(snap.get_untracked(), dy) {
            SheetDrag::Snap(next) => snap.set(next),
            SheetDrag::Close => on_close.run(()),
        }
    };

    let children = StoredValue::new_local(Some(children));

    view! {
        <Portal>
            {
                let title_id = title_id.clone();
                let heading_id = heading_id.clone();
                let title = title.clone();
                let mut body = None;
                children.update_value(|c| body = c.take());
                view! {
                    <div class="mob-sheet-scrim" on:click=on_backdrop>
                        <div
                            node_ref=panel_ref
                            role="dialog"
                            aria-modal="true"
                            aria-labelledby=title_id
                            tabindex="-1"
                            class="mob-sheet"
                            data-snap=move || snap.get().attr()
                            data-testid="sheet"
                            style:transform=move || sheet_drag_transform(drag_dy.get())
                        >
                            <div
                                class="mob-sheet-grab"
                                on:pointerdown=on_pointer_down
                                on:pointermove=on_pointer_move
                                on:pointerup=on_pointer_end
                                on:pointercancel=on_pointer_end
                            >
                                // The handle is also a button, so the snap point can be
                                // changed without dragging (screen readers, switch access).
                                <button
                                    type="button"
                                    class="mob-sheet-handle"
                                    aria-expanded=move || sheet_handle_expanded(snap.get())
                                    aria-label=move || match snap.get() {
                                        SheetSnap::Half => "Expand", // proposed copy
                                        SheetSnap::Full => "Shrink", // proposed copy
                                    }
                                    on:click=move |_| snap.update(|s| *s = s.toggled())
                                ></button>
                            </div>
                            <div class="mob-sheet-head">
                                <h3 id=heading_id class="mob-sheet-title">{title}</h3>
                                <button
                                    type="button"
                                    aria-label="Close"
                                    class="mob-sheet-close"
                                    on:click=move |_| on_close.run(())
                                    inner_html=CLOSE_ICON
                                ></button>
                            </div>
                            <div class="mob-sheet-body">{body.map(|render| render())}</div>
                            {footer.clone().map(|footer| view! {
                                <div class="mob-sheet-foot">{footer.run()}</div>
                            })}
                        </div>
                    </div>
                }
            }
        </Portal>
    }
}

/// Browser-only parts: focus management and the Tab trap.
#[cfg(feature = "theme")]
mod dom {
    use leptos::prelude::*;
    use leptos::wasm_bindgen::JsCast;
    use leptos::web_sys::{HtmlElement, KeyboardEvent};

    use super::{FOCUSABLE_SELECTOR, wrap_focus_target};

    /// Collect the focusable elements inside `panel`, in document order.
    fn focusables(panel: &HtmlElement) -> Vec<HtmlElement> {
        let Ok(list) = panel.query_selector_all(FOCUSABLE_SELECTOR) else {
            return Vec::new();
        };
        (0..list.length())
            .filter_map(|i| list.item(i))
            .filter_map(|n| n.dyn_into::<HtmlElement>().ok())
            .collect()
    }

    /// The element that currently has focus, if it is an HTML element.
    fn active_element() -> Option<HtmlElement> {
        leptos::web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.active_element())
            .and_then(|e| e.dyn_into::<HtmlElement>().ok())
    }

    /// Wire up focus-in on open, the key handler, and focus restore on close.
    pub(super) fn install(
        panel_ref: NodeRef<leptos::html::Div>,
        on_close: Callback<()>,
        can_dismiss: bool,
    ) {
        // Remember who had focus before the dialog opened, then move focus inside.
        let previous = StoredValue::new_local(None::<HtmlElement>);
        Effect::new(move |_| {
            let Some(panel) = panel_ref.get() else { return };
            let panel: HtmlElement = panel.into();
            previous.set_value(active_element());
            let target = focusables(&panel).into_iter().next().unwrap_or(panel);
            let _ = target.focus();
        });

        let handle = window_event_listener(leptos::ev::keydown, move |e: KeyboardEvent| {
            match e.key().as_str() {
                "Escape" if can_dismiss => {
                    e.prevent_default();
                    on_close.run(());
                }
                "Tab" => {
                    let Some(panel) = panel_ref.get_untracked() else {
                        return;
                    };
                    let panel: HtmlElement = panel.into();
                    let items = focusables(&panel);
                    let active = active_element();
                    let current = active
                        .as_ref()
                        .and_then(|a| items.iter().position(|el| el == a));
                    match wrap_focus_target(current, items.len(), e.shift_key()) {
                        Some(i) => {
                            e.prevent_default();
                            if let Some(el) = items.get(i) {
                                let _ = el.focus();
                            }
                        }
                        None if items.is_empty() => {
                            e.prevent_default();
                            let _ = panel.focus();
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        });

        on_cleanup(move || {
            handle.remove();
            if let Some(Some(el)) = previous.try_get_value() {
                // Only restore if the element is still in the page.
                if el.is_connected() {
                    let _ = el.focus();
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tab on the last element wraps to the first.
    #[test]
    fn tab_on_last_wraps_to_first() {
        assert_eq!(wrap_focus_target(Some(2), 3, false), Some(0));
    }

    /// Shift+Tab on the first element wraps to the last.
    #[test]
    fn shift_tab_on_first_wraps_to_last() {
        assert_eq!(wrap_focus_target(Some(0), 3, true), Some(2));
    }

    /// In the middle the browser's own Tab order is fine: no manual move.
    #[test]
    fn middle_elements_use_browser_default() {
        assert_eq!(wrap_focus_target(Some(1), 3, false), None);
        assert_eq!(wrap_focus_target(Some(1), 3, true), None);
    }

    /// Focus outside the dialog is pulled back in: first element for Tab, last for
    /// Shift+Tab.
    #[test]
    fn focus_outside_is_pulled_in() {
        assert_eq!(wrap_focus_target(None, 3, false), Some(0));
        assert_eq!(wrap_focus_target(None, 3, true), Some(2));
    }

    /// A single focusable element always keeps focus.
    #[test]
    fn single_element_keeps_focus() {
        assert_eq!(wrap_focus_target(Some(0), 1, false), Some(0));
        assert_eq!(wrap_focus_target(Some(0), 1, true), Some(0));
    }

    /// No focusable elements: the caller keeps focus on the panel.
    #[test]
    fn no_focusable_elements() {
        assert_eq!(wrap_focus_target(None, 0, false), None);
    }

    /// The selector covers the controls dialogs use and skips disabled ones and
    /// elements removed from the tab order.
    #[test]
    fn focusable_selector_covers_dialog_controls() {
        for part in [
            "button:not([disabled])",
            "input:not([disabled])",
            "textarea:not([disabled])",
            "a[href]",
            "[tabindex]:not([tabindex='-1'])",
        ] {
            assert!(FOCUSABLE_SELECTOR.contains(part), "missing {part}");
        }
    }

    /// Regression (VIS-1): at the 960x600 minimum window the "Run cleanup now?"
    /// dialog ran past the bottom of the window. It was mounted inside a settings
    /// card with `.glass` (`backdrop-filter`), which becomes the containing block
    /// of `position: fixed` descendants, so the overlay was centred on the card
    /// instead of the window. Modal must render its backdrop through `<Portal>`
    /// (mounted at `document.body`) so no ancestor can capture it. This reads the
    /// source because the portal only mounts in a browser; the e2e layout check
    /// covers the real placement.
    #[test]
    fn modal_backdrop_is_rendered_through_a_portal() {
        let src = include_str!("dialog.rs");
        let start = src.find("pub fn Modal(").expect("Modal not found");
        let end = src[start..]
            .find("pub fn ConfirmDialog(")
            .map_or(src.len(), |i| start + i);
        let body = &src[start..end];
        let portal_open = body
            .find("<Portal>")
            .expect("Modal must render through <Portal>");
        let backdrop = body
            .find("class=MODAL_BACKDROP_CLASS")
            .expect("Modal must use MODAL_BACKDROP_CLASS");
        let portal_close = body.find("</Portal>").expect("<Portal> must be closed");
        assert!(
            portal_open < backdrop && backdrop < portal_close,
            "the backdrop must sit inside <Portal>"
        );
    }

    /// The backdrop covers the whole window and stacks above page content.
    #[test]
    fn backdrop_class_covers_the_window() {
        for part in ["fixed", "inset-0", "z-50"] {
            assert!(
                MODAL_BACKDROP_CLASS.split_whitespace().any(|c| c == part),
                "missing {part}"
            );
        }
    }

    /// A short drag (under the threshold) springs back to where it started, so a
    /// shaky tap on the handle never closes or resizes the sheet.
    #[test]
    fn short_drag_keeps_the_snap_point() {
        for start in [SheetSnap::Half, SheetSnap::Full] {
            assert_eq!(sheet_drag_outcome(start, 0.0), SheetDrag::Snap(start));
            assert_eq!(
                sheet_drag_outcome(start, SHEET_DRAG_THRESHOLD_PX),
                SheetDrag::Snap(start)
            );
            assert_eq!(
                sheet_drag_outcome(start, -SHEET_DRAG_THRESHOLD_PX),
                SheetDrag::Snap(start)
            );
        }
    }

    /// Dragging down steps one level: full height to half, half to closed. A
    /// full-height sheet never closes in one drag, so long content isn't lost
    /// by a single swipe.
    #[test]
    fn drag_down_steps_one_level_down() {
        assert_eq!(
            sheet_drag_outcome(SheetSnap::Full, 200.0),
            SheetDrag::Snap(SheetSnap::Half)
        );
        assert_eq!(sheet_drag_outcome(SheetSnap::Half, 200.0), SheetDrag::Close);
    }

    /// Dragging up opens the sheet fully (and stays full if it already is).
    #[test]
    fn drag_up_opens_fully() {
        assert_eq!(
            sheet_drag_outcome(SheetSnap::Half, -200.0),
            SheetDrag::Snap(SheetSnap::Full)
        );
        assert_eq!(
            sheet_drag_outcome(SheetSnap::Full, -200.0),
            SheetDrag::Snap(SheetSnap::Full)
        );
    }

    /// The panel follows the finger down but never moves up past its edge.
    #[test]
    fn drag_transform_only_moves_down() {
        assert_eq!(sheet_drag_transform(42.0), "translateY(42px)");
        assert_eq!(sheet_drag_transform(-42.0), "translateY(0px)");
    }

    /// The handle button toggles between the two snap points, and each has the
    /// attribute value the phone stylesheet sizes.
    #[test]
    fn snap_toggle_and_attribute() {
        assert_eq!(SheetSnap::Half.toggled(), SheetSnap::Full);
        assert_eq!(SheetSnap::Full.toggled(), SheetSnap::Half);
        assert_eq!(SheetSnap::Half.attr(), "half");
        assert_eq!(SheetSnap::Full.attr(), "full");
    }

    /// The handle reports itself expanded only at full height, matching its
    /// label (it expands at half height and returns to half at full height).
    #[test]
    fn handle_is_expanded_only_at_full_height() {
        assert_eq!(sheet_handle_expanded(SheetSnap::Half), "false");
        assert_eq!(sheet_handle_expanded(SheetSnap::Full), "true");
    }

    /// The source of one component, from `pub fn <name>(` to the next `pub fn`
    /// or the end of the file's components.
    fn component_source(name: &str) -> &'static str {
        let src = include_str!("dialog.rs");
        let start = src
            .find(&format!("pub fn {name}("))
            .unwrap_or_else(|| panic!("{name} not found"));
        let end = src[start + 1..]
            .find("\n/// Browser-only parts")
            .map_or(src.len(), |i| start + 1 + i);
        &src[start..end]
    }

    /// The sheet gets the same focus handling as Modal: focus moves in on open
    /// and returns to the opener on close (plus the Tab trap and Escape). Both
    /// go through `install_dialog_behaviour`, which calls `dom::install` with the
    /// `theme` feature. Read from source because focus needs a browser.
    #[test]
    fn sheet_returns_focus_like_modal() {
        let sheet = component_source("Sheet");
        assert!(sheet.contains("install_dialog_behaviour(panel_ref, on_close, true)"));
        let modal = component_source("Modal");
        assert!(modal.contains("install_dialog_behaviour(panel_ref, on_close, can_dismiss)"));
        let install = include_str!("dialog.rs");
        let start = install
            .find("fn install_dialog_behaviour(")
            .expect("install_dialog_behaviour not found");
        assert!(install[start..].contains("dom::install(panel_ref, on_close, can_dismiss)"));
        // dom::install's cleanup is what restores focus.
        assert!(install.contains("if el.is_connected() {"));
    }

    /// The sheet is a labelled dialog rendered through a portal, like Modal,
    /// and its title is the required `title` prop.
    #[test]
    fn sheet_is_a_labelled_dialog_in_a_portal() {
        let sheet = component_source("Sheet");
        let portal_open = sheet.find("<Portal>").expect("Sheet must use <Portal>");
        let scrim = sheet
            .find("class=\"mob-sheet-scrim\"")
            .expect("Sheet must render the scrim");
        let portal_close = sheet.find("</Portal>").expect("<Portal> must be closed");
        assert!(portal_open < scrim && scrim < portal_close);
        for part in [
            "role=\"dialog\"",
            "aria-modal=\"true\"",
            "aria-labelledby=title_id",
            "<h3 id=heading_id",
            "title: String,",
        ] {
            assert!(sheet.contains(part), "Sheet is missing {part}");
        }
    }

    /// Title ids are distinct per dialog.
    #[test]
    fn title_ids_are_unique() {
        assert_ne!(dialog_title_id(1), dialog_title_id(2));
        assert_eq!(dialog_title_id(7), "cl-dialog-title-7");
    }
}
