use std::error::Error;

use api_types::remote_storage::S3Credentials;
use async_trait::async_trait;
use aws_sdk_s3::Client;
use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use aws_sdk_s3::error::{ProvideErrorMetadata, SdkError};
use aws_sdk_s3::operation::delete_object::DeleteObjectError;
use aws_sdk_s3::operation::get_object::GetObjectError;
use aws_sdk_s3::operation::head_object::HeadObjectError;
use aws_sdk_s3::operation::list_objects_v2::ListObjectsV2Error;
use aws_sdk_s3::operation::put_object::PutObjectError;
use aws_sdk_s3::primitives::ByteStream;

use aws_smithy_http_client::tls;
use uuid::Uuid;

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

/// S3 error codes that can only mean the access keys themselves are wrong or
/// no longer valid: the key id is unknown (deleted or deactivated key) or the
/// secret does not match it (rotated secret). Only a reconnect with new keys
/// fixes these.
///
/// Deliberately short. `AccessDenied` is left out because it is also what a
/// bucket policy, an IAM policy or a KMS key policy returns for valid keys;
/// `ExpiredToken`/`InvalidToken` (temporary STS credentials, which the app does
/// not store) and `RequestTimeTooSkewed` (device clock) are left out because a
/// reconnect would not fix them. Those stay generic errors.
const S3_CREDENTIAL_REJECTION_CODES: [&str; 2] = ["InvalidAccessKeyId", "SignatureDoesNotMatch"];

/// Returns the matching credential-rejection code if `code` is one of
/// [`S3_CREDENTIAL_REJECTION_CODES`], else `None` (unknown, missing or policy
/// codes are never treated as a credential rejection).
fn credential_rejection_code(code: Option<&str>) -> Option<&'static str> {
    let code = code?;
    S3_CREDENTIAL_REJECTION_CODES
        .iter()
        .copied()
        .find(|known| *known == code)
}

