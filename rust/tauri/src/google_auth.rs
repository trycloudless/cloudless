use api_types::remote_storage::GoogleDriveCredentials;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::Rng;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};

use crate::error::{TauriError, TauriResult};
use crate::oauth_flow::{accept_callback, bind_loopback, OAuthFlowGuard, OAUTH_CALLBACK_TIMEOUT};

const AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const DRIVE_API: &str = "https://www.googleapis.com/drive/v3/files";
const USERINFO_ENDPOINT: &str = "https://www.googleapis.com/oauth2/v1/userinfo";
/// OAuth scopes: drive.file for backup storage, openid+email for identity verification during reauth.
const SCOPE: &str = "https://www.googleapis.com/auth/drive.file openid email";
/// The scope CloudLess needs to read and write its backup folder.
const DRIVE_FILE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
/// Shown when the user signs in but leaves the Drive checkbox unticked on Google's
/// consent screen. Sent as [`TauriError::PermissionNotGranted`]: a newer UI shows
/// it in a calm notice with "Try again", an older UI shows it as-is.
const DRIVE_SCOPE_NOT_GRANTED: &str = "Google Drive permission is needed. On Google's \
     screen, tick the box that lets CloudLess see, edit, create and delete the files it uses, \
     then try again.";

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    /// Space-separated scopes the user actually granted. Google lets users
    /// untick individual scopes, so this can be narrower than [`SCOPE`].
    scope: Option<String>,
}

/// Returns `true` when the token response shows the Drive scope was not granted.
///
/// A missing `scope` field is treated as granted: Google normally includes it,
/// and if it doesn't, the first Drive call will surface any problem.
fn drive_scope_missing(granted: Option<&str>) -> bool {
    granted.is_some_and(|scopes| !scopes.split_whitespace().any(|s| s == DRIVE_FILE_SCOPE))
}

/// Refuses a token that lacks the Drive scope with the typed "permission not
/// granted" error, so the add and reauth paths both get the friendly retry.
/// Only the granted scope list is logged (no email, no token).
fn require_drive_scope(granted: Option<&str>) -> TauriResult<()> {
    if drive_scope_missing(granted) {
        tracing::warn!(granted = ?granted, "Google Drive scope not granted");
        return Err(TauriError::permission_not_granted(DRIVE_SCOPE_NOT_GRANTED));
    }
    Ok(())
}

#[derive(Deserialize)]
struct FileListResponse {
    files: Option<Vec<FileResource>>,
}

#[derive(Deserialize)]
struct FileResource {
    id: String,
}

#[derive(Deserialize)]
struct CreateFileResponse {
    id: String,
}

/// Google userinfo API response.
/// Used to capture the stable account ID and email for identity verification.
#[derive(Deserialize)]
struct GoogleUserInfo {
    /// Stable Google account identifier (never changes for a given account).
    id: String,
    /// Google account email address.
    email: String,
}

/// Generates a cryptographically random URL-safe string of `len` bytes.
fn random_url_safe(len: usize) -> String {
    let bytes: Vec<u8> = rand::rng().random_iter::<u8>().take(len).collect();
    URL_SAFE_NO_PAD.encode(&bytes)
}

/// Returns the Google OAuth client secret, read from the `GOOGLE_CLIENT_SECRET`
/// env var at runtime or baked in at build time (via `.env` + `build.rs`).
/// Empty values are treated as absent.
pub fn google_client_secret() -> Option<String> {
    std::env::var("GOOGLE_CLIENT_SECRET")
        .ok()
        .or_else(|| option_env!("GOOGLE_CLIENT_SECRET").map(String::from))
        .filter(|s| !s.trim().is_empty())
}

/// Builds the authorization-code token exchange form. `client_secret` is
/// included only when configured.
fn token_exchange_form<'a>(
    code: &'a str,
    client_id: &'a str,
    client_secret: Option<&'a str>,
    redirect_uri: &'a str,
    code_verifier: &'a str,
) -> Vec<(&'static str, &'a str)> {
    let mut form = vec![
        ("code", code),
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("grant_type", "authorization_code"),
        ("code_verifier", code_verifier),
    ];
    if let Some(secret) = client_secret {
        form.push(("client_secret", secret));
    }
    form
}

