//! The platform name the app reports to the frontend (`get_platform`).
//!
//! Normal builds return `std::env::consts::OS` and nothing else. Builds with the
//! `e2e` feature (functional tests only, never shipped) also read
//! [`E2E_PLATFORM_ENV`]: when it is set to `android` or `ios`, that value is
//! reported instead, so the phone shell can be driven by the desktop test
//! runner. Any other value is ignored, so a typo can't make the app claim an
//! unknown platform.

/// Environment variable that overrides the reported platform in `e2e` builds
/// only. Ignored by every other build.
pub const E2E_PLATFORM_ENV: &str = "CLOUDLESS_E2E_PLATFORM";

/// Platforms the override may report. Desktop platforms are not accepted:
/// a desktop test run already reports its real platform.
#[cfg(any(feature = "e2e", test))]
const OVERRIDABLE_PLATFORMS: [&str; 2] = ["android", "ios"];

/// The platform name for this build: the e2e override when it applies, or
/// the real OS name.
pub fn current() -> String {
    #[cfg(feature = "e2e")]
    if let Some(platform) = e2e_override(std::env::var(E2E_PLATFORM_ENV).ok()) {
        tracing::warn!("Reporting platform {platform} from {E2E_PLATFORM_ENV} (e2e build)");
        return platform;
    }
    std::env::consts::OS.to_string()
}

/// The override for a raw env value: the trimmed, lower-cased value when it is
/// one of [`OVERRIDABLE_PLATFORMS`], or `None` (unset, blank or unknown means
/// "report the real platform").
#[cfg(any(feature = "e2e", test))]
fn e2e_override(raw: Option<String>) -> Option<String> {
    raw.map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| OVERRIDABLE_PLATFORMS.contains(&v.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An unset variable never overrides the real platform.
    #[test]
    fn unset_variable_is_no_override() {
        assert_eq!(e2e_override(None), None);
    }

    /// Blank values behave like an unset variable.
    #[test]
    fn blank_variable_is_no_override() {
        assert_eq!(e2e_override(Some(String::new())), None);
        assert_eq!(e2e_override(Some("  ".to_string())), None);
    }

    /// The two phone platforms are accepted, trimmed and lower-cased.
    #[test]
    fn phone_platforms_are_accepted() {
        assert_eq!(
            e2e_override(Some(" Android\n".to_string())),
            Some("android".to_string())
        );
        assert_eq!(
            e2e_override(Some("ios".to_string())),
            Some("ios".to_string())
        );
    }

    /// Unknown or desktop values are ignored rather than reported, so the
    /// frontend never sees a platform name it doesn't handle.
    #[test]
    fn other_values_are_ignored() {
        for raw in ["macos", "windows", "linux", "iphone", "android-tablet"] {
            assert_eq!(e2e_override(Some(raw.to_string())), None, "{raw}");
        }
    }

    /// Builds without the `e2e` feature ignore the variable entirely and
    /// report the real OS.
    #[cfg(not(feature = "e2e"))]
    #[test]
    fn non_e2e_build_reports_the_real_os() {
        assert_eq!(current(), std::env::consts::OS);
    }
}
