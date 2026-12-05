//! Redaction of email addresses from text that comes from outside providers.
//!
//! Provider error text (SES rejection messages, Resend and Dodo error bodies, serde
//! errors quoting a payload value) can contain email addresses. That text ends up in
//! `CoreError`, whose Display chain `web_app_error.rs` logs and whose Debug form other
//! log lines print. Redacting where the error is built covers every later log line.
//!
//! [`redact_emails`] replaces *any* address, not only a known recipient, in its plain,
//! percent-encoded (`%40`), JSON-escaped (`@`) and HTML-entity (`&#64;`, `&#x40;`)
//! forms. [`RedactedError`] holds the redacted text of a whole error chain and has no
//! source, so neither Display, Debug nor a chain walk can reach the original error.

use std::error::Error;
use std::fmt;

/// Placeholder written in place of every redacted address.
pub const REDACTED_EMAIL: &str = "[redacted-email]";

/// Ways an `@` can be written in provider text. Matched ignoring ASCII case, so
/// `%40`, `@` and `&#X40;` are all covered. `\\u0040` is the JSON escape after
/// one more round of escaping (a JSON body printed inside a Debug string or nested in
/// another JSON string); it comes before `@` so the longer form wins.
const AT_FORMS: [&str; 6] = ["@", "%40", "\\\\u0040", "\\u0040", "&#64;", "&#x40;"];

/// Bytes allowed in the local part (before the `@`). This is the practical set used
/// by real addresses; `%` is included so percent-encoded local parts (`a%2Bb`) are
/// consumed whole. Non-ASCII bytes are allowed for internationalised addresses (they
/// are always whole UTF-8 sequences, so slicing stays on char boundaries).
fn is_local_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-') || b >= 0x80
}

/// Bytes allowed in the domain (after the `@`): labels, dots and hyphens.
fn is_domain_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-') || b >= 0x80
}

/// If one of [`AT_FORMS`] starts at `i`, return its length in bytes.
fn at_form_len(bytes: &[u8], i: usize) -> Option<usize> {
    AT_FORMS.iter().map(|f| f.as_bytes()).find_map(|form| {
        let end = i.checked_add(form.len())?;
        let candidate = bytes.get(i..end)?;
        candidate.eq_ignore_ascii_case(form).then_some(form.len())
    })
}

