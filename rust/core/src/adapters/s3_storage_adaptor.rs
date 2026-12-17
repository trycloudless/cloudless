use std::error::Error;

use api_types::remote_storage::S3Credentials;
use async_trait::async_trait;
use aws_sdk_s3::Client;
use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use aws_sdk_s3::error::SdkError;
use aws_sdk_s3::operation::delete_object::DeleteObjectError;
use aws_sdk_s3::operation::get_object::GetObjectError;
use aws_sdk_s3::operation::head_object::HeadObjectError;
use aws_sdk_s3::operation::list_objects_v2::ListObjectsV2Error;
use aws_sdk_s3::operation::put_object::PutObjectError;
use aws_sdk_s3::primitives::ByteStream;

use aws_smithy_http_client::tls;

use crate::model::app_error::AppError;
use crate::model::base::AppResult;
use crate::model::file::ObjectKey;
use crate::ports::storage::StoragePort;

/// Builds an HTTP client with bundled Mozilla root certificates instead of
/// relying on the system certificate store.
///
/// This is required for Android where `rustls-native-certs` cannot find system
/// root certificates and panics with "no valid root certificates parsed".
fn build_http_client() -> impl aws_sdk_s3::config::HttpClient {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    // Convert DER-encoded X.509 root certificates to a PEM bundle.
    // webpki-root-certs provides full certificates (not just trust anchors).
    let mut pem_bundle = Vec::new();
    for cert_der in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
        pem_bundle.extend_from_slice(b"-----BEGIN CERTIFICATE-----\n");
        let b64 = STANDARD.encode(cert_der.as_ref());
        for chunk in b64.as_bytes().chunks(76) {
            pem_bundle.extend_from_slice(chunk);
            pem_bundle.push(b'\n');
        }
        pem_bundle.extend_from_slice(b"-----END CERTIFICATE-----\n");
    }

    let trust_store = tls::TrustStore::empty()
        .with_native_roots(false)
        .with_pem_certificate(pem_bundle);

    let tls_context = tls::TlsContext::builder()
        .with_trust_store(trust_store)
        .build()
        .expect("valid TLS context");

    aws_smithy_http_client::Builder::new()
        .tls_provider(tls::Provider::Rustls(
            tls::rustls_provider::CryptoMode::Ring,
        ))
        .tls_context(tls_context)
        .build_https()
}

#[derive(thiserror::Error, Debug)]
enum S3BackendError {
    #[error("Network error")]
    Network {
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    #[error("Other S3 error")]
    Other {
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },
}

impl From<S3BackendError> for AppError {
    fn from(err: S3BackendError) -> Self {
        match err {
            S3BackendError::Network { source } => AppError::Network {
                message: "temporary s3 network failure".into(),
                source,
            },

            S3BackendError::Other { source } => AppError::Internal {
                message: "unexpected s3 error".into(),
                source,
            },
        }
    }
}

fn map_s3_error<E: Error + Send + Sync + 'static>(err: SdkError<E>) -> S3BackendError {
    tracing::error!("S3 error: {err}");
    match err {
        SdkError::ServiceError(_) => S3BackendError::Other {
            source: err.into_source().ok(),
        },
        _ => S3BackendError::Network {
            source: err.into_source().ok(),
        },
    }
}

impl From<SdkError<GetObjectError>> for S3BackendError {
    fn from(err: SdkError<GetObjectError>) -> Self {
        map_s3_error(err)
    }
}

impl From<SdkError<PutObjectError>> for S3BackendError {
    fn from(err: SdkError<PutObjectError>) -> Self {
        map_s3_error(err)
    }
}

impl From<SdkError<ListObjectsV2Error>> for S3BackendError {
    fn from(err: SdkError<ListObjectsV2Error>) -> Self {
        map_s3_error(err)
    }
}

impl From<SdkError<DeleteObjectError>> for S3BackendError {
    fn from(err: SdkError<DeleteObjectError>) -> Self {
        map_s3_error(err)
    }
}

impl From<SdkError<HeadObjectError>> for S3BackendError {
    fn from(err: SdkError<HeadObjectError>) -> Self {
        map_s3_error(err)
    }
}

pub struct S3StorageAdaptor {
    client: Client,
    bucket: String,
}

impl S3StorageAdaptor {
    /// Creates an adaptor from a pre-built S3 client and bucket name.
    ///
    /// Use this when the client is configured via the default AWS credential
    /// chain (e.g. `~/.aws/credentials`, `AWS_PROFILE`, instance metadata).
    pub fn from_client(client: Client, bucket: String) -> Self {
        Self { client, bucket }
    }