/// Runs the full Google Drive OAuth2 PKCE authorization flow.
///
/// 1. Starts a local HTTP listener on a random port.
/// 2. Opens the Google consent screen in the user's default browser.
/// 3. Captures the authorization code from the redirect callback.
/// 4. Exchanges the code for access + refresh tokens (PKCE, plus the client
///    secret when one is configured).
/// 5. Creates (or finds) the root backup folder in Google Drive.
/// 6. Returns [`GoogleDriveCredentials`] ready for encryption and storage.
///
/// Google's token endpoint still requires `client_secret` for "Desktop app"
/// OAuth clients, even with PKCE. For installed apps Google does not treat that
/// secret as confidential, so it is baked into the binary at build time (see
/// [`google_client_secret`]). It is sent only when configured.
///
/// `flow` registers this run as the one OAuth flow (UX-SETUP-05): its URL can be
/// reopened, and the wait stops when it is cancelled or after
/// [`OAUTH_CALLBACK_TIMEOUT`].
pub async fn google_drive_oauth_flow(
    app: &tauri::AppHandle,
    client_id: &str,
    client_secret: Option<&str>,
    flow: &OAuthFlowGuard,
) -> TauriResult<GoogleDriveCredentials> {
    // ── 1. Generate PKCE pair + state ───────────────────────────────
    let code_verifier = random_url_safe(64);
    let code_challenge = {
        let digest = Sha256::digest(code_verifier.as_bytes());
        URL_SAFE_NO_PAD.encode(digest)
    };
    let state = random_url_safe(32);

    // ── 2. Start local HTTP listener ────────────────────────────────
    let listener = bind_loopback("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://localhost:{}/callback", port);

    // ── 3. Build + open authorization URL ───────────────────────────
    let auth_url = format!(
        "{}?client_id={}&redirect_uri={}&response_type=code&scope={}\
         &access_type=offline&prompt=consent\
         &code_challenge={}&code_challenge_method=S256&state={}",
        AUTH_ENDPOINT,
        urlencoded(client_id),
        urlencoded(&redirect_uri),
        urlencoded(SCOPE),
        urlencoded(&code_challenge),
        urlencoded(&state),
    );

    flow.set_auth_url(&auth_url);
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(&auth_url, None::<&str>)
        .map_err(|e| TauriError::from(format!("Failed to open browser: {}", e)))?;

    // ── 4. Wait for the callback ────────────────────────────────────
    // Block on a std TCP accept in a spawn_blocking to avoid tying up
    // the async runtime.
    let expected_state = state.clone();
    let cancel = flow.cancel_token();
    let (auth_code, _) = tokio::task::spawn_blocking(move || -> TauriResult<(String, String)> {
        // Waits at most OAUTH_CALLBACK_TIMEOUT, and stops early on cancel.
        let stream = accept_callback(&listener, OAUTH_CALLBACK_TIMEOUT, &cancel)?;
        drop(listener); // stop listening after first connection
        stream
            .set_read_timeout(Some(OAUTH_CALLBACK_TIMEOUT))
            .map_err(|e| TauriError::from(e.to_string()))?;

        let mut reader = BufReader::new(&stream);
        let mut request_line = String::new();
        reader
            .read_line(&mut request_line)
            .map_err(|e| TauriError::from(format!("Failed to read request: {}", e)))?;

        // Parse GET /callback?code=...&state=... HTTP/1.1
        let path = request_line
            .split_whitespace()
            .nth(1)
            .ok_or_else(|| TauriError::from("Invalid HTTP request"))?
            .to_owned();

        // Send success response and close
        let html = "<html><body><h2>Authorization successful!</h2>\
                     <p>You can close this tab and return to CloudLess.</p></body></html>";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        );
        (&stream)
            .write_all(response.as_bytes())
            .map_err(|e| TauriError::from(format!("Failed to send response: {}", e)))?;
        stream
            .shutdown(std::net::Shutdown::Both)
            .ok();

        // Parse query parameters
        let query = path
            .split('?')
            .nth(1)
            .ok_or_else(|| TauriError::from("No query parameters in callback"))?;

        let mut code = None;
        let mut received_state = None;
        for param in query.split('&') {
            let mut kv = param.splitn(2, '=');
            match (kv.next(), kv.next()) {
                (Some("code"), Some(v)) => code = Some(urldecoded(v)),
                (Some("state"), Some(v)) => received_state = Some(urldecoded(v)),
                _ => {}
            }
        }

        // Check for error parameter
        if code.is_none() {
            for param in query.split('&') {
                let mut kv = param.splitn(2, '=');
                if let (Some("error"), Some(v)) = (kv.next(), kv.next()) {
                    return Err(TauriError::from(format!(
                        "Google authorization denied: {}",
                        urldecoded(v)
                    )));
                }
            }
        }

        let code =
            code.ok_or_else(|| TauriError::from("No authorization code in callback"))?;
        let received_state =
            received_state.ok_or_else(|| TauriError::from("No state in callback"))?;

        // Verify state
        if received_state != expected_state {
            return Err(TauriError::from("OAuth state mismatch — possible CSRF"));
        }

        Ok((code, received_state))
    })
    .await
    .map_err(|e| TauriError::from(format!("OAuth callback task failed: {}", e)))??;

    // ── 5. Exchange code for tokens ─────────────────────────────────
    let http = reqwest::Client::new();
    let form = token_exchange_form(
        &auth_code,
        client_id,
        client_secret,
        &redirect_uri,
        &code_verifier,
    );
    let token_resp = http
        .post(TOKEN_ENDPOINT)
        .form(&form)
        .send()
        .await
        .map_err(|e| TauriError::from(format!("Token exchange request failed: {}", e)))?;

    if !token_resp.status().is_success() {
        let body = token_resp.text().await.unwrap_or_default();
        return Err(TauriError::from(format!("Token exchange failed: {}", body)));
    }

    let tokens: TokenResponse = token_resp
        .json()
        .await
        .map_err(|e| TauriError::from(format!("Failed to parse token response: {}", e)))?;

    require_drive_scope(tokens.scope.as_deref())?;

    let refresh_token = tokens
        .refresh_token
        .ok_or_else(|| TauriError::from("No refresh token in response — ensure prompt=consent"))?;
    let access_token = tokens.access_token;

    // ── 6. Fetch Google user identity ─────────────────────────────────
    // Capture user ID and email for identity verification during reauth.
    let user_info = fetch_google_userinfo(&http, &access_token).await?;
    // Masked: the log is sent to support. The account id is not logged at all.
    tracing::info!(
        google_user_email = %crate::logging::mask_email(&user_info.email),
        "Captured Google account identity"
    );

    // ── 7. Find or create root backup folder ────────────────────────
    let root_folder_id = find_or_create_root_folder(&http, &access_token).await?;

    Ok(GoogleDriveCredentials {
        client_id: client_id.to_owned(),
        client_secret: client_secret.map(str::to_owned),
        refresh_token,
        root_folder_id,
        google_user_id: Some(user_info.id),
        google_user_email: Some(user_info.email),
    })
}

