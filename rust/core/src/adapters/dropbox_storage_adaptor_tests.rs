//! Tests of the Dropbox adaptor: pure helpers first, then end-to-end behaviour
//! against the local fake (`fake_dropbox.rs`) with a zero-delay retry policy,
//! so every retry scenario runs instantly and deterministically.

use std::sync::Mutex;

use super::*;
use crate::adapters::fake_dropbox::{FakeDropbox, Fault, MAX_COMPONENT_LEN};

// ── Helpers ───────────────────────────────────────────────────────

const USER: &str = "0193a5b0-7c00-7000-8000-000000000070";

/// Credentials with a fake app key and refresh token (no real secret).
fn creds() -> DropboxCredentials {
    DropboxCredentials {
        app_key: "test-app-key".into(),
        refresh_token: "test-refresh-token".into(),
        dropbox_account_id: None,
        dropbox_account_email: None,
    }
}

/// Retry settings that never sleep but record every requested wait.
fn zero_delay_retry(waits: Arc<Mutex<Vec<Duration>>>) -> DropboxRetry {
    DropboxRetry {
        policy: RetryPolicy {
            max_attempts: 4,
            base_delay: Duration::ZERO,
            max_delay: Duration::ZERO,
        },
        sleep: Arc::new(move |d| {
            if let Ok(mut w) = waits.lock() {
                w.push(d);
            }
            Box::pin(async {})
        }),
    }
}

/// An adaptor (chunk layout) pointed at `fake`, plus the recorded waits.
async fn adaptor(fake: &FakeDropbox) -> (DropboxStorageAdaptor, Arc<Mutex<Vec<Duration>>>) {
    let waits = Arc::new(Mutex::new(Vec::new()));
    let a = DropboxStorageAdaptor::with_endpoints(
        creds(),
        Uuid::now_v7(),
        fake.endpoints(),
        zero_delay_retry(waits.clone()),
    )
    .await
    .expect("adaptor builds");
    (a, waits)
}

/// A chunk object key `{USER}/{name}`.
fn chunk_key(name: &str) -> ObjectKey {
    ObjectKey::new(format!("{USER}/{name}"))
}

/// Path the fake stores a chunk under (lowercased, as Dropbox's path_lower).
fn stored_path(name: &str) -> String {
    format!("/cloudless/{USER}/{name}").to_lowercase()
}

// ── Pure helpers ──────────────────────────────────────────────────

/// Chunk keys map to `/cloudless/{user}/{name}`; malformed keys are rejected
/// before any request.
#[test]
fn chunk_keys_map_to_cloudless_paths() {
    assert_eq!(
        cloudless_path(&chunk_key("abc123")).expect("path"),
        format!("/cloudless/{USER}/abc123")
    );
    for bad in [
        "no-slash", "/name", "user/", "u/a/b", "u/..", "u/a\\b", "u/a\u{1}",
    ] {
        assert!(
            cloudless_path(&ObjectKey::new(bad.into())).is_err(),
            "{bad} must be rejected"
        );
    }
}

/// Every recovery object key (keyfile, HOW-TO, roots, parts) is a valid key
/// and keeps its exact name in the Dropbox path.
#[test]
fn recovery_object_keys_are_valid_dropbox_keys() {
    for key in crate::domain::recovery_index::names::all_object_keys_for_tests() {
        let (user, name) = parse_object_key(&key).expect("valid key");
        assert_eq!(
            cloudless_path(&key).expect("path"),
            format!("/cloudless/{user}/{name}")
        );
    }
}

/// Restored files keep their relative path under `/cloudless-restored/`;
/// traversal and other prefixes are rejected.
#[test]
fn restored_paths_are_validated() {
    let ok = ObjectKey::new(format!("cloudless-restored/{USER}/Photos/2024/ä b.jpg"));
    assert_eq!(
        restored_path(&ok).expect("path"),
        format!("/cloudless-restored/{USER}/Photos/2024/ä b.jpg")
    );
    for bad in [
        format!("cloudless-restored/{USER}"),
        format!("other/{USER}/a"),
        format!("cloudless-restored/{USER}/../a"),
        format!("cloudless-restored/{USER}//a"),
    ] {
        assert!(
            restored_path(&ObjectKey::new(bad.clone())).is_err(),
            "{bad}"
        );
    }
}

