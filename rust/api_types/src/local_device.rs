use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
pub struct LocalDeviceEntity {
    pub id: Uuid,
    pub user_id: Uuid,
    pub physical_device_id: String,
    pub display_name: Option<String>,
    pub platform: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CreateLocalDeviceRequest {
    pub physical_device_id: String,
    pub display_name: Option<String>,
    pub platform: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CreateLocalDeviceResponse {
    pub id: Uuid,
    pub physical_device_id: String,
    pub display_name: Option<String>,
    pub platform: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetLocalDeviceByPhysicalIdRequest {
    pub physical_device_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetLocalDeviceByPhysicalIdResponse {
    pub id: Uuid,
    pub physical_device_id: String,
    pub display_name: Option<String>,
    pub platform: String,
    pub created_at: DateTime<Utc>,
    /// When this device was replaced by another computer (DEV-1). `None` = active.
    /// `serde(default)` so a new client reading an older server gets `None`.
    #[serde(default)]
    pub retired_at: Option<DateTime<Utc>>,
    /// The device that replaced this one; set exactly when `retired_at` is set.
    #[serde(default)]
    pub replaced_by_device_id: Option<Uuid>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetOrCreateLocalDeviceRequest {
    pub physical_device_id: String,
    pub display_name: Option<String>,
    pub platform: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetOrCreateLocalDeviceResponse {
    pub id: Uuid,
    pub physical_device_id: String,
    pub display_name: Option<String>,
    pub platform: String,
    pub created_at: DateTime<Utc>,
    pub was_created: bool,
    /// When this device was replaced by another computer (DEV-1). `None` = active.
    /// `serde(default)` so a new client reading an older server gets `None`.
    #[serde(default)]
    pub retired_at: Option<DateTime<Utc>>,
    /// The device that replaced this one; set exactly when `retired_at` is set.
    #[serde(default)]
    pub replaced_by_device_id: Option<Uuid>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListDevicesByPlatformRequest {
    pub platform: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSummary {
    pub id: Uuid,
    pub physical_device_id: String,
    pub display_name: Option<String>,
    pub platform: String,
    pub created_at: DateTime<Utc>,
    /// When this device was replaced by another computer (DEV-1). `None` = active.
    /// `serde(default)` so a new client reading an older server gets `None`.
    #[serde(default)]
    pub retired_at: Option<DateTime<Utc>>,
    /// The device that replaced this one; set exactly when `retired_at` is set.
    #[serde(default)]
    pub replaced_by_device_id: Option<Uuid>,
    /// Latest completed backup job over this device's folders, so a device picker can
    /// tell two machines with the same name apart ("last backed up 3 days ago").
    #[serde(default)]
    pub last_backup_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListDevicesByPlatformResponse {
    pub devices: Vec<DeviceSummary>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListAllDevicesResponse {
    pub devices: Vec<DeviceSummary>,
}

/// Replace another computer with this one (DEV-1, `POST /api/local_device/replace`).
///
/// In one server transaction the device `replaced_device_id` is retired (soft, never
/// deleted), its folders are paused, and a device for this machine is created. The
/// two namespaces are never merged: this machine gets its own new device row.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplaceLocalDeviceRequest {
    /// The active device being given up. Must belong to the caller.
    pub replaced_device_id: Uuid,
    /// This machine's stable id (`machine_uid`). Must be non-empty: replacing is a
    /// desktop flow, and mobile devices have no stable id to match a retry on.
    pub physical_device_id: String,
    pub display_name: Option<String>,
    pub platform: String,
}

/// Result of a replace. Retrying the same request returns the same response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplaceLocalDeviceResponse {
    /// The device for this machine (`was_created` is false on a replayed retry).
    pub device: GetOrCreateLocalDeviceResponse,
    pub replaced_device_id: Uuid,
    /// When the old device was retired.
    pub replaced_at: DateTime<Utc>,
}

/// User-facing message for every write the server refuses because the device was
/// replaced by another computer (DEV-1). Shown verbatim by old and new clients (it
/// travels as `ApiError::Conflict { message }`), so it must explain both what happened
/// and that nothing was lost. The desktop app shows the same text next to the backup
/// buttons it disables on a replaced computer.
pub const RETIRED_DEVICE_MESSAGE: &str = "This computer was replaced by another computer, so it can't back up any more. \
     Its backups are kept and can still be restored.";

/// What the desktop app should do with this machine after unlock (DEV-1).
///
/// Decided by `cloudless_core`'s pure `decide_device_step`, returned by the Tauri
/// `resolve_desktop_device` command and rendered by the UI's device step, so all three
/// share this one type. Not a server API type: no endpoint sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum DeviceStep {
    /// This machine is an active device: carry on as usual.
    Proceed {
        device: GetLocalDeviceByPhysicalIdResponse,
    },
    /// No active devices on the account: register this machine as a new device.
    RegisterNew,
    /// There is room for another device, but the account already has some: ask
    /// whether this is an extra computer or replaces one of `replaceable`.
    ChooseNewOrReplace { replaceable: Vec<DeviceSummary> },
    /// The plan's device limit is reached: the only way to back up this machine is to
    /// replace one of `replaceable` (restoring works either way).
    MustReplace { replaceable: Vec<DeviceSummary> },
    /// This machine was replaced by another computer: restore only, no backups.
    /// `device` is this machine's (retired) row; `replaced_by` is the computer that
    /// replaced it, when it is still on the account.
    Retired {
        device: GetLocalDeviceByPhysicalIdResponse,
        replaced_by: Option<DeviceSummary>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new client talking to a server from before DEV-1 receives device JSON without
    /// the retirement fields. They must default to `None` (= active), not fail to parse.
    #[test]
    fn device_json_from_older_server_defaults_retirement_fields_to_none() {
        let json = r#"{
            "id": "0190a6b2-0000-7000-8000-000000000001",
            "physical_device_id": "mac-1",
            "display_name": "Mac",
            "platform": "macos",
            "created_at": "2026-01-01T00:00:00Z"
        }"#;
        let summary: DeviceSummary = serde_json::from_str(json).expect("summary parses");
        assert!(summary.retired_at.is_none());
        assert!(summary.replaced_by_device_id.is_none());
        assert!(summary.last_backup_at.is_none());

        let by_id: GetLocalDeviceByPhysicalIdResponse =
            serde_json::from_str(json).expect("get response parses");
        assert!(by_id.retired_at.is_none());
        assert!(by_id.replaced_by_device_id.is_none());
    }

    /// Older get-or-create responses (with `was_created`, without retirement fields)
    /// still parse.
    #[test]
    fn get_or_create_json_from_older_server_parses() {
        let json = r#"{
            "id": "0190a6b2-0000-7000-8000-000000000001",
            "physical_device_id": "mac-1",
            "display_name": null,
            "platform": "macos",
            "created_at": "2026-01-01T00:00:00Z",
            "was_created": false
        }"#;
        let resp: GetOrCreateLocalDeviceResponse =
            serde_json::from_str(json).expect("get-or-create parses");
        assert!(!resp.was_created);
        assert!(resp.retired_at.is_none());
    }

    /// The replace request round-trips through JSON unchanged (the server compares
    /// fields of a retried request against the stored replacement).
    #[test]
    fn replace_request_round_trips() {
        let req = ReplaceLocalDeviceRequest {
            replaced_device_id: Uuid::now_v7(),
            physical_device_id: "mac-new".into(),
            display_name: Some("New Mac".into()),
            platform: "macos".into(),
        };
        let json = serde_json::to_string(&req).expect("serialize");
        let back: ReplaceLocalDeviceRequest = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, req);
    }

    /// The device step crosses the Tauri boundary as JSON tagged by `type`, which the
    /// UI matches on; a round trip must keep every field.
    #[test]
    fn device_step_round_trips_with_type_tag() {
        let device = GetLocalDeviceByPhysicalIdResponse {
            id: Uuid::nil(),
            physical_device_id: "uid".into(),
            display_name: Some("Old".into()),
            platform: "macos".into(),
            created_at: Utc::now(),
            retired_at: Some(Utc::now()),
            replaced_by_device_id: Some(Uuid::nil()),
        };
        let step = DeviceStep::Retired {
            device,
            replaced_by: None,
        };
        let json = serde_json::to_value(&step).expect("serialises");
        assert_eq!(json["type"], "Retired");
        let back: DeviceStep = serde_json::from_value(json).expect("parses");
        assert_eq!(back, step);

        let json = serde_json::to_value(DeviceStep::RegisterNew).expect("serialises");
        assert_eq!(json, serde_json::json!({ "type": "RegisterNew" }));
    }
}
