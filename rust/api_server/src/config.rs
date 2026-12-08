use std::fmt;
use std::sync::Arc;

use api_types::capabilities::Capabilities;
use serde::Deserialize;

use crate::{
    core::ports::capabilities::CapabilityProvider,
    infra::capabilities::{FixedCapabilities, UnlimitedCapabilities},
};

/// Printed in place of a secret value in `Debug` output.
pub const REDACTED_SECRET: &str = "<redacted>";

/// Central configuration for the API server.
///
/// All fields are populated from environment variables (or a `.env` file).
/// Each field has a sensible default for local development.
///
/// `Debug` is implemented by hand so that secrets (database URL, JWT secret,
/// Resend API key, AWS keys) never reach logs or panic messages; see the `Debug`
/// impl below.
#[derive(Deserialize)]
pub struct AppServerConfig {
    #[serde(default = "default_database_url")]
    pub database_url: String,

    #[serde(default = "default_host")]
    pub host: String,

    #[serde(default = "default_port")]
    pub port: u16,

    #[serde(default = "default_jwt_secret")]
    pub jwt_secret: String,

    #[serde(default = "default_jwt_access_ttl_secs")]
    pub jwt_access_ttl_secs: u64,

    #[serde(default = "default_frontend_base_url")]
    pub frontend_base_url: String,

    #[serde(default = "default_rust_log")]
    pub rust_log: String,

    /// Which email backend to use: "log" (dev), "ses", or "resend".
    /// Defaults to "log" so local dev never accidentally sends real email.
    #[serde(default = "default_email_provider")]
    pub email_provider: String,

    /// `EMAIL_LOG_BODY`: with `EMAIL_PROVIDER=log`, also log email bodies (recipient
    /// address redacted). Off unless explicitly set to 1/true/yes/on; kept as a raw
    /// string so an unrecognised value means "off" instead of a startup error.
    /// Bodies hold live password reset links: local or trusted use only.
    #[serde(default)]
    pub email_log_body: Option<String>,

    #[serde(default = "default_ses_from_address")]
    pub ses_from_address: String,

    // Resend (resend.com) configuration
    #[serde(default)]
    pub resend_api_key: Option<String>,

    #[serde(default = "default_resend_from_address")]
    pub resend_from_address: String,

    #[serde(default)]
    pub aws_access_key_id: Option<String>,

    #[serde(default)]
    pub aws_secret_access_key: Option<String>,

    #[serde(default = "default_aws_region")]
    pub aws_region: String,

    #[serde(default = "default_media_s3_bucket")]
    pub media_s3_bucket: String,

    /// Additional allowed CORS origins, comma-separated.
    ///
    /// The Tauri origins (`tauri://localhost`, `https://tauri.localhost`) and
    /// `http://localhost:3000` are always included. Add your frontend domain here
    /// when deploying behind a reverse proxy, e.g. `https://backup.example.com`.
    #[serde(default)]
    pub cors_origins: Option<String>,

    /// `LIMITS_MODE`: which capabilities every account gets.
    /// - `"unlimited"` (default): nothing is capped (self-hosted).
    /// - `"fixed"`: the same limits for everyone, from the `LIMIT_*` settings
    ///   below. Meant for tests and CI; unset `LIMIT_*` values mean "no limit".
    ///
    /// Anything else is a startup error, never a silent fallback.
    #[serde(default = "default_limits_mode")]
    pub limits_mode: String,

    /// `LIMIT_MAX_DEVICES`: active computers per account (fixed mode).
    #[serde(default)]
    pub limit_max_devices: Option<u32>,

    /// `LIMIT_MAX_BACKUP_CONFIGS`: backup folders per account (fixed mode).
    #[serde(default)]
    pub limit_max_backup_configs: Option<u32>,

    /// `LIMIT_SCHEDULED_BACKUPS`: whether scheduled backups are allowed (fixed
    /// mode; unset = allowed).
    #[serde(default)]
    pub limit_scheduled_backups: Option<bool>,

    /// `LIMIT_MIN_SCHEDULE_INTERVAL_SECS`: shortest schedule interval (fixed mode).
    #[serde(default)]
    pub limit_min_schedule_interval_secs: Option<u32>,

    /// `LIMIT_HISTORY_DAYS`: days of version history shown (fixed mode).
    #[serde(default)]
    pub limit_history_days: Option<u32>,

