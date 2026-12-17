use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::common::Base64EncryptedData;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteStorageEntity {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub storage_type: RemoteStorageType,
    pub config: Base64EncryptedData,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRemoteStorageRequest {
    pub name: String,
    pub storage_type: RemoteStorageType,
    pub config: Base64EncryptedData,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRemoteStorageResponse {
    pub id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RemoteStorageType {
    Aws,
    GoogleDrive,
    LocalFilesystem,
    Sftp,
    OneDrive,
    Dropbox,
}

impl std::fmt::Display for RemoteStorageType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Aws => write!(f, "AWS S3"),
            Self::GoogleDrive => write!(f, "Google Drive"),
            Self::LocalFilesystem => write!(f, "Local Filesystem"),
            Self::Sftp => write!(f, "SFTP Server"),
            Self::OneDrive => write!(f, "Microsoft OneDrive"),
            Self::Dropbox => write!(f, "Dropbox"),
        }
    }
}

impl std::str::FromStr for RemoteStorageType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "Aws" | "AWS S3" => Ok(Self::Aws),
            "GoogleDrive" | "Google Drive" => Ok(Self::GoogleDrive),
            "LocalFilesystem" | "Local Filesystem" => Ok(Self::LocalFilesystem),
            "Sftp" | "SFTP" | "SFTP Server" => Ok(Self::Sftp),
            "OneDrive" | "Microsoft OneDrive" | "MS OneDrive" => Ok(Self::OneDrive),
            "Dropbox" => Ok(Self::Dropbox),
            _ => Err(format!("unknown storage type: {}", s)),
        }
    }
}

/// Returns the database-safe serialization key for `RemoteStorageType`.
///
/// `Display` is user-facing ("AWS S3", "Google Drive") while this method
/// returns the stable string stored in the `storage_type` DB column and
/// parsed back via `FromStr`.
impl RemoteStorageType {
    pub fn as_db_str(&self) -> &'static str {
        match self {
            Self::Aws => "Aws",
            Self::GoogleDrive => "GoogleDrive",
            Self::LocalFilesystem => "LocalFilesystem",
            Self::Sftp => "Sftp",
            Self::OneDrive => "OneDrive",
            Self::Dropbox => "Dropbox",
        }
    }
}

/// Status of a remote storage connection.
///
/// Tracks whether the storage's auth credentials are still valid.
/// Stored in the `status` column of the `remote_storages` DB table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RemoteStorageStatus {
    #[default]
    Active,
    AuthTokenExpired,
}

impl std::fmt::Display for RemoteStorageStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Active => write!(f, "Active"),
            Self::AuthTokenExpired => write!(f, "AuthTokenExpired"),
        }
    }
}

impl std::str::FromStr for RemoteStorageStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "Active" | "active" => Ok(Self::Active),
            "AuthTokenExpired" | "auth_token_expired" => Ok(Self::AuthTokenExpired),
            _ => Err(format!("unknown remote storage status: {}", s)),
        }
    }
}

/// Returns the database-safe serialization key for `RemoteStorageStatus`.
impl RemoteStorageStatus {
    pub fn as_db_str(&self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::AuthTokenExpired => "AuthTokenExpired",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct S3Credentials {
    pub access_key: String,
    pub secret: String,
    pub region: String,
    pub bucket: String,
}

/// Google Drive OAuth2 credentials.
///
/// Stores the refresh token and app-managed root folder ID. The access token
/// is short-lived and obtained at runtime by exchanging the refresh token.
/// Identity fields (`google_user_id`, `google_user_email`) are captured during
/// initial OAuth and used for reauth identity verification on the client side.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleDriveCredentials {
    pub client_id: String,
    /// Legacy field — no longer written for new authorisations.
    ///
    /// Google treats desktop/installed-app OAuth clients as public clients, so
    /// the secret provides no security benefit and should not be embedded in
    /// distributed binaries. Kept as `Option` so existing encrypted credentials
    /// that were stored before this change can still be deserialised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    pub refresh_token: String,
    /// The root folder ID in Google Drive where all backup data is stored.
    pub root_folder_id: String,
    /// Stable Google account identifier from the userinfo endpoint.
    /// Used to verify reauth uses the same account (prevents data loss).
    /// `None` for storages created before identity capture was added.
    #[serde(default)]
    pub google_user_id: Option<String>,
    /// Google account email, displayed to help users pick the correct account during reauth.
    #[serde(default)]
    pub google_user_email: Option<String>,
}

/// Microsoft OneDrive OAuth2 credentials.
///
/// The refresh token is encrypted client-side inside `RemoteStorageConfig`.
/// Identity fields are captured during OAuth and used to prevent reauth with a
/// different Microsoft account.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OneDriveCredentials {
    pub client_id: String,
    pub tenant: String,
    pub refresh_token: String,
    #[serde(default)]
    pub microsoft_user_id: Option<String>,
    #[serde(default)]
    pub microsoft_user_email: Option<String>,
}

