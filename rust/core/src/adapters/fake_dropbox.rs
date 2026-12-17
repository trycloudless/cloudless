//! Test-only fake of the Dropbox OAuth token endpoint and the parts of the
//! Dropbox v2 HTTP API that [`DropboxStorageAdaptor`] uses, served over plain
//! HTTP on 127.0.0.1.
//!
//! A real Dropbox account is not available in unit tests, so this fake models
//! the behaviour the adaptor depends on:
//!
//! - bearer tokens issued by `/oauth2/token` (refresh grant), with knobs for a
//!   revoked refresh token, a token-endpoint outage and mid-job revocation;
//! - files keyed **case-insensitively** by path (like Dropbox's `path_lower`)
//!   while keeping the first spelling for listings (`path_display`);
//! - `Dropbox-API-Arg` must be ASCII (non-ASCII sent raw is answered 400);
//! - 409 endpoint errors with Dropbox-shaped `error_summary`s (`path/not_found/`,
//!   `path_lookup/not_found/`, `path/malformed_path/`, `content_hash_mismatch/`);
//! - scripted faults for the next API requests: any status with headers and a
//!   body (429 + `Retry-After`, 503 HTML, 409 write contention) or a dropped
//!   connection;
//! - `list_folder` paging with a small page size so `/continue` is exercised.
//!
//! Path length: Dropbox documents no API limit. The fake rejects path
//! components over [`MAX_COMPONENT_LEN`] bytes with `path/malformed_path/` only
//! to exercise the adaptor's handling of a non-retryable path error.
//!
//! It is a small HTTP/1.1 server on tokio with keep-alive and `Content-Length`
//! bodies (what reqwest sends); no extra dependency.
//!
//! [`DropboxStorageAdaptor`]: crate::adapters::dropbox_storage_adaptor::DropboxStorageAdaptor

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::adapters::dropbox_storage_adaptor::{DropboxEndpoints, dropbox_content_hash};

/// Longest path component the fake accepts (see the module docs).
pub(crate) const MAX_COMPONENT_LEN: usize = 255;

/// A scripted answer for the next API (non-token) request.
#[derive(Debug, Clone)]
pub(crate) enum Fault {
    /// Answer with this status, extra headers and body.
    Status {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
    },
    /// Close the connection without answering.
    Drop,
}

impl Fault {
    /// A 429 `too_many_requests` with `Retry-After: secs`.
    pub(crate) fn rate_limited(secs: u64) -> Self {
        Fault::Status {
            status: 429,
            headers: vec![("Retry-After".into(), secs.to_string())],
            body: format!(
                r#"{{"error_summary":"too_many_requests/","error":{{"reason":{{".tag":"too_many_requests"}},"retry_after":{secs}}}}}"#
            ),
        }
    }

    /// A 503 with an HTML body (what a load balancer error page looks like).
    pub(crate) fn unavailable() -> Self {
        Fault::Status {
            status: 503,
            headers: vec![],
            body: "<html><body>Service Unavailable</body></html>".into(),
        }
    }
}

/// One stored file.
#[derive(Debug, Clone)]
pub(crate) struct StoredFile {
    /// The path as first written (Dropbox keeps the first spelling).
    pub display_path: String,
    pub data: Vec<u8>,
}

/// What the fake saw, plus the knobs a test can turn.
#[derive(Debug, Default)]
pub(crate) struct FakeDropboxState {
    // ── Counters ──────────────────────────────────────────────────
    /// Requests to the token endpoint (successful or not).
    pub token_requests: usize,
    /// API requests answered 401.
    pub unauthorized: usize,
    /// API requests by endpoint (`files/upload`, ...), including faulted ones.
    pub calls: HashMap<String, usize>,

    // ── Knobs ─────────────────────────────────────────────────────
    /// Token requests answer 400 `invalid_grant` (app unlinked / token revoked).
    pub reject_refresh_token: bool,
    /// The next N token requests answer 503 (Dropbox auth outage).
    pub fail_token_requests: usize,
    /// Every API request answers 401 even with a fresh token (e.g. a scope the
    /// app lacks): the adaptor must refresh once and then stop.
    pub always_unauthorized: bool,
    /// The next API requests get these answers, in order, before normal handling.
    pub faults: VecDeque<Fault>,
    /// Entries per `list_folder` page.
    pub list_page_size: usize,
    /// `expires_in` in token responses.
    pub expires_in: u64,
    /// Last `Dropbox-API-Arg` header seen (raw), for header-encoding checks.
    pub last_api_arg: Option<String>,

    // ── Internal ──────────────────────────────────────────────────
    tokens_issued: usize,
    valid_tokens: HashSet<String>,
    /// `path_lower -> file`. Sorted so listings are deterministic.
    pub files: BTreeMap<String, StoredFile>,
    /// `cursor -> remaining entry names`.
    cursors: HashMap<String, Vec<String>>,
}

impl FakeDropboxState {
    /// Makes every token issued so far invalid (the next API call gets a 401).
    pub(crate) fn expire_access_tokens(&mut self) {
        self.valid_tokens.clear();
    }