    /// `LIMIT_REPLACE_COOLDOWN_DAYS`: days between computer replacements (fixed mode).
    #[serde(default)]
    pub limit_replace_cooldown_days: Option<u32>,
}

/// A `LIMITS_MODE` / `LIMIT_*` combination the server refuses to start with.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LimitsConfigError {
    #[error("LIMITS_MODE must be \"unlimited\" or \"fixed\", got {0:?}")]
    UnknownMode(String),
    /// `LIMIT_*` values would be ignored, which would silently run without the
    /// limits the operator asked for.
    #[error("LIMIT_* settings are only used with LIMITS_MODE=fixed (LIMITS_MODE is {0:?})")]
    LimitsWithoutFixedMode(String),
}

/// `Debug` view of an optional secret: shows whether it is set, never its value.
struct OptionalSecret<'a>(&'a Option<String>);

impl fmt::Debug for OptionalSecret<'_> {
    /// Prints `Some("<redacted>")` when set and `None` when not, so a debug dump
    /// still tells an operator whether the setting was picked up.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(_) => f.debug_tuple("Some").field(&REDACTED_SECRET).finish(),
            None => f.write_str("None"),
        }
    }
}

impl fmt::Debug for AppServerConfig {
    /// Lists every field, with secrets replaced by [`REDACTED_SECRET`].
    ///
    /// The database URL is redacted whole because it usually carries the database
    /// password. The AWS access key id is redacted too: it is half of a credential
    /// pair. Destructuring makes a newly added field a compile error here, so it
    /// cannot slip into the output without a decision about whether it is secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            database_url: _,
            host,
            port,
            jwt_secret: _,
            jwt_access_ttl_secs,
            frontend_base_url,
            rust_log,
            email_provider,
            email_log_body,
            ses_from_address,
            resend_api_key,
            resend_from_address,
            aws_access_key_id,
            aws_secret_access_key,
            aws_region,
            media_s3_bucket,
            cors_origins,
            limits_mode,
            limit_max_devices,
            limit_max_backup_configs,
            limit_scheduled_backups,
            limit_min_schedule_interval_secs,
            limit_history_days,
            limit_replace_cooldown_days,
        } = self;
        f.debug_struct("AppServerConfig")
            .field("database_url", &REDACTED_SECRET)
            .field("host", host)
            .field("port", port)
            .field("jwt_secret", &REDACTED_SECRET)
            .field("jwt_access_ttl_secs", jwt_access_ttl_secs)
            .field("frontend_base_url", frontend_base_url)
            .field("rust_log", rust_log)
            .field("email_provider", email_provider)
            .field("email_log_body", email_log_body)
            .field("ses_from_address", ses_from_address)
            .field("resend_api_key", &OptionalSecret(resend_api_key))
            .field("resend_from_address", resend_from_address)
            .field("aws_access_key_id", &OptionalSecret(aws_access_key_id))
            .field(
                "aws_secret_access_key",
                &OptionalSecret(aws_secret_access_key),
            )
            .field("aws_region", aws_region)
            .field("media_s3_bucket", media_s3_bucket)
            .field("cors_origins", cors_origins)
            .field("limits_mode", limits_mode)
            .field("limit_max_devices", limit_max_devices)
            .field("limit_max_backup_configs", limit_max_backup_configs)
            .field("limit_scheduled_backups", limit_scheduled_backups)
            .field(
                "limit_min_schedule_interval_secs",
                limit_min_schedule_interval_secs,
            )
            .field("limit_history_days", limit_history_days)
            .field("limit_replace_cooldown_days", limit_replace_cooldown_days)
            .finish()
    }
}