/// The listing prefix yields the user folder.
#[test]
fn user_folder_from_prefix() {
    let (user, folder) = user_folder(&ObjectKey::new(format!("{USER}/"))).expect("folder");
    assert_eq!(user, USER);
    assert_eq!(folder, format!("/cloudless/{USER}"));
    assert!(user_folder(&ObjectKey::new("/x".into())).is_err());
}

/// `Dropbox-API-Arg` must be ASCII: non-ASCII, astral characters and DEL are
/// escaped as UTF-16 `\uXXXX`, and the result still parses to the same JSON.
#[test]
fn header_safe_json_escapes_non_ascii() {
    let value = serde_json::json!({ "path": "/a/é😀\u{7f}x" });
    let encoded = header_safe_json(&value);
    assert!(encoded.is_ascii());
    assert!(encoded.contains("\\u00e9"));
    assert!(encoded.contains("\\ud83d\\ude00"));
    assert!(encoded.contains("\\u007f"));
    let back: serde_json::Value = serde_json::from_str(&encoded).expect("valid JSON");
    assert_eq!(back, value);
}

/// Content hash matches Dropbox's definition: per-4-MiB-block SHA-256,
/// concatenated, hashed again.
#[test]
fn content_hash_matches_block_definition() {
    // Empty input: SHA-256 of the empty concatenation.
    assert_eq!(dropbox_content_hash(b""), hex::encode(Sha256::digest(b"")));
    // One block: SHA-256(SHA-256(data)).
    assert_eq!(
        dropbox_content_hash(b"abc"),
        hex::encode(Sha256::digest(Sha256::digest(b"abc")))
    );
    // Two blocks: the second block starts after exactly 4 MiB.
    let data = vec![7u8; CONTENT_HASH_BLOCK + 10];
    let mut outer = Sha256::new();
    outer.update(Sha256::digest(&data[..CONTENT_HASH_BLOCK]));
    outer.update(Sha256::digest(&data[CONTENT_HASH_BLOCK..]));
    assert_eq!(dropbox_content_hash(&data), hex::encode(outer.finalize()));
}

/// Token endpoint: 400/401 mean a revoked refresh token; 429/5xx retry.
#[test]
fn token_failures_are_classified() {
    use reqwest::StatusCode as S;
    assert!(matches!(
        classify_token_failure(S::BAD_REQUEST, None),
        DropboxBackendError::RefreshRejected
    ));
    assert!(matches!(
        classify_token_failure(S::UNAUTHORIZED, None),
        DropboxBackendError::RefreshRejected
    ));
    assert!(classify_token_failure(S::SERVICE_UNAVAILABLE, None).is_transient());
    assert!(classify_token_failure(S::TOO_MANY_REQUESTS, None).is_transient());
    assert!(!classify_token_failure(S::FORBIDDEN, None).is_transient());
}

/// API errors: 401 auth, 429/5xx transient with Retry-After (header first,
/// then body), 409 not_found / write contention / hash mismatch, others plain.
#[test]
fn api_failures_are_classified() {
    use reqwest::StatusCode as S;
    assert!(matches!(
        classify_api_failure(S::UNAUTHORIZED, None, "{}", "x"),
        DropboxBackendError::Auth { .. }
    ));
    let body = r#"{"error_summary":"too_many_requests/","error":{"retry_after":7}}"#;
    match classify_api_failure(S::TOO_MANY_REQUESTS, None, body, "x") {
        DropboxBackendError::Transient { retry_after, .. } => {
            assert_eq!(retry_after, Some(Duration::from_secs(7)))
        }
        e => panic!("unexpected {e:?}"),
    }
    match classify_api_failure(
        S::TOO_MANY_REQUESTS,
        Some(Duration::from_secs(2)),
        body,
        "x",
    ) {
        DropboxBackendError::Transient { retry_after, .. } => {
            assert_eq!(retry_after, Some(Duration::from_secs(2)))
        }
        e => panic!("unexpected {e:?}"),
    }
    assert!(classify_api_failure(S::BAD_GATEWAY, None, "<html>", "x").is_transient());
    assert!(matches!(
        classify_api_failure(
            S::CONFLICT,
            None,
            r#"{"error_summary":"path/not_found/.."}"#,
            "x"
        ),
        DropboxBackendError::NotFound
    ));
    assert!(
        classify_api_failure(
            S::CONFLICT,
            None,
            r#"{"error_summary":"path/too_many_write_operations/"}"#,
            "x"
        )
        .is_transient()
    );
    assert!(
        classify_api_failure(
            S::CONFLICT,
            None,
            r#"{"error_summary":"content_hash_mismatch/"}"#,
            "x"
        )
        .is_transient()
    );
    let other = classify_api_failure(
        S::CONFLICT,
        None,
        r#"{"error_summary":"path/malformed_path/"}"#,
        "file upload",
    );
    assert!(!other.is_transient());
    assert!(
        other
            .into_app_error(Uuid::now_v7())
            .to_string()
            .contains("malformed_path")
    );
}

