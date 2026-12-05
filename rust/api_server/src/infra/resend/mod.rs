use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::core::{CoreError, CoreResult, ports::EmailPort};
use crate::infra::redact::{RedactedError, redact_emails};

const RESEND_API_URL: &str = "https://api.resend.com/emails";

/// Resend (resend.com) email adapter.
///
/// Sends transactional emails via the Resend REST API using a Bearer API key.
/// Use this as a drop-in replacement for SES while awaiting SES sandbox removal.
#[derive(Clone)]
pub struct ResendEmailAdapter {
    client: reqwest::Client,
    api_key: String,
    from_address: String,
    /// Endpoint emails are posted to: always `RESEND_API_URL` outside tests, where
    /// a local server stands in so no real provider is called.
    api_url: String,
}

impl ResendEmailAdapter {
    /// Build adapter from an API key and sender address.
    pub fn new(api_key: String, from_address: String) -> Self {
        Self {
            client: reqwest::Client::new(),
            api_key,
            from_address,
            api_url: RESEND_API_URL.to_string(),
        }
    }
}

/// JSON body sent to the Resend API.
#[derive(Debug, Serialize)]
struct ResendEmailRequest<'a> {
    from: &'a str,
    to: Vec<&'a str>,
    subject: &'a str,
    html: &'a str,
}

/// Minimal fields we care about from the Resend API response.
#[derive(Debug, Deserialize)]
struct ResendEmailResponse {
    id: Option<String>,
    // Resend returns `message` on errors alongside a non-2xx status.
    // We surface the raw body via the error path instead.
}

#[async_trait]
impl EmailPort for ResendEmailAdapter {
    /// Send an HTML email via the Resend API.
    ///
    /// Returns `CoreError::ExternalService` on HTTP or API-level failures.
    async fn send_email(&self, to: &str, subject: &str, body_html: &str) -> CoreResult<()> {
        let payload = ResendEmailRequest {
            from: &self.from_address,
            to: vec![to],
            subject,
            html: body_html,
        };

        let response = self
            .client
            .post(&self.api_url)
            .bearer_auth(&self.api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                CoreError::external_service(
                    "Resend HTTP request failed",
                    RedactedError::from_error(&e),
                )
            })?;

        let status = response.status();
        if !status.is_success() {
            // Capture the body for diagnostics without swallowing the error. Resend
            // error messages can quote addresses (e.g. an invalid `to`), so any email
            // address in it is redacted before it can reach a log line.
            let body = response
                .text()
                .await
                .unwrap_or_else(|_| "<unreadable body>".to_string());
            return Err(CoreError::ExternalService {
                message: format!("Resend API returned {}: {}", status, redact_emails(&body)),
                source: None,
            });
        }

        let resend_response: ResendEmailResponse = response.json().await.map_err(|e| {
            CoreError::external_service(
                "Resend response parse error",
                RedactedError::from_error(&e),
            )
        })?;

        // No recipient here: email addresses must never reach the log.
        tracing::info!(
            email_id = ?resend_response.id,
            subject = subject,
            "Resend email sent"
        );

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verify the adapter is constructable and fields are set correctly.
    /// Does not make real HTTP calls — live sending is covered by integration tests.
    #[test]
    fn test_new_stores_fields() {
        let adapter = ResendEmailAdapter::new(
            "re_test_key_123".to_string(),
            "noreply@example.com".to_string(),
        );
        assert_eq!(adapter.api_key, "re_test_key_123");
        assert_eq!(adapter.from_address, "noreply@example.com");
    }