#[derive(thiserror::Error, Debug)]
enum S3BackendError {
    #[error("Network error")]
    Network {
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    /// S3 rejected the access keys themselves (see
    /// [`S3_CREDENTIAL_REJECTION_CODES`]).
    #[error("S3 rejected the access keys ({code})")]
    CredentialsRejected {
        code: &'static str,
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    #[error("Other S3 error")]
    Other {
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },
}

impl S3BackendError {
    /// Converts to the app error. A credential rejection becomes
    /// `AuthTokenExpired` when the adaptor knows which remote storage it serves,
    /// so the backup/restore job marks that storage for reconnect; without a
    /// storage id (connection probes, server media storage) it is
    /// `PermissionDenied`. Every other service error stays `Internal`.
    fn into_app_error(self, storage_id: Option<Uuid>) -> AppError {
        match self {
            S3BackendError::Network { source } => AppError::Network {
                message: "temporary s3 network failure".into(),
                source,
            },
            S3BackendError::CredentialsRejected { code, source } => match storage_id {
                Some(storage_id) => AppError::AuthTokenExpired { storage_id },
                None => AppError::PermissionDenied {
                    message: format!("s3 rejected the access keys ({code})"),
                    source,
                },
            },
            S3BackendError::Other { source } => AppError::Internal {
                message: "unexpected s3 error".into(),
                source,
            },
        }
    }
}

/// Classifies an SDK error: a service error with a credential-rejection code
/// is `CredentialsRejected`, any other service error is `Other`, and anything
/// that never got a service response (timeout, connection, dispatch) is
/// `Network`.
fn map_s3_error<E>(err: SdkError<E>) -> S3BackendError
where
    E: ProvideErrorMetadata + Error + Send + Sync + 'static,
{
    tracing::error!(code = ?err.code(), "S3 error: {err}");
    match err {
        SdkError::ServiceError(_) => match credential_rejection_code(err.code()) {
            Some(code) => S3BackendError::CredentialsRejected {
                code,
                source: err.into_source().ok(),
            },
            None => S3BackendError::Other {
                source: err.into_source().ok(),
            },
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
    /// The remote storage this adaptor serves, if any. When set, S3 rejecting
    /// the access keys is reported as `AuthTokenExpired { storage_id }` so the
    /// job marks the storage for reconnect (see [`S3BackendError::into_app_error`]).
    storage_id: Option<Uuid>,
}

impl S3StorageAdaptor {
    /// Creates an adaptor from a pre-built S3 client and bucket name.
    ///
    /// Use this when the client is configured via the default AWS credential
    /// chain (e.g. `~/.aws/credentials`, `AWS_PROFILE`, instance metadata).
    pub fn from_client(client: Client, bucket: String) -> Self {
        Self {
            client,
            bucket,
            storage_id: None,
        }
    }

    /// Binds the adaptor to the remote storage `storage_id`, so rejected access
    /// keys (`InvalidAccessKeyId`, `SignatureDoesNotMatch`) surface as
    /// `AppError::AuthTokenExpired { storage_id }` and the backup/restore job
    /// marks that storage for reconnect. Policy denials (`AccessDenied`) are
    /// unaffected.
    pub fn with_storage_id(mut self, storage_id: Uuid) -> Self {
        self.storage_id = Some(storage_id);
        self
    }

    /// Converts a classified S3 error into the app error for this adaptor.
    fn app_error(&self, err: S3BackendError) -> AppError {
        err.into_app_error(self.storage_id)
    }

    /// Classifies a `HeadObject` 403. S3 answers HEAD without a body, so the
    /// error carries no code and a rejected key cannot be told apart from a
    /// policy denial. A one-byte ranged GET of the same key returns the code;
    /// its error is used only if it is a credential rejection. Anything else
    /// (success, `NoSuchKey`, `AccessDenied`, network error) keeps the HEAD's
    /// own error, so an ambiguous 403 is never reported as a rejected key.
    async fn classify_head_denial(&self, key: &ObjectKey, head: S3BackendError) -> S3BackendError {
        let probe = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key.as_str())
            .range("bytes=0-0")
            .send()
            .await;
        match probe {
            Err(e @ SdkError::ServiceError(_)) => match map_s3_error(e) {
                rejected @ S3BackendError::CredentialsRejected { .. } => rejected,
                _ => head,
            },
            _ => head,
        }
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
            storage_id: None,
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
            .map_err(|e| self.app_error(e.into()))?;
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
            .map_err(|e| self.app_error(e.into()))?;

        let data = resp
            .body
            .collect()
            .await
            .map_err(|e| {
                self.app_error(S3BackendError::Network {
                    source: Some(e.into()),
                })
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
            .map_err(|e| self.app_error(e.into()))?;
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
            .map_err(|e| self.app_error(e.into()))?;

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
        let err = match resp {
            Ok(_) => return Ok(true),
            Err(SdkError::ServiceError(ref e)) if e.err().is_not_found() => return Ok(false),
            Err(e) => e,
        };
        let forbidden = matches!(&err, SdkError::ServiceError(service)
            if service.raw().status().as_u16() == 403
                && credential_rejection_code(err.code()).is_none());
        let mapped = map_s3_error(err);
        let mapped = if forbidden {
            self.classify_head_denial(key, mapped).await
        } else {
            mapped
        };
        Err(self.app_error(mapped))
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
    //! The credential tests run the real SDK against a local plain-HTTP stub that
    //! answers 403 (`fake_s3_denial`), to pin which S3 denials mark a storage for
    //! reconnect (rejected keys) and which stay generic errors (policy denials).

    use std::time::Duration;

    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    use super::*;
    use crate::adapters::fake_s3_denial::{adaptor_for, start_denying_s3};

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

    /// The classifier only knows the two codes that can only mean "these keys are
    /// wrong or gone". Policy denials, temporary-credential codes, clock skew,
    /// lookalikes and a missing code are never a credential rejection.
    #[test]
    fn only_key_rejection_codes_are_credential_rejections() {
        assert_eq!(
            credential_rejection_code(Some("InvalidAccessKeyId")),
            Some("InvalidAccessKeyId")
        );
        assert_eq!(
            credential_rejection_code(Some("SignatureDoesNotMatch")),
            Some("SignatureDoesNotMatch")
        );
        for ambiguous in [
            "AccessDenied",
            "AllAccessDisabled",
            "ExpiredToken",
            "InvalidToken",
            "TokenRefreshRequired",
            "RequestTimeTooSkewed",
            "AccountProblem",
            "Forbidden",
            "invalidaccesskeyid",
            "",
        ] {
            assert_eq!(
                credential_rejection_code(Some(ambiguous)),
                None,
                "{ambiguous}"
            );
        }
        assert_eq!(credential_rejection_code(None), None);
    }

    /// Runs put, get, exists, list and delete against `storage` and returns the
    /// five results as `Result<(), AppError>` in that order.
    async fn every_storage_call(storage: &S3StorageAdaptor) -> Vec<(&'static str, AppResult<()>)> {
        let key = ObjectKey::new("user/0123abcd".to_string());
        let call = Duration::from_secs(10);
        let put = tokio::time::timeout(call, storage.put(&key, b"sealed chunk".to_vec()))
            .await
            .expect("put finishes");
        let get = tokio::time::timeout(call, storage.get(&key))
            .await
            .expect("get finishes")
            .map(|_| ());
        let exists = tokio::time::timeout(call, storage.exists(&key))
            .await
            .expect("exists finishes")
            .map(|_| ());
        let list = tokio::time::timeout(call, storage.list(&ObjectKey::new("user/".to_string())))
            .await
            .expect("list finishes")
            .map(|_| ());
        let delete = tokio::time::timeout(call, storage.delete(&key))
            .await
            .expect("delete finishes");
        vec![
            ("put", put),
            ("get", get),
            ("exists", exists),
            ("list", list),
            ("delete", delete),
        ]
    }

    /// Keys rejected by S3 (`InvalidAccessKeyId` for a deleted or deactivated key,
    /// `SignatureDoesNotMatch` for a wrong secret) on an adaptor bound to a
    /// storage: every storage call fails with `AuthTokenExpired` for exactly that
    /// storage, which is what makes the backup/restore job mark it for reconnect.
    ///
    /// `exists` matters most: S3 answers HEAD without a body, so the code comes
    /// from the one-byte ranged GET the adaptor sends next (HEAD then GET below).
    /// It must never answer `false` (would just re-upload) or `true` (would skip
    /// the upload: a silent hole in the backup).
    #[tokio::test]
    async fn rejected_keys_on_a_bound_adaptor_are_auth_token_expired_for_that_storage() {
        for code in ["InvalidAccessKeyId", "SignatureDoesNotMatch"] {
            let stub = start_denying_s3(code, 0).await;
            let storage_id = Uuid::now_v7();
            let storage = adaptor_for(&stub.endpoint).with_storage_id(storage_id);

            for (op, result) in every_storage_call(&storage).await {
                match result {
                    Err(AppError::AuthTokenExpired { storage_id: id }) => {
                        assert_eq!(id, storage_id, "{code} {op}");
                    }
                    other => panic!("{code} {op}: expected AuthTokenExpired, got {other:?}"),
                }
            }
            // One request per call (no retries), plus the ranged GET after the
            // body-less HEAD 403; all to the configured bucket.
            assert_eq!(
                stub.methods(),
                ["PUT", "GET", "HEAD", "GET", "GET", "DELETE"],
                "{code}"
            );
            let seen = stub.seen.lock().expect("stub log").clone();
            assert!(
                seen.iter().all(|(_, p)| p.starts_with("/family-backups")),
                "{code}: {seen:?}"
            );
        }
    }

    /// The same rejected keys on an adaptor with no storage id (the Settings
    /// connection test, the server's media storage) are `PermissionDenied`
    /// naming the S3 code, never `AuthTokenExpired`: there is no storage to mark.
    #[tokio::test]
    async fn rejected_keys_on_an_unbound_adaptor_are_permission_denied() {
        let stub = start_denying_s3("InvalidAccessKeyId", 0).await;
        let storage = adaptor_for(&stub.endpoint);
        for (op, result) in every_storage_call(&storage).await {
            match result {
                Err(AppError::PermissionDenied { message, .. }) => {
                    assert!(message.contains("InvalidAccessKeyId"), "{op}: {message}");
                    assert!(!message.contains("AKIDREVOKEDTEST"), "{op}: key leaked");
                }
                other => panic!("{op}: expected PermissionDenied, got {other:?}"),
            }
        }
    }

    /// A policy denial (`AccessDenied`: bucket policy, IAM policy, KMS key
    /// policy, all with valid keys) is NOT a credential rejection, even on a bound
    /// adaptor: every call still fails loudly, as `Internal` ("unexpected s3
    /// error"), so the storage is not marked for reconnect (new keys would not
    /// help). For `exists` the ranged GET also says `AccessDenied`, so the HEAD's
    /// own error is kept.
    #[tokio::test]
    async fn access_denied_on_a_bound_adaptor_stays_internal_and_is_not_a_reconnect() {
        let stub = start_denying_s3("AccessDenied", 0).await;
        let storage = adaptor_for(&stub.endpoint).with_storage_id(Uuid::now_v7());
        for (op, result) in every_storage_call(&storage).await {
            match result {
                Err(AppError::Internal { message, .. }) => {
                    assert_eq!(message, "unexpected s3 error", "{op}");
                }
                other => panic!("{op}: expected Internal, got {other:?}"),
            }
        }
        assert_eq!(
            stub.methods(),
            ["PUT", "GET", "HEAD", "GET", "GET", "DELETE"]
        );
    }

    /// Ambiguous codes stay generic too: temporary-credential expiry and clock
    /// skew are not fixed by entering new keys, so they never mark reconnect.
    #[tokio::test]
    async fn ambiguous_403_codes_stay_internal() {
        for code in ["ExpiredToken", "RequestTimeTooSkewed", "AllAccessDisabled"] {
            let stub = start_denying_s3(code, 0).await;
            let storage = adaptor_for(&stub.endpoint).with_storage_id(Uuid::now_v7());
            for (op, result) in every_storage_call(&storage).await {
                assert!(
                    matches!(result, Err(AppError::Internal { .. })),
                    "{code} {op}: expected Internal, got {result:?}"
                );
            }
        }
    }
}
