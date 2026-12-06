use std::fmt;

use serde::Deserialize;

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

    /// Billing mode:
    /// - `"disabled"` (default) — no tier limits; all users get Pro-equivalent limits (self-hosted).
    /// - `"enforce"`  — tier limits enforced using DB subscription rows; no real payment provider.
    /// - `"external"` — used by the private hosted binary, which wires a real payment
    ///   provider (Dodo, behind the `billing-dodo` feature).
    #[serde(default = "default_billing_mode")]
    pub billing_mode: String,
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
            billing_mode,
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
            .field("billing_mode", billing_mode)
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

fn default_billing_mode() -> String {
    "disabled".to_string()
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
