//! Network type and device details read from the OS, decoded and cleaned on
//! every platform so the rules are unit tested on the host.
//!
//! Only what the app shows is read: the model name (for the default device
//! name and About) and the OS version (About). No serial number, IMEI,
//! advertising id or other identifier.

use serde::Deserialize;

/// The longest model or OS label kept, in characters. Longer values are cut,
/// so a strange OS answer cannot stretch the UI or the device name.
pub const MAX_LABEL_CHARS: usize = 64;

/// The network the phone uses right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkType {
    /// Wi-Fi.
    Wifi,
    /// Mobile data.
    Cellular,
    /// Connected some other way (Ethernet, VPN only, unknown).
    Other,
    /// Not connected.
    None,
}

impl NetworkType {
    /// Maps the native code to a type. Unknown codes are [`NetworkType::Other`],
    /// which shows no mobile-data warning (the warning is informational only).
    pub fn from_code(code: &str) -> Self {
        match code {
            "wifi" => NetworkType::Wifi,
            "cellular" => NetworkType::Cellular,
            "none" => NetworkType::None,
            _ => NetworkType::Other,
        }
    }

    /// The wire name the UI reads: `wifi`, `cellular`, `other` or `none`.
    pub fn as_str(self) -> &'static str {
        match self {
            NetworkType::Wifi => "wifi",
            NetworkType::Cellular => "cellular",
            NetworkType::Other => "other",
            NetworkType::None => "none",
        }
    }
}

/// The reply of the native `networkType` command: `{type: "<code>"}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct NetworkReply {
    /// The network code; missing decodes as empty, which maps to `Other`.
    #[serde(rename = "type", default)]
    pub kind: String,
}

/// The reply of the native `deviceInfo` command, before cleaning.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfoReply {
    /// Android `Build.MODEL`; iOS "iPhone" or "iPad".
    #[serde(default)]
    pub model: Option<String>,
    /// "Android 15" or "iOS 18.2".
    #[serde(default)]
    pub os_version: Option<String>,
}

/// Device details ready to show. A field is `None` when the OS gave nothing
/// usable, and the UI then says it is unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    /// The model name, cleaned.
    pub model: Option<String>,
    /// The OS name and version, cleaned.
    pub os_version: Option<String>,
}

/// Cleans a label from the OS: drops control characters, collapses runs of
/// whitespace to one space, trims, and cuts to [`MAX_LABEL_CHARS`]. Returns
/// `None` when nothing is left.
pub fn sanitize_label(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .split_whitespace()
        .map(|word| word.chars().filter(|c| !c.is_control()).collect::<String>())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let cut: String = cleaned.chars().take(MAX_LABEL_CHARS).collect();
    let cut = cut.trim_end().to_string();
    (!cut.is_empty()).then_some(cut)
}

/// Cleans a `deviceInfo` reply.
pub fn interpret_device_info(reply: DeviceInfoReply) -> DeviceInfo {
    DeviceInfo {
        model: reply.model.as_deref().and_then(sanitize_label),
        os_version: reply.os_version.as_deref().and_then(sanitize_label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The four native codes round-trip; anything else is `Other`, so an
    /// unexpected answer never triggers the mobile-data warning.
    #[test]
    fn network_codes_map_to_types() {
        for t in [
            NetworkType::Wifi,
            NetworkType::Cellular,
            NetworkType::Other,
            NetworkType::None,
        ] {
            assert_eq!(NetworkType::from_code(t.as_str()), t);
        }
        assert_eq!(NetworkType::from_code("ethernet"), NetworkType::Other);
        assert_eq!(NetworkType::from_code(""), NetworkType::Other);
    }

    /// The network reply uses the `type` field; a missing field is `Other`.
    #[test]
    fn network_reply_decodes() {
        let r: NetworkReply = serde_json::from_str(r#"{"type":"cellular"}"#).expect("decodes");
        assert_eq!(NetworkType::from_code(&r.kind), NetworkType::Cellular);
        let r: NetworkReply = serde_json::from_str("{}").expect("decodes");
        assert_eq!(NetworkType::from_code(&r.kind), NetworkType::Other);
    }

    /// Labels lose control characters and extra spaces; blank labels are None.
    #[test]
    fn labels_are_cleaned() {
        assert_eq!(
            sanitize_label("  Pixel   8\tPro \n"),
            Some("Pixel 8 Pro".into())
        );
        assert_eq!(sanitize_label("Pix\u{7}el"), Some("Pixel".into()));
        assert_eq!(sanitize_label("   "), None);
        assert_eq!(sanitize_label("\u{0}\u{1}"), None);
    }

    /// Long labels are cut to the limit, counted in characters (not bytes),
    /// so a multi-byte name is never split inside a character.
    #[test]
    fn long_labels_are_cut_on_characters() {
        let long = "é".repeat(MAX_LABEL_CHARS + 10);
        let cut = sanitize_label(&long).expect("not blank");
        assert_eq!(cut.chars().count(), MAX_LABEL_CHARS);
    }

    /// The device reply decodes from camelCase and each field is cleaned on
    /// its own; a missing field stays None.
    #[test]
    fn device_info_reply_is_cleaned() {
        let r: DeviceInfoReply =
            serde_json::from_str(r#"{"model":" SM-S911B ","osVersion":"Android 15"}"#)
                .expect("decodes");
        assert_eq!(
            interpret_device_info(r),
            DeviceInfo {
                model: Some("SM-S911B".into()),
                os_version: Some("Android 15".into()),
            }
        );
        let r: DeviceInfoReply = serde_json::from_str(r#"{"model":""}"#).expect("decodes");
        assert_eq!(interpret_device_info(r), DeviceInfo::default());
    }
}