/// Replace every email address in `text` with [`REDACTED_EMAIL`].
///
/// An address is a non-empty local part, one of the `@` forms, and a domain with at
/// least one dot and a non-empty label after it (`user@example.com`, not `@team` or
/// `name@host`). Everything else in the text is kept, so status codes, error codes
/// and the rest of a provider message stay available for diagnosis.
pub fn redact_emails(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    // `copied` = how much of `text` is already in `out`; `i` = scan position.
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        let Some(at_len) = at_form_len(bytes, i) else {
            i += 1;
            continue;
        };

        // Expand left over the local part, but never into text already copied.
        let mut start = i;
        while start > copied && is_local_byte(bytes[start - 1]) {
            start -= 1;
        }

        // Expand right over the domain, then drop trailing dots/hyphens
        // ("write to user@example.com." keeps its full stop).
        let domain_start = i + at_len;
        let mut end = domain_start;
        while end < bytes.len() && is_domain_byte(bytes[end]) {
            end += 1;
        }
        while end > domain_start && matches!(bytes[end - 1], b'.' | b'-') {
            end -= 1;
        }

        let domain = &bytes[domain_start..end];
        let has_dotted_domain = domain
            .iter()
            .rposition(|&b| b == b'.')
            .is_some_and(|dot| dot > 0 && dot + 1 < domain.len());

        if start < i && has_dotted_domain {
            out.push_str(&text[copied..start]);
            out.push_str(REDACTED_EMAIL);
            copied = end;
            i = end;
        } else {
            i += at_len;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// The text of a provider error (its whole source chain) with email addresses
/// redacted, kept as an error so it can be a `CoreError` source.
///
/// It deliberately has no `source()`: the original error stays out of reach of
/// `format_error_chain`, `{:?}` and anything else that walks or prints the chain.
#[derive(Clone, PartialEq, Eq)]
pub struct RedactedError {
    text: String,
}

impl RedactedError {
    /// Redact already-formatted provider text.
    pub fn from_text(text: &str) -> Self {
        Self {
            text: redact_emails(text),
        }
    }

    /// Redact an error's Display text and that of every error in its source chain,
    /// joined with ": " (the same detail a chain walk would print).
    pub fn from_error(err: &(dyn Error + 'static)) -> Self {
        let mut text = err.to_string();
        let mut current = err.source();
        while let Some(cause) = current {
            let cause_text = cause.to_string();
            // Wrapper errors often repeat their cause's text; don't print it twice.
            if !text.ends_with(&cause_text) {
                text.push_str(": ");
                text.push_str(&cause_text);
            }
            current = cause.source();
        }
        Self::from_text(&text)
    }

    /// The redacted text.
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for RedactedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl fmt::Debug for RedactedError {
    /// Same redacted text as Display, so `{:?}` of a `CoreError` cannot leak either.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("RedactedError").field(&self.text).finish()
    }
}

impl Error for RedactedError {}

/// Test support: a one-shot local HTTP server, so provider clients (SES, Resend,
/// Dodo) can be pointed at it and fail with a chosen response. No real provider
/// is ever called.
#[cfg(test)]
pub(crate) mod test_http {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Serve exactly one request with `status` (e.g. "400 Bad Request"), the extra
    /// `headers` and `body`, then close. Returns the `http://127.0.0.1:port` base URL.
    pub(crate) async fn serve_once(
        status: &'static str,
        headers: &'static [(&'static str, &'static str)],
        body: String,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local listener");
        let addr = listener.local_addr().expect("listener address");
        tokio::spawn(async move {
            let Ok(Ok((mut socket, _))) =
                tokio::time::timeout(Duration::from_secs(10), listener.accept()).await
            else {
                return;
            };
            read_request(&mut socket).await;
            let mut response = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n",
                body.len()
            );
            for (name, value) in headers {
                response.push_str(&format!("{name}: {value}\r\n"));
            }
            response.push_str("\r\n");
            response.push_str(&body);
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
        });
        format!("http://{addr}")
    }

    /// Read the request head and its `content-length` body so the client sees a
    /// normal exchange (an unread body could reset the connection).
    async fn read_request(socket: &mut tokio::net::TcpStream) {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let Ok(Ok(n)) =
                tokio::time::timeout(Duration::from_secs(5), socket.read(&mut chunk)).await
            else {
                return;
            };
            if n == 0 {
                return;
            }
            buf.extend_from_slice(&chunk[..n]);
            let Some(head_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).to_ascii_lowercase();
            let body_len = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if buf.len() >= head_end + 4 + body_len {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! Provider text reaches the server log through `CoreError`. These tests pin
    //! down what `redact_emails` removes (every address form) and what it must keep
    //! (status, error codes, the rest of the message), and that `RedactedError`
    //! never exposes the original text through Display, Debug or `source()`.

    use super::*;

    /// A plain address is replaced and the surrounding diagnosis text is kept.
    #[test]
    fn plain_address_is_redacted_and_context_kept() {
        let text = "MessageRejected: Email address is not verified. The following \
                    identities failed the check in region EU-WEST-1: user.name+tag@example.co.uk";
        let out = redact_emails(text);
        assert_eq!(
            out,
            "MessageRejected: Email address is not verified. The following \
             identities failed the check in region EU-WEST-1: [redacted-email]"
        );
    }

    /// Every address in the text goes, not only a known recipient.
    #[test]
    fn every_address_is_redacted() {
        let out =
            redact_emails("from noreply@cloudless.example to a@b.io, cc: x_y-z@sub.domain.org");
        assert_eq!(
            out,
            "from [redacted-email] to [redacted-email], cc: [redacted-email]"
        );
    }

    /// Percent-encoded addresses (`%40`, either case), including an encoded `+`.
    #[test]
    fn percent_encoded_address_is_redacted() {
        let out =
            redact_emails("GET /v1/customers?email=user%2Bx%40Example.com&page=2 and a%40b.io");
        assert_eq!(
            out,
            "GET /v1/customers?email=[redacted-email]&page=2 and [redacted-email]"
        );
    }

    /// JSON-escaped `@` (`@`, either case) inside a provider JSON body.
    #[test]
    fn json_escaped_address_is_redacted() {
        let body = r#"{"statusCode":422,"name":"validation_error","message":"Invalid `to`: user@example.com, ADMIN@EXAMPLE.ORG"}"#;
        let out = redact_emails(body);
        assert_eq!(
            out,
            r#"{"statusCode":422,"name":"validation_error","message":"Invalid `to`: [redacted-email], [redacted-email]"}"#
        );
    }

    /// A JSON escape escaped once more (`\\u0040`), as seen when a JSON body is
    /// printed inside a Debug string.
    #[test]
    fn double_escaped_json_address_is_redacted() {
        let out = redact_emails(r#"body: "{\"to\":\"other\\u0040example.net\"}""#);
        assert_eq!(out, r#"body: "{\"to\":\"[redacted-email]\"}""#);
    }

    /// HTML-entity `@` forms, as an HTML error page might contain.
    #[test]
    fn html_entity_address_is_redacted() {
        let out = redact_emails("<p>user&#64;example.com and user&#x40;example.com</p>");
        assert_eq!(out, "<p>[redacted-email] and [redacted-email]</p>");
    }

    /// Addresses inside quotes, ARNs and URLs are cut out cleanly.
    #[test]
    fn address_embedded_in_json_arn_and_url_is_redacted() {
        let out = redact_emails(
            r#"{"email":"user@example.com"} arn:aws:ses:eu-west-1:123:identity/user@example.com mailto:user@example.com."#,
        );
        assert_eq!(
            out,
            r#"{"email":"[redacted-email]"} arn:aws:ses:eu-west-1:123:identity/[redacted-email] mailto:[redacted-email]."#
        );
    }

    /// Things that only look a bit like addresses are left alone: a lone `@`, a
    /// handle, a missing domain, a host without a dot, an encoded `@` with nothing
    /// around it.
    #[test]
    fn non_addresses_are_kept() {
        for text in [
            "@team please check",
            "user@ example.com",
            "name@localhost",
            "50%40 off",
            "a@.com",
            "trailing@example.",
            "",
        ] {
            assert_eq!(redact_emails(text), text, "should not change: {text:?}");
        }
    }

    /// Non-ASCII text around an address survives, and an internationalised address
    /// is still redacted (no panic on char boundaries).
    #[test]
    fn non_ascii_text_is_kept_and_idn_address_redacted() {
        let out = redact_emails("Grüße — müller@bücher.de — ok ✓");
        assert_eq!(out, "Grüße — [redacted-email] — ok ✓");
    }

    /// A chain of errors: every level's text is included and redacted, Debug shows
    /// the same redacted text, and there is no source to walk back to the original.
    #[test]
    fn redacted_error_covers_the_whole_chain_and_hides_the_source() {
        #[derive(Debug)]
        struct Inner;
        impl fmt::Display for Inner {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("identity user@example.com is not verified")
            }
        }
        impl Error for Inner {}

        #[derive(Debug)]
        struct Outer(Inner);
        impl fmt::Display for Outer {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("service error")
            }
        }
        impl Error for Outer {
            fn source(&self) -> Option<&(dyn Error + 'static)> {
                Some(&self.0)
            }
        }

        let redacted = RedactedError::from_error(&Outer(Inner));
        assert_eq!(
            redacted.to_string(),
            "service error: identity [redacted-email] is not verified"
        );
        assert!(!format!("{redacted:?}").contains("example.com"));
        assert!(redacted.source().is_none());
    }

    /// A cause whose text the wrapper already ends with is not printed twice.
    #[test]
    fn repeated_cause_text_is_not_duplicated() {
        #[derive(Debug)]
        struct Same(&'static str, Option<Box<Same>>);
        impl fmt::Display for Same {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.0)
            }
        }
        impl Error for Same {
            fn source(&self) -> Option<&(dyn Error + 'static)> {
                self.1.as_deref().map(|e| e as &(dyn Error + 'static))
            }
        }
        let err = Same("timed out", Some(Box::new(Same("timed out", None))));
        assert_eq!(RedactedError::from_error(&err).as_str(), "timed out");
    }
}