    /// How many times `endpoint` (e.g. `files/upload`) was called.
    pub(crate) fn count(&self, endpoint: &str) -> usize {
        self.calls.get(endpoint).copied().unwrap_or(0)
    }
}

/// A running fake. The server task stops when this is dropped.
pub(crate) struct FakeDropbox {
    addr: SocketAddr,
    state: Arc<Mutex<FakeDropboxState>>,
    task: JoinHandle<()>,
}

impl Drop for FakeDropbox {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeDropbox {
    /// Starts the fake on an ephemeral port. Tokens last four hours like Dropbox's.
    pub(crate) async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake dropbox");
        let addr = listener.local_addr().expect("fake dropbox addr");
        let state = Arc::new(Mutex::new(FakeDropboxState {
            expires_in: 14_400,
            list_page_size: 2,
            ..FakeDropboxState::default()
        }));
        let accept_state = state.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve_connection(stream, accept_state.clone()));
            }
        });
        Self { addr, state, task }
    }

    /// Endpoints that point the adaptor at this fake.
    pub(crate) fn endpoints(&self) -> DropboxEndpoints {
        DropboxEndpoints {
            api: format!("http://{}", self.addr),
            content: format!("http://{}", self.addr),
            token: format!("http://{}/oauth2/token", self.addr),
        }
    }

    /// Runs `f` with the locked state (read counters or turn knobs).
    pub(crate) fn with_state<T>(&self, f: impl FnOnce(&mut FakeDropboxState) -> T) -> T {
        f(&mut self.state.lock().expect("state"))
    }
}

/// One parsed request.
struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

/// One answer: status, extra headers, body. `None` drops the connection.
type Answer = Option<(u16, Vec<(String, String)>, Vec<u8>)>;

/// Serves keep-alive requests on one connection until the client closes it.
async fn serve_connection(mut stream: TcpStream, state: Arc<Mutex<FakeDropboxState>>) {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let Some(request) = read_request(&mut stream, &mut buf).await else {
            return;
        };
        let Some((status, headers, body)) = route(&request, &state) else {
            // Dropped connection: close without a response.
            let _ = stream.shutdown().await;
            return;
        };
        let mut head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\n", body.len());
        for (k, v) in headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        if stream.write_all(head.as_bytes()).await.is_err()
            || stream.write_all(&body).await.is_err()
        {
            return;
        }
    }
}

/// Reads one request (head and `Content-Length` body), keeping leftovers in `buf`.
async fn read_request(stream: &mut TcpStream, buf: &mut Vec<u8>) -> Option<Request> {
    let head_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        read_more(stream, buf).await?;
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    buf.drain(..head_end + 4);
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next()?.split(' ');
    let method = request_line.next()?.to_string();
    let path = request_line.next()?.to_string();
    let headers: HashMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while buf.len() < len {
        read_more(stream, buf).await?;
    }
    let body = buf.drain(..len).collect();
    Some(Request {
        method,
        path,
        headers,
        body,
    })
}

/// Appends whatever the socket has to `buf`; `None` once the peer closed.
async fn read_more(stream: &mut TcpStream, buf: &mut Vec<u8>) -> Option<()> {
    let mut chunk = [0u8; 16 * 1024];
    let n = stream.read(&mut chunk).await.ok()?;
    if n == 0 {
        return None;
    }
    buf.extend_from_slice(&chunk[..n]);
    Some(())
}

/// A JSON answer with the given status.
fn json(status: u16, value: serde_json::Value) -> Answer {
    Some((
        status,
        vec![("Content-Type".into(), "application/json".into())],
        value.to_string().into_bytes(),
    ))
}

/// A Dropbox endpoint error (409) with `error_summary` = `summary`.
fn conflict(summary: &str) -> Answer {
    json(
        409,
        serde_json::json!({ "error_summary": summary, "error": { ".tag": summary } }),
    )
}

/// Checks a Dropbox path the way the fake models Dropbox: absolute, no empty
/// or dot components, no backslash, components at most [`MAX_COMPONENT_LEN`].
fn path_ok(path: &str) -> bool {
    path.starts_with('/')
        && path[1..].split('/').all(|c| {
            !c.is_empty()
                && c != "."
                && c != ".."
                && !c.contains('\\')
                && c.len() <= MAX_COMPONENT_LEN
        })
}

