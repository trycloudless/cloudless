use async_trait::async_trait;
use aws_config::BehaviorVersion;
use aws_config::Region;
use aws_sdk_sesv2::Client;
use aws_sdk_sesv2::config::Credentials;
use aws_sdk_sesv2::types::{Body, Content, Destination, EmailContent, Message};

use crate::config::AppServerConfig;
use crate::core::{CoreError, CoreResult, ports::EmailPort};
use crate::infra::resend::ResendEmailAdapter;

/// AWS SES v2 email adapter for production use.
#[derive(Clone)]
pub struct SesEmailAdapter {
    client: Client,
    from_address: String,
}

/// Build the AWS config loader shared by the server's AWS clients (SES and media S3).
///
/// Uses explicit credentials when both `access_key_id` and `secret_access_key` are
/// set, otherwise the default AWS credential chain (instance profile, ECS task role,
/// etc.). Keeping this in one place means the BehaviorVersion pin and credential
/// handling cannot drift between the SES adapter and the media storage in `main.rs`.
pub fn aws_config_loader(
    region: &str,
    access_key_id: Option<&str>,
    secret_access_key: Option<&str>,
) -> aws_config::ConfigLoader {
    // Keep the pinned BehaviorVersion: newer versions turn on default retries and a
    // 3.1s connect timeout, which is a behaviour change to decide on separately.
    // With the legacy `rustls` SDK feature disabled, aws-smithy-runtime >= 1.15 serves
    // this version with the hyper 1.x / rustls 0.23 HTTPS client (see the tests below).
    #[allow(deprecated)]
    let mut loader = aws_config::defaults(BehaviorVersion::v2025_08_07())
        .region(Region::new(region.to_string()));

    if let (Some(key_id), Some(secret)) = (access_key_id, secret_access_key) {
        let credentials = Credentials::new(key_id, secret, None, None, "cloudless-api-server");
        loader = loader.credentials_provider(credentials);
    }
    loader
}

impl SesEmailAdapter {
    /// Construct from `AppServerConfig`.
    ///
    /// If `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY` are set, uses
    /// explicit credentials. Otherwise falls back to the default AWS
    /// credential chain (instance profile, ECS task role, etc.).
    pub async fn from_config(config: &AppServerConfig) -> Self {
        let aws_config = aws_config_loader(
            &config.aws_region,
            config.aws_access_key_id.as_deref(),
            config.aws_secret_access_key.as_deref(),
        )
        .load()
        .await;
        let client = Client::new(&aws_config);
        Self {
            client,
            from_address: config.ses_from_address.clone(),
        }
    }
}

#[async_trait]
impl EmailPort for SesEmailAdapter {
    async fn send_email(&self, to: &str, subject: &str, body_html: &str) -> CoreResult<()> {
        self.client
            .send_email()
            .from_email_address(&self.from_address)
            .destination(Destination::builder().to_addresses(to).build())
            .content(
                EmailContent::builder()
                    .simple(
                        Message::builder()
                            .subject(
                                Content::builder()
                                    .data(subject)
                                    .charset("UTF-8")
                                    .build()
                                    .map_err(|e| {
                                        CoreError::external_service("SES content error", e)
                                    })?,
                            )
                            .body(
                                Body::builder()
                                    .html(
                                        Content::builder()
                                            .data(body_html)
                                            .charset("UTF-8")
                                            .build()
                                            .map_err(|e| {
                                                CoreError::external_service("SES content error", e)
                                            })?,
                                    )
                                    .build(),
                            )
                            .build(),
                    )
                    .build(),
            )
            .send()
            .await
            .map_err(|e| CoreError::external_service("SES send_email failed", e))?;
        Ok(())
    }
}

/// Log-based email adapter for local development.
/// Logs the email details instead of actually sending.
#[derive(Clone)]
pub struct LogEmailAdapter;

#[async_trait]
impl EmailPort for LogEmailAdapter {
    async fn send_email(&self, to: &str, subject: &str, body_html: &str) -> CoreResult<()> {
        tracing::info!(
            "EMAIL [dev mode] to={}, subject={}, body_length={}",
            to,
            subject,
            body_html.len()
        );
        tracing::debug!("EMAIL body:\n{}", body_html);
        Ok(())
    }
}

/// Runtime email adapter — dispatches to SES, Resend, or the log sink.
///
/// Selected at startup via the `EMAIL_PROVIDER` env var ("ses", "resend", "log").
#[derive(Clone)]
pub enum EmailAdapter {
    Ses(SesEmailAdapter),
    Resend(ResendEmailAdapter),
    Log(LogEmailAdapter),
}

