//! Building blocks of the phone shell: the bottom tab bar, list rows and the
//! segmented control. The bottom sheet lives with the other dialogs in
//! [`crate::dialog::Sheet`].
//!
//! These components use semantic `mob-*` classes rather than Tailwind
//! utilities. Their look is defined in `shared_ui/mobile.css`, which only the
//! phone stylesheet (`leptos_ui/input-mobile.css`) includes, so adding them
//! leaves the desktop stylesheet byte-for-byte unchanged.

use leptos::prelude::*;

/// One entry of the bottom [`TabBar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabItem {
    /// Visible label under the glyph, e.g. "Files".
    pub label: &'static str,
    /// Short glyph shown above the label. Decorative: hidden from screen
    /// readers, which read the label.
    pub glyph: &'static str,
    /// `data-testid` of the tab button.
    pub testid: &'static str,
}

/// Value of `aria-current` for a tab or list entry: `"page"` on the active one,
/// absent otherwise (Leptos drops an attribute whose value is `None`).
pub fn aria_current(active: bool) -> Option<&'static str> {
    active.then_some("page")
}

/// Bottom tab bar of the phone shell. Tapping a tab calls `on_select` with its
/// index, including the active tab: the shell treats a second tap as "back to
/// the top of this tab".
#[component]
pub fn TabBar(
    /// Tabs, left to right.
    items: Vec<TabItem>,
    /// Index of the active tab.
    #[prop(into)]
    active: Signal<usize>,
    /// Called with the index of the tapped tab.
    on_select: Callback<usize>,
) -> impl IntoView {
    view! {
        // proposed copy: the landmark name screen readers announce.
        <nav class="mob-tabbar" aria-label="Main" data-testid="tab-bar">
            {items
                .into_iter()
                .enumerate()
                .map(|(i, item)| {
                    view! {
                        <button
                            type="button"
                            class="mob-tab"
                            data-testid=item.testid
                            aria-current=move || aria_current(active.get() == i)
                            on:click=move |_| on_select.run(i)
                        >
                            <span class="mob-tab-glyph" aria-hidden="true">{item.glyph}</span>
                            <span class="mob-tab-label">{item.label}</span>
                        </button>
                    }
                })
                .collect_view()}
        </nav>
    }
}

/// Class of a [`ListRow`]: settings-style rows are taller (56 px) than
/// ordinary list rows (52 px), as in the phone wireframes.
pub fn list_row_class(tall: bool) -> &'static str {
    if tall {
        "mob-row mob-row-tall"
    } else {
        "mob-row"
    }
}

/// One row of a phone list. With `on_select` it is a button (and shows a
/// chevron when `chevron` is set); without it, plain text.
#[component]
pub fn ListRow(
    /// Main text of the row.
    #[prop(into)]
    label: String,
    /// Secondary text under the label.
    #[prop(optional, into)]
    detail: Option<String>,
    /// Show a trailing chevron: the row opens another screen.
    #[prop(optional)]
    chevron: bool,
    /// Use the taller settings row height.
    #[prop(optional)]
    tall: bool,
    /// `data-testid` of the row.
    #[prop(optional)]
    testid: &'static str,
    /// Called when the row is tapped. `None` makes the row non-interactive.
    #[prop(optional)]
    on_select: Option<Callback<()>>,
) -> impl IntoView {
    let class = list_row_class(tall);
    let text = view! {
        <span class="mob-row-text">
            <span class="mob-row-label">{label}</span>
            {detail.map(|d| view! { <span class="mob-row-detail">{d}</span> })}
        </span>
    };
    match on_select {
        Some(on_select) => view! {
            <button
                type="button"
                class=class
                data-testid=testid
                on:click=move |_| on_select.run(())
            >
                {text}
                {chevron.then(|| view! { <span class="mob-row-chevron" aria-hidden="true">"›"</span> })}
            </button>
        }
        .into_any(),
        None => view! { <div class=class data-testid=testid>{text}</div> }.into_any(),
    }
}