/// Answers one request and updates the counters.
fn route(request: &Request, state: &Arc<Mutex<FakeDropboxState>>) -> Answer {
    let mut s = state.lock().expect("state");

    if request.method == "POST" && request.path == "/oauth2/token" {
        s.token_requests += 1;
        let form: HashMap<String, String> = url::form_urlencoded::parse(&request.body)
            .into_owned()
            .collect();
        assert_eq!(
            form.get("grant_type").map(String::as_str),
            Some("refresh_token")
        );
        assert!(
            form.contains_key("client_id"),
            "PKCE refresh needs client_id"
        );
        assert!(!form.contains_key("client_secret"), "no app secret is sent");
        if s.reject_refresh_token {
            return json(
                400,
                serde_json::json!({"error":"invalid_grant","error_description":"refresh token is invalid or revoked"}),
            );
        }
        if s.fail_token_requests > 0 {
            s.fail_token_requests -= 1;
            return Some((503, vec![], b"<html>down</html>".to_vec()));
        }
        s.tokens_issued += 1;
        let token = format!("fake-dbx-access-{}", s.tokens_issued);
        s.valid_tokens.insert(token.clone());
        return json(
            200,
            serde_json::json!({ "access_token": token, "expires_in": s.expires_in, "token_type": "bearer" }),
        );
    }

    let endpoint = request.path.trim_start_matches("/2/").to_string();
    *s.calls.entry(endpoint.clone()).or_default() += 1;

    let bearer = request
        .headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_string();
    if s.always_unauthorized || !s.valid_tokens.contains(&bearer) {
        s.unauthorized += 1;
        return json(
            401,
            serde_json::json!({"error_summary":"expired_access_token/","error":{".tag":"expired_access_token"}}),
        );
    }

    if let Some(fault) = s.faults.pop_front() {
        return match fault {
            Fault::Drop => None,
            Fault::Status {
                status,
                headers,
                body,
            } => Some((status, headers, body.into_bytes())),
        };
    }

    // Arguments: the Dropbox-API-Arg header (content endpoints) or the JSON body.
    let arg: serde_json::Value = match request.headers.get("dropbox-api-arg") {
        Some(raw) => {
            s.last_api_arg = Some(raw.clone());
            if !raw.is_ascii() {
                return Some((400, vec![], b"Dropbox-API-Arg must be ASCII".to_vec()));
            }
            serde_json::from_str(raw).unwrap_or_default()
        }
        None => serde_json::from_slice(&request.body).unwrap_or_default(),
    };
    let path = arg["path"].as_str().unwrap_or_default().to_string();
    let lower = path.to_lowercase();

    match endpoint.as_str() {
        "files/upload" => {
            if !path_ok(&path) {
                return conflict("path/malformed_path/");
            }
            if let Some(expected) = arg["content_hash"].as_str()
                && expected != dropbox_content_hash(&request.body)
            {
                return conflict("content_hash_mismatch/");
            }
            assert_eq!(arg["mode"], "overwrite");
            let display_path = s
                .files
                .get(&lower)
                .map(|f| f.display_path.clone())
                .unwrap_or_else(|| path.clone());
            let name = display_path
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string();
            s.files.insert(
                lower,
                StoredFile {
                    display_path: display_path.clone(),
                    data: request.body.clone(),
                },
            );
            json(
                200,
                serde_json::json!({ "name": name, "path_display": display_path, "size": request.body.len() }),
            )
        }
        "files/download" => match s.files.get(&lower) {
            Some(file) => Some((200, vec![], file.data.clone())),
            None => conflict("path/not_found/"),
        },
        "files/get_metadata" => {
            if let Some(file) = s.files.get(&lower) {
                return json(
                    200,
                    serde_json::json!({ ".tag": "file", "path_display": file.display_path }),
                );
            }
            let folder_prefix = format!("{lower}/");
            if !lower.is_empty() && s.files.keys().any(|k| k.starts_with(&folder_prefix)) {
                return json(200, serde_json::json!({ ".tag": "folder" }));
            }
            conflict("path/not_found/")
        }
        "files/delete_v2" => match s.files.remove(&lower) {
            Some(_) => json(200, serde_json::json!({ "metadata": { ".tag": "file" } })),
            None => conflict("path_lookup/not_found/"),
        },
        "files/list_folder" => {
            let prefix = format!("{lower}/");
            let names: Vec<String> = s
                .files
                .iter()
                .filter(|(k, _)| k.starts_with(&prefix) && !k[prefix.len()..].contains('/'))
                .map(|(_, f)| {
                    f.display_path
                        .rsplit('/')
                        .next()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect();
            if names.is_empty() {
                return conflict("path/not_found/");
            }
            list_page(&mut s, names)
        }
        "files/list_folder/continue" => {
            let cursor = arg["cursor"].as_str().unwrap_or_default().to_string();
            match s.cursors.remove(&cursor) {
                Some(rest) => list_page(&mut s, rest),
                None => conflict("reset/"),
            }
        }
        _ => Some((404, vec![], Vec::new())),
    }
}

/// Answers one `list_folder` page and stores the rest behind a cursor.
fn list_page(s: &mut FakeDropboxState, mut names: Vec<String>) -> Answer {
    let rest = names.split_off(names.len().min(s.list_page_size.max(1)));
    let has_more = !rest.is_empty();
    let cursor = format!(
        "cursor-{}",
        s.cursors.len() + s.count("files/list_folder/continue")
    );
    if has_more {
        s.cursors.insert(cursor.clone(), rest);
    }
    let entries: Vec<_> = names
        .into_iter()
        .map(|n| serde_json::json!({ ".tag": "file", "name": n }))
        .collect();
    json(
        200,
        serde_json::json!({ "entries": entries, "cursor": cursor, "has_more": has_more }),
    )
}