/// Fetches the Google account identity (user ID and email) from the userinfo endpoint.
/// The `id` field is a stable identifier that never changes for a given Google account,
/// making it suitable for identity verification during reauth.
async fn fetch_google_userinfo(
    http: &reqwest::Client,
    access_token: &str,
) -> TauriResult<GoogleUserInfo> {
    let resp = http
        .get(USERINFO_ENDPOINT)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| TauriError::from(format!("Failed to fetch Google userinfo: {}", e)))?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(TauriError::from(format!(
            "Google userinfo request failed: {}",
            body
        )));
    }

    resp.json::<GoogleUserInfo>()
        .await
        .map_err(|e| TauriError::from(format!("Failed to parse Google userinfo: {}", e)))
}

/// Searches for an existing "CloudLess Backups" folder, or creates one.
async fn find_or_create_root_folder(
    http: &reqwest::Client,
    access_token: &str,
) -> TauriResult<String> {
    let query =
        "name = 'CloudLess Backups' and mimeType = 'application/vnd.google-apps.folder' and trashed = false";

    let resp = http
        .get(DRIVE_API)
        .bearer_auth(access_token)
        .query(&[("q", query), ("fields", "files(id)")])
        .send()
        .await
        .map_err(|e| TauriError::from(format!("Drive folder search failed: {}", e)))?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(TauriError::from(format!(
            "Drive folder search failed: {}",
            body
        )));
    }

    let list: FileListResponse = resp
        .json()
        .await
        .map_err(|e| TauriError::from(format!("Failed to parse folder search: {}", e)))?;

    if let Some(files) = list.files {
        if let Some(folder) = files.into_iter().next() {
            tracing::info!("Found existing CloudLess Backups folder: {}", folder.id);
            return Ok(folder.id);
        }
    }

    // Create the folder
    let metadata = serde_json::json!({
        "name": "CloudLess Backups",
        "mimeType": "application/vnd.google-apps.folder",
    });

    let resp = http
        .post(DRIVE_API)
        .bearer_auth(access_token)
        .json(&metadata)
        .send()
        .await
        .map_err(|e| TauriError::from(format!("Drive folder creation failed: {}", e)))?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(TauriError::from(format!(
            "Drive folder creation failed: {}",
            body
        )));
    }

    let created: CreateFileResponse = resp
        .json()
        .await
        .map_err(|e| TauriError::from(format!("Failed to parse folder creation: {}", e)))?;

    tracing::info!("Created CloudLess Backups folder: {}", created.id);
    Ok(created.id)
}

