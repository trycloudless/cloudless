//! Root component of the phone shell.

use leptos::prelude::*;

use crate::state::SessionSignal;

/// Value for the `data-platform` attribute on `<html>`, from the platform
/// string the Rust side reports (`get_platform`, i.e. `std::env::consts::OS`).
///
/// Only `"android"` and `"ios"` map to a value; anything else returns `None` and
/// the attribute is left as the page set it. The phone shell sets the attribute
/// from the real platform because the desktop page guesses it from the user
/// agent, which calls every Mac "ios" (decision D7: fix it in the phone shell
/// only, so the desktop stays unchanged).
pub fn platform_attr(platform: &str) -> Option<&'static str> {
    match platform {
        "android" => Some("android"),
        "ios" => Some("ios"),
        _ => None,
    }
}

/// Root of the signed-in phone app. Rendered by `App` in place of `MainLayout`
/// when the `mobile` feature is on.
#[component]
pub fn MobileShell() -> impl IntoView {
    let (session, _) = use_context::<SessionSignal>().unwrap();

    // Publish the real platform for the platform token overrides in tokens.css.
    Effect::new(move |_| {
        let platform = session.with(|s| platform_attr(&s.device_platform));
        let Some(value) = platform else { return };
        if let Some(root) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.document_element())
            && let Err(e) = root.set_attribute("data-platform", value)
        {
            leptos::logging::error!("Couldn't set the platform attribute: {e:?}");
        }
    });

    view! {
        <div class="mob-shell" data-testid="mobile-shell"></div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two phone platforms map to the attribute values tokens.css styles.
    #[test]
    fn phone_platforms_map_to_their_attribute() {
        assert_eq!(platform_attr("android"), Some("android"));
        assert_eq!(platform_attr("ios"), Some("ios"));
    }

    /// Desktop platforms (and an empty string before `get_platform` answers)
    /// leave the attribute alone instead of guessing.
    #[test]
    fn other_platforms_leave_the_attribute_alone() {
        for p in ["macos", "windows", "linux", ""] {
            assert_eq!(platform_attr(p), None, "{p}");
        }
    }
}
