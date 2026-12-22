//! Seams for the device features of Back up now (wireframe 25): the network
//! type (the mobile-data warning) and keep-awake (the "keep the screen on"
//! switch).
//!
//! Both need native code that lands with S7 (plan §3, A4 and A6). Until then
//! the screen asks these functions and they give the safe answer: the network
//! type is unknown, so no warning is shown, and keep-awake is unavailable, so
//! the switch is hidden. The decisions themselves are pure functions so unit
//! tests can drive every branch with a mocked probe result.

/// What the phone is connected through, as far as the app can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkType {
    /// The probe failed or is not available (always the case before S7).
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

/// The phone's current network type.
///
/// Seam: the native network-type command arrives with S7. Until then this
/// does not call anything and answers [`NetworkType::Unknown`].
pub async fn network_type() -> NetworkType {
    NetworkType::Unknown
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

/// Whether the phone can keep its screen on during a backup. `false` until
/// the native keep-awake code lands (S7, ON decision: native code, no new
/// dependency), so the switch on screen 25 stays hidden.
pub const KEEP_AWAKE_AVAILABLE: bool = false;

/// Turn keep-awake on or off. Seam: does nothing until S7.
pub fn set_keep_awake(_on: bool) {}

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

    /// Until S7 the keep-awake switch is hidden and setting it is harmless.
    #[test]
    fn keep_awake_is_inert_before_native_code() {
        const { assert!(!KEEP_AWAKE_AVAILABLE) };
        set_keep_awake(true);
        set_keep_awake(false);
    }
}