impl AppServerConfig {
    /// Load configuration from environment variables and an optional `.env` file.
    ///
    /// The `.env` file is loaded first (if present), then environment variables
    /// take precedence. Missing values fall back to defaults.
    pub fn load() -> Result<Self, envy::Error> {
        // Try .env relative to current dir first, then fall back to the
        // crate's own directory so `cargo run -p api_server` from the
        // workspace root still picks up api_server/.env.
        if dotenvy::dotenv().is_err() {
            let manifest_env = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".env");
            let _ = dotenvy::from_path(&manifest_env);
        }
        envy::from_env::<Self>()
    }

    /// The capabilities the `LIMIT_*` settings describe (unset = no limit).
    ///
    /// Only meaningful with `LIMITS_MODE=fixed`; used to build the fixed
    /// provider and to log what the server started with.
    pub fn fixed_limits(&self) -> Capabilities {
        Capabilities {
            max_devices: self.limit_max_devices,
            max_backup_configs: self.limit_max_backup_configs,
            scheduled_backups: self.limit_scheduled_backups.unwrap_or(true),
            min_schedule_interval_secs: self.limit_min_schedule_interval_secs,
            history_days: self.limit_history_days,
            replace_cooldown_days: self.limit_replace_cooldown_days,
        }
    }

    /// The capability provider selected by `LIMITS_MODE` and `LIMIT_*`, ready
    /// to put in `AppEnv::capabilities`.
    ///
    /// Fails (instead of guessing) on an unknown mode, or when `LIMIT_*` values
    /// are set without `LIMITS_MODE=fixed`, so a typo can't quietly turn limits off.
    pub fn capabilities(&self) -> Result<Arc<dyn CapabilityProvider>, LimitsConfigError> {
        let any_limit_set = self.limit_max_devices.is_some()
            || self.limit_max_backup_configs.is_some()
            || self.limit_scheduled_backups.is_some()
            || self.limit_min_schedule_interval_secs.is_some()
            || self.limit_history_days.is_some()
            || self.limit_replace_cooldown_days.is_some();

        match self.limits_mode.trim() {
            "unlimited" if any_limit_set => Err(LimitsConfigError::LimitsWithoutFixedMode(
                self.limits_mode.clone(),
            )),
            "unlimited" => Ok(Arc::new(UnlimitedCapabilities)),
            "fixed" => Ok(Arc::new(FixedCapabilities::new(self.fixed_limits()))),
            other => Err(LimitsConfigError::UnknownMode(other.to_string())),
        }
    }
}

fn default_database_url() -> String {
    "postgres://postgres:admin@localhost:54321/cloudless".to_string()
}

fn default_host() -> String {
    "0.0.0.0".to_string()
}

fn default_port() -> u16 {
    9000
}

fn default_jwt_secret() -> String {
    "secret".to_string()
}

fn default_jwt_access_ttl_secs() -> u64 {
    1800
}

fn default_frontend_base_url() -> String {
    "http://localhost:3000".to_string()
}

fn default_rust_log() -> String {
    "api_server=debug,tower_http=debug,core=debug".to_string()
}

fn default_email_provider() -> String {
    "log".to_string()
}

fn default_ses_from_address() -> String {
    "noreply@example.com".to_string()
}

fn default_resend_from_address() -> String {
    "noreply@example.com".to_string()
}

fn default_aws_region() -> String {
    "us-east-1".to_string()
}

fn default_media_s3_bucket() -> String {
    "cloudless-media".to_string()
}