/// Error summaries are capped and HTML is never passed on.
#[test]
fn summaries_are_sanitized() {
    assert_eq!(sanitized_summary("<html>oops</html>"), "");
    let long = "a".repeat(500);
    assert_eq!(sanitized_summary(&long).chars().count(), 163);
    assert_eq!(err_summary("not json"), "");
}

/// The wait is the backoff unless the server asked for longer; the request
/// is capped at `MAX_RETRY_AFTER`.
#[test]
fn wait_before_retry_honours_and_caps_retry_after() {
    let b = Duration::from_millis(500);
    assert_eq!(wait_before_retry(b, None), b);
    assert_eq!(
        wait_before_retry(b, Some(Duration::from_secs(3))),
        Duration::from_secs(3)
    );
    assert_eq!(
        wait_before_retry(Duration::from_secs(5), Some(Duration::from_secs(1))),
        Duration::from_secs(5)
    );
    assert_eq!(
        wait_before_retry(b, Some(Duration::from_secs(3600))),
        MAX_RETRY_AFTER
    );
}

/// Revoked refresh token maps to `AuthTokenExpired` with the storage id, so
/// the reconnect card appears; transient maps to `Network`.
#[test]
fn backend_errors_map_to_app_errors() {
    let id = Uuid::now_v7();
    assert!(matches!(
        DropboxBackendError::RefreshRejected.into_app_error(id),
        AppError::AuthTokenExpired { storage_id } if storage_id == id
    ));
    assert!(matches!(
        DropboxBackendError::NotFound.into_app_error(id),
        AppError::NotFound { .. }
    ));
    assert!(matches!(
        DropboxBackendError::Transient {
            message: "m".into(),
            retry_after: None
        }
        .into_app_error(id),
        AppError::Network { .. }
    ));
}

// ── Against the fake ─────────────────────────────────────────────

/// Full roundtrip in the chunk layout: put, exists, get, list (paged across
/// `list_folder/continue`), delete, and deleting again is still Ok.
#[tokio::test]
async fn roundtrip_upload_download_exists_list_delete() {
    let fake = FakeDropbox::start().await;
    let (a, waits) = adaptor(&fake).await;
    let names = ["aa11", "bb22", "cc33", "dd44", "recovery-key-v1"];
    for (i, n) in names.iter().enumerate() {
        a.put(&chunk_key(n), vec![i as u8; 100 + i])
            .await
            .expect("put");
    }
    assert!(fake.with_state(|s| s.files.contains_key(&stored_path("aa11"))));
    assert!(a.exists(&chunk_key("bb22")).await.expect("exists"));
    assert!(!a.exists(&chunk_key("missing")).await.expect("exists"));
    assert_eq!(
        a.get(&chunk_key("cc33")).await.expect("get"),
        vec![2u8; 102]
    );

    let mut listed: Vec<String> = a
        .list(&ObjectKey::new(format!("{USER}/")))
        .await
        .expect("list")
        .into_iter()
        .map(|k| k.as_str().to_string())
        .collect();
    listed.sort();
    let mut expected: Vec<String> = names.iter().map(|n| format!("{USER}/{n}")).collect();
    expected.sort();
    assert_eq!(listed, expected);
    // Page size 2 with 5 files: first page plus two continuations.
    assert_eq!(
        fake.with_state(|s| s.count("files/list_folder/continue")),
        2
    );

    a.delete(&chunk_key("aa11")).await.expect("delete");
    assert!(!a.exists(&chunk_key("aa11")).await.expect("exists"));
    a.delete(&chunk_key("aa11"))
        .await
        .expect("delete of missing is ok");
    assert!(waits.lock().expect("waits").is_empty(), "no retries needed");
}

/// Listing a user folder that was never created is an empty list, not an error.
#[tokio::test]
async fn list_of_missing_folder_is_empty() {
    let fake = FakeDropbox::start().await;
    let (a, _) = adaptor(&fake).await;
    let keys = a
        .list(&ObjectKey::new(format!("{USER}/")))
        .await
        .expect("list");
    assert!(keys.is_empty());
}

