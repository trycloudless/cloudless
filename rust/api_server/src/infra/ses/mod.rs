use async_trait::async_trait;
use aws_config::BehaviorVersion;
use aws_config::Region;
use aws_sdk_sesv2::Client;
use aws_sdk_sesv2::config::Credentials;
use aws_sdk_sesv2::error::SdkError;
use aws_sdk_sesv2::operation::RequestId;
use aws_sdk_sesv2::operation::send_email::SendEmailError;
use aws_sdk_sesv2::types::{Body, Content, Destination, EmailContent, Message};

use crate::config::AppServerConfig;
use crate::core::{CoreError, CoreResult, ports::EmailPort};
use crate::infra::redact::{REDACTED_EMAIL, RedactedError};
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
                                        CoreError::external_service(
                                            "SES content error",
                                            RedactedError::from_error(&e),
                                        )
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
                                                CoreError::external_service(
                                                    "SES content error",
                                                    RedactedError::from_error(&e),
                                                )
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
            .map_err(|e| {
                CoreError::external_service("SES send_email failed", ses_send_error(&e))
            })?;
        Ok(())
    }
}

/// Turn an SES `send_email` failure into a log-safe error source.
///
/// SES rejection messages can quote addresses ("identities failed the check ...:
/// user@example.com"), and the SDK error's Debug form includes the raw HTTP
/// response. Keep only the HTTP status, the Display text of the error chain (error
/// code and message) and the request id, with every email address redacted, and
/// drop the SDK error itself so nothing later can print the unredacted text.
fn ses_send_error(
    err: &SdkError<SendEmailError, aws_sdk_sesv2::config::http::HttpResponse>,
) -> RedactedError {
    // The Display chain only: `DisplayErrorContext` (and Debug) also print the raw
    // HTTP response, body and headers included.
    let chain = RedactedError::from_error(err);
    let mut text = String::new();
    if let Some(raw) = err.raw_response() {
        text.push_str(&format!("HTTP {}: ", raw.status().as_u16()));
    }
    text.push_str(chain.as_str());
    if let Some(request_id) = err.request_id() {
        text.push_str(&format!(" (request id {request_id})"));
    }
    RedactedError::from_text(&text)
}

/// Name of the env setting that opts in to logging email bodies with the log adapter.
pub const EMAIL_LOG_BODY_ENV: &str = "EMAIL_LOG_BODY";

/// Placeholder written in place of the recipient address wherever it appears.
const REDACTED_ADDRESS: &str = REDACTED_EMAIL;

/// Parse the `EMAIL_LOG_BODY` setting.
///
/// Only an explicit "on" value (`1`, `true`, `yes`, `on`, any case, surrounding
/// whitespace ignored) turns body logging on. Unset, empty and unrecognised values
/// mean off: the body carries live password reset links, so a typo must never turn
/// it on by accident.
pub fn email_log_body_enabled(raw: Option<&str>) -> bool {
    match raw {
        Some(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        None => false,
    }
}

/// Percent-encode `input`, leaving the bytes for which `keep` is true as they are.
/// Used to build the encoded forms an address can take inside a link.
fn percent_encode_with(input: &str, keep: impl Fn(u8) -> bool) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.bytes() {
        if keep(byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// HTML-escape `input` the way Tera's autoescape does (`& < > " ' /`), so an address
/// rendered into a template is still recognised.
fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            '/' => out.push_str("&#x2F;"),
            other => out.push(other),
        }
    }
    out
}

/// Replace every ASCII-case-insensitive occurrence of `needle` in `haystack`.
///
/// ASCII lowercasing never changes byte lengths or touches non-ASCII bytes, so
/// match offsets found in the lowercased copy are valid in the original.
fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    let lower_haystack = haystack.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut last = 0;
    for (start, _) in lower_haystack.match_indices(&lower_needle) {
        out.push_str(&haystack[last..start]);
        out.push_str(replacement);
        last = start + needle.len();
    }
    out.push_str(&haystack[last..]);
    out
}

/// Remove the recipient address from `text`: the plain address, its HTML-escaped form,
/// and its percent-encoded forms (strict RFC 3986, and `encodeURIComponent`-style),
/// all matched ignoring ASCII case so `%40` and `%40`/`%2b`/`%2B` variants are covered.
pub fn redact_address(text: &str, address: &str) -> String {
    let address = address.trim();
    if address.is_empty() {
        return text.to_string();
    }
    let unreserved = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~');
    let uri_component = |b: u8| unreserved(b) || matches!(b, b'!' | b'\'' | b'(' | b')' | b'*');
    let mut variants = vec![
        address.to_string(),
        html_escape(address),
        percent_encode_with(address, unreserved),
        percent_encode_with(address, uri_component),
    ];
    // Longest first, so a longer encoded form is not partly consumed by a shorter one.
    variants.sort_by_key(|v| std::cmp::Reverse(v.len()));
    variants.dedup();
    variants.iter().fold(text.to_string(), |acc, variant| {
        replace_ascii_case_insensitive(&acc, variant, REDACTED_ADDRESS)
    })
}