fn default_limits_mode() -> String {
    "unlimited".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_defaults_are_applied() {
        // Clear relevant env vars to ensure defaults are used
        let config: AppServerConfig = envy::prefixed("_TEST_NONEXISTENT_PREFIX_")
            .from_env()
            .unwrap();

        assert_eq!(config.port, 9000);
        assert_eq!(config.host, "0.0.0.0");
        assert_eq!(config.jwt_access_ttl_secs, 1800);
    }

    /// Verify email provider defaults to "log" so local dev never sends real email.
    #[test]
    fn test_email_provider_defaults_to_log() {
        let config: AppServerConfig = envy::prefixed("_TEST_NONEXISTENT_PREFIX_")
            .from_env()
            .unwrap();

        assert_eq!(config.email_provider, "log");
        assert!(
            config.resend_api_key.is_none(),
            "resend_api_key must be absent by default"
        );
        assert_eq!(config.resend_from_address, "noreply@example.com");
        // Body logging is opt-in: with nothing set, the raw value is absent (= off).
        assert!(
            config.email_log_body.is_none(),
            "email_log_body must be absent by default"
        );
    }

    /// A config with only defaults (no env vars read).
    fn default_config() -> AppServerConfig {
        envy::prefixed("_TEST_NONEXISTENT_PREFIX_")
            .from_env()
            .unwrap()
    }

    /// The resolved capabilities of `config`, for comparing with expectations.
    async fn resolved(config: &AppServerConfig) -> Capabilities {
        config
            .capabilities()
            .expect("valid limits config")
            .resolve(uuid::Uuid::now_v7())
            .await
            .expect("resolve")
            .capabilities
    }

    /// With nothing set, the server is unlimited (self-hosted default).
    #[tokio::test]
    async fn limits_default_to_unlimited() {
        let config = default_config();
        assert_eq!(config.limits_mode, "unlimited");
        assert_eq!(resolved(&config).await, Capabilities::unlimited());
    }

    /// `LIMITS_MODE=fixed` hands every account exactly the `LIMIT_*` values; the
    /// CI shape (1 computer, 1 folder, no schedule, 7 days, 30-day cooldown).
    #[tokio::test]
    async fn fixed_mode_uses_limit_settings() {
        let mut config = default_config();
        config.limits_mode = "fixed".into();
        config.limit_max_devices = Some(1);
        config.limit_max_backup_configs = Some(1);
        config.limit_scheduled_backups = Some(false);
        config.limit_history_days = Some(7);
        config.limit_replace_cooldown_days = Some(30);
        assert_eq!(
            resolved(&config).await,
            Capabilities {
                max_devices: Some(1),
                max_backup_configs: Some(1),
                scheduled_backups: false,
                min_schedule_interval_secs: None,
                history_days: Some(7),
                replace_cooldown_days: Some(30),
            }
        );
    }

    /// In fixed mode an unset `LIMIT_*` means "no limit" (scheduled backups allowed).
    #[tokio::test]
    async fn fixed_mode_without_limits_is_unlimited() {
        let mut config = default_config();
        config.limits_mode = "fixed".into();
        assert_eq!(resolved(&config).await, Capabilities::unlimited());
    }

    /// A typo in the mode is a startup error, never a silent "unlimited".
    #[test]
    fn unknown_limits_mode_is_rejected() {
        let mut config = default_config();
        config.limits_mode = "enforce".into();
        assert_eq!(
            config.capabilities().err(),
            Some(LimitsConfigError::UnknownMode("enforce".into()))
        );
    }

    /// `LIMIT_*` without `LIMITS_MODE=fixed` would be ignored: refuse to start.
    #[test]
    fn limits_without_fixed_mode_are_rejected() {
        let mut config = default_config();
        config.limit_max_devices = Some(1);
        assert_eq!(
            config.capabilities().err(),
            Some(LimitsConfigError::LimitsWithoutFixedMode(
                "unlimited".into()
            ))
        );
    }

    /// Builds a config whose every secret is a distinctive marker string, so the
    /// tests can search the Debug output for any of them.
    fn config_with_secrets() -> AppServerConfig {
        let mut config: AppServerConfig = envy::prefixed("_TEST_NONEXISTENT_PREFIX_")
            .from_env()
            .unwrap();
        config.database_url = "postgres://app:db-password-marker@db.internal/prod".to_string();
        config.jwt_secret = "jwt-secret-marker".to_string();
        config.resend_api_key = Some("resend-key-marker".to_string());
        config.aws_access_key_id = Some("aws-key-id-marker".to_string());
        config.aws_secret_access_key = Some("aws-secret-marker".to_string());
        config.media_s3_bucket = "bucket-is-not-secret".to_string();
        config
    }

    /// Debug output (plain and pretty) must contain none of the secret values,
    /// while ordinary settings stay visible for troubleshooting.
    #[test]
    fn debug_redacts_every_secret() {
        let config = config_with_secrets();
        for output in [format!("{config:?}"), format!("{config:#?}")] {
            for secret in [
                "db-password-marker",
                "db.internal",
                "jwt-secret-marker",
                "resend-key-marker",
                "aws-key-id-marker",
                "aws-secret-marker",
            ] {
                assert!(
                    !output.contains(secret),
                    "Debug output leaks {secret}: {output}"
                );
            }
            assert!(output.contains(REDACTED_SECRET));
            assert!(output.contains("bucket-is-not-secret"));
            assert!(output.contains("port: 9000"));
        }
    }

    /// An unset optional secret shows as `None`, a set one as redacted, so a debug
    /// dump still says whether the setting was picked up.
    #[test]
    fn debug_shows_whether_optional_secrets_are_set() {
        let mut config = config_with_secrets();
        config.aws_access_key_id = None;
        let output = format!("{config:?}");
        assert!(output.contains("aws_access_key_id: None"), "{output}");
        assert!(
            output.contains(r#"aws_secret_access_key: Some("<redacted>")"#),
            "{output}"
        );
    }
}