/// Download of a missing object is `NotFound` (409 path/not_found), not retried.
#[tokio::test]
async fn missing_object_is_not_found_without_retry() {
    let fake = FakeDropbox::start().await;
    let (a, waits) = adaptor(&fake).await;
    let err = a.get(&chunk_key("nope")).await.expect_err("missing");
    assert!(matches!(err, AppError::NotFound { .. }), "{err:?}");
    assert_eq!(fake.with_state(|s| s.count("files/download")), 1);
    assert!(waits.lock().expect("waits").is_empty());
}

/// Restored-files layout writes under `/cloudless-restored/` and keeps names.
#[tokio::test]
async fn restored_files_layout_roundtrip() {
    let fake = FakeDropbox::start().await;
    let (mut a, _) = adaptor(&fake).await;
    a.layout = DropboxStorageLayout::RestoredFiles;
    let key = ObjectKey::new(format!("cloudless-restored/{USER}/Docs/Résumé (final).pdf"));
    a.put(&key, b"pdf".to_vec()).await.expect("put");
    assert_eq!(a.get(&key).await.expect("get"), b"pdf");
    let stored = format!("/cloudless-restored/{USER}/docs/résumé (final).pdf");
    assert!(fake.with_state(|s| s.files.contains_key(&stored)));
}

/// An expired access token gets a 401; the adaptor refreshes once and the
/// request succeeds.
#[tokio::test]
async fn expired_access_token_refreshes_once_then_succeeds() {
    let fake = FakeDropbox::start().await;
    let (a, _) = adaptor(&fake).await;
    assert_eq!(fake.with_state(|s| s.token_requests), 1, "initial refresh");
    fake.with_state(|s| s.expire_access_tokens());
    a.put(&chunk_key("aa"), b"x".to_vec())
        .await
        .expect("put after refresh");
    fake.with_state(|s| {
        assert_eq!(s.token_requests, 2);
        assert_eq!(s.unauthorized, 1);
        assert_eq!(s.count("files/upload"), 2);
    });
}

/// The user unlinked the app mid-job: the 401 refresh is rejected, so the
/// operation fails at once with `AuthTokenExpired` and no retries.
#[tokio::test]
async fn revoked_refresh_token_mid_job_is_auth_token_expired_without_retry() {
    let fake = FakeDropbox::start().await;
    let (a, waits) = adaptor(&fake).await;
    fake.with_state(|s| {
        s.expire_access_tokens();
        s.reject_refresh_token = true;
    });
    let err = a
        .put(&chunk_key("aa"), b"x".to_vec())
        .await
        .expect_err("revoked");
    assert!(matches!(err, AppError::AuthTokenExpired { storage_id } if storage_id == a.storage_id));
    fake.with_state(|s| {
        assert_eq!(s.token_requests, 2, "one refresh attempt only");
        assert_eq!(s.count("files/upload"), 1);
    });
    assert!(waits.lock().expect("waits").is_empty(), "no backoff");
}

/// A revoked refresh token fails adaptor construction with `AuthTokenExpired`
/// after a single token request.
#[tokio::test]
async fn revoked_refresh_token_at_build_is_auth_token_expired() {
    let fake = FakeDropbox::start().await;
    fake.with_state(|s| s.reject_refresh_token = true);
    let id = Uuid::now_v7();
    let result = DropboxStorageAdaptor::with_endpoints(
        creds(),
        id,
        fake.endpoints(),
        zero_delay_retry(Arc::default()),
    )
    .await;
    assert!(matches!(result, Err(AppError::AuthTokenExpired { storage_id }) if storage_id == id));
    assert_eq!(fake.with_state(|s| s.token_requests), 1);
}

/// A 401 even with a fresh token (e.g. a missing scope) refreshes once and
/// then fails with `PermissionDenied`: no refresh loop, no backoff retries.
#[tokio::test]
async fn second_401_does_not_loop() {
    let fake = FakeDropbox::start().await;
    let (a, waits) = adaptor(&fake).await;
    fake.with_state(|s| s.always_unauthorized = true);
    let err = a.exists(&chunk_key("aa")).await.expect_err("401");
    assert!(matches!(err, AppError::PermissionDenied { .. }), "{err:?}");
    fake.with_state(|s| {
        assert_eq!(s.unauthorized, 2);
        assert_eq!(s.token_requests, 2);
    });
    assert!(waits.lock().expect("waits").is_empty());
}

