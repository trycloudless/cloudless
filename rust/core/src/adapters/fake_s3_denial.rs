//! Test-only S3 endpoint, served over plain HTTP on 127.0.0.1, that denies requests
//! with a 403 and a chosen S3 error code, optionally after letting a first batch
//! of requests through.
//!
//! Why it exists: whether rejected keys mark a storage for reconnect depends on the
//! exact error the real AWS SDK hands back for a 403 (the code in the XML body, or
//! no code at all for HEAD, which S3 answers without a body). This stub lets tests
//! run the real SDK, the real [`S3StorageAdaptor`] error mapping and the real backup
//! job loop against those responses, with no AWS account, network or secret.
//!
//! It is a tiny HTTP/1.1 server on tokio (no extra dependency): one request per
//! connection, `Content-Length` and chunked request bodies.
//!
//! [`S3StorageAdaptor`]: crate::adapters::s3_storage_adaptor::S3StorageAdaptor

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use aws_sdk_s3::Client;
use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::adapters::s3_storage_adaptor::S3StorageAdaptor;

/// Bucket every adaptor from [`adaptor_for`] uses.
pub(crate) const FAKE_BUCKET: &str = "family-backups";

/// One request the stub received: method and path (with query).
pub(crate) type SeenRequest = (String, String);

/// A running stub: its endpoint URL and every request it received, in order.
pub(crate) struct DenyingS3 {
    pub endpoint: String,
    pub seen: Arc<Mutex<Vec<SeenRequest>>>,
}

impl DenyingS3 {
    /// Methods of the requests seen so far, in order.
    pub(crate) fn methods(&self) -> Vec<String> {
        self.seen
            .lock()
            .expect("stub log")
            .iter()
            .map(|(m, _)| m.clone())
            .collect()
    }
}

/// Body of an S3 error response with the given code.
fn s3_error_xml(code: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>{code}</Code>\
         <Message>denied by stub</Message><RequestId>STUB</RequestId></Error>"
    )
}

/// Reads one HTTP/1.1 request (headers and body) from `socket`.
///
/// The body is read by `Content-Length`, or up to the closing empty line of a
/// chunked body, so the stub never answers before the client finished sending
/// (which would show up as a network error instead of a 403).
async fn read_request(socket: &mut TcpStream) -> Option<SeenRequest> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = socket.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut first = head.lines().next()?.split_whitespace();
    let method = first.next()?.to_string();
    let path = first.next()?.to_string();
    let header = |name: &str| {
        head.lines().find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_ascii_lowercase())
        })
    };
    let content_length: Option<usize> = header("content-length").and_then(|v| v.parse().ok());
    let chunked = header("transfer-encoding").is_some_and(|v| v.contains("chunked"));
    let body_done = |body: &[u8]| match content_length {
        Some(len) => body.len() >= len,
        None if chunked => body.ends_with(b"\r\n\r\n") && body.len() >= 5,
        None => true,
    };
    while !body_done(&buf[header_end..]) {
        let n = socket.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    Some((method, path))
}

/// The answer of a working, empty-ish bucket: HEAD finds nothing (404, so the
/// backup uploads), PUT succeeds, anything else is `NoSuchKey`.
fn allowed_response(method: &str) -> (u16, &'static str, String) {
    match method {
        "HEAD" => (404, "Not Found", String::new()),
        "PUT" => (200, "OK", String::new()),
        _ => (404, "Not Found", s3_error_xml("NoSuchKey")),
    }
}

/// Starts the stub. The first `allow_first` requests get a working bucket's
/// answer ([`allowed_response`]); every later one gets 403 with the S3 error
/// `code` (HEAD gets no body, as from real S3).
pub(crate) async fn start_denying_s3(code: &'static str, allow_first: usize) -> DenyingS3 {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local listener");
    let addr = listener.local_addr().expect("listener address");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let served = Arc::new(AtomicUsize::new(0));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let log = Arc::clone(&log);
            let served = Arc::clone(&served);
            tokio::spawn(async move {
                let Some((method, path)) = read_request(&mut socket).await else {
                    return;
                };
                let (status, reason, body) = if served.fetch_add(1, Ordering::SeqCst) < allow_first
                {
                    allowed_response(&method)
                } else if method == "HEAD" {
                    (403, "Forbidden", String::new())
                } else {
                    (403, "Forbidden", s3_error_xml(code))
                };
                log.lock().expect("stub log").push((method, path));
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/xml\r\n\
                     Content-Length: {}\r\nx-amz-request-id: STUB\r\nETag: \"stub\"\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    DenyingS3 {
        endpoint: format!("http://{addr}"),
        seen,
    }
}

/// An adaptor built like `S3StorageAdaptor::new` (pinned BehaviorVersion, static
/// test-only keys) but on the SDK's default HTTP client, pointed at `endpoint`
/// with path-style addressing and retries off, so each call is one request.
/// Not bound to a storage id: call `with_storage_id` for that.
pub(crate) fn adaptor_for(endpoint: &str) -> S3StorageAdaptor {
    #[allow(deprecated)]
    let s3_config = aws_sdk_s3::Config::builder()
        .behavior_version(BehaviorVersion::v2025_08_07())
        .region(Region::new("eu-west-1"))
        .credentials_provider(Credentials::new(
            "AKIDREVOKEDTEST",
            "test-secret-only",
            None,
            None,
            "static",
        ))
        .endpoint_url(endpoint)
        .force_path_style(true)
        .retry_config(aws_sdk_s3::config::retry::RetryConfig::disabled())
        .build();
    S3StorageAdaptor::from_client(Client::from_conf(s3_config), FAKE_BUCKET.into())
}
