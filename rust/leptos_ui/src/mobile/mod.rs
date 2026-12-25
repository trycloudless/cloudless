//! The phone shell: what the Android and iOS apps show once the user is signed in.
//!
//! Compiled only with the `mobile` feature, which the phone frontend build
//! (`dist-mobile`, see `index.mobile.html`) turns on. The desktop build never
//! enables it, so nothing here can change the desktop app.
//!
//! The shell replaces the desktop sidebar layout (`MainLayout`) with four bottom
//! tabs. The phases before it (sign-in, verification, policies, unlock) have
//! their own phone screens in `screens::auth`, built on the frame in [`flow`].

pub mod backups_store;
pub mod biometric_offer;
pub mod copy;
pub mod diagnostics;
pub mod edge_swipe;
pub mod files_model;
pub mod files_store;
pub mod flow;
pub mod flow_back;
pub mod folder_access;
pub mod folder_access_sheet;
pub mod folder_readable;
pub mod history;
pub mod keep_awake;
pub mod media_location;
pub mod media_location_watch;
pub mod nav;
pub mod path_label;
pub mod photos_preset;
pub mod restore_model;
pub mod reveal;
pub mod run_outcome;
pub mod run_seams;
pub mod screens;
pub mod shell;
pub mod viewport;

pub use shell::MobileShell;

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    /// Every `.rs` file under `dir`, recursively.
    fn rust_files(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let Ok(entries) = fs::read_dir(dir) else {
            return out;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(rust_files(&path));
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
        out
    }

    /// Walkfix 7, fix C: while the keyboard is open the form's secondary
    /// links and hints hide.
    #[test]
    fn keyboard_open_hides_the_secondary_form_links() {
        // Walk finding F-1: with the keyboard up the form has about 220 pt,
        // so the links and hints under the pinned primary button and the
        // body links marked `mob-kb-hide` hide while `data-kb="open"`.
        let css = include_str!("../../input-mobile.css");
        let start = css
            .find(r#"html[data-kb="open"] .mob-flow-actions > .mob-btn-link"#)
            .expect("the keyboard-open rule exists");
        let rule = &css[start..start + css[start..].find('}').expect("rule ends")];
        for sel in [
            ".mob-flow-actions > .mob-btn-link",
            ".mob-flow-actions > .mob-hint",
            ".mob-screen-actions > .mob-btn-link",
            ".mob-screen-actions > .mob-hint",
            ".mob-kb-hide",
        ] {
            assert!(
                rule.contains(&format!(r#"html[data-kb="open"] {sel}"#)),
                "{sel}"
            );
        }
        assert!(rule.contains("display: none"));
        // The attribute name and value are the ones viewport.rs writes.
        assert_eq!(super::viewport::KB_OPEN_ATTR, "data-kb");
        assert_eq!(super::viewport::KB_OPEN_VALUE, "open");
        // The body links named in the finding carry the marker class.
        const MARKER: &str = concat!("mob-", "kb-hide");
        let sign_in = include_str!("screens/auth/sign_in.rs");
        let unlock = include_str!("screens/auth/unlock.rs");
        // The line before each link's test id holds its class list.
        let class_before = |src: &str, testid: &str| -> String {
            let at = src.find(testid).expect("the link exists");
            src[..at]
                .lines()
                .last()
                .map(str::to_owned)
                .unwrap_or_default()
                + src[..at].lines().rev().nth(1).unwrap_or_default()
        };
        for (src, testid) in [
            (sign_in, "mobile-forgot-link"),
            (unlock, "mobile-use-recovery-key"),
            (unlock, "mobile-other-account"),
        ] {
            assert!(class_before(src, testid).contains(MARKER), "{testid}");
        }
    }

    /// Walkfix 7, fix I: the phone text that was under 4.5:1 now reads the
    /// phone tokens whose contrast `shared_ui/src/mobile.rs` checks (the
    /// pills, the primary button and pressed chip, the banner action and
    /// primary glyphs), not the desktop tone colours.
    #[test]
    fn low_contrast_phone_rules_use_the_checked_tokens() {
        let css = include_str!("../../input-mobile.css");
        let body = |selector: &str| {
            let head = format!("\n{selector} {{");
            let start = css
                .find(&head)
                .unwrap_or_else(|| panic!("no rule {selector}"))
                + head.len();
            let end = css[start..].find('}').map_or(css.len(), |e| e + start);
            css[start..end].to_string()
        };
        for (selector, want) in [
            (".mob-pill-ok", "color: var(--mob-pill-ok-text);"),
            (".mob-pill-warn", "color: var(--mob-pill-warn-text);"),
            (".mob-pill-error", "color: var(--mob-pill-error-text);"),
            (".mob-btn-primary", "background: var(--mob-primary-bg);"),
            (
                ".mob-chip[aria-pressed=\"true\"]",
                "background: var(--mob-primary-bg);",
            ),
            (".mob-banner-action", "color: var(--mob-primary-text);"),
            (".mob-card-action", "color: var(--mob-primary-text);"),
            (".mob-icon-btn", "color: var(--mob-primary-text);"),
        ] {
            let rule = body(selector);
            assert!(rule.contains(want), "{selector}: {rule}");
        }
        // No phone rule paints text in a desktop tone colour any more.
        for desktop in [
            "color: var(--color-primary);",
            "color: var(--color-warning);",
            "color: var(--color-error);",
        ] {
            assert!(
                !css.contains(desktop),
                "input-mobile.css still has {desktop}"
            );
        }
    }

    /// Every `mob-*` class the phone shell uses is styled in the phone
    /// stylesheet (`input-mobile.css`) or the shared phone styles
    /// (`shared_ui/mobile.css`), so a typo can't leave a screen unstyled.
    #[test]
    fn every_shell_class_is_styled() {
        let css = format!(
            "{}{}",
            include_str!("../../input-mobile.css"),
            include_str!("../../../shared_ui/mobile.css")
        );
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/mobile");
        let mut checked = 0;
        for file in rust_files(&dir) {
            let Ok(src) = fs::read_to_string(&file) else {
                panic!("can't read {}", file.display());
            };
            for (i, _) in src.match_indices("\"mob-") {
                let rest = &src[i + 1..];
                let end = rest.find('"').unwrap_or(rest.len());
                for class in rest[..end].split_whitespace() {
                    checked += 1;
                    assert!(
                        css.contains(&format!(".{class}")),
                        "{class} (in {}) is not styled",
                        file.display()
                    );
                }
            }
        }
        assert!(
            checked > 10,
            "only {checked} classes found: is the scanner broken?"
        );
    }
}