/// Log-based email adapter for local development (`EMAIL_PROVIDER=log`).
///
/// Nothing is sent. The recipient address is never logged, at any level. By default
/// only the redacted subject and the body length are logged; the body itself (which
/// holds live password reset links) is logged only when `EMAIL_LOG_BODY` is turned
/// on, and even then with the recipient address redacted.
#[derive(Clone, Debug, Default)]
pub struct LogEmailAdapter {
    log_body: bool,
}

impl LogEmailAdapter {
    /// Create the adapter; `log_body` comes from [`email_log_body_enabled`].
    pub fn new(log_body: bool) -> Self {
        Self { log_body }
    }

    /// Build the lines this adapter logs for one email: a summary line, and the body
    /// only when body logging is on. Kept pure so the tests can check exactly what
    /// would be written to the log.
    fn log_lines(&self, to: &str, subject: &str, body_html: &str) -> (String, Option<String>) {
        let summary = format!(
            "EMAIL [dev mode] subject={}, body_length={}, body_logged={}",
            redact_address(subject, to),
            body_html.len(),
            self.log_body
        );
        let body = self
            .log_body
            .then(|| format!("EMAIL body:\n{}", redact_address(body_html, to)));
        (summary, body)
    }
}

#[async_trait]
impl EmailPort for LogEmailAdapter {
    async fn send_email(&self, to: &str, subject: &str, body_html: &str) -> CoreResult<()> {
        let (summary, body) = self.log_lines(to, subject, body_html);
        tracing::info!("{}", summary);
        if let Some(body) = body {
            // Explicit opt-in, so log at info: the self-hosted compose runs with
            // RUST_LOG=info and must be able to show it.
            tracing::info!("{}", body);
        }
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
                let log_body = email_log_body_enabled(config.email_log_body.as_deref());
                if log_body {
                    tracing::warn!(
                        "Using log email adapter (no real emails sent). {}=on: email bodies, \
                         including live password reset links, are written to the log. \
                         Use only for local or trusted setups.",
                        EMAIL_LOG_BODY_ENV
                    );
                } else {
                    tracing::info!(
                        "Using log email adapter (no real emails sent; bodies not logged, \
                         set {}=true to log them)",
                        EMAIL_LOG_BODY_ENV
                    );
                }
                Self::Log(LogEmailAdapter::new(log_body))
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

    /// An SES rejection whose message quotes addresses (plain, `%40` and JSON-escaped
    /// `\u0040`) must not put any of them in the server log. The real SES client is
    /// pointed at a local one-shot server that answers 400 MessageRejected; the test
    /// then checks the error exactly as `web_app_error.rs` logs it (Display chain)
    /// and as `{:?}` log lines print it, and that the diagnosis (status, error code,
    /// the rest of the message) is still there.
    #[tokio::test]
    async fn ses_send_error_redacts_addresses_and_keeps_diagnosis() {
        let body = r#"{"message":"Email address is not verified. The following identities failed the check in region EU-WEST-1: rcpt@example.com, sender%40example.org, other\u0040example.net"}"#;
        let endpoint = crate::infra::redact::test_http::serve_once(
            "400 Bad Request",
            &[
                ("content-type", "application/json"),
                ("x-amzn-ErrorType", "MessageRejected"),
                ("x-amzn-RequestId", "req-1234"),
            ],
            body.to_string(),
        )
        .await;
        let adapter = SesEmailAdapter {
            client: Client::new(&local_sdk_config(&endpoint).await),
            from_address: "sender@example.org".to_string(),
        };

        let err = tokio::time::timeout(
            Duration::from_secs(20),
            adapter.send_email("rcpt@example.com", "Subject", "<p>body</p>"),
        )
        .await
        .expect("SES call finished")
        .expect_err("a 400 response is an error");

        let chain = crate::web::web_app_error::format_error_chain(&err);
        let debug = format!("{err:?}");
        for logged in [&chain, &debug] {
            for leaked in [
                "rcpt",
                "sender",
                "other",
                "example.com",
                "example.org",
                "example.net",
            ] {
                assert!(!logged.contains(leaked), "{leaked:?} leaked into {logged}");
            }
        }
        assert!(matches!(err, CoreError::ExternalService { .. }));
        assert!(chain.starts_with("External service error: SES send_email failed -> HTTP 400: "));
        assert!(
            chain.contains("MessageRejected"),
            "error code kept: {chain}"
        );
        assert!(
            chain.contains("Email address is not verified"),
            "message kept: {chain}"
        );
        assert!(chain.contains("EU-WEST-1: [redacted-email], [redacted-email], [redacted-email]"));
        assert!(
            chain.contains("(request id req-1234)"),
            "request id kept: {chain}"
        );
        // The raw response (body, headers) is not carried at all.
        assert!(
            !debug.contains("SdkBody") && !debug.contains("x-amzn"),
            "{debug}"
        );
    }
}

#[cfg(test)]
mod log_email_adapter_tests {
    //! The log adapter is what local and self-hosted installs use by default. These
    //! tests pin down two promises: the recipient address never reaches the log, and
    //! the body (with its live reset link) is logged only after an explicit opt-in.

