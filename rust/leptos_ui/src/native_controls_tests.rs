//! Native form controls in the dark theme.
//!
//! The app's theme is `data-theme` on `<html>` (see `shared_ui::theme`), not the
//! OS theme. Native controls such as `<select>` follow `color-scheme`, so
//! without it a dark app on a light (or default) OS theme gets a light native
//! select with light token text on it: near-invisible text. This was seen in
//! the Linux build (WebKitGTK) on Settings > Backups and Settings > Retention.
//!
//! These tests pin the fix:
//! 1. `input.css` sets `color-scheme` for both themes.
//! 2. `input.css` gives `select` and its options token colours.
//! 3. Every `<select` in the UI source sets a `bg-*` and a `text-text-primary`
//!    class, so none relies on the native default colours.

use std::fs;
use std::path::{Path, PathBuf};

/// The app stylesheet, read at compile time so the test checks the real file.
const INPUT_CSS: &str = include_str!("../input.css");

/// Declarations of the first `selector { ... }` rule in `css`, as trimmed
/// `name: value` pairs. `None` when the selector has no rule. Comments in the
/// body are dropped. Enough for the flat rules in `input.css`.
fn rule_decls(css: &str, selector: &str) -> Option<Vec<(String, String)>> {
    let needle = format!("{selector} {{");
    let start = css.find(&needle)? + needle.len();
    let end = start + css[start..].find('}')?;
    let mut body = css[start..end].to_string();
    while let (Some(a), Some(b)) = (body.find("/*"), body.find("*/")) {
        if b < a {
            break;
        }
        body.replace_range(a..b + 2, "");
    }
    Some(
        body.split(';')
            .filter_map(|d| d.split_once(':'))
            .map(|(n, v)| (n.trim().to_string(), v.trim().to_string()))
            .collect(),
    )
}

/// Value of `name` in a rule's declarations.
fn decl<'a>(decls: &'a [(String, String)], name: &str) -> Option<&'a str> {
    decls
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// Both themes declare the matching `color-scheme`, so native controls (select,
/// scrollbars, date pickers) are drawn for the app's theme, not the OS theme.
#[test]
fn both_themes_declare_color_scheme() {
    for theme in ["light", "dark"] {
        let decls = rule_decls(INPUT_CSS, &format!("[data-theme=\"{theme}\"]"))
            .unwrap_or_else(|| panic!("input.css has no [data-theme=\"{theme}\"] rule"));
        assert_eq!(
            decl(&decls, "color-scheme"),
            Some(theme),
            "[data-theme=\"{theme}\"] must set color-scheme: {theme}"
        );
    }
}

/// The closed select and its options use the theme tokens, never the native
/// default colours. Options get an opaque surface: the open list has no card
/// behind it, so the translucent input colour would not do.
#[test]
fn select_and_options_use_theme_tokens() {
    let select = rule_decls(INPUT_CSS, "select").expect("input.css has a select rule");
    assert_eq!(
        decl(&select, "background-color"),
        Some("var(--color-input)")
    );
    assert_eq!(decl(&select, "color"), Some("var(--color-text-primary)"));

    let option = rule_decls(INPUT_CSS, "select option,\n    select optgroup")
        .expect("input.css has a select option, select optgroup rule");
    assert_eq!(
        decl(&option, "background-color"),
        Some("var(--color-surface-elevated)")
    );
    assert_eq!(decl(&option, "color"), Some("var(--color-text-primary)"));
}

/// Recursively list the `.rs` files under `dir`, sorted. Panics on a bad path
/// so the scan can't pass by reading nothing.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            out.extend(rust_files(&path));
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// The class string of the `<select` tag starting at `start` in `code`: the
/// quoted literal, or, for `class=ident`, the literal bound by
/// `let ident = "..."` in the same file. `None` when there is no class.
fn select_class(code: &str, start: usize) -> Option<String> {
    let tag_end = start + code[start..].find('>')?;
    let tag = &code[start..tag_end];
    let at = tag.find("class=")? + "class=".len();
    let rest = &tag[at..];
    if let Some(lit) = rest.strip_prefix('"') {
        return lit.find('"').map(|e| lit[..e].to_string());
    }
    let ident: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let binding = format!("let {ident} = \"");
    let from = code.find(&binding)? + binding.len();
    code[from..]
        .find('"')
        .map(|e| code[from..from + e].to_string())
}

/// Whether a class string sets both a background and the primary text colour.
fn has_explicit_colours(class: &str) -> bool {
    let classes: Vec<&str> = class.split_whitespace().collect();
    classes.iter().any(|c| c.starts_with("bg-")) && classes.contains(&"text-text-primary")
}

/// Every `<select` in leptos_ui and shared_ui sets its background and text
/// colour with token classes. Lists every offender as `file: class`.
#[test]
fn every_select_sets_background_and_text_colour() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut seen = 0;
    let mut offenders = Vec::new();
    for dir in [root.join("src"), root.join("../shared_ui/src")] {
        for path in rust_files(&dir) {
            // Test files quote `<select` in docs and samples; only UI code counts.
            if path.to_string_lossy().ends_with("_tests.rs") {
                continue;
            }
            let code = fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            for (start, _) in code.match_indices("<select") {
                seen += 1;
                let class = select_class(&code, start).unwrap_or_default();
                if !has_explicit_colours(&class) {
                    offenders.push(format!("{}: {class:?}", path.display()));
                }
            }
        }
    }
    assert!(
        seen > 0,
        "found no <select in the UI source; is the path right?"
    );
    assert!(
        offenders.is_empty(),
        "<select without bg-* and text-text-primary:\n{}",
        offenders.join("\n")
    );
}

/// The helpers read literal and `let`-bound class strings and the colour check
/// needs both classes.
#[test]
fn select_class_helpers() {
    let lit = r#"<select class="bg-input text-text-primary" on:change=f>"#;
    assert_eq!(
        select_class(lit, 0).as_deref(),
        Some("bg-input text-text-primary")
    );

    let bound = "let cls = \"bg-input text-sm\";\n<select class=cls\n>";
    let at = bound.find("<select").expect("tag in sample");
    assert_eq!(select_class(bound, at).as_deref(), Some("bg-input text-sm"));

    assert_eq!(select_class("<select id=\"x\">", 0), None);
    assert!(has_explicit_colours("w-full bg-input text-text-primary"));
    assert!(!has_explicit_colours("w-full bg-input text-sm"));
    assert!(!has_explicit_colours("text-text-primary"));
}
