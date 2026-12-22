//! Seams for the device features of Back up now (wireframe 25): the network
//! type (the mobile-data warning) and keep-awake (the "keep the screen on"
//! switch).
//!
//! The native side lives in the device plugin (plan §3, A4 and A6) and is
//! reached through the `get_network_type` and `set_keep_awake` commands. A
//! failed call gives the safe answer: the network type is unknown, so no
//! warning is shown, and a failed keep-awake call is logged and otherwise
//! ignored. The decisions themselves are pure functions so unit tests can
//! drive every branch with a mocked probe result.

use leptos::task::spawn_local;

use crate::components::common::{is_mobile_platform, tauri_invoke, tauri_invoke_no_args};

/// What the phone is connected through, as far as the app can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkType {
    /// The probe failed, answered "other"/"none", or is not available.
    Unknown,
    /// Wi-Fi or Ethernet: no warning.
    Wifi,
    /// Mobile data only: warn before starting.
    Cellular,
}

/// Reads the native probe's answer (`"wifi"`, `"ethernet"`, `"cellular"`).
/// Anything else is [`NetworkType::Unknown`], so an unexpected answer never
/// blocks or warns by mistake.
pub fn parse_network_type(raw: &str) -> NetworkType {
    match raw.trim().to_ascii_lowercase().as_str() {
        "wifi" | "ethernet" => NetworkType::Wifi,
        "cellular" => NetworkType::Cellular,
        _ => NetworkType::Unknown,
    }
}

/// The phone's current network type, asked from the `get_network_type`
/// command. A failed call is logged and answers [`NetworkType::Unknown`], so
/// the warning never appears by mistake and never blocks a backup.
pub async fn network_type() -> NetworkType {
    match tauri_invoke_no_args::<String>("get_network_type").await {
        Ok(raw) => parse_network_type(&raw),
        Err(e) => {
            leptos::logging::warn!("network type probe failed: {e}");
            NetworkType::Unknown
        }
    }
}

/// What tapping "Back up now" does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartGate {
    /// Start the backup straight away.
    Start,
    /// Ask first: the phone is on mobile data only. The warning only
    /// informs; Continue starts the backup.
    WarnMobileData,
}

/// Decides [`StartGate`] from the probe's result (`Ok(raw answer)` or
/// `Err(reason)`). A failed probe starts the backup: the warning is a
/// courtesy, and a broken probe must never stop a backup.
pub fn start_gate(probe: Result<&str, &str>) -> StartGate {
    match probe.map(parse_network_type) {
        Ok(NetworkType::Cellular) => StartGate::WarnMobileData,
        Ok(NetworkType::Wifi | NetworkType::Unknown) | Err(_) => StartGate::Start,
    }
}

/// [`start_gate`] for an already parsed network type.
pub fn start_gate_for(network: NetworkType) -> StartGate {
    match network {
        NetworkType::Cellular => StartGate::WarnMobileData,
        NetworkType::Wifi | NetworkType::Unknown => StartGate::Start,
    }
}

/// Whether the phone can keep its screen on during a backup: true on the
/// phone app (Android and iOS, native code in the device plugin, no new
/// dependency), false elsewhere so the switch on screen 25 stays hidden.
pub fn keep_awake_available(platform: &str) -> bool {
    is_mobile_platform(platform)
}

/// Turn keep-awake on or off through the `set_keep_awake` command. Runs in
/// the background; a failure is logged, because the backup itself must carry
/// on whether or not the screen stays on.
pub fn set_keep_awake(on: bool) {
    spawn_local(async move {
        if let Err(e) = tauri_invoke::<_, ()>("set_keep_awake", "enabled", on).await {
            leptos::logging::warn!("keep-awake ({on}) failed: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The probe's words map to the three network types; unknown words and
    /// odd casing never produce a warning by mistake.
    #[test]
    fn network_answers_are_parsed_conservatively() {
        assert_eq!(parse_network_type("wifi"), NetworkType::Wifi);
        assert_eq!(parse_network_type("Ethernet"), NetworkType::Wifi);
        assert_eq!(parse_network_type(" CELLULAR "), NetworkType::Cellular);
        assert_eq!(parse_network_type("bluetooth"), NetworkType::Unknown);
        assert_eq!(parse_network_type(""), NetworkType::Unknown);
    }

    /// Plan S5 test "cellular-only warning (mocked command)": only a probe
    /// that answers "cellular" warns; Wi-Fi, unknown answers and a failed
    /// probe start the backup at once.
    #[test]
    fn only_cellular_warns_before_starting() {
        assert_eq!(start_gate(Ok("cellular")), StartGate::WarnMobileData);
        assert_eq!(start_gate(Ok("wifi")), StartGate::Start);
        assert_eq!(start_gate(Ok("none")), StartGate::Start);
        assert_eq!(start_gate(Err("command not found")), StartGate::Start);
        assert_eq!(
            start_gate_for(NetworkType::Cellular),
            StartGate::WarnMobileData
        );
        assert_eq!(start_gate_for(NetworkType::Unknown), StartGate::Start);
    }

    /// The keep-awake switch shows only in the phone app; desktop and an
    /// unknown platform (still loading) never see it.
    #[test]
    fn keep_awake_is_offered_only_on_phones() {
        assert!(keep_awake_available("android"));
        assert!(keep_awake_available("ios"));
        assert!(!keep_awake_available("macos"));
        assert!(!keep_awake_available(""));
    }
}