    use super::*;

    const TO: &str = "Jane.Doe+backup@Example.com";

    /// A reset email whose subject and body mention the recipient in every form a
    /// template could produce: plain, different case, HTML-escaped and URL-encoded.
    fn sample_email() -> (&'static str, String) {
        let subject = "Reset the password for Jane.Doe+backup@Example.com";
        let body = format!(
            "<p>Hi jane.doe+backup@example.com</p>\
             <a href=\"https://app.test/reset-password?token=tok123&email={}\">reset</a>\
             <a href=\"https://app.test/x?e={}\">lower-hex</a>",
            "Jane.Doe%2Bbackup%40Example.com", "jane.doe%2bbackup%40example.com"
        );
        (subject, body)
    }

    /// Fail with a clear message if any form of the address survived.
    fn assert_no_address(text: &str) {
        let lower = text.to_ascii_lowercase();
        for needle in ["jane.doe", "%40example.com", "@example.com"] {
            assert!(
                !lower.contains(needle),
                "address leaked ({needle}) in: {text}"
            );
        }
    }

    /// Unset and empty settings mean off: body logging is opt-in only.
    #[test]
    fn body_logging_is_off_by_default() {
        assert!(!email_log_body_enabled(None));
        assert!(!email_log_body_enabled(Some("")));
        assert!(!email_log_body_enabled(Some("   ")));
    }

    /// The documented "on" values, in any case and with stray whitespace, turn it on.
    #[test]
    fn explicit_on_values_enable_body_logging() {
        for value in ["1", "true", "TRUE", " yes ", "On"] {
            assert!(
                email_log_body_enabled(Some(value)),
                "{value:?} should be on"
            );
        }
    }

    /// Typos and other values must not turn on logging of live reset links.
    #[test]
    fn unrecognised_values_mean_off() {
        for value in ["0", "false", "off", "no", "ture", "enable", "2", "y"] {
            assert!(
                !email_log_body_enabled(Some(value)),
                "{value:?} should be off"
            );
        }
    }

    /// Default adapter: one summary line, no body, and no address anywhere.
    #[test]
    fn default_adapter_logs_no_body_and_no_address() {
        let (subject, body) = sample_email();
        let (summary, logged_body) = LogEmailAdapter::default().log_lines(TO, subject, &body);
        assert!(logged_body.is_none(), "body must not be logged when off");
        assert_no_address(&summary);
        assert!(summary.contains(&format!("body_length={}", body.len())));
        assert!(summary.contains("body_logged=false"));
    }

    /// Opted in: the body is logged with the reset token intact (so local password
    /// reset still works from the log) but with every form of the address removed.
    #[test]
    fn opted_in_adapter_logs_redacted_body_with_working_link() {
        let (subject, body) = sample_email();
        let (summary, logged_body) = LogEmailAdapter::new(true).log_lines(TO, subject, &body);
        let logged_body = logged_body.expect("body must be logged when on");
        assert_no_address(&summary);
        assert_no_address(&logged_body);
        assert!(logged_body.contains("https://app.test/reset-password?token=tok123"));
        assert!(logged_body.contains(REDACTED_ADDRESS));
    }

    /// Tera autoescape turns `'` into `&#x27;` and `/` into `&#x2F;`; that form of an
    /// address must be redacted too.
    #[test]
    fn html_escaped_address_is_redacted() {
        let to = "o'neil/x@example.org";
        let text = "Hi o&#x27;neil&#x2F;x@example.org and O'NEIL/X@EXAMPLE.ORG";
        let out = redact_address(text, to);
        assert_eq!(out, format!("Hi {REDACTED_ADDRESS} and {REDACTED_ADDRESS}"));
    }

    /// An empty address leaves the text alone instead of inserting placeholders
    /// between every character.
    #[test]
    fn empty_address_leaves_text_unchanged() {
        assert_eq!(redact_address("hello", ""), "hello");
        assert_eq!(redact_address("hello", "  "), "hello");
    }

    /// Non-ASCII text around the address must not shift offsets or panic.
    #[test]
    fn redaction_keeps_non_ascii_text_intact() {
        let out = redact_address("Grüße, a@b.de — ünd A@B.DE", "a@b.de");
        assert_eq!(
            out,
            format!("Grüße, {REDACTED_ADDRESS} — ünd {REDACTED_ADDRESS}")
        );
    }
}