/// 429 with `Retry-After: 3`: the adaptor waits 3 s (recorded, not slept)
/// and then succeeds.
#[tokio::test]
async fn rate_limit_honours_retry_after() {
    let fake = FakeDropbox::start().await;
    let (a, waits) = adaptor(&fake).await;
    fake.with_state(|s| s.faults.push_back(Fault::rate_limited(3)));
    a.put(&chunk_key("aa"), b"x".to_vec())
        .await
        .expect("put after 429");
    assert_eq!(*waits.lock().expect("waits"), vec![Duration::from_secs(3)]);
    assert_eq!(fake.with_state(|s| s.count("files/upload")), 2);
}

/// A very long `Retry-After` is capped at `MAX_RETRY_AFTER`.
#[tokio::test]
async fn long_retry_after_is_capped() {
    let fake = FakeDropbox::start().await;
    let (a, waits) = adaptor(&fake).await;
    fake.with_state(|s| s.faults.push_back(Fault::rate_limited(3600)));
    a.exists(&chunk_key("aa")).await.expect("exists");
    assert_eq!(*waits.lock().expect("waits"), vec![MAX_RETRY_AFTER]);
}

/// Nested write contention (409 `path/too_many_write_operations`) is retried.
#[tokio::test]
async fn write_contention_is_retried() {
    let fake = FakeDropbox::start().await;
    let (a, waits) = adaptor(&fake).await;
    fake.with_state(|s| {
        s.faults.push_back(Fault::Status {
            status: 409,
            headers: vec![],
            body: r#"{"error_summary":"path/too_many_write_operations/.","error":{".tag":"path"}}"#
                .into(),
        })
    });
    a.put(&chunk_key("aa"), b"x".to_vec()).await.expect("put");
    assert_eq!(waits.lock().expect("waits").len(), 1);
}

/// A 503 (HTML body) is retried; repeated 503s exhaust the policy and fail
/// with a readable `Network` error that contains no HTML.
#[tokio::test]
async fn service_unavailable_is_retried_then_reported() {
    let fake = FakeDropbox::start().await;
    let (a, _) = adaptor(&fake).await;
    fake.with_state(|s| s.faults.push_back(Fault::unavailable()));
    a.put(&chunk_key("aa"), b"x".to_vec())
        .await
        .expect("put after 503");

    fake.with_state(|s| {
        for _ in 0..4 {
            s.faults.push_back(Fault::unavailable());
        }
    });
    let err = a.get(&chunk_key("aa")).await.expect_err("exhausted");
    let msg = err.to_string();
    assert!(matches!(err, AppError::Network { .. }), "{err:?}");
    assert!(!msg.contains('<'), "{msg}");
    assert_eq!(
        fake.with_state(|s| s.count("files/download")),
        4,
        "max_attempts"
    );
}

/// A dropped connection (no response) is retried and the operation succeeds.
#[tokio::test]
async fn dropped_connection_is_retried() {
    let fake = FakeDropbox::start().await;
    let (a, waits) = adaptor(&fake).await;
    a.put(&chunk_key("aa"), b"data".to_vec())
        .await
        .expect("put");
    fake.with_state(|s| s.faults.push_back(Fault::Drop));
    assert_eq!(a.get(&chunk_key("aa")).await.expect("get"), b"data");
    assert_eq!(waits.lock().expect("waits").len(), 1);
}

/// Dropbox paths are case-insensitive: writing `AbC` then `abc` hits the same
/// file (second write overwrites), and the first spelling is listed. Chunk
/// names are lowercase hex, so real chunks never collide this way.
#[tokio::test]
async fn case_insensitive_paths_collide() {
    let fake = FakeDropbox::start().await;
    let (a, _) = adaptor(&fake).await;
    a.put(&chunk_key("AbC"), b"first".to_vec())
        .await
        .expect("put");
    a.put(&chunk_key("abc"), b"second".to_vec())
        .await
        .expect("put");
    assert_eq!(a.get(&chunk_key("ABC")).await.expect("get"), b"second");
    let listed = a
        .list(&ObjectKey::new(format!("{USER}/")))
        .await
        .expect("list");
    assert_eq!(listed, vec![chunk_key("AbC")]);
}

