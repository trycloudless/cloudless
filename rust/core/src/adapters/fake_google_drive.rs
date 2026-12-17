//! Test-only fake of the Google OAuth token endpoint and the parts of the Drive v3
//! API the [`GoogleDriveStorageAdaptor`] uses, served over plain HTTP on 127.0.0.1.
//!
//! Why it exists: a real Google run is not possible in unit tests (no credentials),
//! but the cost of a Drive backup is dominated by *how many* requests it makes per
//! file (token refreshes, folder lookups, new connections). This fake counts them,
//! so tests can pin "one token refresh per job, not per file" as numbers.
//!
//! It is a deliberately tiny HTTP/1.1 server on top of tokio (no extra dependency):
//! keep-alive, `Content-Length` and chunked request bodies, JSON responses. It keeps
//! folders and files in memory so a search after a create finds the object.
//!
//! It also answers the few Microsoft Graph app-folder calls the OneDrive adaptor
//! makes (`/me/drive/special/approot:/{path}` metadata, `:/content` upload and
//! download, delete), keeping objects in memory, and can play back a script of
//! failures (429, 503, dropped connections) so retry and 401 handling can be
//! tested end to end without a real account.
//!
//! [`GoogleDriveStorageAdaptor`]: crate::adapters::google_drive_storage_adaptor::GoogleDriveStorageAdaptor

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::adapters::google_drive_storage_adaptor::GoogleDriveEndpoints;

/// What the fake saw, plus the knobs a test can turn.
#[derive(Debug, Default)]
pub(crate) struct FakeDriveState {
    // ── Counters ──────────────────────────────────────────────────
    /// TCP connections accepted (each one is a new TCP + TLS handshake in production).
    pub connections: usize,
    /// Requests to the OAuth token endpoint (successful or not).
    pub token_requests: usize,
    /// Folder searches (`mimeType = folder` queries).
    pub folder_searches: usize,
    /// Folder creations.
    pub folder_creates: usize,
    /// File searches by name (dedup `exists` checks and the pre-upload search).
    pub file_searches: usize,
    /// Uploads (multipart create or media PATCH).
    pub uploads: usize,
    /// Drive requests answered with 401.
    pub unauthorized: usize,
    /// Requests to the Microsoft Graph drive API (`/me/drive...`), counted before
    /// the bearer check, so every attempt (401s and scripted failures included) shows.
    pub graph_requests: usize,

    // ── Knobs ─────────────────────────────────────────────────────
    /// The next N token requests answer 500 (simulates a Google outage).
    pub fail_token_requests: usize,
    /// Token requests answer 400 `invalid_grant` (the user revoked access).
    pub reject_refresh_token: bool,
    /// After this many tokens were issued, further token requests answer 400
    /// `invalid_grant` (access revoked in the middle of a job).
    pub max_tokens_issued: Option<usize>,
    /// `expires_in` (seconds) put in each token response.
    pub expires_in: u64,
    /// After this many authorised Drive requests, every token issued so far stops
    /// being accepted (one time): the next request gets a 401.
    pub revoke_tokens_after_drive_requests: Option<usize>,
    /// Replies played back, in order, to the next authorised API requests before
    /// normal routing (e.g. two 503s then real handling). Token requests are not affected.
    pub scripted_replies: VecDeque<ScriptedReply>,

    // ── Internal ──────────────────────────────────────────────────
    drive_requests: usize,
    tokens_issued: usize,
    next_id: usize,
    valid_tokens: HashSet<String>,
    /// `(parent id, name) -> folder id`.
    folders: HashMap<(String, String), String>,
    /// `(parent id, name) -> file id`.
    files: HashMap<(String, String), String>,
    /// Microsoft Graph app-folder path (after `approot:/`) -> content.
    graph_objects: HashMap<String, Vec<u8>>,
}

/// One scripted reply for [`FakeDriveState::scripted_replies`].
#[derive(Debug, Clone)]
pub(crate) enum ScriptedReply {
    /// Answer with this status and JSON body.
    Status(u16, &'static str),
    /// Close the connection without answering (a dropped home connection).
    DropConnection,
}

/// What [`route`] decided: a response, or hang up.
enum Reply {
    Respond(u16, Vec<u8>),
    Drop,
}

/// Shorthand for a response with a text/JSON body.
fn respond(status: u16, body: impl Into<String>) -> Reply {
    Reply::Respond(status, body.into().into_bytes())
}

/// A running fake. The server task stops when this is dropped.
pub(crate) struct FakeGoogleDrive {
    addr: SocketAddr,
    pub(crate) state: Arc<Mutex<FakeDriveState>>,
    task: JoinHandle<()>,
}

impl Drop for FakeGoogleDrive {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeGoogleDrive {
    /// Starts the fake on an ephemeral port. Tokens last one hour by default,
    /// like Google's.
    pub(crate) async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake drive");
        let addr = listener.local_addr().expect("fake drive addr");
        let state = Arc::new(Mutex::new(FakeDriveState {
            expires_in: 3600,
            ..FakeDriveState::default()
        }));
        let accept_state = state.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                accept_state.lock().expect("state").connections += 1;
                tokio::spawn(serve_connection(stream, accept_state.clone()));
            }
        });
        Self { addr, state, task }
    }

    /// Endpoints that point the adaptor at this fake.
    pub(crate) fn endpoints(&self) -> GoogleDriveEndpoints {
        GoogleDriveEndpoints {
            drive_api: format!("http://{}/drive/v3/files", self.addr),
            upload_api: format!("http://{}/upload/drive/v3/files", self.addr),
            token: format!("http://{}/token", self.addr),
        }
    }

    /// Base URL of the fake (`http://127.0.0.1:port`), for adaptors that build
    /// their own paths (the token endpoint answers any `POST .../token`).
    pub(crate) fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Runs `f` with the locked state (read counters or turn knobs).
    pub(crate) fn with_state<T>(&self, f: impl FnOnce(&mut FakeDriveState) -> T) -> T {
        f(&mut self.state.lock().expect("state"))
    }
}