/// Segmented control: a row of mutually exclusive options that switch the
/// content below it (for example "Folders | Backup reports | Restore reports").
/// Exposed as a tab list, which is what it is for screen readers.
#[component]
pub fn SegmentedControl(
    /// Accessible name of the control.
    label: &'static str,
    /// Option labels, left to right.
    options: Vec<&'static str>,
    /// Index of the selected option.
    #[prop(into)]
    selected: Signal<usize>,
    /// Called with the index of the tapped option.
    on_select: Callback<usize>,
) -> impl IntoView {
    view! {
        <div class="mob-seg" role="tablist" aria-label=label data-testid="segmented-control">
            {options
                .into_iter()
                .enumerate()
                .map(|(i, option)| {
                    view! {
                        <button
                            type="button"
                            role="tab"
                            class="mob-seg-item"
                            aria-selected=move || if selected.get() == i { "true" } else { "false" }
                            on:click=move |_| on_select.run(i)
                        >
                            {option}
                        </button>
                    }
                })
                .collect_view()}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the active entry carries `aria-current="page"`; the others carry no
    /// attribute at all (not `"false"`), which is what screen readers expect.
    #[test]
    fn aria_current_marks_only_the_active_entry() {
        assert_eq!(aria_current(true), Some("page"));
        assert_eq!(aria_current(false), None);
    }

    /// Settings rows add the tall modifier on top of the base row class, so
    /// both share padding, borders and text styles.
    #[test]
    fn tall_rows_extend_the_base_row() {
        assert_eq!(list_row_class(false), "mob-row");
        assert_eq!(list_row_class(true), "mob-row mob-row-tall");
    }

    /// Every class these components use is styled in `mobile.css`, so a renamed
    /// class can't silently leave a component unstyled.
    #[test]
    fn every_component_class_is_styled() {
        let css = include_str!("../mobile.css");
        let src = include_str!("mobile.rs");
        let dialog = include_str!("dialog.rs");
        let mut classes: Vec<&str> = Vec::new();
        for text in [src, dialog] {
            for (i, _) in text.match_indices("mob-") {
                // `--mob-*` names are CSS custom properties, not classes.
                if text[..i].ends_with("--") {
                    continue;
                }
                let end = text[i..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                    .map_or(text.len(), |e| i + e);
                let class = &text[i..end];
                if class.len() > "mob-".len() && !classes.contains(&class) {
                    classes.push(class);
                }
            }
        }
        assert!(classes.contains(&"mob-tabbar"), "scanner found {classes:?}");
        for class in classes {
            assert!(
                css.contains(&format!(".{class}")),
                "{class} is not styled in mobile.css"
            );
        }
    }

    /// Returns the declarations of the first rule whose selector is exactly
    /// `selector` in `css` (test helper; mobile.css has no nested rules).
    fn rule_body<'a>(css: &'a str, selector: &str) -> Option<&'a str> {
        let head = format!("\n{selector} {{");
        let start = css.find(&head)? + head.len();
        let end = css[start..].find('}')? + start;
        Some(&css[start..end])
    }

    /// Bottom sheets cover the page, so their background must be opaque in
    /// both themes. They once used the desktop's translucent `--color-surface`
    /// and the screen behind "Stop this backup?" showed through. The sheet now
    /// reads `--mob-sheet-bg`, which each theme sets to a plain `#rrggbb`
    /// colour (no alpha channel, so it can't be see-through).
    #[test]
    fn sheet_background_is_opaque_in_both_themes() {
        let css = include_str!("../mobile.css");
        let sheet = rule_body(css, ".mob-sheet").expect(".mob-sheet rule");
        assert!(
            sheet.contains("background: var(--mob-sheet-bg);"),
            ".mob-sheet must use the opaque sheet token, got: {sheet}"
        );
        assert!(
            !sheet.contains("--color-surface"),
            ".mob-sheet must not use the translucent surface token"
        );
        for theme in ["light", "dark"] {
            let body = rule_body(css, &format!("[data-theme=\"{theme}\"]"))
                .unwrap_or_else(|| panic!("mobile.css has no {theme} theme rule"));
            let value = body
                .split(';')
                .find_map(|d| d.trim().strip_prefix("--mob-sheet-bg:"))
                .map(str::trim)
                .unwrap_or_else(|| panic!("{theme} theme does not set --mob-sheet-bg"));
            let hex = value.strip_prefix('#').unwrap_or("");
            assert!(
                hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()),
                "{theme} --mob-sheet-bg must be an opaque #rrggbb colour, got {value}"
            );
        }
    }
}