/// Minimal percent-encoding for URL query parameters.
fn urlencoded(s: &str) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair("v", s)
        .finish()
        .strip_prefix("v=")
        .unwrap_or("")
        .to_owned()
}

/// Minimal percent-decoding for URL query parameter values.
fn urldecoded(s: &str) -> String {
    url::form_urlencoded::parse(s.as_bytes())
        .next()
        .map(|(k, v)| {
            if v.is_empty() {
                k.into_owned()
            } else {
                format!("{}={}", k, v)
            }
        })
        .unwrap_or_else(|| s.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a configured secret the form is PKCE-only.
    #[test]
    fn token_form_omits_secret_when_absent() {
        let form = token_exchange_form("code", "cid", None, "http://127.0.0.1:1", "verifier");
        assert!(form.iter().all(|(k, _)| *k != "client_secret"));
        assert!(form.contains(&("code_verifier", "verifier")));
        assert!(form.contains(&("grant_type", "authorization_code")));
    }

    /// Google requires client_secret for Desktop clients; it must be sent when set.
    #[test]
    fn token_form_includes_secret_when_present() {
        let form = token_exchange_form(
            "code",
            "cid",
            Some("s3cret"),
            "http://127.0.0.1:1",
            "verifier",
        );
        assert!(form.contains(&("client_secret", "s3cret")));
        assert!(form.contains(&("code_verifier", "verifier")));
    }

    /// All requested scopes granted: Drive is available.
    #[test]
    fn drive_scope_present_is_not_missing() {
        let granted = "openid https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/drive.file";
        assert!(!drive_scope_missing(Some(granted)));
    }

    /// User unticked the Drive checkbox: only identity scopes come back.
    #[test]
    fn drive_scope_unticked_is_missing() {
        let granted = "openid https://www.googleapis.com/auth/userinfo.email";
        assert!(drive_scope_missing(Some(granted)));
    }

    /// A similar-looking scope must not count as drive.file.
    #[test]
    fn drive_scope_requires_exact_match() {
        let granted = "openid https://www.googleapis.com/auth/drive.file.readonly";
        assert!(drive_scope_missing(Some(granted)));
    }

    /// No scope field in the response: don't block, let the Drive call decide.
    #[test]
    fn drive_scope_absent_field_is_not_missing() {
        assert!(!drive_scope_missing(None));
    }

    /// Only the identity scopes, without the userinfo URL form: still missing.
    #[test]
    fn drive_scope_only_openid_email_is_missing() {
        assert!(drive_scope_missing(Some("openid email")));
    }

    /// Drive scope among several others, in any position: present.
    #[test]
    fn drive_scope_among_others_is_not_missing() {
        let granted = "https://www.googleapis.com/auth/drive.file openid email";
        assert!(!drive_scope_missing(Some(granted)));
    }

    /// An empty (or blank) scope list means nothing was granted: missing.
    #[test]
    fn drive_scope_empty_is_missing() {
        assert!(drive_scope_missing(Some("")));
        assert!(drive_scope_missing(Some("   ")));
    }

    /// The unticked box becomes the typed "permission not granted" error (not a
    /// plain internal string), carrying the curated retry text.
    #[test]
    fn missing_drive_scope_is_permission_not_granted() {
        let err = require_drive_scope(Some("openid email")).expect_err("must refuse");
        assert!(matches!(
            err,
            TauriError::PermissionNotGranted { ref message } if message == DRIVE_SCOPE_NOT_GRANTED
        ));
        let v = serde_json::to_value(&err).expect("serialise");
        assert_eq!(v["reason"], "permission_not_granted");
        assert_eq!(v["user_facing"], true);
    }

    /// Granted (or no scope field at all): no error, the flow continues.
    #[test]
    fn present_or_absent_drive_scope_passes() {
        assert!(require_drive_scope(Some(DRIVE_FILE_SCOPE)).is_ok());
        assert!(require_drive_scope(None).is_ok());
    }

    /// The retry text says what to tick and has no OAuth jargon.
    #[test]
    fn not_granted_text_is_plain() {
        assert!(DRIVE_SCOPE_NOT_GRANTED.starts_with("Google Drive permission is needed."));
        assert!(DRIVE_SCOPE_NOT_GRANTED.contains("tick the box"));
        assert!(!DRIVE_SCOPE_NOT_GRANTED.contains("scope"));
        assert!(!DRIVE_SCOPE_NOT_GRANTED.contains("  "));
    }
}
