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

    /// Value of the custom property `name` (e.g. `--mob-sheet-bg`) in the
    /// first `[data-theme="<theme>"]` rule of `css`, trimmed (test helper).
    fn theme_token<'a>(css: &'a str, theme: &str, name: &str) -> &'a str {
        let body = rule_body(css, &format!("[data-theme=\"{theme}\"]"))
            .unwrap_or_else(|| panic!("no {theme} theme rule"));
        body.split(';')
            // A declaration may follow a `/* ... */` comment; skip it.
            .map(|d| d.rsplit("*/").next().unwrap_or(d))
            .find_map(|d| d.trim().strip_prefix(&format!("{name}:")))
            .map(str::trim)
            .unwrap_or_else(|| panic!("{theme} theme does not set {name}"))
    }

    /// Parses an opaque `#rrggbb` colour; `None` for anything else (alpha,
    /// short forms, `rgba()`), which the opacity tests treat as a failure.
    fn opaque_hex(value: &str) -> Option<[f64; 3]> {
        let hex = value.strip_prefix('#')?;
        if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let ch = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok().map(f64::from);
        Some([ch(0)?, ch(2)?, ch(4)?])
    }

    /// Parses `rgba(r, g, b, a)` into its channels and alpha.
    fn rgba(value: &str) -> Option<([f64; 3], f64)> {
        let inner = value.strip_prefix("rgba(")?.strip_suffix(')')?;
        let parts: Vec<f64> = inner
            .split(',')
            .map(|p| p.trim().parse::<f64>())
            .collect::<Result<_, _>>()
            .ok()?;
        match parts.as_slice() {
            [r, g, b, a] => Some(([*r, *g, *b], *a)),
            _ => None,
        }
    }

    /// WCAG 2.x contrast ratio of two opaque sRGB colours (channels 0-255).
    fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
        let lum = |c: [f64; 3]| {
            let lin = |v: f64| {
                let v = v / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
        };
        let (hi, lo) = {
            let (x, y) = (lum(a), lum(b));
            if x > y { (x, y) } else { (y, x) }
        };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Minimum contrast for normal-size text (WCAG 2.x AA).
    const MIN_TEXT_CONTRAST: f64 = 4.5;

    /// The contrast helper matches known WCAG values, so the checks below
    /// measure what they claim to: black on white is 21:1, a colour on
    /// itself is 1:1, and #767676 on white is the classic 4.54:1.
    #[test]
    fn contrast_helper_matches_known_values() {
        let white = [255.0, 255.0, 255.0];
        assert!((contrast([0.0, 0.0, 0.0], white) - 21.0).abs() < 1e-9);
        assert!((contrast(white, white) - 1.0).abs() < 1e-9);
        let grey = [118.0, 118.0, 118.0];
        assert!((contrast(grey, white) - 4.54).abs() < 0.01);
    }

    /// Toast text must be readable on the opaque toast background: every
    /// tone's phone text token reaches at least 4.5:1 on its background in
    /// both themes, and the phone rule actually uses that token. The desktop
    /// tone colours did not (error 4.13:1 light / 3.56:1 dark, success
    /// 4.50:1 light / 3.91:1 dark), so the phone has its own shades.
    #[test]
    fn toast_text_reaches_aa_contrast_in_both_themes() {
        let css = include_str!("../mobile.css");
        for theme in ["light", "dark"] {
            for (tone, bg_token) in [
                ("error", "--mob-toast-error-bg"),
                ("success", "--mob-toast-success-bg"),
                ("info", "--mob-sheet-bg"),
            ] {
                let text_token = format!("--mob-toast-{tone}-text");
                let text_value = theme_token(css, theme, &text_token);
                let text = opaque_hex(text_value).unwrap_or_else(|| {
                    panic!("{theme} {text_token} must be #rrggbb, got {text_value}")
                });
                let bg = opaque_hex(theme_token(css, theme, bg_token))
                    .unwrap_or_else(|| panic!("{theme} {bg_token} is not opaque"));
                let ratio = contrast(text, bg);
                assert!(
                    ratio >= MIN_TEXT_CONTRAST,
                    "{theme} {tone} toast text {text_value} is {ratio:.2}:1"
                );
                let rule = rule_body(css, &format!(".cl-toast[data-tone=\"{tone}\"]"))
                    .unwrap_or_else(|| panic!("no phone rule for the {tone} toast"));
                assert!(
                    rule.contains(&format!("color: var({text_token});")),
                    "{rule}"
                );
            }
        }
    }

    /// The destructive button ("Stop backup" in the cancel sheet, styled by
    /// `.mob-btn-danger` in leptos_ui/input-mobile.css) has white text on red.
    /// Its tokens reach at least 4.5:1 in both themes; white on the dark
    /// theme's `--color-error` (#ef4444) was 3.76:1.
    #[test]
    fn danger_button_text_reaches_aa_contrast_in_both_themes() {
        let css = include_str!("../mobile.css");
        for theme in ["light", "dark"] {
            let bg = opaque_hex(theme_token(css, theme, "--mob-danger-bg"))
                .unwrap_or_else(|| panic!("{theme} --mob-danger-bg is not #rrggbb"));
            let text = opaque_hex(theme_token(css, theme, "--mob-danger-text"))
                .unwrap_or_else(|| panic!("{theme} --mob-danger-text is not #rrggbb"));
            let ratio = contrast(text, bg);
            assert!(ratio >= MIN_TEXT_CONTRAST, "{theme} danger is {ratio:.2}:1");
        }
    }

    /// `tint` (an `rgba()` token of `tokens.css`) mixed over the opaque `base`.
    fn mix_over(tint: &str, base: [f64; 3]) -> [f64; 3] {
        let (rgb, alpha) = rgba(tint).unwrap_or_else(|| panic!("{tint} is not rgba()"));
        let mut out = [0.0; 3];
        for i in 0..3 {
            out[i] = (rgb[i] * alpha + base[i] * (1.0 - alpha)).round();
        }
        out
    }

    /// The opaque surfaces phone text sits on in `theme`: the page
    /// (`--color-bg` from tokens.css) and a sheet (`--mob-sheet-bg`).
    fn phone_surfaces(css: &str, tokens: &str, theme: &str) -> [(&'static str, [f64; 3]); 2] {
        let page = opaque_hex(theme_token(tokens, theme, "--color-bg"))
            .unwrap_or_else(|| panic!("{theme} --color-bg is not #rrggbb"));
        let sheet = opaque_hex(theme_token(css, theme, "--mob-sheet-bg"))
            .unwrap_or_else(|| panic!("{theme} --mob-sheet-bg is not #rrggbb"));
        [("page", page), ("sheet", sheet)]
    }

    /// Walkfix 7, fix I: the status pills (report and run cards) were below
    /// 4.5:1 with the desktop tone colours on their tints (light ok 4.29,
    /// warn 4.47, error 3.97; dark error 4.35). Each phone pill text token
    /// reaches 4.5:1 on its tint mixed over the page and over a sheet, in
    /// both themes.
    #[test]
    fn status_pill_text_reaches_aa_contrast_in_both_themes() {
        let css = include_str!("../mobile.css");
        let tokens = include_str!("../tokens.css");
        for theme in ["light", "dark"] {
            for (pill, tint) in [
                ("ok", "--color-success-tint"),
                ("warn", "--color-warning-tint"),
                ("error", "--color-error-tint"),
            ] {
                let name = format!("--mob-pill-{pill}-text");
                let text = opaque_hex(theme_token(css, theme, &name))
                    .unwrap_or_else(|| panic!("{theme} {name} is not #rrggbb"));
                for (surface, base) in phone_surfaces(css, tokens, theme) {
                    let bg = mix_over(theme_token(tokens, theme, tint), base);
                    let ratio = contrast(text, bg);
                    assert!(
                        ratio >= MIN_TEXT_CONTRAST,
                        "{theme} {pill} pill on the {surface} is {ratio:.2}:1"
                    );
                }
            }
        }
    }

    /// Walkfix 7, fix I: white on the primary button was 4.47:1 in the dark
    /// theme, and primary-coloured text (banner action, current tab) was
    /// 4.0:1 on the dark page and 3.45:1 on the warning banner. The phone
    /// primary tokens reach 4.5:1: white on `--mob-primary-bg`, and
    /// `--mob-primary-text` on the page, a sheet, a card and the warning
    /// tint over the page (where the folder warning banner sits).
    #[test]
    fn primary_button_and_text_reach_aa_contrast_in_both_themes() {
        let css = include_str!("../mobile.css");
        let tokens = include_str!("../tokens.css");
        let white = [255.0, 255.0, 255.0];
        for theme in ["light", "dark"] {
            let bg = opaque_hex(theme_token(css, theme, "--mob-primary-bg"))
                .unwrap_or_else(|| panic!("{theme} --mob-primary-bg is not #rrggbb"));
            let ratio = contrast(white, bg);
            assert!(
                ratio >= MIN_TEXT_CONTRAST,
                "{theme} primary button {ratio:.2}:1"
            );

            let text = opaque_hex(theme_token(css, theme, "--mob-primary-text"))
                .unwrap_or_else(|| panic!("{theme} --mob-primary-text is not #rrggbb"));
            let [(_, page), (_, sheet)] = phone_surfaces(css, tokens, theme);
            let banner = mix_over(theme_token(tokens, theme, "--color-warning-tint"), page);
            // Fix Q: the path label (primary text) also sits on cards
            // (the card surface token over the page).
            let card = mix_over(theme_token(tokens, theme, "--color-surface"), page);
            for (surface, base) in [
                ("page", page),
                ("sheet", sheet),
                ("warning banner", banner),
                ("card", card),
            ] {
                let ratio = contrast(text, base);
                assert!(
                    ratio >= MIN_TEXT_CONTRAST,
                    "{theme} primary text on the {surface} is {ratio:.2}:1"
                );
            }
        }
        let tab = rule_body(css, ".mob-tab[aria-current=\"page\"]").expect("current tab rule");
        assert!(tab.contains("color: var(--mob-primary-text);"), "{tab}");
    }

    /// Walkfix 7, fix I: the toast's dismiss cross is `opacity-70` in the
    /// shared component, which drops it below its tone's text contrast. The
    /// phone stylesheet puts it back at full strength (the tone colours are
    /// checked above); the component still renders that button.
    #[test]
    fn toast_dismiss_cross_is_full_strength_on_the_phone() {
        let css = include_str!("../mobile.css");
        let display = include_str!("display.rs");
        assert!(display.contains("aria-label=\"Dismiss\""));
        let rule = rule_body(css, ".cl-toast button[aria-label=\"Dismiss\"]")
            .expect("phone rule for the toast dismiss button");
        assert!(rule.contains("opacity: 1;"), "{rule}");
    }

    /// Phone toasts must be opaque: over a list or a sheet the desktop's glass
    /// toast let the content behind it show through. Each tone's background
    /// token is a plain `#rrggbb` in both themes, and it is exactly that
    /// tone's tint from `tokens.css` mixed over the opaque sheet colour, so a
    /// change to a tint can't leave the phone colour stale. The info tone uses
    /// the sheet colour itself.
    #[test]
    fn toast_backgrounds_are_opaque_tint_mixes_in_both_themes() {
        let css = include_str!("../mobile.css");
        let tokens = include_str!("../tokens.css");
        for theme in ["light", "dark"] {
            let base = opaque_hex(theme_token(css, theme, "--mob-sheet-bg"))
                .unwrap_or_else(|| panic!("{theme} sheet colour is not opaque"));
            for (tone, tint) in [
                ("error", "--color-error-tint"),
                ("success", "--color-success-tint"),
            ] {
                let name = format!("--mob-toast-{tone}-bg");
                let value = theme_token(css, theme, &name);
                let got = opaque_hex(value).unwrap_or_else(|| {
                    panic!("{theme} {name} must be an opaque #rrggbb colour, got {value}")
                });
                let (rgb, alpha) = rgba(theme_token(tokens, theme, tint))
                    .unwrap_or_else(|| panic!("{theme} {tint} is not rgba()"));
                for i in 0..3 {
                    let want = (rgb[i] * alpha + base[i] * (1.0 - alpha)).round();
                    assert_eq!(got[i], want, "{theme} {name} channel {i}: {value}");
                }
                let rule = rule_body(css, &format!(".cl-toast[data-tone=\"{tone}\"]"))
                    .unwrap_or_else(|| panic!("no phone rule for the {tone} toast"));
                assert!(
                    rule.contains(&format!("background: var({name});")),
                    "{rule}"
                );
            }
        }
        let info = rule_body(css, ".cl-toast[data-tone=\"info\"]").expect("info toast rule");
        assert!(info.contains("background: var(--mob-sheet-bg);"), "{info}");
    }

    /// The toast hooks the phone stylesheet relies on exist in the shared
    /// component and are styled here. (The class-coverage test above only
    /// scans `mob-` classes, so the `cl-toast` hooks are checked separately.)
    #[test]
    fn toast_hooks_are_in_the_component_and_styled() {
        let css = include_str!("../mobile.css");
        let display = include_str!("display.rs");
        for class in ["cl-toast-stack", "cl-toast"] {
            assert!(
                display.contains(&format!("\"{class} ")),
                "{class} not in display.rs"
            );
            assert!(css.contains(&format!(".{class}")), "{class} not styled");
        }
        assert!(display.contains("data-tone=toast_tone_name(t.tone)"));
        let stack = rule_body(css, ".cl-toast-stack").expect("toast stack rule");
        // Above the tab bar and home indicator, or the keyboard if taller.
        for token in ["--mob-kb", "--mob-bar-h", "--mob-safe-bottom"] {
            assert!(stack.contains(token), "toast stack ignores {token}");
        }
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