impl EmailAdapter {
    /// Build from config based on `email_provider`:
    /// - `"ses"`    → AWS SES v2
    /// - `"resend"` → Resend REST API (requires `RESEND_API_KEY`)
    /// - `"log"`    → log-only, no real sending (default for local dev)
    pub async fn from_config(config: &AppServerConfig) -> Self {
        match config.email_provider.as_str() {
            "ses" => {
                tracing::info!("Using SES email adapter");
                Self::Ses(SesEmailAdapter::from_config(config).await)
            }
            "resend" => {
                let api_key = config
                    .resend_api_key
                    .clone()
                    .expect("RESEND_API_KEY must be set when EMAIL_PROVIDER=resend");
                tracing::info!("Using Resend email adapter");
                Self::Resend(ResendEmailAdapter::new(
                    api_key,
                    config.resend_from_address.clone(),
                ))
            }
            _ => {
                tracing::info!("Using log email adapter (no real emails sent)");
                Self::Log(LogEmailAdapter)
            }
        }
    }
}

#[async_trait]
impl EmailPort for EmailAdapter {
    async fn send_email(&self, to: &str, subject: &str, body_html: &str) -> CoreResult<()> {
        match self {
            Self::Ses(adapter) => adapter.send_email(to, subject, body_html).await,
            Self::Resend(adapter) => adapter.send_email(to, subject, body_html).await,
            Self::Log(adapter) => adapter.send_email(to, subject, body_html).await,
        }
    }
}

#[cfg(test)]
mod tests {
    //! These tests guard the AWS SDK feature set in `api_server/Cargo.toml`.
    //!
    //! The SDK crates are built without their legacy `rustls` feature (hyper 0.14 /
    //! rustls 0.21). With our pinned BehaviorVersion, older aws-smithy-runtime
    //! releases only offered that legacy client, so dropping the feature there would
    //! leave the clients with no HTTP client at all and every SES / S3 call would fail
    //! at runtime. These tests point real SDK clients at a local TCP listener and
    //! check that a TLS ClientHello arrives, i.e. an HTTPS client is present.

    use std::time::Duration;

    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    use super::*;

    /// First byte of a TLS record carrying a handshake message (ClientHello).
    const TLS_HANDSHAKE_RECORD: u8 = 0x16;

    /// Start a listener on 127.0.0.1 and return its `https://` URL plus a task that
    /// resolves to the first byte the client sends (or `None` on timeout).
    async fn tls_probe_listener() -> (String, tokio::task::JoinHandle<Option<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local listener");
        let addr = listener.local_addr().expect("listener address");
        let probe = tokio::spawn(async move {
            let accept = tokio::time::timeout(Duration::from_secs(10), listener.accept()).await;
            let (mut socket, _) = accept.ok()?.ok()?;
            let mut first = [0u8; 1];
            socket.read_exact(&mut first).await.ok()?;
            Some(first[0])
        });
        (format!("https://{addr}"), probe)
    }

    /// Loader with fake static credentials and the local endpoint, so nothing ever
    /// reaches AWS and no credential chain lookup happens.
    async fn local_sdk_config(endpoint: &str) -> aws_config::SdkConfig {
        aws_config_loader("eu-west-1", Some("AKIDTESTONLY"), Some("test-secret-only"))
            .endpoint_url(endpoint)
            .load()
            .await
    }

    /// The SES client built from the shared loader opens a TLS connection.
    /// A failure here means the SDK has no default HTTPS client for our pinned
    /// BehaviorVersion: check the aws-sdk-* features and aws-smithy-runtime version.
    #[tokio::test]
    async fn ses_client_from_shared_loader_speaks_tls() {
        let (endpoint, probe) = tls_probe_listener().await;
        let client = Client::new(&local_sdk_config(&endpoint).await);

        // The request itself fails (the listener never answers the handshake); we only
        // care that it got as far as sending a ClientHello.
        let _ = tokio::time::timeout(
            Duration::from_secs(10),
            client
                .send_email()
                .from_email_address("a@example.com")
                .send(),
        )
        .await;

        assert_eq!(probe.await.expect("probe task"), Some(TLS_HANDSHAKE_RECORD));
    }

    /// Same check for the media S3 client, which `main.rs` builds from this loader.
    #[tokio::test]
    async fn s3_client_from_shared_loader_speaks_tls() {
        let (endpoint, probe) = tls_probe_listener().await;
        let sdk_config = local_sdk_config(&endpoint).await;
        let s3_config = aws_sdk_s3::config::Builder::from(&sdk_config)
            .force_path_style(true)
            .build();
        let client = aws_sdk_s3::Client::from_conf(s3_config);

        let _ = tokio::time::timeout(
            Duration::from_secs(10),
            client.head_bucket().bucket("probe").send(),
        )
        .await;

        assert_eq!(probe.await.expect("probe task"), Some(TLS_HANDSHAKE_RECORD));
    }
}