/// Odd characters (spaces, unicode, emoji, quotes, `%`, `#`) reach Dropbox
/// intact through the ASCII-escaped `Dropbox-API-Arg` header.
#[tokio::test]
async fn odd_characters_roundtrip() {
    let fake = FakeDropbox::start().await;
    let (a, _) = adaptor(&fake).await;
    let name = "naïve \"quote\" 100% #1 😀 日本";
    a.put(&chunk_key(name), b"odd".to_vec()).await.expect("put");
    assert!(fake.with_state(|s| s.last_api_arg.as_deref().is_some_and(str::is_ascii)));
    assert_eq!(a.get(&chunk_key(name)).await.expect("get"), b"odd");
    assert!(a.exists(&chunk_key(name)).await.expect("exists"));
}

/// Long names: one at the limit the fake models works; a longer one gets a
/// non-retried `malformed_path` error with a readable message.
#[tokio::test]
async fn long_names_are_handled() {
    let fake = FakeDropbox::start().await;
    let (a, waits) = adaptor(&fake).await;
    let ok = "a".repeat(MAX_COMPONENT_LEN);
    a.put(&chunk_key(&ok), b"x".to_vec()).await.expect("put");
    let too_long = "b".repeat(MAX_COMPONENT_LEN + 1);
    let err = a
        .put(&chunk_key(&too_long), b"x".to_vec())
        .await
        .expect_err("too long");
    assert!(matches!(err, AppError::Internal { .. }), "{err:?}");
    assert!(err.to_string().contains("malformed_path"));
    assert!(waits.lock().expect("waits").is_empty());
}

/// Unsafe keys are rejected before any request is sent.
#[tokio::test]
async fn invalid_keys_fail_before_any_request() {
    let fake = FakeDropbox::start().await;
    let (a, _) = adaptor(&fake).await;
    let err = a
        .put(&ObjectKey::new(format!("{USER}/..")), vec![])
        .await
        .expect_err("bad");
    assert!(matches!(err, AppError::Internal { .. }));
    assert_eq!(fake.with_state(|s| s.count("files/upload")), 0);
}

/// Token endpoint outage: 503s are retried during construction, and an outage
/// longer than the policy fails with `Network` (not `AuthTokenExpired`).
#[tokio::test]
async fn token_endpoint_outage_is_retried_then_reported() {
    let fake = FakeDropbox::start().await;
    fake.with_state(|s| s.fail_token_requests = 2);
    let (a, waits) = adaptor(&fake).await;
    assert_eq!(fake.with_state(|s| s.token_requests), 3);
    assert_eq!(waits.lock().expect("waits").len(), 2);
    drop(a);

    fake.with_state(|s| s.fail_token_requests = 10);
    let result = DropboxStorageAdaptor::with_endpoints(
        creds(),
        Uuid::now_v7(),
        fake.endpoints(),
        zero_delay_retry(Arc::default()),
    )
    .await;
    assert!(matches!(result, Err(AppError::Network { .. })));
}

/// Unreachable endpoints at build time fail with `Network` after the retries.
#[tokio::test]
async fn unreachable_token_endpoint_fails_build_with_network_error() {
    let endpoints = DropboxEndpoints {
        api: "http://127.0.0.1:9".into(),
        content: "http://127.0.0.1:9".into(),
        token: "http://127.0.0.1:9/oauth2/token".into(),
    };
    let result = DropboxStorageAdaptor::with_endpoints(
        creds(),
        Uuid::now_v7(),
        endpoints,
        zero_delay_retry(Arc::default()),
    )
    .await;
    assert!(matches!(result, Err(AppError::Network { .. })));
}

/// The upload request carries the ASCII arg header, overwrite mode, the content
/// hash, and a deadline sized for the payload.
#[tokio::test]
async fn upload_request_shape() {
    let fake = FakeDropbox::start().await;
    let (a, _) = adaptor(&fake).await;
    let data = vec![1u8; 1000];
    let request = a
        .upload_request("/cloudless/u/é", "tok", data.clone())
        .expect("builder")
        .build()
        .expect("request");
    let arg = request
        .headers()
        .get("Dropbox-API-Arg")
        .expect("arg header")
        .to_str()
        .expect("ascii");
    let parsed: serde_json::Value = serde_json::from_str(arg).expect("json");
    assert_eq!(parsed["mode"], "overwrite");
    assert_eq!(parsed["path"], "/cloudless/u/é");
    assert_eq!(parsed["content_hash"], dropbox_content_hash(&data));
    assert_eq!(
        request.timeout().copied(),
        Some(transfer_deadline_for_len(1000))
    );
    let download = a.download_request("/p", "tok").build().expect("request");
    assert_eq!(download.timeout().copied(), Some(max_object_deadline()));
}