    /// Verify the request payload serialises to the shape Resend expects.
    ///
    /// Resend requires `from`, `to` (array), `subject`, and `html` fields.
    /// A mismatch here would cause silent 422 errors from their API.
    #[test]
    fn test_request_payload_serialization() {
        let payload = ResendEmailRequest {
            from: "noreply@example.com",
            to: vec!["user@example.com"],
            subject: "Verify your email",
            html: "<p>Your code is <b>123456</b></p>",
        };

        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["from"], "noreply@example.com");
        assert_eq!(json["to"][0], "user@example.com");
        assert_eq!(json["subject"], "Verify your email");
        assert_eq!(json["html"], "<p>Your code is <b>123456</b></p>");
    }

    /// Verify `to` is always serialised as an array, even for a single recipient.
    ///
    /// Resend's API requires `to` to be an array; passing a plain string causes a 422.
    #[test]
    fn test_to_field_is_always_array() {
        let payload = ResendEmailRequest {
            from: "noreply@example.com",
            to: vec!["single@example.com"],
            subject: "Test",
            html: "<p>hi</p>",
        };

        let json = serde_json::to_value(&payload).unwrap();
        assert!(
            json["to"].is_array(),
            "`to` must be a JSON array for the Resend API"
        );
        assert_eq!(json["to"].as_array().unwrap().len(), 1);
    }

    /// Adapter pointed at a local one-shot server instead of api.resend.com.
    fn local_adapter(base_url: &str) -> ResendEmailAdapter {
        ResendEmailAdapter {
            api_url: format!("{base_url}/emails"),
            ..ResendEmailAdapter::new("re_test_key".to_string(), "sender@example.org".to_string())
        }
    }

    /// Outside tests the adapter always posts to the real Resend endpoint.
    #[test]
    fn test_new_uses_resend_endpoint() {
        let adapter = ResendEmailAdapter::new("k".to_string(), "a@example.com".to_string());
        assert_eq!(adapter.api_url, RESEND_API_URL);
    }

    /// A failed Resend response whose body quotes addresses (plain and JSON-escaped)
    /// keeps the status and the rest of the message but no address, both in the
    /// Display chain `web_app_error.rs` logs and in `{:?}`.
    #[tokio::test]
    async fn test_failed_response_redacts_addresses() {
        let body = r#"{"statusCode":422,"name":"validation_error","message":"Invalid `to` field: rcpt@example.com is not valid; from sender\u0040example.org"}"#;
        let base = crate::infra::redact::test_http::serve_once(
            "422 Unprocessable Entity",
            &[("content-type", "application/json")],
            body.to_string(),
        )
        .await;

        let err = local_adapter(&base)
            .send_email("rcpt@example.com", "Subject", "<p>hi</p>")
            .await
            .expect_err("a 422 response is an error");

        let chain = crate::web::web_app_error::format_error_chain(&err);
        let debug = format!("{err:?}");
        for logged in [&chain, &debug] {
            for leaked in ["rcpt", "sender", "example.com", "example.org"] {
                assert!(!logged.contains(leaked), "{leaked:?} leaked into {logged}");
            }
        }
        assert!(matches!(err, CoreError::ExternalService { .. }));
        assert!(
            chain.starts_with(
                "External service error: Resend API returned 422 Unprocessable Entity: "
            )
        );
        assert!(chain.contains(r#""name":"validation_error""#), "{chain}");
        assert!(
            chain.contains("Invalid `to` field: [redacted-email] is not valid"),
            "{chain}"
        );
    }

    /// A 2xx response that is not the expected JSON: the parse error is still an
    /// ExternalService error and its text carries no address.
    #[tokio::test]
    async fn test_parse_error_redacts_addresses() {
        let base = crate::infra::redact::test_http::serve_once(
            "200 OK",
            &[("content-type", "application/json")],
            "not json for rcpt@example.com".to_string(),
        )
        .await;

        let err = local_adapter(&base)
            .send_email("rcpt@example.com", "Subject", "<p>hi</p>")
            .await
            .expect_err("an unparsable body is an error");

        let chain = crate::web::web_app_error::format_error_chain(&err);
        assert!(matches!(err, CoreError::ExternalService { .. }));
        assert!(chain.starts_with("External service error: Resend response parse error -> "));
        assert!(!chain.contains("example.com") && !format!("{err:?}").contains("example.com"));
    }

    /// A transport failure (nothing listening) is an ExternalService error whose
    /// text says what failed, with no address in it.
    #[tokio::test]
    async fn test_transport_error_is_external_service() {
        // Bind then drop a listener to get a local port nobody is listening on.
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            l.local_addr().expect("addr").port()
        };
        let err = local_adapter(&format!("http://127.0.0.1:{port}"))
            .send_email("rcpt@example.com", "Subject", "<p>hi</p>")
            .await
            .expect_err("connection refused is an error");

        let chain = crate::web::web_app_error::format_error_chain(&err);
        assert!(matches!(err, CoreError::ExternalService { .. }));
        assert!(chain.starts_with("External service error: Resend HTTP request failed -> "));
        assert!(!chain.contains("rcpt") && !format!("{err:?}").contains("rcpt"));
    }
}
