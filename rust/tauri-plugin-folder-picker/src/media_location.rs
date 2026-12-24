//! The photo-location permission (`ACCESS_MEDIA_LOCATION`, Android 10+).
//!
//! Android removes the place a photo was taken (EXIF GPS) from photos an app
//! reads unless the app holds this permission. The Kotlin side only reports
//! raw facts ([`MediaLocationReply`]); [`media_location_state`] turns them into
//! the state the app shows, so the rule is tested on the host.

use serde::{Deserialize, Serialize};

/// First Android API level with `ACCESS_MEDIA_LOCATION` (Android 10).
pub const MEDIA_LOCATION_MIN_SDK: u32 = 29;

/// What the Kotlin `mediaLocationStatus` / `requestMediaLocation` reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaLocationReply {
    /// `Build.VERSION.SDK_INT`.
    pub sdk: u32,
    /// The permission is granted.
    pub granted: bool,
    /// The app has asked for it before (remembered by the plugin).
    #[serde(default)]
    pub asked: bool,
    /// Android would show a rationale: refused once, may be asked again.
    #[serde(default)]
    pub rationale: bool,
}

/// The photo-location permission as the app sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaLocationState {
    /// Granted: photo locations are kept.
    Granted,
    /// Never asked yet: the Photos & videos sheet asks once.
    NotAsked,
    /// Refused, Android would still show the dialog again.
    Denied,
    /// Refused for good (or Android did not show the dialog): only the
    /// app's settings page can change it.
    Blocked,
    /// Below Android 10 (no such permission; locations are not removed),
    /// iOS and desktop.
    NotApplicable,
}

/// The status the app command returns: the state and, on Android, the API
/// level (for the UI rule and the logs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaLocationStatus {
    pub state: MediaLocationState,
    /// `None` off Android.
    pub sdk: Option<u32>,
}

impl MediaLocationStatus {
    /// The status off Android: nothing to ask.
    pub fn not_applicable() -> Self {
        Self {
            state: MediaLocationState::NotApplicable,
            sdk: None,
        }
    }
}

/// Turns the Kotlin reply into a state. Below Android 10 there is nothing to
/// grant; a grant wins over everything; an app that never asked may ask;
/// after a refusal Android either still offers the dialog (`rationale`,
/// denied) or no longer does (blocked).
pub fn media_location_state(reply: MediaLocationReply) -> MediaLocationState {
    if reply.sdk < MEDIA_LOCATION_MIN_SDK {
        MediaLocationState::NotApplicable
    } else if reply.granted {
        MediaLocationState::Granted
    } else if !reply.asked {
        MediaLocationState::NotAsked
    } else if reply.rationale {
        MediaLocationState::Denied
    } else {
        MediaLocationState::Blocked
    }
}

/// The app command's answer for a Kotlin reply.
pub fn media_location_status(reply: MediaLocationReply) -> MediaLocationStatus {
    MediaLocationStatus {
        state: media_location_state(reply),
        sdk: Some(reply.sdk),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reply with the given facts.
    fn reply(sdk: u32, granted: bool, asked: bool, rationale: bool) -> MediaLocationReply {
        MediaLocationReply {
            sdk,
            granted,
            asked,
            rationale,
        }
    }

    /// Android 9 has no such permission, whatever the other facts say.
    #[test]
    fn below_android_10_is_not_applicable() {
        assert_eq!(
            media_location_state(reply(28, false, true, false)),
            MediaLocationState::NotApplicable
        );
        assert_eq!(
            media_location_state(reply(29, false, false, false)),
            MediaLocationState::NotAsked
        );
    }

    /// A grant wins, even if the app asked before.
    #[test]
    fn granted_wins() {
        assert_eq!(
            media_location_state(reply(34, true, true, false)),
            MediaLocationState::Granted
        );
        assert_eq!(
            media_location_state(reply(34, true, false, false)),
            MediaLocationState::Granted
        );
    }

    /// Never asked: the app may ask (once).
    #[test]
    fn never_asked_is_not_asked() {
        assert_eq!(
            media_location_state(reply(33, false, false, false)),
            MediaLocationState::NotAsked
        );
    }

    /// After a refusal: denied while Android still offers the dialog,
    /// blocked once it no longer does (or never showed it).
    #[test]
    fn refusals_are_denied_or_blocked() {
        assert_eq!(
            media_location_state(reply(34, false, true, true)),
            MediaLocationState::Denied
        );
        assert_eq!(
            media_location_state(reply(34, false, true, false)),
            MediaLocationState::Blocked
        );
    }

    /// The Kotlin reply decodes (missing flags are false), and the status
    /// has the wire form the UI mirrors: `{"state":"not_asked","sdk":34}`.
    #[test]
    fn wire_forms() {
        let r: MediaLocationReply =
            serde_json::from_str(r#"{"sdk":34,"granted":false}"#).expect("decodes");
        assert_eq!(r, reply(34, false, false, false));
        let status = media_location_status(r);
        assert_eq!(
            serde_json::to_string(&status).expect("encodes"),
            r#"{"state":"not_asked","sdk":34}"#
        );
        assert_eq!(
            serde_json::to_string(&MediaLocationStatus::not_applicable()).expect("encodes"),
            r#"{"state":"not_applicable","sdk":null}"#
        );
    }
}