/// One parsed request.
struct Request {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

/// Serves keep-alive requests on one connection until the client closes it.
async fn serve_connection(mut stream: TcpStream, state: Arc<Mutex<FakeDriveState>>) {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let Some(request) = read_request(&mut stream, &mut buf).await else {
            return;
        };
        let (status, body) = match route(&request, &state) {
            Reply::Respond(status, body) => (status, body),
            Reply::Drop => return,
        };
        let reason = match status {
            200 => "OK",
            201 => "Created",
            204 => "No Content",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            429 => "Too Many Requests",
            503 => "Service Unavailable",
            _ => "Internal Server Error",
        };
        // One write per response: two small writes trip Nagle / delayed ACK and
        // make the client open extra connections, which would skew the counters.
        let mut response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        response.extend_from_slice(&body);
        if stream.write_all(&response).await.is_err() {
            return;
        }
    }
}

/// Reads one request (head and body) from `stream`, keeping leftover bytes in `buf`.
async fn read_request(stream: &mut TcpStream, buf: &mut Vec<u8>) -> Option<Request> {
    let head_end = loop {
        if let Some(pos) = find(buf, b"\r\n\r\n") {
            break pos;
        }
        read_more(stream, buf).await?;
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    buf.drain(..head_end + 4);
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next()?.split(' ');
    let method = request_line.next()?.to_string();
    let target = request_line.next()?.to_string();
    let headers: HashMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();

    let body = if let Some(len) = headers.get("content-length") {
        let len: usize = len.parse().ok()?;
        while buf.len() < len {
            read_more(stream, buf).await?;
        }
        buf.drain(..len).collect()
    } else if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.eq_ignore_ascii_case("chunked"))
    {
        let mut body = Vec::new();
        loop {
            let line_end = loop {
                if let Some(pos) = find(buf, b"\r\n") {
                    break pos;
                }
                read_more(stream, buf).await?;
            };
            let size_hex = String::from_utf8_lossy(&buf[..line_end]).to_string();
            let size = usize::from_str_radix(size_hex.split(';').next()?.trim(), 16).ok()?;
            buf.drain(..line_end + 2);
            while buf.len() < size + 2 {
                read_more(stream, buf).await?;
            }
            body.extend(buf.drain(..size));
            buf.drain(..2);
            if size == 0 {
                break body;
            }
        }
    } else {
        Vec::new()
    };
    Some(Request {
        method,
        target,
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

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Extracts `'value'` that follows `prefix` in a Drive `q` query.
fn quoted_after<'a>(q: &'a str, prefix: &str) -> Option<&'a str> {
    let start = q.find(prefix)? + prefix.len();
    let rest = &q[start..];
    let end = rest.find('\'')?;
    Some(&rest[..end])
}

/// Answers one request and updates the counters.
fn route(request: &Request, state: &Arc<Mutex<FakeDriveState>>) -> Reply {
    let mut s = state.lock().expect("state");
    let url = url::Url::parse(&format!("http://fake{}", request.target)).expect("target url");
    let path = url.path().to_string();
    let query: HashMap<String, String> = url.query_pairs().into_owned().collect();

    // OAuth token endpoint (Google's `/token`, or OneDrive's `.../oauth2/v2.0/token`).
    if request.method == "POST" && path.ends_with("/token") {
        s.token_requests += 1;
        if s.reject_refresh_token
            || s.max_tokens_issued
                .is_some_and(|max| s.tokens_issued >= max)
        {
            return respond(400, r#"{"error":"invalid_grant"}"#);
        }
        if s.fail_token_requests > 0 {
            s.fail_token_requests -= 1;
            return respond(500, r#"{"error":"backend_error"}"#);
        }
        s.tokens_issued += 1;
        let token = format!("fake-access-{}", s.tokens_issued);
        s.valid_tokens.insert(token.clone());
        return respond(
            200,
            serde_json::json!({
                "access_token": token,
                "expires_in": s.expires_in,
                "token_type": "Bearer",
            })
            .to_string(),
        );
    }

    if path.starts_with("/me/drive") {
        s.graph_requests += 1;
    }

    // Everything else is the Drive API and needs a currently valid bearer token.
    let bearer = request
        .headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_string();
    if !s.valid_tokens.contains(&bearer) {
        s.unauthorized += 1;
        return respond(401, r#"{"error":"unauthorized"}"#);
    }
    s.drive_requests += 1;
    if let Some(limit) = s.revoke_tokens_after_drive_requests
        && s.drive_requests > limit
    {
        s.revoke_tokens_after_drive_requests = None;
        s.valid_tokens.clear();
        s.unauthorized += 1;
        return respond(401, r#"{"error":"unauthorized"}"#);
    }

    if let Some(scripted) = s.scripted_replies.pop_front() {
        return match scripted {
            ScriptedReply::Status(status, body) => {
                if status == 401 {
                    s.unauthorized += 1;
                }
                respond(status, body)
            }
            ScriptedReply::DropConnection => Reply::Drop,
        };
    }

    if let Some(graph_path) = path.strip_prefix("/me/drive/special/approot:/") {
        return route_graph(&mut s, &request.method, graph_path, &request.body);
    }

    match (request.method.as_str(), path.as_str()) {
        ("GET", "/drive/v3/files") => {
            let q = query.get("q").cloned().unwrap_or_default();
            let parent = quoted_after(&q, "'").unwrap_or_default().to_string();
            let Some(name) = quoted_after(&q, "name = '") else {
                // Listing a folder: not needed by these tests.
                return respond(200, r#"{"files":[]}"#);
            };
            let key = (parent, name.to_string());
            let found = if q.contains("mimeType = 'application/vnd.google-apps.folder'") {
                s.folder_searches += 1;
                s.folders.get(&key).cloned()
            } else {
                s.file_searches += 1;
                s.files.get(&key).cloned()
            };
            let files: Vec<_> = found
                .into_iter()
                .map(|id| serde_json::json!({ "id": id }))
                .collect();
            respond(200, serde_json::json!({ "files": files }).to_string())
        }
        ("POST", "/drive/v3/files") => {
            let meta: serde_json::Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let (parent, name) = parent_and_name(&meta);
            s.folder_creates += 1;
            s.next_id += 1;
            let id = format!("folder-{}", s.next_id);
            s.folders.insert((parent, name), id.clone());
            respond(200, serde_json::json!({ "id": id }).to_string())
        }
        ("POST", "/upload/drive/v3/files") => {
            // Multipart: the metadata part is the one JSON line in the body.
            let text = String::from_utf8_lossy(&request.body).to_string();
            let meta: serde_json::Value = text
                .lines()
                .find(|l| l.starts_with('{'))
                .and_then(|l| serde_json::from_str(l).ok())
                .unwrap_or_default();
            let (parent, name) = parent_and_name(&meta);
            s.uploads += 1;
            s.next_id += 1;
            let id = format!("file-{}", s.next_id);
            s.files.insert((parent, name), id.clone());
            respond(200, serde_json::json!({ "id": id }).to_string())
        }
        ("PATCH", p) if p.starts_with("/upload/drive/v3/files/") => {
            s.uploads += 1;
            respond(200, r#"{"id":"patched"}"#)
        }
        ("DELETE", _) => respond(204, ""),
        _ => respond(404, r#"{"error":"not found"}"#),
    }
}

/// Microsoft Graph app-folder calls, `graph_path` being what follows `approot:/`:
/// `{path}:/content` (PUT stores, GET returns the bytes) and `{path}` (GET
/// metadata, DELETE removes). Unknown objects answer 404 like Graph does.
fn route_graph(s: &mut FakeDriveState, method: &str, graph_path: &str, body: &[u8]) -> Reply {
    if let Some(object) = graph_path.strip_suffix(":/content") {
        return match method {
            "PUT" => {
                s.graph_objects.insert(object.to_string(), body.to_vec());
                respond(201, r#"{"id":"item"}"#)
            }
            "GET" => match s.graph_objects.get(object) {
                Some(bytes) => Reply::Respond(200, bytes.clone()),
                None => respond(404, r#"{"error":{"code":"itemNotFound"}}"#),
            },
            _ => respond(404, r#"{"error":"not found"}"#),
        };
    }
    let exists = s.graph_objects.contains_key(graph_path);
    match (method, exists) {
        ("GET", true) => {
            let name = graph_path.rsplit('/').next().unwrap_or_default();
            respond(200, serde_json::json!({ "name": name }).to_string())
        }
        ("DELETE", true) => {
            s.graph_objects.remove(graph_path);
            respond(204, "")
        }
        _ => respond(404, r#"{"error":{"code":"itemNotFound"}}"#),
    }
}

/// Reads `name` and the first of `parents` from Drive file metadata.
fn parent_and_name(meta: &serde_json::Value) -> (String, String) {
    let name = meta["name"].as_str().unwrap_or_default().to_string();
    let parent = meta["parents"][0].as_str().unwrap_or_default().to_string();
    (parent, name)
}