    /// Creates an adaptor using explicit static credentials.
    ///
    /// Useful for client-side apps (Tauri/mobile) where user-provided
    /// credentials are passed directly.
    pub async fn new(s3_creds: S3Credentials) -> AppResult<Self> {
        let region = Region::new(s3_creds.region.clone());
        let creds = Credentials::new(&s3_creds.access_key, &s3_creds.secret, None, None, "static");

        // Build S3 client config directly instead of using aws_config::defaults().load().
        // Two issues with the defaults loader on Android:
        // 1. It probes the EC2 IMDS endpoint (169.254.169.254) which hangs on Android.
        // 2. The default TLS client uses rustls-native-certs which panics on Android
        //    because there are no system root certificates at the expected paths.
        //
        // We solve both by building the config directly and providing a custom HTTP client
        // that bundles Mozilla's root certificates via webpki-roots.
        let http_client = build_http_client();

        // Keep the pinned BehaviorVersion: newer versions turn on default retries and a
        // 3.1s connect timeout, which is a behaviour change to decide on separately.
        #[allow(deprecated)]
        let s3_config = aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::v2025_08_07())
            .region(region)
            .credentials_provider(creds)
            .http_client(http_client)
            .build();

        let client = Client::from_conf(s3_config);
        Ok(Self {
            client,
            bucket: s3_creds.bucket,
        })
    }
}

#[async_trait]
impl StoragePort for S3StorageAdaptor {
    async fn put(&self, key: &ObjectKey, data: Vec<u8>) -> AppResult<()> {
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(key.as_str())
            .body(ByteStream::from(data))
            .send()
            .await
            .map_err(S3BackendError::from)?;
        Ok(())
    }