/// Dropbox OAuth2 credentials (app folder access, PKCE, offline refresh token).
///
/// Encrypted client-side inside `RemoteStorageConfig` like every other
/// storage config; the server never sees them in plaintext. The access token is
/// short-lived and obtained at runtime from `refresh_token`. `app_key` is the
/// public OAuth client id of the Dropbox app (PKCE, no app secret).
/// `dropbox_account_id` is captured during the first authorisation and checked
/// on reconnect so the storage can never be re-pointed at another account.
///
/// `Debug` is written by hand so the refresh token never reaches a log line.
#[derive(Clone, Serialize, Deserialize)]
pub struct DropboxCredentials {
    pub app_key: String,
    pub refresh_token: String,
    #[serde(default)]
    pub dropbox_account_id: Option<String>,
    #[serde(default)]
    pub dropbox_account_email: Option<String>,
}

impl std::fmt::Debug for DropboxCredentials {
    /// Prints everything except the refresh token.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DropboxCredentials")
            .field("app_key", &self.app_key)
            .field("refresh_token", &"<redacted>")
            .field("dropbox_account_id", &self.dropbox_account_id)
            .field("dropbox_account_email", &self.dropbox_account_email)
            .finish()
    }
}

/// Local filesystem storage configuration.
/// The root path is where chunk files are stored on the local disk
/// (e.g. an external USB drive or NAS mount point).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalFilesystemConfig {
    pub root_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SftpCredentials {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: SftpAuthConfig,
    pub remote_root_path: String,
    pub host_key_policy: SftpHostKeyPolicy,
    pub known_host_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SftpAuthConfig {
    Password {
        password: String,
    },
    PrivateKey {
        private_key_pem: String,
        passphrase: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SftpHostKeyPolicy {
    Strict,
    TrustOnFirstUse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RemoteStorageConfig {
    Aws(S3Credentials),
    GoogleDrive(GoogleDriveCredentials),
    LocalFilesystem(LocalFilesystemConfig),
    Sftp(SftpCredentials),
    OneDrive(OneDriveCredentials),
    Dropbox(DropboxCredentials),
}

impl RemoteStorageConfig {
    pub fn get_type(&self) -> RemoteStorageType {
        match self {
            Self::Aws(_) => RemoteStorageType::Aws,
            Self::GoogleDrive(_) => RemoteStorageType::GoogleDrive,
            Self::LocalFilesystem(_) => RemoteStorageType::LocalFilesystem,
            Self::Sftp(_) => RemoteStorageType::Sftp,
            Self::OneDrive(_) => RemoteStorageType::OneDrive,
            Self::Dropbox(_) => RemoteStorageType::Dropbox,
        }
    }
}

/// Result of one step of a storage connection test (UX-SETUP-03).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionProbeStep {
    /// The step worked.
    Passed,
    /// The step failed; `message` is safe to show the user.
    Failed { message: String },
    /// Not attempted because an earlier step failed.
    NotRun,
}

impl ConnectionProbeStep {
    /// Whether the step worked.
    pub fn passed(&self) -> bool {
        matches!(self, ConnectionProbeStep::Passed)
    }
}

/// Write, read back and delete a small test object, reported step by step, so the
/// UI never claims "write access confirmed" after only checking that a key exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionProbeReport {
    pub write: ConnectionProbeStep,
    pub read: ConnectionProbeStep,
    pub delete: ConnectionProbeStep,
}

impl ConnectionProbeReport {
    /// Backups can run: the test object was written and read back intact.
    /// A failed delete still allows backups, but clean-up won't free space.
    pub fn can_back_up(&self) -> bool {
        self.write.passed() && self.read.passed()
    }

    /// Backups can run but deleting objects failed.
    pub fn delete_failed(&self) -> bool {
        self.can_back_up() && !self.delete.passed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    /// The reconnect request carries new S3 keys; its Debug output must never
    /// contain them, because requests are easy to log by accident.
    #[test]
    fn reconnect_s3_request_debug_redacts_keys() {
        let req = ReconnectS3StorageRequest {
            storage_id: Uuid::nil(),
            s3_access_key: "AKIAEXAMPLEKEY".into(),
            s3_secret: "very-secret-value".into(),
        };
        let printed = format!("{req:?}");
        assert!(!printed.contains("AKIAEXAMPLEKEY"));
        assert!(!printed.contains("very-secret-value"));
        assert!(printed.contains("<redacted>"));
    }

    /// UX-SETUP-03: write and read decide whether backups can run; a failed delete
    /// is a warning, not a blocker.
    #[test]
    fn probe_report_rules() {
        let ok = ConnectionProbeReport {
            write: ConnectionProbeStep::Passed,
            read: ConnectionProbeStep::Passed,
            delete: ConnectionProbeStep::Passed,
        };
        assert!(ok.can_back_up());
        assert!(!ok.delete_failed());

        let no_delete = ConnectionProbeReport {
            delete: ConnectionProbeStep::Failed {
                message: "Access denied".into(),
            },
            ..ok.clone()
        };
        assert!(no_delete.can_back_up());
        assert!(no_delete.delete_failed());

        let no_write = ConnectionProbeReport {
            write: ConnectionProbeStep::Failed {
                message: "Access denied".into(),
            },
            read: ConnectionProbeStep::NotRun,
            delete: ConnectionProbeStep::NotRun,
        };
        assert!(!no_write.can_back_up());
        assert!(!no_write.delete_failed());
    }

    #[test]
    fn sftp_storage_type_display_parse_and_db_string() {
        assert_eq!(RemoteStorageType::Sftp.to_string(), "SFTP Server");
        assert_eq!(RemoteStorageType::Sftp.as_db_str(), "Sftp");
        assert!(matches!(
            RemoteStorageType::from_str("Sftp").unwrap(),
            RemoteStorageType::Sftp
        ));
        assert!(matches!(
            RemoteStorageType::from_str("SFTP").unwrap(),
            RemoteStorageType::Sftp
        ));
        assert!(matches!(
            RemoteStorageType::from_str("SFTP Server").unwrap(),
            RemoteStorageType::Sftp
        ));
    }

    #[test]
    fn sftp_storage_config_json_round_trip() {
        let config = RemoteStorageConfig::Sftp(SftpCredentials {
            host: "sftp.example.com".to_string(),
            port: 22,
            username: "backup-user".to_string(),
            auth: SftpAuthConfig::PrivateKey {
                private_key_pem: "-----BEGIN OPENSSH PRIVATE KEY-----".to_string(),
                passphrase: Some("passphrase".to_string()),
            },
            remote_root_path: "/backups/cloudless".to_string(),
            host_key_policy: SftpHostKeyPolicy::Strict,
            known_host_key: Some("SHA256:abc123".to_string()),
        });

        let json = serde_json::to_string(&config).unwrap();
        let decoded: RemoteStorageConfig = serde_json::from_str(&json).unwrap();

        match decoded {
            RemoteStorageConfig::Sftp(creds) => {
                assert_eq!(creds.host, "sftp.example.com");
                assert_eq!(creds.port, 22);
                assert_eq!(creds.known_host_key.as_deref(), Some("SHA256:abc123"));
            }
            _ => panic!("expected SFTP config"),
        }
    }

    #[test]
    fn onedrive_storage_type_display_parse_and_db_string() {
        assert_eq!(
            RemoteStorageType::OneDrive.to_string(),
            "Microsoft OneDrive"
        );
        assert_eq!(RemoteStorageType::OneDrive.as_db_str(), "OneDrive");
        assert!(matches!(
            RemoteStorageType::from_str("OneDrive").unwrap(),
            RemoteStorageType::OneDrive
        ));
        assert!(matches!(
            RemoteStorageType::from_str("Microsoft OneDrive").unwrap(),
            RemoteStorageType::OneDrive
        ));
        assert!(matches!(
            RemoteStorageType::from_str("MS OneDrive").unwrap(),
            RemoteStorageType::OneDrive
        ));
    }

    #[test]
    fn onedrive_storage_config_json_round_trip() {
        let config = RemoteStorageConfig::OneDrive(OneDriveCredentials {
            client_id: "client-id".to_string(),
            tenant: "common".to_string(),
            refresh_token: "refresh-token".to_string(),
            microsoft_user_id: Some("user-id".to_string()),
            microsoft_user_email: Some("user@example.com".to_string()),
        });

        let json = serde_json::to_string(&config).unwrap();
        let decoded: RemoteStorageConfig = serde_json::from_str(&json).unwrap();

        match decoded {
            RemoteStorageConfig::OneDrive(creds) => {
                assert_eq!(creds.client_id, "client-id");
                assert_eq!(creds.tenant, "common");
                assert_eq!(creds.microsoft_user_id.as_deref(), Some("user-id"));
                assert_eq!(
                    creds.microsoft_user_email.as_deref(),
                    Some("user@example.com")
                );
            }
            _ => panic!("expected OneDrive config"),
        }
    }

    /// Dropbox is stored as `Dropbox` in the `storage_type` column, shown as
    /// "Dropbox", and parses back from the DB string.
    #[test]
    fn dropbox_storage_type_display_parse_and_db_string() {
        assert_eq!(RemoteStorageType::Dropbox.to_string(), "Dropbox");
        assert_eq!(RemoteStorageType::Dropbox.as_db_str(), "Dropbox");
        assert!(matches!(
            RemoteStorageType::from_str("Dropbox").unwrap(),
            RemoteStorageType::Dropbox
        ));
    }

    /// The encrypted Dropbox config survives a JSON round trip, and configs
    /// written without the identity fields still parse (they default to None).
    #[test]
    fn dropbox_storage_config_json_round_trip() {
        let config = RemoteStorageConfig::Dropbox(DropboxCredentials {
            app_key: "app-key".to_string(),
            refresh_token: "refresh-token".to_string(),
            dropbox_account_id: Some("dbid:abc".to_string()),
            dropbox_account_email: Some("user@example.com".to_string()),
        });
        let json = serde_json::to_string(&config).unwrap();
        let decoded: RemoteStorageConfig = serde_json::from_str(&json).unwrap();
        match decoded {
            RemoteStorageConfig::Dropbox(creds) => {
                assert_eq!(creds.app_key, "app-key");
                assert_eq!(creds.refresh_token, "refresh-token");
                assert_eq!(creds.dropbox_account_id.as_deref(), Some("dbid:abc"));
            }
            _ => panic!("expected Dropbox config"),
        }
        assert!(matches!(config.get_type(), RemoteStorageType::Dropbox));

        let minimal: RemoteStorageConfig =
            serde_json::from_str(r#"{"Dropbox":{"app_key":"k","refresh_token":"r"}}"#).unwrap();
        match minimal {
            RemoteStorageConfig::Dropbox(creds) => assert!(creds.dropbox_account_id.is_none()),
            _ => panic!("expected Dropbox config"),
        }
    }

    /// The refresh token must never appear in Debug output (logs).
    #[test]
    fn dropbox_credentials_debug_redacts_refresh_token() {
        let creds = DropboxCredentials {
            app_key: "app-key".to_string(),
            refresh_token: "very-secret-refresh".to_string(),
            dropbox_account_id: None,
            dropbox_account_email: None,
        };
        let printed = format!("{creds:?}");
        assert!(!printed.contains("very-secret-refresh"));
        assert!(printed.contains("<redacted>"));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetRemoteStorageRequest {
    pub id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetRemoteStorageResponse {
    pub storage: RemoteStorageEntity,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListRemoteStoragesResponse {
    pub list: Vec<RemoteStorageSummary>,
}

/// Lightweight summary for listing remote storages.
/// Includes `status` so the UI can show expiry indicators without decrypting config.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteStorageSummary {
    pub id: Uuid,
    pub name: String,
    pub storage_type: RemoteStorageType,
    pub status: RemoteStorageStatus,
    pub created_at: DateTime<Utc>,
}

/// Request to update the status of a remote storage (e.g. mark as AuthTokenExpired).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateRemoteStorageStatusRequest {
    pub id: Uuid,
    pub status: RemoteStorageStatus,
}

/// Response after updating remote storage status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateRemoteStorageStatusResponse {
    pub success: bool,
}

/// Request to reauth a remote storage with new encrypted credentials.
/// Identity verification is done client-side; the server just stores the
/// new encrypted config and resets status to Active.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReauthRemoteStorageRequest {
    pub id: Uuid,
    pub config: Base64EncryptedData,
}

/// Response after successful reauth.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReauthRemoteStorageResponse {
    pub success: bool,
}

/// Desktop request to reconnect an existing S3 storage with new access keys.
///
/// Only the keys can change: bucket and region stay as stored in the encrypted
/// config, so a reconnect can never point the storage record at different data.
/// `Debug` is written by hand so the keys never reach a log line.
#[derive(Clone, Serialize, Deserialize)]
pub struct ReconnectS3StorageRequest {
    pub storage_id: Uuid,
    pub s3_access_key: String,
    pub s3_secret: String,
}

impl std::fmt::Debug for ReconnectS3StorageRequest {
    /// Prints the storage id only; both keys are redacted.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReconnectS3StorageRequest")
            .field("storage_id", &self.storage_id)
            .field("s3_access_key", &"<redacted>")
            .field("s3_secret", &"<redacted>")
            .finish()
    }
}

/// Result of an S3 reconnect: the connection test run with the new keys, and
/// whether the new keys were saved. Keys are saved only when the test shows
/// backups can run (`probe.can_back_up()`); otherwise the old config is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconnectS3StorageResponse {
    pub saved: bool,
    pub probe: ConnectionProbeReport,
}