    async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
        let resp = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key.as_str())
            .send()
            .await
            .map_err(S3BackendError::from)?;

        let data = resp
            .body
            .collect()
            .await
            .map_err(|e| S3BackendError::Network {
                source: Some(e.into()),
            })?
            .to_vec();
        Ok(data)
    }

    async fn delete(&self, key: &ObjectKey) -> AppResult<()> {
        self.client
            .delete_object()
            .bucket(&self.bucket)
            .key(key.as_str())
            .send()
            .await
            .map_err(S3BackendError::from)?;
        Ok(())
    }

    async fn list(&self, prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
        let mut out = Vec::new();

        let resp = self
            .client
            .list_objects_v2()
            .bucket(&self.bucket)
            .prefix(prefix.as_str())
            .send()
            .await
            .map_err(S3BackendError::from)?;

        if let Some(contents) = resp.contents {
            for obj in contents {
                if let Some(key) = obj.key {
                    out.push(ObjectKey::new(key));
                }
            }
        }
        Ok(out)
    }

    async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
        let resp = self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(key.as_str())
            .send()
            .await;
        match resp {
            Ok(_) => Ok(true),
            Err(e) => match &e {
                SdkError::ServiceError(err) => {
                    if err.err().is_not_found() {
                        Ok(false)
                    } else {
                        Err(map_s3_error(e).into())
                    }
                }
                _ => Err(map_s3_error(e).into()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    //! Guards the desktop/mobile S3 HTTP client (`build_http_client`).
    //!
    //! The adaptor supplies its own rustls (ring) client with bundled Mozilla roots
    //! instead of the SDK default. These tests make sure that client still builds and
    //! opens a TLS connection after AWS SDK / aws-smithy-http-client upgrades, without
    //! any network access or real credentials: the endpoint is a local TCP listener.
    //!
    //! The `denied_*` tests run the real SDK against a local plain-HTTP stub that
    //! answers 403, to pin how revoked or wrong S3 keys reach the app.

    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    /// First byte of a TLS record carrying a handshake message (ClientHello).
    const TLS_HANDSHAKE_RECORD: u8 = 0x16;

    /// An S3 client built the same way as `S3StorageAdaptor::new` (custom HTTP client,
    /// pinned BehaviorVersion, static credentials) but pointed at a local listener
    /// sends a TLS ClientHello. If this fails, the custom client is missing or broken.
    #[tokio::test]
    async fn custom_http_client_speaks_tls() {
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

        #[allow(deprecated)]
        let s3_config = aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::v2025_08_07())
            .region(Region::new("eu-west-1"))
            .credentials_provider(Credentials::new(
                "AKIDTESTONLY",
                "test-secret-only",
                None,
                None,
                "static",
            ))
            .http_client(build_http_client())
            .endpoint_url(format!("https://{addr}"))
            .force_path_style(true)
            .build();
        let client = Client::from_conf(s3_config);

        // The request fails (the listener never completes the handshake); only the
        // ClientHello matters here.
        let _ = tokio::time::timeout(
            Duration::from_secs(10),
            client.head_bucket().bucket("probe").send(),
        )
        .await;

        assert_eq!(probe.await.expect("probe task"), Some(TLS_HANDSHAKE_RECORD));
    }

    // -----------------------------------------------------------------------
    // Credential denial (403) through the real SDK and error mapping
    // -----------------------------------------------------------------------

    /// One request the stub received: method and path.
    type SeenRequest = (String, String);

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
    async fn read_request(socket: &mut tokio::net::TcpStream) -> Option<SeenRequest> {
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
        let mut lines = head.lines();
        let mut first = lines.next()?.split_whitespace();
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

    /// Starts a plain-HTTP stub on 127.0.0.1 that answers every request with
    /// 403 and the S3 error `code` (HEAD gets no body, as from real S3). Returns
    /// the endpoint URL and the requests seen so far.
    async fn start_denying_stub(code: &'static str) -> (String, Arc<Mutex<Vec<SeenRequest>>>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local listener");
        let addr = listener.local_addr().expect("listener address");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    let Some((method, path)) = read_request(&mut socket).await else {
                        return;
                    };
                    let body = if method == "HEAD" {
                        String::new()
                    } else {
                        s3_error_xml(code)
                    };
                    log.lock().expect("stub log").push((method, path));
                    let response = format!(
                        "HTTP/1.1 403 Forbidden\r\nContent-Type: application/xml\r\n\
                         Content-Length: {}\r\nx-amz-request-id: STUB\r\n\
                         Connection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (format!("http://{addr}"), seen)
    }

    /// An adaptor built like `S3StorageAdaptor::new` (pinned BehaviorVersion,
    /// static keys) but on the SDK's default HTTP client, pointed at `endpoint`
    /// with path-style addressing and retries off, so each call is one request.
    fn adaptor_for(endpoint: &str) -> S3StorageAdaptor {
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
        S3StorageAdaptor::from_client(Client::from_conf(s3_config), "family-backups".into())
    }

    /// Asserts `result` is the adaptor's service-error mapping for a 403:
    /// `AppError::Internal` ("unexpected s3 error"), never a success, a
    /// `NotFound` or a `Network` error that a retry loop would keep retrying.
    fn assert_denied<T: std::fmt::Debug>(op: &str, result: AppResult<T>) {
        match result {
            Err(AppError::Internal { message, .. }) => {
                assert_eq!(message, "unexpected s3 error", "{op}");
            }
            other => panic!("{op}: expected the 403 as AppError::Internal, got {other:?}"),
        }
    }

    /// Revoked or wrong access keys: S3 answers 403 `InvalidAccessKeyId` (or
    /// `AccessDenied`, `SignatureDoesNotMatch`). Every storage call the backup and
    /// restore pipelines make fails with an error, through the real SDK
    /// deserialisation and `map_s3_error`:
    /// - `put` and `get` fail (nothing is written or read);
    /// - `exists` fails too, instead of answering `false` (would only re-upload)
    ///   or `true` (would skip the upload: a silent hole in the backup);
    /// - `list` and `delete` fail (GC can't act on a denied bucket).
    ///
    /// The error is `Internal`, not `AuthTokenExpired`: S3 storage is not flagged
    /// for reconnect automatically, which is why the S3 reconnect form is always
    /// offered in Settings.
    #[tokio::test]
    async fn denied_credentials_fail_every_storage_call_loudly() {
        for code in [
            "InvalidAccessKeyId",
            "AccessDenied",
            "SignatureDoesNotMatch",
        ] {
            let (endpoint, seen) = start_denying_stub(code).await;
            let storage = adaptor_for(&endpoint);
            let key = ObjectKey::new("user/0123abcd".to_string());
            let call = Duration::from_secs(10);

            let put = tokio::time::timeout(call, storage.put(&key, b"sealed chunk".to_vec()))
                .await
                .expect("put finishes");
            assert_denied(&format!("{code} put"), put);
            let get = tokio::time::timeout(call, storage.get(&key))
                .await
                .expect("get finishes");
            assert_denied(&format!("{code} get"), get);
            let exists = tokio::time::timeout(call, storage.exists(&key))
                .await
                .expect("exists finishes");
            assert_denied(&format!("{code} exists"), exists);
            let list =
                tokio::time::timeout(call, storage.list(&ObjectKey::new("user/".to_string())))
                    .await
                    .expect("list finishes");
            assert_denied(&format!("{code} list"), list);
            let delete = tokio::time::timeout(call, storage.delete(&key))
                .await
                .expect("delete finishes");
            assert_denied(&format!("{code} delete"), delete);

            // One request per call (no retries), each to the configured bucket.
            let seen = seen.lock().expect("stub log").clone();
            let methods: Vec<&str> = seen.iter().map(|(m, _)| m.as_str()).collect();
            assert_eq!(methods, ["PUT", "GET", "HEAD", "GET", "DELETE"], "{code}");
            assert!(
                seen.iter().all(|(_, p)| p.starts_with("/family-backups")),
                "{code}: {seen:?}"
            );
        }
    }
}
